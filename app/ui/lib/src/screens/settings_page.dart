import 'dart:async';
import 'dart:convert';

import 'package:caney/appearance.dart';
import 'package:caney/shell.dart';
import 'package:caney/window_files.dart';
import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../core/core.dart';
import '../sessions/sessions.dart';
import 'about.dart';
import 'import_dialog.dart';
import 'record_actions.dart';
import 'session_view.dart';
import 'shortcuts.dart';
import 'vault_section.dart';
import 'words.dart';

/// What the person chooses for the whole app.
class SettingsPage extends StatelessWidget {
  const SettingsPage({
    super.key,
    required this.sessions,
    required this.appearance,
    this.toVaults = false,
    this.onShownVaults,
  });

  final Sessions sessions;
  final Appearance appearance;

  /// The person was led to the vaults from elsewhere; [onShownVaults] once they are in view.
  final bool toVaults;
  final VoidCallback? onShownVaults;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([sessions.shelf, sessions, sessions.reaches]),
    builder: (context, _) {
      final shelf = sessions.shelf;
      final look = LookTokens.of(context);
      if (shelf.why case final why?) {
        return EmptyState(
          problem: true,
          icon: Icons.folder_off_outlined,
          title: 'Nothing can be kept',
          body: why,
        );
      }
      final choices = shelf.choices;
      final opened = shelf.history().length;
      final trusted = shelf.trusted();
      return Align(
        alignment: AlignmentDirectional.topStart,
        child: SingleChildScrollView(
          padding: EdgeInsets.all(look.gap),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 720),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: look.gap,
              children: [
                AppearanceSettings(appearance: appearance),
                SettingsGroup(
                  title: 'History',
                  children: [
                    SettingsSwitch(
                      title: 'Remember what is opened',
                      description:
                          'Turned off, what is remembered already stays.',
                      value: choices.keepHistory ?? true,
                      onChanged: (keep) => tryIt(
                        context,
                        () => shelf.choose('keep_history', keep),
                      ),
                    ),
                    SettingsRow(
                      title: 'Forget what was opened',
                      description: switch (opened) {
                        0 => 'Nothing is remembered.',
                        1 => 'One opening is remembered.',
                        _ => '$opened openings are remembered.',
                      },
                      control: OutlinedButton(
                        onPressed: opened == 0
                            ? null
                            : () => unawaited(_forget(context, opened)),
                        child: const Text('Forget'),
                      ),
                    ),
                  ],
                ),
                SettingsGroup(
                  title: 'Connections',
                  children: [
                    SettingsSwitch(
                      title: 'Check whether machines answer',
                      description:
                          'Until the app is closed. A connection is opened to the address of each and closed again, with nothing sent. On a '
                          'network that is watched this can look like an attack.',
                      value: sessions.reaches.on,
                      onChanged: (on) => sessions.reaches.turn(on: on),
                    ),
                  ],
                ),
                VaultSettings(
                  sessions: sessions,
                  wanted: toVaults,
                  onShown: onShownVaults,
                ),
                _TerminalSettings(shelf: shelf),
                ShortcutSettings(
                  title: 'Shortcuts',
                  table: shortcutsWith(choices.shortcuts),
                  onChanged: (keys) => tryIt(
                    context,
                    () => shelf.choose('shortcuts', keys.isEmpty ? null : keys),
                  ),
                ),
                Text(
                  'No machine gets the keys of a shortcut, so choose some that nothing there needs.',
                  style: Theme.of(context).textTheme.bodySmall,
                ),
                const AboutSettings(),
                SettingsGroup(
                  title: 'Trusted machines',
                  children: [
                    if (trusted.isEmpty)
                      const SettingsRow(
                        title: 'None yet',
                        description: 'A machine is here once you answer "Yes, always" about it.',
                      ),
                    for (final each in trusted)
                      SettingsRow(
                        key: ValueKey(each.machine),
                        title: each.machine,
                        content: SelectableText(
                          shownFingerprint(each.algorithm, each.fingerprint),
                          style: const TextStyle(fontFamily: 'monospace'),
                        ),
                        control: OutlinedButton(
                          onPressed: () => unawaited(_distrust(context, each)),
                          child: const Text('Forget'),
                        ),
                      ),
                  ],
                ),
                SettingsGroup(
                  title: 'Import and export',
                  children: [
                    SettingsRow(
                      title: 'Import connections',
                      description: 'From PuTTY, mRemoteNG, Remmina, a Remote Desktop file or another Bohío app. You choose what is kept.',
                      control: OutlinedButton(
                        onPressed: () =>
                            unawaited(importInto(context, shelf, null)),
                        child: const Text('Import'),
                      ),
                    ),
                    SettingsRow(
                      title: 'Export all that is kept',
                      description: 'To a file that Bohío imports on another computer. Passwords are not in it, but where they are kept is.',
                      control: OutlinedButton(
                        onPressed: shelf.all.isEmpty
                            ? null
                            : () => unawaited(_export(context)),
                        child: const Text('Export'),
                      ),
                    ),
                    SettingsRow(
                      title: 'Take over the connections of Batey',
                      description: 'From its config.toml. The file is only read, and stays as it is.',
                      control: OutlinedButton(
                        onPressed: () => _import(context),
                        child: const Text('Choose the file'),
                      ),
                    ),
                  ],
                ),
                SettingsGroup(
                  title: 'This app',
                  children: [
                    SettingsRow(
                      title: 'Its id',
                      content: SelectableText(
                        sessions.core.clientId,
                        style: const TextStyle(fontFamily: 'monospace'),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      );
    },
  );

  Future<void> _forget(BuildContext context, int opened) async {
    final sure = await confirmRemoval(
      context,
      title: 'Forget what was opened?',
      body: opened == 1
          ? 'One opening is forgotten. The connections stay.'
          : '$opened openings are forgotten. The connections stay.',
      action: 'Forget them',
    );
    if (sure && context.mounted) tryIt(context, sessions.shelf.clearHistory);
  }

  Future<void> _distrust(
    BuildContext context,
    TrustedMachinesMachinesItem trusted,
  ) async {
    final sure = await confirmRemoval(
      context,
      title: 'Forget ${trusted.machine}?',
      body: 'You are asked whether it is the right machine the next time it is opened.',
      action: 'Forget it',
    );
    if (sure && context.mounted) {
      tryIt(context, () => sessions.shelf.forget(trusted.machine));
    }
  }

  Future<void> _export(BuildContext context) async {
    String? text;
    if (!tryIt(context, () => text = sessions.shelf.exported())) return;
    final saved = await saveFile(
      context,
      name: 'bohio-app.json',
      bytes: utf8.encode(text!),
      mimeType: 'application/json',
    );
    if (!context.mounted || saved is SaveCancelled) return;
    ShellNotices.maybeOf(context)?.show(switch (saved) {
      Saved(:final path?) => 'Exported to $path',
      Saved() => 'It was exported',
      _ => 'The file could not be written',
    }, kind: saved is Saved ? NoticeKind.info : NoticeKind.error);
  }

  Future<void> _import(BuildContext context) async {
    final picked = await pickFiles(
      context,
      multiple: false,
      accept: const ['.toml', '.json', '.yaml', '.yml'],
    );
    if (picked is! PickedFiles || picked.files.isEmpty) return;
    final path = picked.files.first.path;
    if (path == null || !context.mounted) return;
    await takeOver(context, sessions, path);
  }
}

/// How every terminal is drawn and pasted into.
class _TerminalSettings extends StatelessWidget {
  const _TerminalSettings({required this.shelf});

  final Shelf shelf;

  @override
  Widget build(BuildContext context) {
    final choices = shelf.choices;
    final size = terminalSizeOf(choices);
    void choose(String name, Object? value) =>
        tryIt(context, () => shelf.choose(name, value));
    // There Ctrl+V is always the program's, and Cmd+V pastes.
    final apple = switch (defaultTargetPlatform) {
      TargetPlatform.iOS || TargetPlatform.macOS => true,
      _ => false,
    };
    return SettingsGroup(
      title: 'Terminals',
      children: [
        SettingsRow(
          title: 'Size of the letters',
          description: apple
              ? 'Also with Cmd and +, - or 0 in a terminal.'
              : 'Also with Ctrl and +, - or 0 in a terminal.',
          control: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              IconButton(
                tooltip: 'Smaller letters',
                icon: const Icon(Icons.text_decrease),
                onPressed: size <= smallestLetters
                    ? null
                    : () => choose('terminal_size', size - 1),
              ),
              Semantics(liveRegion: true, child: Text('$size')),
              IconButton(
                tooltip: 'Larger letters',
                icon: const Icon(Icons.text_increase),
                onPressed: size >= largestLetters
                    ? null
                    : () => choose('terminal_size', size + 1),
              ),
            ],
          ),
        ),
        if (!apple)
          SettingsSwitch(
            title: 'Paste with Ctrl+V',
            description:
                'Turned off, the program gets Ctrl+V, and Ctrl+Shift+V pastes.',
            value: !(choices.ctrlVTyped ?? false),
            onChanged: (pastes) => choose('ctrl_v_typed', !pastes),
          ),
        SettingsSwitch(
          title: 'Ask before several lines are pasted',
          description: 'A program may run each line as it arrives.',
          value: !(choices.linesUnasked ?? false),
          onChanged: (asks) => choose('lines_unasked', !asks),
        ),
      ],
    );
  }
}

/// Takes over the file of Batey, this app under its earlier name, and says what came of it, and what did not.
Future<void> takeOver(
  BuildContext context,
  Sessions sessions,
  String file,
) async {
  Imported? imported;
  tryIt(context, () => imported = sessions.shelf.import(file));
  final result = imported;
  if (result == null || !context.mounted) return;
  await showShellDialog<void>(
    context,
    builder: (context) {
      final look = LookTokens.of(context);
      return ShellDialog(
        title: result.new_ == BigInt.zero
            ? 'Nothing new was in it'
            : '${result.new_} entries were taken over',
        body: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: look.padding,
          children: [
            Text(
              result.leftovers.isEmpty
                  ? 'Nothing was left out.'
                  : 'This was not, and is still in the file:',
            ),
            for (final left in result.leftovers)
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(placeOf(left)),
                  Text(left.words, style: TextStyle(color: look.muted)),
                ],
              ),
          ],
        ),
        actions: [
          FilledButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Close'),
          ),
        ],
      );
    },
  );
}
