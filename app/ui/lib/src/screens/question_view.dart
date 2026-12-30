import 'package:caney/command_line.dart';
import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:caney/text.dart';
import 'package:guatiao_flutter/guatiao_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../sessions/asking.dart';

/// Asks what [session] needs to know before it goes on: whether a machine is the right one, a password.
class QuestionView extends StatelessWidget {
  const QuestionView({
    super.key,
    required this.session,
    required this.question,
    this.onVaults,
    this.autofocus = true,
  });

  final Asking session;
  final SessionQuestion question;

  /// Whether a remote begins at the answer that trusts nobody. False while the person is elsewhere: an `autofocus` would take
  /// the focus from there.
  final bool autofocus;

  /// Leads to where vaults are set up, where a password could be kept and there is none to keep it.
  final VoidCallback? onVaults;

  @override
  Widget build(BuildContext context) => question.asked.identity == null
      ? _Fill(
          key: ValueKey(question.number),
          session: session,
          question: question,
          onVaults: onVaults,
        )
      : _Identity(session: session, question: question, autofocus: autofocus);
}

/// Asks whether a machine is the one that is meant.
class _Identity extends StatelessWidget {
  const _Identity({
    required this.session,
    required this.question,
    required this.autofocus,
  });

  final Asking session;
  final bool autofocus;
  final SessionQuestion question;

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final asked = question.asked;
    final shown = asked.identity!;
    final node = shown.algorithm == 'bohio';
    // The key's file is named for what the key is: `ssh-ed25519` is in `ssh_host_ed25519_key.pub`.
    final file = switch (shown.algorithm) {
      'ssh-ed25519' => 'ed25519',
      final other when other.startsWith('ecdsa-') => 'ecdsa',
      'ssh-rsa' || 'rsa-sha2-256' || 'rsa-sha2-512' => 'rsa',
      _ => null,
    };
    final compare = node
        ? 'bohio id'
        : file == null
        ? null
        : 'ssh-keygen -lf /etc/ssh/ssh_host_${file}_key.pub';
    return EmptyState(
      icon: Icons.verified_user_outlined,
      title: 'Is this the right machine?',
      body: [
        '${shown.machine} answered with this ${switch (shown.algorithm) {
          'bohio' || 'bohio-made' => 'id',
          'x509' => 'certificate',
          _ => 'key',
        }}, and nothing here knows it.',
        if (asked.detail case final detail?) '${showHidden(detail)}.',
      ].join(' '),
      content: Column(
        spacing: look.padding,
        children: [
          SelectableText(
            shown.shown ?? shown.fingerprint,
            textAlign: TextAlign.center,
            style: const TextStyle(fontFamily: 'monospace'),
          ),
          if (asked.said case final said?) _Said(said),
          if (compare != null) ...[
            Text(
              'Its owner sees the same there with:',
              style: TextStyle(color: look.muted),
            ),
            CommandLine(compare),
          ],
        ],
      ),
      actions: [
        // A remote starts here: a press that was meant for something else trusts nobody.
        TextButton(
          autofocus:
              autofocus && ShellReach.of(context).steering == Steering.arrows,
          onPressed: session.decline,
          child: const Text('No'),
        ),
        if (question.keepable)
          OutlinedButton(
            onPressed: () => session.trust(always: false),
            child: const Text('Only this time'),
          ),
        FilledButton(
          onPressed: () => session.trust(always: question.keepable),
          child: Text(question.keepable ? 'Yes, always' : 'Yes, go on'),
        ),
      ],
    );
  }
}

/// Asks for what a machine or a key wants to be told.
class _Fill extends StatefulWidget {
  const _Fill({
    super.key,
    required this.session,
    required this.question,
    this.onVaults,
  });

  final Asking session;
  final SessionQuestion question;
  final VoidCallback? onVaults;

  @override
  State<_Fill> createState() => _FillState();
}

class _FillState extends State<_Fill> {
  late final FormModel _model;
  final _form = FocusNode(canRequestFocus: false, skipTraversal: true);
  var _problems = const <String, String>{};

  /// The vault the answer is to be kept in.
  String? _keepIn;

  @override
  void initState() {
    super.initState();
    final schema = widget.question.asked.schema;
    _model = FormModel(
      schema: schema is Map<String, Object?>
          ? schema
          : const {'type': 'object', 'properties': <String, Object?>{}},
    );
    // What is typed next is the answer, whatever else on the page can have the keyboard. A remote begins there too, and
    // the keyboard comes when it presses OK.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || ShellReach.of(context).steering == Steering.arrows) {
        return;
      }
      _form.traversalDescendants.firstOrNull?.requestFocus();
    });
  }

  @override
  void dispose() {
    _model.dispose();
    _form.dispose();
    super.dispose();
  }

  void _answer() {
    final problems = _model.check();
    if (problems.isNotEmpty) {
      setState(() => _problems = problems);
      return;
    }
    widget.session.fill(_model.value(), keepIn: _keepIn);
  }

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final asked = widget.question.asked;
    final password = asked.kind == 'password' || asked.kind == 'passphrase';
    return EmptyState(
      icon: Icons.key_outlined,
      problem: asked.again ?? false,
      title: oneLine(asked.title),
      body: switch (asked.detail) {
        final detail? => showHidden(detail),
        null => null,
      },
      content: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: look.gap,
        children: [
          if (asked.said case final said?) _Said(said),
          FirstFocus(
            child: Focus(
              focusNode: _form,
              child: IntakeFormView(
                model: _model,
                problems: _problems,
                onSubmitted: (_) => _answer(),
              ),
            ),
          ),
          for (final vault in widget.question.vaults)
            CheckboxListTile(
              controlAffinity: ListTileControlAffinity.leading,
              contentPadding: EdgeInsets.zero,
              dense: true,
              title: Text('Keep it in the vault $vault'),
              value: _keepIn == vault,
              onChanged: (on) =>
                  setState(() => _keepIn = on == true ? vault : null),
            ),
          if (widget.onVaults case final toVaults?
              when password && widget.question.vaults.isEmpty)
            TextButton(
              onPressed: toVaults,
              child: Text(
                'No vault can keep it. Set one up in Settings.',
                style: TextStyle(color: look.muted),
              ),
            ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: widget.session.decline,
          child: const Text('Do not answer'),
        ),
        FilledButton(onPressed: _answer, child: const Text('Go on')),
      ],
    );
  }
}

/// What the other machine said, apart from the app's own words: anybody can write there what they like.
class _Said extends StatelessWidget {
  const _Said(this.words);

  final String words;

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: look.padding / 2,
      children: [
        Text('The other machine says:', style: TextStyle(color: look.muted)),
        DecoratedBox(
          decoration: BoxDecoration(
            border: Border.all(color: look.border),
            borderRadius: BorderRadius.circular(look.radius),
          ),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: 160),
            child: SingleChildScrollView(
              padding: EdgeInsets.all(look.padding),
              child: SelectableText(
                showHidden(words),
                style: const TextStyle(fontFamily: 'monospace'),
              ),
            ),
          ),
        ),
      ],
    );
  }
}
