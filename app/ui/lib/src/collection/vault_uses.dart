import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../core/core.dart';
import 'shelf.dart';

/// What names a vault in a reference: the records whose passwords are kept in it, and the vaults whose own settings or
/// password are.
typedef VaultUses = ({List<Record> records, List<VaultRow> vaults});

/// The vault a reference `secret:NAME/ITEM#FIELD` is into, or null for what is none.
String? _vaultOf(Object? text) {
  if (text is! String || !text.startsWith('secret:')) return null;
  final slash = text.indexOf('/');
  if (slash < 0) return null;
  try {
    return Uri.decodeComponent(text.substring('secret:'.length, slash));
  } on Object {
    return null;
  }
}

bool _names(Object? value, String vault) => switch (value) {
  final Map<Object?, Object?> map => map.values.any((v) => _names(v, vault)),
  final List<Object?> list => list.any((v) => _names(v, vault)),
  _ => _vaultOf(value) == vault,
};

/// [value] with every reference into [from] made one into [to].
Object? _moved(Object? value, String from, String to) => switch (value) {
  final Map<Object?, Object?> map => {
    for (final MapEntry(:key, :value) in map.entries)
      key! as String: _moved(value, from, to),
  },
  final List<Object?> list => [for (final each in list) _moved(each, from, to)],
  final String text when _vaultOf(text) == from =>
    'secret:${_encoded(to)}${text.substring(text.indexOf('/'))}',
  _ => value,
};

/// As the core writes a part of a reference: letters, digits and `-._~` stay.
String _encoded(String part) => Uri.encodeComponent(part).replaceAllMapped(
  RegExp(r"[!*'()]"),
  (found) => '%${found[0]!.codeUnitAt(0).toRadixString(16).toUpperCase()}',
);

/// What names the vault [name] among what is kept and among the other [rows]. No vault is asked anything for it.
Future<VaultUses> usesOf(
  Shelf shelf,
  Vaults vaults,
  List<VaultRow> rows,
  String name,
) async {
  final records = shelf.why != null
      ? <Record>[]
      : [
          for (final record in shelf.all)
            if (_names(record.toDart()['secrets'], name)) record,
        ];
  Future<bool> names(VaultRow row) async {
    try {
      final form = await vaults.settings(row.name);
      return _vaultOf(form.unlockWith) == name || _names(form.settings, name);
    } on VaultRefusal {
      return false;
    }
  }

  final others = [
    for (final row in rows)
      if (row.name != name) row,
  ];
  final naming = await Future.wait(others.map(names));
  return (
    records: records,
    vaults: [
      for (final (index, row) in others.indexed)
        if (naming[index]) row,
    ],
  );
}

/// Makes what named the vault [from] in [uses] name [to]. Answers what could not be changed, in words.
Future<List<String>> moveUses(
  Shelf shelf,
  Vaults vaults,
  VaultUses uses,
  String from,
  String to, {
  bool writeWhole = false,
}) async {
  final left = <String>[];
  for (final used in uses.records) {
    // As it is now, not as it was when it was found.
    final record = shelf[used.id];
    if (record == null) continue;
    try {
      await shelf.save(
        record.changed({
          'secrets': _moved(record.toDart()['secrets'], from, to),
        }),
      );
    } on GuatiaoException catch (refusal) {
      left.add('${record.name}: ${refusal.message}');
    }
  }
  for (final row in uses.vaults) {
    if (row.fixed case final file?) {
      left.add('The vault ${row.name} is set in $file and is changed there.');
      continue;
    }
    try {
      final form = await vaults.settings(row.name);
      await vaults.save(
        VaultSaving(
          was: row.name,
          name: row.name,
          provider: form.provider,
          settings: _moved(form.settings, from, to),
          unlockWith: _moved(form.unlockWith, from, to) as String?,
          revision: form.revision,
          writeWhole: writeWhole,
        ),
      );
    } on VaultRefusal catch (refusal) {
      left.add('The vault ${row.name}: ${refusal.words}');
    }
  }
  return left;
}
