import 'dart:async';

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:caney_forms/caney_forms.dart';
import 'package:guatiao_flutter/guatiao_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../collection/vault_uses.dart';
import '../core/core.dart';
import 'vault_board.dart';
import 'vault_schema.dart';
import 'vault_secret_field.dart';
import 'vault_words.dart';

/// Adds a vault, or changes the one named [name]. Answers the name it is kept under, or null when nothing was saved.
Future<String?> editVault(
  BuildContext context,
  VaultBoard board,
  Shelf shelf,
  String? name,
) async {
  String? kept;
  await showCaneyFormDialog(
    context,
    title: name == null ? 'Add a vault' : 'Edit $name',
    maxWidth: 600,
    builder: (_) => _Editor(
      board: board,
      shelf: shelf,
      name: name,
      onKept: (name) => kept = name,
    ),
  );
  return kept;
}

class _Editor extends StatefulWidget {
  const _Editor({
    required this.board,
    required this.shelf,
    required this.name,
    required this.onKept,
  });

  final VaultBoard board;
  final Shelf shelf;

  /// The vault that is changed; null for a new one.
  final String? name;
  final ValueChanged<String> onKept;

  @override
  State<_Editor> createState() => _EditorState();
}

class _EditorState extends State<_Editor> {
  final _name = TextEditingController();
  List<VaultProvider>? _providers;

  /// The vault as it is kept, with a placeholder for what is not shown.
  VaultForm? _stored;
  String? _provider;

  /// What is filled in for each kind of vault, so that it is there when the person comes back to it.
  final _drafts = <String, FormModel>{};

  /// The name and the kind the dialog opened with.
  ({String name, String? provider})? _began;

  /// Which content of the file the change is made from.
  late String _revision = widget.board.revision;
  Future<VaultUses>? _finding;
  VaultUses? _uses;
  var _move = true;

  /// Why there is nothing to fill in.
  String? _said;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    for (final draft in _drafts.values) {
      draft.dispose();
    }
    _name.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final vaults = widget.board.vaults;
    final name = widget.name;
    try {
      final providers = (await vaults.providers()).providers;
      final stored = name == null ? null : await vaults.settings(name);
      if (!mounted) return;
      setState(() {
        _providers = providers;
        _stored = stored;
        _name.text = stored?.name ?? _suggested();
        _name.selection = TextSelection(
          baseOffset: 0,
          extentOffset: _name.text.length,
        );
        _revision = stored?.revision ?? _revision;
        _choose(
          stored?.provider ??
              providers.where((each) => each.available).firstOrNull?.id,
        );
        _began = (name: _name.text, provider: _provider);
      });
      if (stored != null) _find(stored.name);
    } on VaultRefusal catch (refusal) {
      if (mounted) setState(() => _said = sentence(refusal.words));
    }
  }

  /// A name no vault has.
  String _suggested() {
    final taken = {for (final row in widget.board.rows ?? []) row.name};
    var name = 'passwords';
    for (var each = 2; taken.contains(name); each++) {
      name = 'passwords-$each';
    }
    return name;
  }

  void _find(String name) {
    final finding = usesOf(
      widget.shelf,
      widget.board.vaults,
      widget.board.rows ?? const [],
      name,
    );
    _finding = finding;
    unawaited(
      finding.then((uses) {
        if (mounted) setState(() => _uses = uses);
      }),
    );
  }

  /// The app's own folder has a file for each setting that names a new one. It goes by the vault's name, so that two
  /// vaults do not get one file.
  String? _proposed(String path, Map<String, Object?> _) {
    final (:made, :store) = fileOf(_chosen?.settings, path);
    final file = widget.board.file;
    final end = file.lastIndexOf(RegExp(r'[/\\]'));
    if (!made || end < 0) return null;
    final typed = _name.text.trim().replaceAll(
      RegExp(r'[^\p{L}\p{N}_.-]+', unicode: true),
      '-',
    );
    final name = typed.isEmpty ? 'passwords' : typed;
    return '${file.substring(0, end + 1)}$name.${store ? 'vault' : path}';
  }

  VaultProvider? get _chosen =>
      _providers?.where((each) => each.id == _provider).firstOrNull;

  /// Takes the kind [provider], and makes its draft the first time: with what is kept where the vault is of that kind.
  void _choose(String? provider) {
    final before = _drafts[_provider];
    _provider = provider;
    final chosen = _chosen;
    if (provider == null || chosen == null) return;
    final stored = _stored;
    final same = stored != null && stored.provider == provider;
    final draft = _drafts[provider] ??= FormModel(
      schema: formOfVault(chosen.settings),
      value: {
        ...same
            ? (stored.settings as Map<Object?, Object?>? ?? const {})
            : offeredToNew(chosen.settings),
        unlockSetting: ?stored?.unlockWith,
      },
      held: same ? _held(stored.settings, stored.placeholder) : const [],
    );
    // This one holds for whichever kind is chosen.
    if (before != null) {
      draft.setText(unlockSetting, before.text(unlockSetting));
    }
  }

  bool _changed() =>
      _name.text != _began?.name ||
      _provider != _began?.provider ||
      _drafts.values.any(
        (each) => each.isChanged || each.pendingEntries.isNotEmpty,
      );

  /// The paths of [value] that hold [placeholder]: what is kept and may not be shown.
  static List<String> _held(
    Object? value,
    String placeholder, [
    String path = '',
  ]) {
    if (value == placeholder) return [path];
    return switch (value) {
      final Map<Object?, Object?> map => [
        for (final MapEntry(:key, :value) in map.entries)
          ..._held(value, placeholder, memberPath(path, '$key')),
      ],
      final List<Object?> list => [
        for (final (index, each) in list.indexed)
          ..._held(each, placeholder, entryPath(path, index)),
      ],
      _ => const [],
    };
  }

  Future<Map<String, String>?> _save(FormModel draft) async {
    final board = widget.board;
    final shelf = widget.shelf;
    final onKept = widget.onKept;
    final provider = _provider!;
    final name = _name.text.trim();
    final was = _stored?.name;
    final given = {...draft.value(placeholder: _stored?.placeholder)};
    final unlockWith = given.remove(unlockSetting) as String?;
    final notices = ShellNotices.maybeOf(context);
    final writeWhole = !board.toml;
    if (writeWhole && !await mayWriteWhole(context, board.file)) return null;
    try {
      // Found before the name is gone from the file.
      final uses = was != null && was != name && _move ? await _finding : null;
      await board.vaults.save(
        VaultSaving(
          was: was,
          name: name,
          provider: provider,
          settings: given,
          unlockWith: unlockWith,
          revision: _revision,
          writeWhole: writeWhole,
        ),
      );
      if (uses != null) {
        final left = await moveUses(
          shelf,
          board.vaults,
          uses,
          was!,
          name,
          writeWhole: writeWhole,
        );
        if (left.isNotEmpty) {
          notices?.show(
            'Not all was moved to $name. ${left.join(' ')}',
            kind: NoticeKind.error,
          );
        }
      }
      onKept(name);
      return const {};
    } on VaultRefusal catch (refusal) {
      if (!refusal.changed) return {'': sentence(refusal.words)};
      // What was typed stays; the file is read again, so that it can be saved once more.
      await board.read();
      _revision = board.revision;
      if (was != null && mounted) _find(was);
      return const {
        '': 'The file changed meanwhile, and was read again. What you typed is still here: save it once more.',
      };
    }
  }

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final providers = _providers;
    final adding = widget.name == null;
    final draft = _drafts[_provider];
    if (draft == null) {
      return ShellDialog(
        title: adding ? 'Add a vault' : 'Edit ${widget.name}',
        body: _said != null
            ? Semantics(
                liveRegion: true,
                child: Text(_said!, style: TextStyle(color: look.danger)),
              )
            : providers != null
            ? _kinds(context, providers)
            : const LinearProgressIndicator(minHeight: 2),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Close'),
          ),
        ],
      );
    }
    return CaneyForm(
      model: draft,
      saveLabel: adding ? 'Add' : null,
      placeholder: _stored?.placeholder,
      proposePath: _proposed,
      proposeAgain: _name,
      fieldBuilder: _field,
      above: Padding(
        padding: EdgeInsets.only(bottom: look.gap),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          spacing: look.gap,
          children: [
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                _FirstField(controller: _name),
                _renaming(context),
              ],
            ),
            _kinds(context, providers!),
          ],
        ),
      ),
      ownChanged: _changed,
      onSave: _save,
    );
  }

  /// The choice of a provider, and why one of them cannot run here.
  Widget _kinds(BuildContext context, List<VaultProvider> providers) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    spacing: 6,
    children: [
      Text('Kind of vault', style: Theme.of(context).textTheme.labelLarge),
      SegmentedChoice<String>(
        label: 'Kind of vault',
        options: [
          for (final each in providers)
            SegmentOption(
              value: each.id,
              label: each.name,
              enabled: each.available,
              tooltip: each.why,
            ),
        ],
        selected: _provider,
        onChanged: (id) => setState(() => _choose(id)),
      ),
      for (final each in providers)
        if (!each.available)
          Text(
            '${each.name} cannot be used here: ${each.why ?? 'it is not there'}.',
            style: Theme.of(context).textTheme.bodySmall
                ?.copyWith(color: LookTokens.of(context).muted),
          ),
    ],
  );

  /// A setting that is a secret takes only where the secret is kept.
  Widget? _field(BuildContext context, FormFieldSlot slot, Widget standard) {
    final unlock = slot.path == unlockSetting;
    final secret =
        slot.sensitive && slot.schema.isText && !slot.schema.isObject;
    if (!unlock && !secret) return null;
    final placeholder = _stored?.placeholder;
    return Padding(
      // Its note would touch the next box.
      padding: const EdgeInsets.only(bottom: 12),
      child: SecretPlaceField(
        key: ValueKey('$_provider ${slot.path}'),
        label: slot.required ? '${slot.title} *' : slot.title,
        about: slot.help.isEmpty ? null : slot.help,
        takes: unlock ? 'secret:vault/item#field' : null,
        // The model has no text for what is kept and not shown.
        initial:
            slot.model.text(slot.path) ?? (slot.isHeld ? placeholder : null),
        placeholder: placeholder,
        problem: slot.problem,
        enabled: slot.enabled,
        onChanged: (text) => text != null && text == placeholder
            ? slot.model.keepSecret(slot.path)
            : slot.setText(text),
      ),
    );
  }

  /// Under a name that is changed: what still says the old one.
  Widget _renaming(BuildContext context) {
    final was = _stored?.name;
    final uses = _uses;
    if (was == null || uses == null) return const SizedBox.shrink();
    return ValueListenableBuilder(
      valueListenable: _name,
      builder: (context, value, _) {
        final name = value.text.trim();
        final lines = usedBy(uses, widget.shelf);
        if (name == was || name.isEmpty || lines.isEmpty) {
          return const SizedBox.shrink();
        }
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            SizedBox(height: LookTokens.of(context).gap),
            for (final line in lines) Text(line),
            CheckboxListTile(
              controlAffinity: ListTileControlAffinity.leading,
              contentPadding: EdgeInsets.zero,
              title: Text('Move them to the name $name'),
              subtitle: _move
                  ? null
                  : const Text('Left as they are, they ask for it again.'),
              value: _move,
              onChanged: (on) => setState(() => _move = on ?? true),
            ),
          ],
        );
      },
    );
  }
}

/// The name, where a keyboard types at once and a remote starts.
class _FirstField extends StatefulWidget {
  const _FirstField({required this.controller});

  final TextEditingController controller;

  @override
  State<_FirstField> createState() => _FirstFieldState();
}

class _FirstFieldState extends State<_FirstField> {
  final _focus = FocusNode(debugLabel: 'vault name');

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _focus.requestFocus();
    });
  }

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => TextField(
    key: const ValueKey('vault name'),
    controller: widget.controller,
    focusNode: _focus,
    autocorrect: false,
    onSubmitted: (_) => CaneyForm.save(context),
    decoration: const InputDecoration(
      labelText: 'Name',
      helperText: 'What you call this vault. It holds no slash.',
      border: OutlineInputBorder(),
    ),
  );
}

/// Asks before a file that cannot be changed in place is written.
Future<bool> mayWriteWhole(BuildContext context, String file) => confirmRemoval(
  context,
  title: 'Write the whole file?',
  body:
      '$file is not TOML, so it can only be written whole, which loses its comments and layout.',
  action: 'Write it whole',
  keep: 'Cancel',
);
