import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../collection/shelf.dart';
import '../core/core.dart';
import 'asking.dart';

/// Where this computer's other apps reach this one.
const hereOnly = 'pipe://bohio-app';

/// Where other computers do.
const fromAnywhere = 'tcp://0.0.0.0:7630';

/// The most apps that are shown as waiting.
const _mostKnocks = 32;

/// An app that is not let in and came.
typedef Knock = ({String app, String? from});

/// Machines of the person's that other apps use through this one, and the apps that ask to.
class Sharing extends ChangeNotifier {
  Sharing(this.core, this.shelf) {
    shelf.addListener(_follow);
    _follow();
  }

  final Core core;
  final Shelf shelf;

  /// Told when an app that is not let in came.
  void Function(Knock knock)? onKnock;

  /// Told when a machine did not open for an app, and why.
  void Function(Visit visit, String words)? onTrouble;

  /// Told when somebody has to answer before an app can go on.
  void Function(Visit visit)? onAsked;

  final _knocks = <String, Knock>{};
  final _visits = <int, Visit>{};
  List<String> _at = const [];
  bool _announce = true;
  Served? _served;
  String? _why;

  /// Where the apps are let in; null while they are not.
  Served? get served => _served;

  /// Why they are not, though they are to be.
  String? get why => _why;

  /// Whether they are to be let in, and also from other computers.
  bool get on => _at.isNotEmpty;
  bool get anywhere => _at.any((each) => !each.startsWith('pipe:'));

  /// Whether other computers on the local network are told of it.
  bool get announce => _announce;

  /// The apps that came and are not let in.
  List<Knock> get knocks => _knocks.values.toList();

  /// The machines that apps have open.
  List<Visit> get visits => _visits.values.toList();

  /// The machines that wait for an answer.
  Iterable<Visit> get asking =>
      _visits.values.where((each) => each.question != null);

  /// How many wait for the person.
  final waiting = ValueNotifier<int>(0);

  /// Lets apps in on this computer, [anywhere] too, or nowhere.
  Future<void> turn({required bool on, bool anywhere = false}) => shelf.choose(
    'share_at',
    on ? [hereOnly, if (anywhere) fromAnywhere] : null,
  );

  /// Tells the local network of it, or not.
  Future<void> tellOthers(bool announce) =>
      shelf.choose('announce', announce ? null : false);

  /// Follows what the person chose, here or in another program.
  void _follow() {
    // What is chosen for the app that serves is left alone by one that cannot.
    final at = core.serves
        ? shelf.choices.shareAt ?? const <String>[]
        : const <String>[];
    final announce = shelf.choices.announce ?? true;
    if (!listEquals(at, _at) || announce != _announce) {
      _at = at;
      _announce = announce;
      _served = null;
      _why = null;
      _last = _last
          .then((_) => _serve(at, announce))
          .then((_) {}, onError: (Object _) {});
    }
    final guests = {for (final each in shelf.shared().guests) each.id};
    _knocks.removeWhere((app, _) => guests.contains(app));
    _tell();
  }

  /// Done once the last change of who is let in is made.
  Future<void> _last = Future.value();
  bool _disposed = false;

  Future<void> _serve(List<String> at, bool announce) async {
    // Chosen otherwise by now: only the last counts.
    bool late() => _disposed || !identical(at, _at) || announce != _announce;
    if (late()) return;
    try {
      if (at.isEmpty) {
        await core.stopServing();
        _knocks.clear();
      } else {
        final served = await core.serve(at, announce: announce);
        if (late()) return;
        _served = served;
      }
    } on GuatiaoException catch (refusal) {
      if (late()) return;
      _why = refusal.message;
    }
    if (!_disposed) _tell();
  }

  /// Tries again to let them in, where that was refused.
  void again() {
    _at = const [];
    _follow();
  }

  /// Leaves the app that knocked outside. It is told of again when it comes again.
  void ignore(String app) {
    _knocks.remove(app);
    _tell();
  }

  /// Takes [event] if it is about this.
  bool take(NewsEventsItem event) {
    switch (event) {
      case NewsEventsItemKnocked(:final app, :final from):
        final isNew = !_knocks.containsKey(app);
        // Anybody may come; the first of a crowd are as good as the last.
        if (isNew && _knocks.length >= _mostKnocks) return true;
        final knock = _knocks[app] = (app: app, from: from);
        if (isNew) onKnock?.call(knock);
      case NewsEventsItemVisited(:final session, :final here):
        final id = session.toInt();
        if (!here && !_visits.containsKey(id)) return true;
        (_visits[id] ??= Visit(core, id)..addListener(_tell)).take(event);
      case NewsEventsItemAsked(:final session):
        final visit = _visits[session.toInt()];
        if (visit == null) return false;
        visit.take(event);
        onAsked?.call(visit);
      case NewsEventsItemWithdrawn(:final session):
        final visit = _visits[session.toInt()];
        if (visit == null) return false;
        visit.take(event);
      case NewsEventsItemNotice(:final session, :final words):
        final visit = _visits[session.toInt()];
        if (visit == null) return false;
        onTrouble?.call(visit, words);
        return true;
      case NewsEventsItemEnded(:final session):
        final visit = _visits.remove(session.toInt());
        if (visit == null) return false;
        visit
          ..removeListener(_tell)
          ..end();
      default:
        return false;
    }
    _tell();
    return true;
  }

  void _tell() {
    waiting.value = _knocks.length + asking.length;
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    shelf.removeListener(_follow);
    for (final each in _visits.values) {
      each
        ..removeListener(_tell)
        ..end();
    }
    waiting.dispose();
    super.dispose();
  }
}

/// A machine that apps opened through this one. It is kept for a while after the last of them left, and asks nothing then.
class Visit extends ChangeNotifier with Asking {
  Visit(this.core, this.id);

  @override
  final Core core;

  @override
  final int id;

  final _apps = <String, int>{};
  String? _connection;
  bool _isOver = false;

  /// The connection that opens it.
  String? get connection => _connection;

  /// The apps that have it open, by their ids.
  Iterable<String> get apps => _apps.keys;

  /// Whether nobody can open it any more.
  bool get isOver => _isOver;

  void take(NewsEventsItem event) {
    switch (event) {
      case NewsEventsItemVisited(:final app, :final connection, :final here):
        _connection = connection;
        // One app may be there more than once.
        final times = (_apps[app] ?? 0) + (here ? 1 : -1);
        times > 0 ? _apps[app] = times : _apps.remove(app);
      case NewsEventsItemAsked():
        asked(event);
        return;
      case NewsEventsItemWithdrawn(:final number):
        withdrawn(number.toInt());
        return;
      default:
        return;
    }
    notifyListeners();
  }

  /// Nobody can open it any more, and nothing of it waits.
  void end() {
    _isOver = true;
    dropQuestions();
    notifyListeners();
    dispose();
  }
}
