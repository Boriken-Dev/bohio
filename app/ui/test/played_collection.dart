import 'package:bohio_app/src/core/core.dart';
import 'package:guatiao/guatiao.dart' show BadValue;

/// A collection the test plays, held in memory. It refuses what the test says.
class PlayedCollection implements Collection {
  final records = <String, ContentsRecordsItem>{};
  final openings = <HistoryOpeningsItem>[];
  final machines = <TrustedMachinesMachinesItem>[];
  var chosen = const Choices(keepHistory: true);
  String? refusal;

  /// The native core's own, for what keeps nothing: how the records are filled in, and how addresses read.
  Collection? real;
  int _changes = 0;

  void put(Record record) => records[record.id] = ContentsRecordsItem(
    revision: ++_changes,
    record: record,
  );

  void _check() {
    if (refusal case final words?) throw BadValue(1, words);
  }

  @override
  List<ContentsRecordsItem> contents() => records.values.toList();

  @override
  int changes() => _changes;

  @override
  void save(Record record, {int? revision}) {
    _check();
    if (records[record.id]?.revision != revision) {
      throw BadValue(1, 'it was changed meanwhile');
    }
    put(record);
  }

  @override
  void remove(Record record, {bool withContents = false}) {
    _check();
    records.remove(record.id);
    for (final each in contents().map((each) => each.record)) {
      if (each.parent != record.id) continue;
      if (withContents) {
        records.remove(each.id);
      } else {
        put(each.changed({'parent': record.parent}));
      }
    }
    _changes++;
  }

  @override
  Resolved resolve(Connection connection) {
    final host = records[connection.parent]?.record;
    final address = connection.address ?? (host is Host ? host.address : null);
    final own = {'kind': 'connection', 'id': connection.id};
    return Resolved.fromDart({
      'scheme': connection.scheme,
      if (address != null)
        'address': {
          'value': address,
          'by': connection.address != null
              ? own
              : {'kind': 'host', 'id': connection.parent},
        },
      if (connection.via case final via?) 'via': {'value': via, 'by': own},
      'secrets': {
        for (final MapEntry(:key, :value)
            in (connection.secrets ?? const {}).entries)
          key: {'value': value, 'by': own},
      },
      'options': {
        for (final MapEntry(:key, :value)
            in (connection.options ?? const {}).entries)
          key: {'value': value, 'by': own},
      },
    });
  }

  @override
  Forms forms() => real!.forms();

  @override
  Typed typed(String text) => real!.typed(text);

  @override
  String uri(Connection connection) =>
      real?.uri(connection) ?? '${connection.address}';

  @override
  List<HistoryOpeningsItem> history() => List.of(openings);

  @override
  void clearHistory() => openings.clear();

  @override
  List<TrustedMachinesMachinesItem> trusted() => List.of(machines);

  @override
  void forget(String machine) =>
      machines.removeWhere((each) => each.machine == machine);

  final guests = <Guest>[];
  final shares = <Share>[];

  @override
  Shared shared() => Shared(guests: List.of(guests), shares: List.of(shares));

  @override
  void letIn(Guest guest) => guests
    ..removeWhere((each) => each.id == guest.id)
    ..add(guest);

  @override
  void turnAway(String id) {
    guests.removeWhere((each) => each.id == id);
    shares.removeWhere((each) => each.guest == id);
  }

  @override
  void unshare(String id) => shares.removeWhere((each) => each.id == id);

  @override
  Choices choices() => chosen;

  @override
  void choose(Choices choices) {
    _check();
    chosen = choices;
  }

  @override
  String location() => '/home/ana/collection.sqlite3';

  @override
  String export() {
    _check();
    return real?.export() ?? 'all of it';
  }

  /// What a look at each file finds; the one at null is this computer's own.
  final found = <String?, Found>{};

  @override
  Found look(String? file) =>
      found[file] ?? (throw BadValue(1, 'it does not read'));

  @override
  void take(List<Record> records) {
    _check();
    records.forEach(put);
  }
}
