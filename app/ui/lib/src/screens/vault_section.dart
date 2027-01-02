import 'dart:async';

import 'package:caney/person_here.dart';
import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../sessions/sessions.dart';
import 'record_actions.dart' show tryIt;
import 'vault_ask.dart';
import 'vault_board.dart';
import 'vault_editor.dart';
import 'vault_remove.dart';
import 'vault_row_view.dart';
import 'vault_words.dart';

/// The vaults of `bohio-app.cfg`: where passwords are kept.
class VaultSettings extends StatefulWidget {
  const VaultSettings({
    super.key,
    required this.sessions,
    this.wanted = false,
    this.onShown,
  });

  final Sessions sessions;

  /// The person was led here from elsewhere: the section is brought into view.
  final bool wanted;
  final VoidCallback? onShown;

  @override
  State<VaultSettings> createState() => _VaultSettingsState();
}

class _VaultSettingsState extends State<VaultSettings> {
  late final _board = VaultBoard(widget.sessions.core.vaults);
  final _add = FocusNode(debugLabel: 'add a vault');

  /// Whether the page is in sight: it stays built while another is shown.
  var _inSight = true;

  @override
  void initState() {
    super.initState();
    unawaited(_askReach());
    widget.sessions.vaultLocks.addListener(_readAgain);
    final read = _board.read();
    // Once the rows are there, it is where it will stay.
    if (widget.wanted) unawaited(read.then((_) => _showNext()));
  }

  @override
  void didUpdateWidget(VaultSettings old) {
    super.didUpdateWidget(old);
    if (widget.wanted && !old.wanted) _showNext();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final inSight = TickerMode.valuesOf(context).enabled;
    // A vault may have been opened or locked since it was last looked at.
    if (inSight && !_inSight) {
      unawaited(_board.read());
      unawaited(_askReach());
    }
    _inSight = inSight;
  }

  /// What this system tells of its lock and its sleep; null until it was asked.
  PersonHereReach? _reach;

  Future<void> _askReach() async {
    final reach = await personHere.reach();
    if (mounted) setState(() => _reach = reach);
  }

  /// When the vaults are locked with the computer, as far as this system says it.
  String get _whenLocked {
    const stay = 'Sessions that are open stay.';
    return switch (_reach) {
      PersonHereReach(lock: false, sleep: false) => 'This system does not say when its screen is locked or when it sleeps, so nothing locks them here.',
      PersonHereReach(lock: false) =>
        'As it goes to sleep: this system does not say when its screen is locked. $stay',
      PersonHereReach(sleep: false) => 'As its screen is locked. $stay',
      _ => 'As its screen is locked and as it goes to sleep. $stay',
    };
  }

  /// Brings the section into view once the frame to come is drawn.
  void _showNext() {
    WidgetsBinding.instance.addPostFrameCallback((_) => _show());
    WidgetsBinding.instance.scheduleFrame();
  }

  void _show() {
    if (!mounted) return;
    _add.requestFocus();
    unawaited(Scrollable.ensureVisible(context));
    widget.onShown?.call();
  }

  void _readAgain() => unawaited(_board.read());

  @override
  void dispose() {
    widget.sessions.vaultLocks.removeListener(_readAgain);
    _board.dispose();
    _add.dispose();
    super.dispose();
  }

  Future<void> _lock(String name) async {
    final notices = ShellNotices.maybeOf(context);
    try {
      await _board.lock(name);
    } on Exception catch (refusal) {
      notices?.show(sentence('$refusal'), kind: NoticeKind.error);
    }
  }

  Future<void> _addOne() async {
    final name = await editVault(context, _board, widget.sessions.shelf, null);
    if (!mounted) return;
    await _board.read();
    if (name == null) return;
    final row = await _board.look(name);
    // A store that is still to be made or opened is led to at once.
    if (row != null && mounted) await leadTo(context, _board, row);
  }

  Future<void> _change(String name) async {
    await editVault(context, _board, widget.sessions.shelf, name);
    // Saved or not: what the dialog read may be news.
    if (mounted) await _board.read();
  }

  Future<void> _remove(String name) async {
    await removeVault(context, _board, widget.sessions.shelf, name);
    if (mounted) await _board.read();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_board, widget.sessions.shelf]),
    builder: (context, _) {
      final rows = _board.rows;
      return SettingsGroup(
        title: 'Vaults',
        description: 'Where a password is kept for the next time.',
        trailing: IconButton(
          tooltip: 'Ask the vaults again',
          icon: const Icon(Icons.refresh),
          onPressed: () => unawaited(_board.read()),
        ),
        children: [
          if (_board.failed case final why?)
            SettingsRow(title: 'The vaults cannot be read', description: why)
          else if (rows == null)
            const SettingsRow(title: 'Reading…')
          else
            for (final row in rows)
              VaultRowView(
                key: ValueKey('vault ${row.name}'),
                row: row,
                asked: _board.asked.contains(row.name),
                onOpen: () => unawaited(openVault(context, _board, row.name)),
                onLock: () => unawaited(_lock(row.name)),
                onAction: (action) =>
                    unawaited(actOnVault(context, _board, row.name, action)),
                onEdit: () => unawaited(_change(row.name)),
                onRemove: () => unawaited(_remove(row.name)),
                usual: usualPlace(widget.sessions.shelf.choices),
                onUsual: (place) => tryIt(
                  context,
                  () => widget.sessions.shelf.choose(
                    'keep_in',
                    place == localVault ? null : place,
                  ),
                ),
              ),
          SettingsSwitch(
            title: 'Lock them with the computer',
            description: _whenLocked,
            value: widget.sessions.shelf.choices.lockWithSystem ?? true,
            onChanged: (locks) => tryIt(
              context,
              () => widget.sessions.shelf.choose('lock_with_system', locks),
            ),
          ),
          SettingsRow(
            title: 'Add a vault',
            description: rows != null && rows.isEmpty
                ? 'There is none yet. A password can be kept once there is.'
                : null,
            control: OutlinedButton(
              focusNode: _add,
              onPressed: rows == null ? null : () => unawaited(_addOne()),
              child: const Text('Add'),
            ),
          ),
        ],
      );
    },
  );
}
