import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'vault_words.dart';

/// One vault: how it stands, and what can be done to it now.
class VaultRowView extends StatelessWidget {
  const VaultRowView({
    super.key,
    required this.row,
    required this.asked,
    required this.onOpen,
    required this.onLock,
    required this.onAction,
    required this.onEdit,
    required this.onRemove,
    required this.usual,
    required this.onUsual,
  });

  final VaultRow row;

  /// It is being asked something, and has not answered.
  final bool asked;

  final VoidCallback onOpen, onLock, onEdit, onRemove;
  final ValueChanged<VaultAction> onAction;

  /// The place a new password is kept in, and told the one it is to be.
  final String usual;
  final ValueChanged<String> onUsual;

  /// Where in this one a password can be kept.
  List<String> get _places => row.places ?? const [];

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final text = Theme.of(context).textTheme.bodySmall;
    final muted = text?.copyWith(color: look.muted);
    final (icon, color) = switch (row.state) {
      VaultState.unlocked => (Icons.lock_open_outlined, look.success),
      VaultState.locked => (Icons.lock_outline, look.text),
      VaultState.unavailable ||
      VaultState.broken => (Icons.error_outline, look.danger),
      VaultState.unknown => (Icons.help_outline, look.muted),
    };
    return SettingsRow(
      title: row.name,
      note: Text(row.providerName),
      content: Padding(
        padding: const EdgeInsets.only(top: 2),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 2,
          children: [
            if (asked)
              Row(
                mainAxisSize: MainAxisSize.min,
                spacing: 8,
                children: [
                  const SizedBox.square(
                    dimension: 12,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  ),
                  Text('Being asked…', style: muted),
                ],
              )
            else ...[
              Row(
                mainAxisSize: MainAxisSize.min,
                spacing: 6,
                children: [
                  Icon(icon, size: 16, color: color),
                  Flexible(child: Text(standsIn(row), style: text)),
                ],
              ),
              if (row.why case final why?) Text(sentence(why), style: muted),
            ],
            if (_places.contains(usual))
              Text(switch (usual.split('/')) {
                [_, ...final within] when within.isNotEmpty =>
                  'New passwords are kept here, in ${within.join('/')}.',
                _ => 'New passwords are kept here.',
              }, style: muted),
            if (row.builtIn ?? false)
              Text(switch (row.provider) {
                'system' => 'What this computer keeps for its programs, and what you keep there.',
                _ => 'A file of this app, opened with a password you choose when it is made.',
              }, style: muted),
            if (row.fixed case final file?)
              Text(
                'It is set in the system’s file, $file, and changed there.',
                style: muted,
              ),
          ],
        ),
      ),
      below: Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          if (!asked) ...[
            if (row.state == VaultState.locked && row.takesSecret)
              FilledButton.tonal(onPressed: onOpen, child: const Text('Open')),
            if (row.state == VaultState.unlocked && row.canLock)
              OutlinedButton(onPressed: onLock, child: const Text('Lock')),
            for (final action in row.actions)
              OutlinedButton(
                onPressed: () => onAction(action),
                child: Text(action.title),
              ),
            for (final place in _places)
              if (place != usual)
                TextButton(
                  onPressed: () => onUsual(place),
                  child: Text(
                    place == row.name
                        ? 'Keep new passwords here'
                        : 'Keep new passwords in ${place.substring(row.name.length + 1)}',
                  ),
                ),
          ],
          if (row.fixed == null) ...[
            TextButton(onPressed: onEdit, child: const Text('Edit')),
            if (!(row.builtIn ?? false))
              TextButton(onPressed: onRemove, child: const Text('Remove')),
          ],
        ],
      ),
    );
  }
}
