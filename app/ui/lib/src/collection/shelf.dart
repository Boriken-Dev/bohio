import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../core/core.dart';

/// What the person keeps, as it was last read, and the changes made to it.
class Shelf extends ChangeNotifier {
  Shelf(this._core) {
    try {
      _collection = _core.collection();
      _read();
    } on GuatiaoException catch (refusal) {
      _collection = null;
      _why = refusal.message;
    }
  }

  final Core _core;
  Collection? _collection;
  String? _why;
  int? _changes;
  var _choices = const Choices();
  var _kept = <String, ContentsRecordsItem>{};
  var _inside = <String?, List<Record>>{};

  /// Why nothing is kept; null while something can be.
  String? get why => _why;

  Iterable<Record> get all => _kept.values.map((each) => each.record);

  List<Profile> get profiles => all.whereType<Profile>().toList()
    // The first word is that of the highest priority.
    ..sort((one, two) {
      final by = (two.priority ?? 0).compareTo(one.priority ?? 0);
      return by != 0 ? by : _before(one, two);
    });

  List<Source> get sources => all.whereType<Source>().toList()..sort(_before);

  Record? operator [](String? id) => _kept[id]?.record;

  /// What is in the folder or the host [id], in order: folders, hosts, connections, each by name. Null is the top, where
  /// whatever has lost its place is too.
  List<Record> inside(String? id) => _inside[id] ?? const [];

  /// The folders and the host [record] is in, the outermost first.
  List<Record> above(Record record) {
    final path = <Record>[];
    var next = this[record.parent];
    while (next != null && !path.contains(next)) {
      path.insert(0, next);
      next = this[next.parent];
    }
    return path;
  }

  /// [record] by the names on the way to it.
  String pathOf(Record record) =>
      [...above(record), record].map((each) => each.name).join(' / ');

  /// Reads it again if another program changed it.
  void look() {
    final collection = _collection;
    if (collection == null) return;
    if (collection.changes() != _changes || collection.choices() != _choices) {
      again();
    }
  }

  /// Reads it again.
  void again() {
    if (_collection == null) return;
    _read();
    notifyListeners();
  }

  void _read() {
    final collection = _collection!;
    // First, so that a change made meanwhile is one still to be read.
    _changes = collection.changes();
    _choices = collection.choices();
    _kept = {for (final each in collection.contents()) each.record.id: each};
    _inside = {};
    for (final record in all) {
      if (record is Profile || record is Source) continue;
      final lost = !_reaches(record);
      (_inside[lost ? null : record.parent] ??= []).add(record);
    }
    for (final list in _inside.values) {
      list.sort(_before);
    }
  }

  /// Whether the way up from [record] ends at the top.
  bool _reaches(Record record) {
    final seen = {record.id};
    var next = record.parent;
    while (next != null) {
      final above = this[next];
      if (above == null || !seen.add(next)) return false;
      next = above.parent;
    }
    return true;
  }

  static int _before(Record one, Record two) {
    int rank(Record record) => switch (record) {
      Folder() => 0,
      Host() => 1,
      _ => 2,
    };
    final by = rank(one).compareTo(rank(two));
    if (by != 0) return by;
    final named = one.name.toLowerCase().compareTo(two.name.toLowerCase());
    return named != 0 ? named : one.id.compareTo(two.id);
  }

  Collection get _there =>
      _collection ?? (throw StateError(_why ?? 'nothing is kept'));

  /// The revision [id] was read at; null for one that is not kept.
  int? revisionOf(String id) => _kept[id]?.revision;

  /// How each kind of record is filled in.
  Forms forms() => _forms ??= _there.forms();
  Forms? _forms;

  /// Keeps [record], in place of the one with its id if there is one. Refused with a [GuatiaoException] when somebody else
  /// changed that one since it was read, or since it was at the revision [over].
  void save(Record record, {int? over}) {
    _there.save(record, revision: over ?? revisionOf(record.id));
    again();
  }

  /// Removes [record]. What was in it moves out, unless [withContents] removes that too.
  void remove(Record record, {bool withContents = false}) {
    _there.remove(record, withContents: withContents);
    again();
  }

  /// What [connection] opens with, and whose each value is.
  Resolved resolve(Connection connection) => _there.resolve(connection);

  /// The connections that open with a value of the profile or the source [record].
  List<Connection> using(Record record) => [
    for (final each in all.whereType<Connection>())
      if (_takesFrom(each, record.id)) each,
  ]..sort(_before);

  /// The relay [connection] goes through, whoever says so; null when it connects directly.
  Connection? relayOf(Connection connection) {
    try {
      final relay = this[resolve(connection).via?.value];
      return relay is Connection ? relay : null;
    } on GuatiaoException {
      return null;
    }
  }

  /// The connections that go through [relay], straight or by way of others.
  List<Connection> through(Connection relay) => [
    for (final each in all.whereType<Connection>())
      if (each.id != relay.id && _goesThrough(each, relay.id)) each,
  ]..sort(_before);

  bool _goesThrough(Connection connection, String id) {
    final seen = {connection.id};
    var relay = relayOf(connection);
    while (relay != null && seen.add(relay.id)) {
      if (relay.id == id) return true;
      relay = relayOf(relay);
    }
    return false;
  }

  bool _takesFrom(Connection connection, String id) {
    bool isBy(Object? value) =>
        value is Map &&
        switch (value['by']) {
          {'id': final by} => by == id,
          _ => value.values.any(isBy),
        };
    try {
      return connection.source == id || isBy(resolve(connection).toDart());
    } on GuatiaoException {
      return false;
    }
  }

  /// A whole address a person typed, taken apart.
  Typed typed(String text) => _there.typed(text);

  /// The whole address of what [connection] opens, with no secret in it.
  String uri(Connection connection) => _there.uri(connection);

  List<HistoryOpeningsItem> history() => _collection?.history() ?? const [];

  void clearHistory() {
    _there.clearHistory();
    notifyListeners();
  }

  /// The machines the person said to trust from then on.
  List<TrustedMachinesMachinesItem> trusted() =>
      _collection?.trusted() ?? const [];

  /// Trusts [machine] no longer.
  void forget(String machine) {
    _there.forget(machine);
    notifyListeners();
  }

  /// The apps that are let in, and what is shared with each.
  Shared shared() =>
      _collection?.shared() ?? const Shared(guests: [], shares: []);

  /// Lets [guest] in, or changes what it is called.
  void letIn(Guest guest) {
    _there.letIn(guest);
    notifyListeners();
  }

  /// Lets the app [id] in no longer, and forgets all that was shared with it.
  void turnAway(String id) {
    _there.turnAway(id);
    notifyListeners();
  }

  /// Keeps [share], in place of the one with its id if there is one.
  void share(Share share) {
    _core.share(share);
    notifyListeners();
  }

  /// Takes back the share [id].
  void unshare(String id) {
    _there.unshare(id);
    notifyListeners();
  }

  /// What the person chose for the whole app.
  Choices get choices => _choices;

  /// Changes one of [choices], by its name there; null leaves it to the app.
  void choose(String name, Object? value) => chooseAll({name: value});

  /// Changes some of [choices], by their names there.
  void chooseAll(Map<String, Object?> changed) {
    final there = _there;
    // Read again, so that what another program chose meanwhile stays.
    final chosen = Choices.fromDart(
      {...there.choices().toDart(), ...changed}
        ..removeWhere((_, value) => value == null),
    );
    there.choose(chosen);
    _choices = chosen;
    notifyListeners();
  }

  /// Where all of it is kept; null while nothing can be.
  String? get location => _collection?.location();

  /// All that is kept as the text of a file that [found] reads.
  String exported() => _there.export();

  /// What a [file] of another tool or another Bohío app holds, or without one this computer's own PuTTY sessions. Keeps nothing.
  Found found(String? file) => _there.look(file);

  /// Keeps all of these new [records], or none of them.
  void take(List<Record> records) {
    _there.take(records);
    again();
  }
}
