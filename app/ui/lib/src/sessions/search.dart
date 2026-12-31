import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../core/core.dart';
import 'asking.dart';

/// A machine that was found.
typedef Machine = NewsEventsItemFoundMachine;

/// A way to open one.
typedef Way = NewsEventsItemFoundMachineWaysItem;

/// What a way that leads to other machines is looked at with.
typedef WayLeads = NewsEventsItemFoundMachineWaysItemLeads;

/// Looks for machines, again and again if asked to. What was found stays until a later look has not found it.
class Search extends ChangeNotifier with Asking {
  Search(this.core, this.provider, {this.source});

  @override
  final Core core;

  /// What looks for them.
  final String provider;

  /// The id of the kept source it looks with; null for the provider as it comes.
  final String? source;

  final _found = <String, Machine>{};

  /// The ids that were found by an earlier look, and not yet by this one.
  final _before = <String>{};
  int? _id;
  // Stands for the look whose number is on its way; a stop or a later look leaves it behind.
  Object? _asking;
  bool _looked = false;
  bool _failed = false;
  String? _why;

  @override
  int? get id => _id;

  bool get looking => _id != null || _asking != null;

  /// Whether all there was to find was found, at least once.
  bool get looked => _looked;

  /// Why the last look failed or found less than there is; null while nothing is known to be wrong.
  String? get why => _why;

  /// Whether it could not go on. What it had found stays.
  bool get failed => _failed;

  /// What was found, by name.
  List<Machine> get machines => _found.values.toList()
    ..sort((one, two) {
      final by = one.name.toLowerCase().compareTo(two.name.toLowerCase());
      return by != 0 ? by : one.id.compareTo(two.id);
    });

  /// Whether [machine] is only known from an earlier look.
  bool isOld(Machine machine) => _before.contains(machine.id);

  /// Looks, and goes on to tell who comes and goes.
  Future<void> start() async {
    if (looking) return;
    _before.addAll(_found.keys);
    _looked = _failed = false;
    _why = null;
    dropQuestions();
    final asking = _asking = Object();
    notifyListeners();
    try {
      final id = await switch (source) {
        final source? => core.searchSaved(source, watch: true),
        null => core.search(provider, watch: true),
      };
      if (_asking != asking) {
        await core.stopSearch(id);
        return;
      }
      _id = id;
      _asking = null;
    } on GuatiaoException catch (refusal) {
      if (_asking != asking) return;
      _asking = null;
      _failed = true;
      _why = refusal.message;
      notifyListeners();
    }
  }

  /// Looks no longer. What was found stays.
  void stop() {
    if (!looking) return;
    final id = _id;
    // What it still tells is not heard any more, so it can begin again at once.
    _id = null;
    _asking = null;
    dropQuestions();
    if (id != null) unawaited(core.stopSearch(id));
    notifyListeners();
  }

  void take(NewsEventsItem event) {
    switch (event) {
      case NewsEventsItemAsked():
        asked(event);
        return;
      case NewsEventsItemWithdrawn(:final number):
        withdrawn(number.toInt());
        return;
      case NewsEventsItemFound(:final machine):
        _found[machine.id] = machine;
        _before.remove(machine.id);
      case NewsEventsItemGone(:final id):
        _found.remove(id);
        _before.remove(id);
      case NewsEventsItemLooked():
        _complete();
      case NewsEventsItemNotice(:final words):
        _why = words;
      case NewsEventsItemEnded(:final ending, :final words):
        _id = null;
        dropQuestions();
        switch (ending) {
          case NewsEventsItemEndedEnding.exited:
            _complete();
          case NewsEventsItemEndedEnding.closed:
            break;
          default:
            _failed = true;
            _why = words.isEmpty ? 'The search could not go on' : words;
        }
      default:
        return;
    }
    notifyListeners();
  }

  void _complete() {
    _looked = true;
    _before
      ..forEach(_found.remove)
      ..clear();
  }

  @override
  void dispose() {
    _asking = null;
    if (_id case final id?) unawaited(core.stopSearch(id));
    super.dispose();
  }
}

/// The protocol of [address]. One that names what carries a link to a node is the address of a node.
String schemeOf(String address) => switch (address.split('://').first) {
  'tcp' || 'ws' || 'wss' || 'webtransport' => 'bohio',
  final scheme => scheme,
};

/// Whether [connection] opens [address]. One without a port has its protocol's own, which is not known here.
bool leadsTo(Connection connection, String address) {
  final uri = Uri.tryParse(address);
  if (uri == null || uri.host.isEmpty) return false;
  final port = connection.port;
  // What follows a `#` is another machine, behind the one at the address.
  final behind = Uri.tryParse('any://any${connection.path ?? ''}')?.fragment;
  return connection.scheme == schemeOf(address) &&
      uri.fragment == (behind ?? '') &&
      connection.address?.toLowerCase() == uri.host &&
      (port == null || !uri.hasPort || port == uri.port);
}
