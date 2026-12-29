import 'dart:async';

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:guatiao_flutter/guatiao_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'vault_board.dart';
import 'vault_words.dart';

/// Asks for the password of the vault [name] and opens it.
Future<void> openVault(BuildContext context, VaultBoard board, String name) =>
    _ask(
      context,
      board,
      name,
      title: 'Open $name',
      yes: 'Open',
      schema: const {
        'type': 'object',
        'properties': {
          'secret': {
            'type': 'string',
            'title': 'Password',
            'x-sensitive': true,
          },
        },
        'required': ['secret'],
      },
      send: (typed, further) => board.vaults.unlock(
        name,
        further
            ? VaultUnlocking(input: typed)
            : VaultUnlocking(secret: typed['secret'] as String?),
      ),
    );

/// Does [action] of the vault [name], asking first for what it takes.
Future<void> actOnVault(
  BuildContext context,
  VaultBoard board,
  String name,
  VaultAction action,
) async {
  Future<VaultAnswer> send(Map<String, Object?>? input) =>
      board.vaults.act(name, VaultActing(action: action.name, input: input));
  var schema = _schema(action.form);
  String? said;
  if (schema == null) {
    final notices = ShellNotices.maybeOf(context);
    try {
      final answer = await board.answered(name, () => send(null));
      if (answer.outcome == VaultOutcome.done) return;
      schema = _schema(answer.form);
      said = answer.why;
      if (schema == null || answer.outcome != VaultOutcome.needsInput) {
        notices?.show(whyNot(answer), kind: NoticeKind.warning);
        return;
      }
    } on VaultRefusal catch (refusal) {
      notices?.show(sentence(refusal.words), kind: NoticeKind.error);
      return;
    }
  }
  if (!context.mounted) return;
  await _ask(
    context,
    board,
    name,
    title: '${action.title}: $name',
    yes: action.title,
    schema: schema,
    said: said,
    send: (typed, _) => send(typed),
  );
}

/// Leads to what a vault needs before it can be used: its store made, or its password.
Future<void> leadTo(
  BuildContext context,
  VaultBoard board,
  VaultRow row,
) async {
  if (row.state != VaultState.locked) return;
  if (row.takesSecret) return openVault(context, board, row.name);
  if (row.actions case [final only]) {
    return actOnVault(context, board, row.name, only);
  }
}

Map<String, Object?>? _schema(Object? form) =>
    form is Map ? form.cast<String, Object?>() : null;

/// [further] says that the vault asked for more, and this is it.
typedef _Send = Future<VaultAnswer> Function(
  Map<String, Object?> typed,
  bool further,
);

Future<void> _ask(
  BuildContext context,
  VaultBoard board,
  String name, {
  required String title,
  required String yes,
  required Map<String, Object?> schema,
  required _Send send,
  String? said,
}) => showShellDialog<void>(
  context,
  maxWidth: 440,
  builder: (_) => _Ask(
    board: board,
    name: name,
    title: title,
    yes: yes,
    schema: schema,
    send: send,
    said: said,
  ),
);

/// What a vault asks for, and every further step of it, in one dialog. What is typed goes with the dialog.
class _Ask extends StatefulWidget {
  const _Ask({
    required this.board,
    required this.name,
    required this.title,
    required this.yes,
    required this.schema,
    required this.send,
    this.said,
  });

  final VaultBoard board;
  final String name, title, yes;
  final Map<String, Object?> schema;
  final _Send send;
  final String? said;

  @override
  State<_Ask> createState() => _AskState();
}

class _AskState extends State<_Ask> {
  late FormModel _model = FormModel(schema: widget.schema);
  final _form = FocusNode(canRequestFocus: false, skipTraversal: true);
  var _problems = const <String, String>{};
  late String? _said = switch (widget.said) {
    final words? => sentence(words),
    null => null,
  };
  var _step = 0;
  var _busy = false;

  @override
  void initState() {
    super.initState();
    _start();
  }

  /// What is typed next is the answer.
  void _start() => WidgetsBinding.instance.addPostFrameCallback((_) {
    if (mounted) _form.traversalDescendants.firstOrNull?.requestFocus();
  });

  @override
  void dispose() {
    _model.dispose();
    _form.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    if (_busy) return;
    final problems = _model.check();
    if (problems.isNotEmpty) {
      setState(() => _problems = problems);
      return;
    }
    setState(() {
      _busy = true;
      _said = null;
      _problems = const {};
    });
    final typed = _model.value();
    final VaultAnswer answer;
    try {
      answer = await widget.board.answered(
        widget.name,
        () => widget.send(typed, _step > 0),
      );
    } on VaultRefusal catch (refusal) {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _said = sentence(refusal.words);
      });
      return;
    }
    if (!mounted) return;
    if (answer.outcome == VaultOutcome.done) {
      Navigator.of(context).pop();
      return;
    }
    final next = answer.outcome == VaultOutcome.needsInput
        ? _schema(answer.form)
        : null;
    setState(() {
      _busy = false;
      if (next == null) {
        _said = whyNot(answer);
      } else {
        final done = _model;
        WidgetsBinding.instance.addPostFrameCallback((_) => done.dispose());
        _model = FormModel(schema: next);
        _step++;
        _said = switch (answer.why) {
          final words? => sentence(words),
          null => null,
        };
        _start();
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    return ShellDialog(
      title: widget.title,
      body: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        spacing: look.padding,
        children: [
          if (_said case final said?)
            Semantics(
              liveRegion: true,
              child: Text(said, style: TextStyle(color: look.danger)),
            ),
          Focus(
            focusNode: _form,
            child: IntakeFormView(
              key: ValueKey(_step),
              model: _model,
              problems: _problems,
              enabled: !_busy,
              onSubmitted: (_) => unawaited(_send()),
            ),
          ),
          if (_busy) ...[
            const LinearProgressIndicator(minHeight: 2),
            Text('Asking the vault…', style: TextStyle(color: look.muted)),
          ],
        ],
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: Text(_busy ? 'Close' : 'Cancel'),
        ),
        FilledButton(
          onPressed: _busy ? null : () => unawaited(_send()),
          child: Text(widget.yes),
        ),
      ],
    );
  }
}
