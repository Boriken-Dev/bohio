import 'package:caney/command_line.dart';
import 'package:caney/input.dart';
import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:caney/terminal.dart';
import 'package:caney/text.dart';
import 'package:desktop_view/desktop_view.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../core/core.dart';
import '../sessions/session.dart';
import 'question_view.dart';
import 'record_actions.dart';
import 'words.dart';

/// The smallest and the largest letters a terminal has.
const smallestLetters = 6, largestLetters = 40;

/// How large a terminal's letters are, whatever was kept.
int terminalSizeOf(Choices choices) =>
    (choices.terminalSize ?? TerminalScreenView.normalFontSize.round()).clamp(
      smallestLetters,
      largestLetters,
    );

/// What a tab shows: what the person is asked, the terminal or the screen, and how it ended.
class SessionView extends StatelessWidget {
  const SessionView({
    super.key,
    required this.session,
    required this.shelf,
    required this.client,
    required this.fit,
    this.fillsRoom = false,
    required this.takesSystemKeys,
    required this.isShortcut,
    required this.onClose,
    this.onVaults,
  });

  final Session session;

  /// Where what is chosen in a terminal is kept.
  final Shelf shelf;

  /// The id nodes know this app by.
  final String client;
  final DesktopFit fit;

  /// Whether the other machine's screen is asked to be as large as the view.
  final bool fillsRoom;

  /// Whether a screen has the keys this machine's system takes for itself, while it has the keyboard.
  final bool takesSystemKeys;

  /// Whether a key is one of the app's shortcuts, which what is above this view runs when it is left to it.
  final bool Function(KeyEvent event) isShortcut;
  final VoidCallback onClose;

  /// Leads to where vaults are set up.
  final VoidCallback? onVaults;

  @override
  // Around all of it: what comes in the place of what had the focus takes it over, and nothing takes it from elsewhere.
  Widget build(BuildContext context) => FirstFocus(
    child: ListenableBuilder(
      listenable: Listenable.merge([session, shelf]),
      builder: (context, _) {
        final session = this.session;
        // Before what is built now takes it away.
        final hadFocus = Focus.of(context, createDependency: false).hasFocus;
        final choices = shelf.choices;
        // With nowhere to keep it, nothing is offered to be chosen.
        final keeps = shelf.why == null;
        if (session.question case final question?) {
          return QuestionView(
            session: session,
            question: question,
            autofocus: hadFocus,
            // Only what is kept has a place for a reference to its password.
            onVaults: keeps && session.kept != null ? onVaults : null,
          );
        }
        final shown = switch (session) {
          TerminalSession() => TerminalScreenView(
            session.screen,
            label: 'Terminal of ${session.title}',
            focusNode: session.focus,
            autofocus: true,
            leaves: isShortcut,
            fontSize: terminalSizeOf(choices).toDouble(),
            onFontSize: keeps
                ? (size) => tryIt(
                    context,
                    () => shelf.choose('terminal_size', size.round()),
                  )
                : null,
            controlVPastes: !(choices.ctrlVTyped ?? false),
            asksBeforeLines: !(choices.linesUnasked ?? false),
            onAsksNoMore: keeps
                ? () =>
                      tryIt(context, () => shelf.choose('lines_unasked', true))
                : null,
          ),
          DesktopSession() => SystemKeysArea(
            enabled: takesSystemKeys && session.takesInput,
            child: DesktopView(
              picture: session.picture,
              pointer: session.ownPointer,
              onRoom: fillsRoom && session.takesInput && session.resizes
                  ? session.size
                  : null,
              label: 'Screen of ${session.title}',
              fit: fit,
              focusNode: session.focus,
              autofocus: true,
              onKey: session.takesInput ? session.key : null,
              onPointer: session.takesInput ? session.pointer : null,
              leaves: isShortcut,
            ),
          ),
        };
        final hasPicture = switch (session) {
          TerminalSession(:final wasOpen) => wasOpen,
          DesktopSession(:final picture) => picture.image != null,
        };
        final overIt = session.end != null && !hasPicture;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Expanded(
              child: Stack(
                fit: StackFit.expand,
                children: [
                  // What lies over it is not reached by arrows from within it, so a remote is let go of it.
                  ExcludeFocus(
                    excluding:
                        overIt &&
                        ShellReach.of(context).steering == Steering.arrows,
                    child: shown,
                  ),
                  if (session.stage == Stage.opening)
                    IgnorePointer(
                      child: Center(
                        child: Semantics(
                          label: 'Opening ${session.title}',
                          child: const CircularProgressIndicator(),
                        ),
                      ),
                    ),
                  // With nothing to look at, the end has the whole place.
                  if (session.end case final end? when overIt)
                    _WholeEnd(
                      session: session,
                      client: client,
                      end: end,
                      hadFocus: hadFocus,
                      onClose: onClose,
                    ),
                ],
              ),
            ),
            if (session.end case final end? when hasPicture)
              _EndBar(
                session: session,
                client: client,
                end: end,
                onClose: onClose,
              ),
          ],
        );
      },
    ),
  );
}

/// Whether the owner of the other machine can let this app do what was refused: a node keeps a list of who may.
bool _ownerCanAllow(Session session, SessionEnd end) =>
    // Of a machine behind another app that one decides.
    !session.request.address.contains('#') &&
    end.ending == NewsEventsItemEndedEnding.refused &&
    session.isOfNode;

/// Starts [session] once more, and gives it the keyboard that the button takes along as it goes.
void _startAgain(Session session) {
  session.start();
  WidgetsBinding.instance.addPostFrameCallback((_) {
    if (session.focus.context != null) session.focus.requestFocus();
  });
}

class _WholeEnd extends StatelessWidget {
  const _WholeEnd({
    required this.session,
    required this.client,
    required this.end,
    required this.hadFocus,
    required this.onClose,
  });

  final Session session;
  final String client;
  final SessionEnd end;

  /// Whether what it comes in the place of had the focus. Otherwise the person is elsewhere, and is left there.
  final bool hadFocus;

  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) => EmptyState(
    icon: Icons.link_off,
    problem: isFault(end),
    title: headlineOf(end),
    body: end.words.isEmpty ? null : showHidden(end.words),
    content: _ownerCanAllow(session, end)
        ? CommandLine(approvalFor(client, session.request.surface))
        : null,
    actions: [
      TextButton(onPressed: onClose, child: const Text('Close')),
      FilledButton(
        autofocus:
            hadFocus && ShellReach.of(context).steering == Steering.arrows,
        onPressed: () => _startAgain(session),
        child: const Text('Open again'),
      ),
    ],
  );
}

class _EndBar extends StatelessWidget {
  const _EndBar({
    required this.session,
    required this.client,
    required this.end,
    required this.onClose,
  });

  final Session session;
  final String client;
  final SessionEnd end;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final said = [
      headlineOf(end),
      if (end.words.isNotEmpty) oneLine(end.words, most: 1000),
    ];
    return Semantics(
      liveRegion: true,
      container: true,
      child: Material(
        color: look.raised,
        child: Padding(
          padding: EdgeInsets.symmetric(
            horizontal: look.padding,
            vertical: look.padding / 2,
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                spacing: look.padding,
                children: [
                  Icon(
                    isFault(end) ? Icons.error_outline : Icons.info_outline,
                    color: isFault(end) ? look.danger : look.muted,
                  ),
                  Expanded(child: SelectableText(said.join(': '))),
                  TextButton(onPressed: onClose, child: const Text('Close')),
                  FilledButton(
                    onPressed: () => _startAgain(session),
                    child: const Text('Open again'),
                  ),
                ],
              ),
              if (_ownerCanAllow(session, end))
                CommandLine(approvalFor(client, session.request.surface)),
            ],
          ),
        ),
      ),
    );
  }
}
