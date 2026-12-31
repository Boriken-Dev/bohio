import 'dart:async';

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'vault_ask.dart';
import 'vault_board.dart';
import 'vault_words.dart';

/// Asks for the password of [name] and keeps it in a vault. Answers the reference to it; null when the person thought
/// better of it. It takes the place of what [replaces] names in the same vault.
Future<String?> keepPassword(
  BuildContext context,
  Vaults vaults, {
  required String name,
  String? account,
  String? replaces,
}) => showShellDialog<String>(
  context,
  maxWidth: 440,
  builder: (_) =>
      _Keep(vaults: vaults, name: name, account: account, replaces: replaces),
);

class _Keep extends StatefulWidget {
  const _Keep({
    required this.vaults,
    required this.name,
    required this.account,
    required this.replaces,
  });

  final Vaults vaults;
  final String name;
  final String? account, replaces;

  @override
  State<_Keep> createState() => _KeepState();
}

class _KeepState extends State<_Keep> {
  late final _board = VaultBoard(widget.vaults);
  final _password = TextEditingController();
  String? _vault, _said;
  var _busy = false;

  @override
  void initState() {
    super.initState();
    unawaited(_board.read());
  }

  @override
  void dispose() {
    _board.dispose();
    _password.dispose();
    super.dispose();
  }

  /// The vault that is chosen: that of the password there is, unless the person says another.
  String? _chosen(List<VaultRow> rows) {
    final before = widget.replaces;
    final names = rows.map((row) => row.name);
    return names.where((name) => name == _vault).firstOrNull ??
        names
            .where((name) => before?.startsWith('secret:$name/') ?? false)
            .firstOrNull ??
        names.firstOrNull;
  }

  Future<void> _keep(String vault) async {
    if (_busy || _password.text.isEmpty) return;
    setState(() => _busy = true);
    String? kept, said;
    try {
      var row = await _board.look(vault);
      if (row?.state == VaultState.locked && mounted) {
        await leadTo(context, _board, row!);
        row = await _board.look(vault);
      }
      if (row?.state != VaultState.unlocked) {
        said = row?.why ?? '$vault is not open';
      } else {
        kept = await widget.vaults.keep(
          vault,
          VaultKeeping(
            title: widget.name,
            account: widget.account,
            secret: _password.text,
            replaces: widget.replaces,
          ),
        );
      }
    } on VaultRefusal catch (refusal) {
      said = refusal.words;
    }
    if (!mounted) return;
    if (kept != null) return Navigator.of(context).pop(kept);
    setState(() {
      _busy = false;
      _said = said;
    });
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_board, _password]),
    builder: (context, _) {
      final rows = [
        for (final row in _board.rows ?? const <VaultRow>[])
          if (row.canWrite || row.state != VaultState.unlocked) row,
      ];
      final chosen = _chosen(rows);
      final said = _board.failed ?? _said;
      return ShellDialog(
        title: 'Keep a password for ${widget.name}',
        body: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: LookTokens.of(context).gap,
          children: [
            if (_board.rows != null && rows.isEmpty)
              const Text(
                'There is no vault to keep it in. Add one in the settings.',
              ),
            if (chosen != null) ...[
              TextField(
                key: const ValueKey('password'),
                controller: _password,
                autofocus: true,
                obscureText: true,
                autocorrect: false,
                enableSuggestions: false,
                enabled: !_busy,
                onSubmitted: (_) => unawaited(_keep(chosen)),
                decoration: const InputDecoration(
                  labelText: 'Password',
                  border: OutlineInputBorder(),
                ),
              ),
              RadioGroup<String>(
                groupValue: chosen,
                onChanged: (name) => setState(() => _vault = name),
                child: Column(
                  children: [
                    for (final row in rows)
                      RadioListTile<String>(
                        value: row.name,
                        enabled: !_busy,
                        title: Text(row.name),
                        subtitle: Text(row.providerName),
                      ),
                  ],
                ),
              ),
            ],
            if (said != null)
              Text(
                sentence(said),
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: _busy || chosen == null || _password.text.isEmpty
                ? null
                : () => unawaited(_keep(chosen)),
            child: const Text('Keep it'),
          ),
        ],
      );
    },
  );
}
