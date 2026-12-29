import 'dart:async';

import 'package:flutter/foundation.dart';

import '../core/core.dart';

/// The vaults as the page shows them. Each is asked how it stands on its own, so that a slow one holds up no other.
class VaultBoard extends ChangeNotifier {
  VaultBoard(this.vaults);

  final Vaults vaults;

  /// The file a change is written to, which content of it was read last, and whether it is changed in place.
  String file = '';
  String revision = '';
  bool toml = true;

  /// Null until they were read once.
  List<VaultRow>? rows;

  /// Why they cannot be read.
  String? failed;

  /// The vaults that are being asked something.
  final asked = <String>{};

  /// How many times each was asked: only the answer to the newest counts.
  final _turns = <String, int>{};
  var _reading = 0;
  var _gone = false;

  /// Reads what the files name, then asks each vault how it stands without waiting for the answers.
  Future<void> read() async {
    final turn = ++_reading;
    final VaultList outline;
    try {
      outline = await vaults.outline();
    } on VaultRefusal catch (refusal) {
      if (_gone || turn != _reading) return;
      failed = refusal.words;
      _tell();
      return;
    }
    if (_gone || turn != _reading) return;
    file = outline.file;
    revision = outline.revision;
    toml = outline.toml;
    failed = null;
    // What was known of a vault stays until it has answered again.
    final known = {for (final row in rows ?? const <VaultRow>[]) row.name: row};
    rows = [
      for (final row in outline.vaults)
        if (row.state != VaultState.broken &&
            known[row.name]?.provider == row.provider)
          known[row.name]!
        else
          row,
    ];
    asked.retainAll({for (final row in outline.vaults) row.name});
    _tell();
    for (final row in outline.vaults) {
      if (row.state != VaultState.broken) unawaited(look(row.name));
    }
  }

  /// Asks the vault [name] how it stands. Null when it did not say, or was asked again meanwhile.
  Future<VaultRow?> look(String name) async {
    final turn = _begin(name);
    VaultRow? row;
    String? why;
    try {
      row = await vaults.vault(name);
    } on VaultRefusal catch (refusal) {
      why = refusal.words;
    }
    if (!_newest(name, turn)) return null;
    asked.remove(name);
    final shown = row ?? _without(name, why!);
    if (shown != null) _put(shown);
    _tell();
    return row;
  }

  /// What [ask] says of the vault [name] takes the place of what was shown. A [VaultRefusal] is the caller's to tell.
  Future<VaultAnswer> answered(
    String name,
    Future<VaultAnswer> Function() ask,
  ) async {
    final turn = _begin(name);
    try {
      final answer = await ask();
      if (_newest(name, turn)) _put(answer.vault);
      return answer;
    } finally {
      if (_newest(name, turn)) asked.remove(name);
      _tell();
    }
  }

  Future<void> lock(String name) async {
    final turn = _begin(name);
    try {
      final row = await vaults.lock(name);
      if (_newest(name, turn)) _put(row);
    } finally {
      if (_newest(name, turn)) asked.remove(name);
      _tell();
    }
  }

  int _begin(String name) {
    asked.add(name);
    _tell();
    return _turns[name] = (_turns[name] ?? 0) + 1;
  }

  bool _newest(String name, int turn) => !_gone && _turns[name] == turn;

  /// The row of a vault that did not say how it stands.
  VaultRow? _without(String name, String why) {
    final row = rows?.where((each) => each.name == name).firstOrNull;
    if (row == null) return null;
    return VaultRow.fromDart({
      ...row.toDart(),
      'state': VaultState.unknown.wire,
      'why': why,
      'actions': <Object?>[],
      'takes_secret': false,
      'can_lock': false,
    });
  }

  void _put(VaultRow row) {
    rows = [
      for (final each in rows ?? const <VaultRow>[])
        each.name == row.name ? row : each,
    ];
  }

  void _tell() {
    if (!_gone) notifyListeners();
  }

  @override
  void dispose() {
    _gone = true;
    super.dispose();
  }
}
