import 'dart:async';

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../collection/vault_uses.dart';
import '../core/core.dart';
import 'vault_board.dart';
import 'vault_editor.dart';
import 'vault_words.dart';

/// Takes the vault [name] out of the file, after saying what names it. Its store stays.
Future<void> removeVault(
  BuildContext context,
  VaultBoard board,
  Shelf shelf,
  String name,
) => showShellDialog<void>(
  context,
  maxWidth: 480,
  builder: (_) => _Remove(board: board, shelf: shelf, name: name),
);

class _Remove extends StatefulWidget {
  const _Remove({required this.board, required this.shelf, required this.name});

  final VaultBoard board;
  final Shelf shelf;
  final String name;

  @override
  State<_Remove> createState() => _RemoveState();
}

class _RemoveState extends State<_Remove> {
  VaultUses? _uses;
  String? _said;
  var _busy = false;

  @override
  void initState() {
    super.initState();
    unawaited(
      usesOf(
        widget.shelf,
        widget.board.vaults,
        widget.board.rows ?? const [],
        widget.name,
      ).then((uses) {
        if (mounted) setState(() => _uses = uses);
      }),
    );
  }

  Future<void> _remove() async {
    final board = widget.board;
    final writeWhole = !board.toml;
    if (writeWhole && !await mayWriteWhole(context, board.file)) return;
    if (!mounted) return;
    setState(() {
      _busy = true;
      _said = null;
    });
    try {
      await board.vaults.remove(
        widget.name,
        revision: board.revision,
        writeWhole: writeWhole,
      );
      if (mounted) Navigator.of(context).pop();
    } on VaultRefusal catch (refusal) {
      if (refusal.changed) await board.read();
      if (!mounted) return;
      setState(() {
        _busy = false;
        _said = refusal.changed
            ? 'The file changed meanwhile, and was read again. Remove it once more if you still want to.'
            : sentence(refusal.words);
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final uses = _uses;
    final lines = uses == null ? null : usedBy(uses, widget.shelf);
    return ShellDialog(
      title: 'Remove ${widget.name}?',
      body: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        spacing: look.padding,
        children: [
          Text(
            'It is taken out of ${widget.board.file}. Its store, and what is kept in it, stay as they are.',
          ),
          if (lines == null)
            const LinearProgressIndicator(minHeight: 2)
          else if (lines.isNotEmpty) ...[
            for (final line in lines) Text(line),
            const Text('Without it, those passwords are asked for again.'),
          ],
          if (_said case final said?)
            Semantics(
              liveRegion: true,
              child: Text(said, style: TextStyle(color: look.danger)),
            ),
        ],
      ),
      actions: [
        TextButton(
          autofocus: true,
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Keep it'),
        ),
        HeldBack(
          child: FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: look.danger,
              foregroundColor: look.bg,
            ),
            onPressed: _busy || uses == null
                ? null
                : () => unawaited(_remove()),
            child: const Text('Remove'),
          ),
        ),
      ],
    );
  }
}
