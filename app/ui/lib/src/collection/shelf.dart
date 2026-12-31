import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../core/core.dart';

/// What the person keeps, as it was last read, and the changes made to it. What is drawn is answered at once from what was
/// read; what has to be asked of the core comes later.
class Shelf extends ChangeNotifier {
  Shelf(this._core) {
    ready = _turn(_open);
  }

  final Core _core;
  Collection? _collection;

  /// Done once it was read for the first time, or refused.
  late final Future<void> ready;
  String? _why;
  int? _changes;
  var _choices = const Choices();
  var _kept = <String, ContentsRecordsItem>{};
  var _inside = <String?, List<Record>>{};
  var _resolved = <String, Resolved>{};
  var _history = const <HistoryOpeningsItem>[];
  var _trusted = const <TrustedMachinesMachinesItem>[];
  var _shared = const Shared(guests: [], shares: []);
  String? _location;
  Forms? _forms;

  /// Whether it is still being read for the first time, or again from the start.
  bool get reading => _reading;
  bool _reading = true;

  /// Why nothing is kept; null while something can be.
  String? get why => _why;

  /// Whether something can be kept: it has been read, and was not refused.
  bool get keeps => _why == null && !_reading;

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

  Future<void> _last = Future.value();

  /// One thing at a time, in the order asked: a change finds what the one before left, and the last read is the newest.
  Future<void> _turn(Future<void> Function() work) {
    final done = _last.then((_) => work());
    _last = done.then((_) {}, onError: (Object _) {});
    return done;
  }

  Future<void> _open() async {
    try {
      _collection = await _core.collection();
      await _read();
    } on GuatiaoException catch (refusal) {
      _collection = null;
      _why = refusal.message;
      _reading = false;
      notifyListeners();
    }
  }

  /// Reads it from the start, as of a core that is new.
  Future<void> reopen() => _turn(() {
    _why = null;
    _forms = null;
    _location = null;
    _reading = true;
    notifyListeners();
    return _open();
  });

  /// Reads it again if another program changed it.
  Future<void> look() => _turn(() async {
    final collection = _collection;
    if (collection == null) return;
    final changes = collection.changes();
    final choices = collection.choices();
    await Future.wait<Object?>([changes, choices]);
    if (await changes != _changes || await choices != _choices) {
      await _read();
    } else {
      await _readBeside(collection);
    }
  });

  /// Reads again what changes with no record changing: the history, the trusted machines and what is shared.
  Future<void> glance() => _turn(() async {
    if (_collection case final collection?) await _readBeside(collection);
  });

  /// Reads it again.
  Future<void> again() => _turn(() async {
    if (_collection != null) await _read();
  });

  Future<void> _read() async {
    final collection = _collection!;
    // All of them go out together, for a core that is a link away.
    final forms = _forms == null ? collection.forms() : Future.value(_forms!);
    final location = _location == null
        ? collection.location()
        : Future.value(_location!);
    final contents = collection.contents();
    final choices = collection.choices();
    final beside = _beside(collection);
    await Future.wait<Object?>([forms, location, contents, choices, beside]);
    final read = await contents;
    // All at once, so that nothing is drawn of one reading beside another.
    _forms = await forms;
    _location = await location;
    _changes = read.changes;
    _choices = await choices;
    final (history, trusted, shared) = await beside;
    _history = history;
    _trusted = trusted;
    _shared = shared;
    _resolved = {
      for (final each in read.records)
        if (each.resolved case final resolved?)
          each.record.id: Resolved.fromDart(resolved.toDart()),
    };
    _kept = {for (final each in read.records) each.record.id: each};
    _inside = {};
    for (final record in all) {
      if (record is Profile || record is Source) continue;
      final lost = !_reaches(record);
      (_inside[lost ? null : record.parent] ??= []).add(record);
    }
    for (final list in _inside.values) {
      list.sort(_before);
    }
    _reading = false;
    notifyListeners();
  }

  /// What changes with no record changing.
  Future<(List<HistoryOpeningsItem>, List<TrustedMachinesMachinesItem>, Shared)>
  _beside(Collection collection) async {
    final history = collection.history();
    final trusted = collection.trusted();
    final shared = collection.shared();
    await Future.wait<Object?>([history, trusted, shared]);
    return (await history, await trusted, await shared);
  }

  Future<void> _readBeside(Collection collection) async {
    final (history, trusted, shared) = await _beside(collection);
    String drawn() => [
      for (final each in _history) each.toDart(),
      for (final each in _trusted) each.toDart(),
      _shared.toDart(),
    ].toString();
    final before = drawn();
    _history = history;
    _trusted = trusted;
    _shared = shared;
    if (drawn() != before) notifyListeners();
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

  /// A [change], and what is kept read again after it.
  Future<void> _change(Future<void> Function(Collection there) change) =>
      _turn(() async {
        await change(_there);
        await _read();
      });

  /// The revision [id] was read at; null for one that is not kept.
  int? revisionOf(String id) => _kept[id]?.revision;

  /// How each kind of record is filled in.
  Forms forms() => _forms ?? (throw StateError(_why ?? 'nothing is kept'));

  /// Keeps [record], in place of the one with its id if there is one. Refused with a [GuatiaoException] when somebody else
  /// changed that one since it was read, or since it was at the revision [over].
  Future<void> save(Record record, {int? over}) {
    // As it is now: the record was made from what is read now.
    final revision = over ?? revisionOf(record.id);
    return _change((there) => there.save(record, revision: revision));
  }

  /// Removes [record]. What was in it moves out, unless [withContents] removes that too.
  Future<void> remove(Record record, {bool withContents = false}) =>
      _change((there) => there.remove(record, withContents: withContents));

  /// What [connection], kept or not, opens with, and whose each value is.
  Future<Resolved> resolve(Connection connection) async {
    if (identical(this[connection.id], connection)) {
      if (_resolved[connection.id] case final read?) return read;
    }
    return _there.resolve(connection);
  }

  /// What the kept connection [id] opens with, as it was read; null for what is not one.
  Resolved? resolvedOf(String id) => _resolved[id];

  /// The connections that open with a value of the profile or the source [record].
  List<Connection> using(Record record) => [
    for (final each in all.whereType<Connection>())
      if (_takesFrom(each, record.id)) each,
  ]..sort(_before);

  /// The relay [connection] goes through, whoever says so; null when it connects directly.
  Connection? relayOf(Connection connection) {
    final relay = this[_resolved[connection.id]?.via?.value];
    return relay is Connection ? relay : null;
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
    return connection.source == id || isBy(_resolved[connection.id]?.toDart());
  }

  /// A whole address a person typed, taken apart.
  Future<Typed> typed(String text) async => _there.typed(text);

  /// The whole address of what [connection] opens, with no secret in it.
  Future<String> uri(Connection connection) async => _there.uri(connection);

  /// What was opened.
  List<HistoryOpeningsItem> history() => _history;

  Future<void> clearHistory() => _change((there) => there.clearHistory());

  /// The machines the person said to trust from then on.
  List<TrustedMachinesMachinesItem> trusted() => _trusted;

  /// Trusts [machine] no longer.
  Future<void> forget(String machine) =>
      _change((there) => there.forget(machine));

  /// The apps that are let in, and what is shared with each.
  Shared shared() => _shared;

  /// Lets [guest] in, or changes what it is called.
  Future<void> letIn(Guest guest) => _change((there) => there.letIn(guest));

  /// Lets the app [id] in no longer, and forgets all that was shared with it.
  Future<void> turnAway(String id) => _change((there) => there.turnAway(id));

  /// Keeps [share], in place of the one with its id if there is one.
  Future<void> share(Share share) => _change((_) => _core.share(share));

  /// Takes back the share [id].
  Future<void> unshare(String id) => _change((there) => there.unshare(id));

  /// What the person chose for the whole app.
  Choices get choices => _choices;

  /// Changes one of [choices], by its name there; null leaves it to the app.
  Future<void> choose(String name, Object? value) => chooseAll({name: value});

  /// Changes some of [choices], by their names there.
  Future<void> chooseAll(Map<String, Object?> changed) => _turn(() async {
    final there = _there;
    // Read again, so that what another program chose meanwhile stays.
    final chosen = Choices.fromDart(
      {...(await there.choices()).toDart(), ...changed}
        ..removeWhere((_, value) => value == null),
    );
    await there.choose(chosen);
    _choices = chosen;
    notifyListeners();
  });

  /// Where all of it is kept; null while nothing can be.
  String? get location => _location;

  /// All that is kept as the text of a file that [found] reads.
  Future<String> exported() async => _there.export();

  /// What a [file] of another tool or another Bohío app holds, or without one this computer's own PuTTY sessions. Keeps nothing.
  Future<Found> found(String? file) async => _there.look(file);

  /// Keeps all of these new [records], or none of them.
  Future<void> take(List<Record> records) =>
      _change((there) => there.take(records));
}
