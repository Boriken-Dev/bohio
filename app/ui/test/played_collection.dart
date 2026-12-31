import 'package:bohio_app/src/core/contents.g.dart';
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

  /// Where only how the records are filled in is wanted of it, which is read as the collection is opened.
  Collection? filling;
  int _changes = 0;

  void put(Record record) => records[record.id] = ContentsRecordsItem(
    revision: ++_changes,
    record: record,
  );

  void _check() {
    if (refusal case final words?) throw BadValue(1, words);
  }

  @override
  Future<Contents> contents() async => Contents(
    changes: _changes,
    records: [
      for (final each in records.values)
        ContentsRecordsItem(
          revision: each.revision,
          record: each.record,
          resolved: switch (each.record) {
            final Connection connection => ContentsRecordsItemResolved.fromDart(
              (await resolve(connection)).toDart(),
            ),
            _ => null,
          },
        ),
    ],
  );

  @override
  Future<int> changes() async => _changes;

  @override
  Future<void> save(Record record, {int? revision}) async {
    _check();
    if (records[record.id]?.revision != revision) {
      throw BadValue(1, 'it was changed meanwhile');
    }
    put(record);
  }

  @override
  Future<void> remove(Record record, {bool withContents = false}) async {
    _check();
    records.remove(record.id);
    for (final each in [...records.values.map((each) => each.record)]) {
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
  Future<Resolved> resolve(Connection connection) async {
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
  Future<Forms> forms() async =>
      await (filling ?? real)?.forms() ??
      const Forms(records: {}, settings: {});

  @override
  Future<Typed> typed(String text) async => real!.typed(text);

  @override
  Future<String> uri(Connection connection) async =>
      await real?.uri(connection) ?? '${connection.address}';

  @override
  Future<List<HistoryOpeningsItem>> history() async => List.of(openings);

  @override
  Future<void> clearHistory() async => openings.clear();

  @override
  Future<List<TrustedMachinesMachinesItem>> trusted() async =>
      List.of(machines);

  @override
  Future<void> forget(String machine) async =>
      machines.removeWhere((each) => each.machine == machine);

  final guests = <Guest>[];
  final shares = <Share>[];

  @override
  Future<Shared> shared() async =>
      Shared(guests: List.of(guests), shares: List.of(shares));

  @override
  Future<void> letIn(Guest guest) async => guests
    ..removeWhere((each) => each.id == guest.id)
    ..add(guest);

  @override
  Future<void> turnAway(String id) async {
    guests.removeWhere((each) => each.id == id);
    shares.removeWhere((each) => each.guest == id);
  }

  @override
  Future<void> unshare(String id) async =>
      shares.removeWhere((each) => each.id == id);

  @override
  Future<Choices> choices() async => chosen;

  @override
  Future<void> choose(Choices choices) async {
    _check();
    chosen = choices;
  }

  @override
  Future<String> location() async => '/home/ana/collection.sqlite3';

  @override
  Future<String> export() async {
    _check();
    return await real?.export() ?? 'all of it';
  }

  /// What a look at each file finds; the one at null is this computer's own.
  final found = <String?, Found>{};

  @override
  Future<Found> look(String? file) async =>
      found[file] ?? (throw BadValue(1, 'it does not read'));

  @override
  Future<void> take(List<Record> records) async {
    _check();
    records.forEach(put);
  }
}
