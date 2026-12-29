import 'package:guatiao/guatiao.dart' show Ref, Value;

import 'contents.g.dart';
import 'forms.g.dart';
import 'found.g.dart' as g;
import 'history.g.dart';
import 'imported.g.dart';
import 'choices.g.dart';
import 'kinds.g.dart';
import 'resolved.g.dart';
import 'shared.g.dart';
import 'trusted.g.dart';
import 'typed.g.dart';

export 'choices.g.dart';
export 'contents.g.dart'
    show ContentsRecordsItem, ContentsRecordsItemRecordProfileMatches;
export 'forms.g.dart' show Forms;
export 'history.g.dart';
export 'imported.g.dart';
export 'node_options.g.dart';
export 'resolved.g.dart';
export 'shared.g.dart' show Shared;
export 'trusted.g.dart' show TrustedMachinesMachinesItem;
export 'typed.g.dart' show Typed;

/// Any record a person edits.
typedef Record = ContentsRecordsItemRecord;
typedef Folder = ContentsRecordsItemRecordFolder;
typedef Host = ContentsRecordsItemRecordHost;
typedef Connection = ContentsRecordsItemRecordConnection;
typedef Profile = ContentsRecordsItemRecordProfile;
typedef Source = ContentsRecordsItemRecordSource;

/// An app that is let in, by the id its key proves.
typedef Guest = SharedGuestsItem;

/// What such an app may do with a folder, a host or a connection, or with everything.
typedef Share = SharedSharesItem;

/// What another tool holds, or [ours], another Bohío app, and what no record took of it. A folder or a host comes before what
/// is in it.
typedef Found = ({
  bool ours,
  List<Record> records,
  List<ImportedLeftoversItem> leftovers,
});

/// What the person keeps. Every call may be refused with a `GuatiaoException` whose message says why.
abstract interface class Collection {
  /// Every record, with the revision a change to it names.
  List<ContentsRecordsItem> contents();

  /// A number that grows with every change to a record, by any program.
  int changes();

  /// Keeps [record]: a new one without a [revision], a change to the one read at [revision] with it.
  void save(Record record, {int? revision});

  /// Removes [record]. What was in it moves out, unless [withContents] removes that too.
  void remove(Record record, {bool withContents = false});

  /// What [connection], kept or not, opens with, and whose each value is.
  Resolved resolve(Connection connection);

  /// How each kind of record is filled in.
  Forms forms();

  /// Takes apart a whole address a person typed, `scheme://user@host:port/path` or a part of it. Refused with a
  /// [GuatiaoException] that says why when it does not read.
  Typed typed(String text);

  /// The whole address of what [connection] opens, with no secret in it. Refused when it has none.
  String uri(Connection connection);

  /// What was opened.
  List<HistoryOpeningsItem> history();
  void clearHistory();

  /// The machines the person said to trust from then on.
  List<TrustedMachinesMachinesItem> trusted();

  /// Trusts [machine] no longer: the person is asked about it the next time.
  void forget(String machine);

  /// The apps that are let in, and what is shared with each.
  Shared shared();

  /// Lets [guest] in, with which nothing is shared yet, or changes what it is called.
  void letIn(Guest guest);

  /// Lets the app [id] in no longer, and forgets all that was shared with it.
  void turnAway(String id);

  /// Takes back the share [id].
  void unshare(String id);

  /// What the person chose for all of it.
  Choices choices();
  void choose(Choices choices);

  /// Takes over the file of an earlier version, which stays as it is.
  Imported import(String file);

  /// Every record as the text of a file that [look] reads. No password is in it, but where one is kept is.
  String export();

  /// What a [file] of PuTTY, mRemoteNG, Remmina or Remote Desktop, or one that was exported, holds, or without one this computer's own PuTTY sessions. Keeps nothing.
  Found look(String? file);

  /// Keeps all of these new [records], or none of them.
  void take(List<Record> records);
}

/// The collection of the core in the app's native file.
class NativeCollection implements Collection {
  const NativeCollection(this._remote);

  final BohioAppCollectionRemote _remote;

  @override
  List<ContentsRecordsItem> contents() =>
      _read(_remote.contents(), Contents.fromValue).records;

  @override
  int changes() => _remote.changes();

  @override
  void save(Record record, {int? revision}) =>
      _remote.save(record.toDart(), revision);

  @override
  void remove(Record record, {bool withContents = false}) =>
      _remote.remove(record.kind, record.id, withContents);

  @override
  Resolved resolve(Connection connection) =>
      _read(_remote.resolve(_bare(connection)), Resolved.fromValue);

  @override
  Typed typed(String text) => _read(_remote.typed(text), Typed.fromValue);

  @override
  String uri(Connection connection) => _remote.uri(_bare(connection));

  /// The record without the tag that says which of the kinds it is.
  static Map<String, Object?> _bare(Connection connection) =>
      connection.toDart()..remove('kind');

  @override
  Forms forms() => _read(_remote.forms(), Forms.fromValue);

  @override
  List<HistoryOpeningsItem> history() =>
      _read(_remote.history(), History.fromValue).openings;

  @override
  void clearHistory() => _remote.clearHistory();

  @override
  List<TrustedMachinesMachinesItem> trusted() =>
      _read(_remote.trusted(), TrustedMachines.fromValue).machines;

  @override
  void forget(String machine) => _remote.forget(machine);

  @override
  Shared shared() => _read(_remote.shared(), Shared.fromValue);

  @override
  void letIn(Guest guest) => _remote.letIn(guest.toDart());

  @override
  void turnAway(String id) => _remote.turnAway(id);

  @override
  void unshare(String id) => _remote.unshare(id);

  @override
  Choices choices() => _read(_remote.choices(), Choices.fromValue);

  @override
  void choose(Choices choices) => _remote.choose(choices.toDart());

  @override
  Imported import(String file) =>
      _read(_remote.import_(file), Imported.fromValue);

  @override
  String export() => _remote.export_();

  @override
  Found look(String? file) {
    final found = _read(_remote.look(file), g.Found.fromValue);
    // The same records and leftovers, which each schema has a type of its own for.
    return (
      ours: found.tool == g.FoundTool.app,
      records: [
        for (final each in found.records) Record.fromDart(each.toDart()),
      ],
      leftovers: [
        for (final each in found.leftovers)
          ImportedLeftoversItem.fromDart(each.toDart()),
      ],
    );
  }

  @override
  void take(List<Record> records) =>
      _remote.take([for (final each in records) each.toDart()]);
}

T _read<T>(Value answer, T Function(Ref value) read) {
  try {
    return read(answer);
  } finally {
    answer.close();
  }
}

/// What every kind of record has.
extension RecordParts on Record {
  /// The kind, as the core writes it.
  String get kind => toDart()['kind']! as String;

  String get id => switch (this) {
    Folder(:final id) ||
    Host(:final id) ||
    Connection(:final id) ||
    Profile(:final id) ||
    Source(:final id) => id,
  };

  String get name => switch (this) {
    Folder(:final name) ||
    Host(:final name) ||
    Connection(:final name) ||
    Profile(:final name) ||
    Source(:final name) => name,
  };

  /// The folder or the host it is in.
  String? get parent => switch (this) {
    Folder(:final parent) ||
    Host(:final parent) ||
    Connection(:final parent) => parent,
    Profile() || Source() => null,
  };

  /// This with other values in some of its fields; null takes one away.
  Record changed(Map<String, Object?> fields) => Record.fromDart(
    {...toDart(), ...fields}..removeWhere((_, value) => value == null),
  );
}
