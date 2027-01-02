import 'dart:async';

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'vault_ask.dart';
import 'vault_board.dart';
import 'vault_words.dart';

/// Asks for the password of [name] and keeps it in a vault. Answers the reference to it; null when the person thought
/// better of it. It takes the place of what [replaces] names in the same vault, and goes in [usual] unless the person picks
/// another.
Future<String?> keepPassword(
  BuildContext context,
  Vaults vaults, {
  required String name,
  required String usual,
  String? account,
  String? replaces,
}) => showShellDialog<String>(
  context,
  maxWidth: 440,
  builder: (_) => _Keep(
    vaults: vaults,
    name: name,
    usual: usual,
    account: account,
    replaces: replaces,
  ),
);

class _Keep extends StatefulWidget {
  const _Keep({
    required this.vaults,
    required this.name,
    required this.usual,
    required this.account,
    required this.replaces,
  });

  final Vaults vaults;
  final String name, usual;
  final String? account, replaces;

  @override
  State<_Keep> createState() => _KeepState();
}

class _KeepState extends State<_Keep> {
  late final _board = VaultBoard(widget.vaults);
  final _password = TextEditingController();
  String? _place, _said;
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

  /// The place that is chosen: that of the password there is, unless the person says another.
  String? _chosen(List<String> places) {
    final before = widget.replaces;
    return places.where((place) => place == _place).firstOrNull ??
        places
            .where((place) => before?.startsWith(_begins(place)) ?? false)
            .firstOrNull ??
        places.where((place) => place == widget.usual).firstOrNull ??
        places.firstOrNull;
  }

  /// How the reference to what is kept in [place] begins. A slash within an item's name is written as `%2F`.
  static String _begins(String place) => switch (place.split('/')) {
    [final vault] => 'secret:$vault/',
    [final vault, ...final within] => 'secret:$vault/${within.join('%2F')}%2F',
    [] => 'secret:',
  };

  Future<void> _keep(String place) async {
    if (_busy || _password.text.isEmpty) return;
    setState(() => _busy = true);
    final vault = place.split('/').first;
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
          place,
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
      // A vault that leads to others is as many places as it has open.
      final places = {
        for (final row in _board.rows ?? const <VaultRow>[])
          if (row.state != VaultState.unlocked)
            row.name: row
          else if (row.canWrite)
            for (final place in row.places ?? [row.name]) place: row,
      };
      final chosen = _chosen([...places.keys]);
      final said = _board.failed ?? _said;
      return ShellDialog(
        title: 'Keep a password for ${widget.name}',
        body: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: LookTokens.of(context).gap,
          children: [
            if (_board.rows != null && places.isEmpty)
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
                onChanged: (place) => setState(() => _place = place),
                child: Column(
                  children: [
                    for (final MapEntry(key: place, value: row)
                        in places.entries)
                      RadioListTile<String>(
                        value: place,
                        enabled: !_busy,
                        title: Text(place),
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
