import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../collection/shelf.dart';
import '../core/core.dart';

/// How a machine is, as far as a TCP connection to it tells.
typedef Reach = NewsEventsItemCheckedReach;

/// How the machine of a connection was at [when].
class Reached {
  const Reached(this.reach, this.words, this.when, this._place);

  final Reach reach;

  /// Why, as the core or the system says it; empty when there is no more to say.
  final String words;
  final DateTime when;

  /// Where the connection led then.
  final String _place;
}

/// Whether the machines of what is kept answer.
///
/// Nobody is asked before the person turns it on, which counts for as long as the app runs: on a network that is watched
/// it looks like somebody who tries its doors. Then each is asked once, again when its connection leads elsewhere, and
/// when the person wants it. Nothing asks by itself as time goes by.
class Reaches extends ChangeNotifier {
  Reaches(this.core, this.shelf, {this.now = DateTime.now});

  /// How old an answer is before the same machine is asked again.
  static const fresh = Duration(seconds: 30);

  final Core core;
  final Shelf shelf;
  final DateTime Function() now;

  final _known = <String, Reached>{};

  /// Where each connection leads that is looked at, by the number of the check.
  final _checks = <int, Map<String, String>>{};

  /// The same of the checks whose numbers are on their way.
  final _asking = <Map<String, String>>{};
  bool _on = false;

  bool get on => _on;

  Iterable<Map<String, String>> get _looks =>
      _checks.values.followedBy(_asking);

  bool get looking => _looks.isNotEmpty;

  void turn({required bool on}) {
    if (on == _on) return;
    _on = on;
    if (on) {
      shelf.addListener(_follow);
      _follow();
    } else {
      shelf.removeListener(_follow);
      _stop();
      _known.clear();
    }
    notifyListeners();
  }

  /// How the machine of the connection [id] was; null while that is not known.
  Reached? of(String id) => _known[id];

  /// Whether the connection [id] is being looked at.
  bool asks(String id) => _looks.any((asked) => asked.containsKey(id));

  /// Asks all of them again, but those that answered a moment ago.
  void again() {
    if (!_on) return;
    final since = now().subtract(fresh);
    _ask((id, _) => _known[id]?.when.isBefore(since) ?? true);
  }

  /// Asks those that are new or lead elsewhere now, and forgets those that are gone.
  void _follow() {
    _known.removeWhere((id, _) => shelf[id] == null);
    _ask((id, place) => _known[id]?._place != place);
  }

  void _ask(bool Function(String id, String place) wanted) {
    final places = <String, String>{};
    for (final each in shelf.all.whereType<Connection>()) {
      final place = _placeOf(each);
      final asked = _looks.any((asked) => asked[each.id] == place);
      if (!asked && wanted(each.id, place)) places[each.id] = place;
    }
    if (places.isEmpty) return;
    _asking.add(places);
    notifyListeners();
    unawaited(_check(places));
  }

  Future<void> _check(Map<String, String> places) async {
    try {
      final check = await core.check(places.keys.toList());
      // Turned off meanwhile.
      if (!_asking.remove(places)) {
        await core.stopSearch(check);
        return;
      }
      _checks[check] = places;
    } on GuatiaoException catch (refusal) {
      if (!_asking.remove(places)) return;
      for (final MapEntry(key: id, value: place) in places.entries) {
        _known[id] = Reached(Reach.unchecked, refusal.message, now(), place);
      }
      notifyListeners();
    }
  }

  /// Where [connection] leads, to be compared.
  String _placeOf(Connection connection) {
    final resolved = shelf.resolvedOf(connection.id);
    if (resolved == null) return shelf.refusalOf(connection.id) ?? '';
    return [
      resolved.scheme,
      resolved.options['carrier']?.value,
      resolved.via?.value,
      resolved.address?.value,
      resolved.port?.value,
    ].join(' ');
  }

  /// Takes what the core tells of a check; others' news are left alone.
  void take(NewsEventsItem event) {
    switch (event) {
      case NewsEventsItemChecked(
        :final session,
        :final id,
        :final reach,
        :final words,
      ):
        final check = _checks[session.toInt()];
        final place = check?[id];
        if (place == null) return;
        check!.remove(id);
        // One that leads elsewhere by now is asked again already.
        if (asks(id)) return;
        _known[id] = Reached(reach, words, now(), place);
      case NewsEventsItemEnded(:final session):
        if (_checks.remove(session.toInt()) == null) return;
      default:
        return;
    }
    notifyListeners();
  }

  void _stop() {
    for (final check in _checks.keys) {
      unawaited(core.stopSearch(check));
    }
    _checks.clear();
    _asking.clear();
  }

  @override
  void dispose() {
    shelf.removeListener(_follow);
    _stop();
    super.dispose();
  }
}
