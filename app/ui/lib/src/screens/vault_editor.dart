import 'dart:async';

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:caney/window_files.dart';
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
  // Writing is not left half done by a press beside the dialog.
  final writing = ValueNotifier(false);
  try {
    return await showShellDialog<String>(
      context,
      maxWidth: 600,
      dismissible: (_) => !writing.value,
      builder: (_) =>
          _Editor(board: board, shelf: shelf, name: name, writing: writing),
    );
  } finally {
    // The dialog is still drawn as it goes.
    WidgetsBinding.instance.addPostFrameCallback((_) => writing.dispose());
  }
}

class _Editor extends StatefulWidget {
  const _Editor({
    required this.board,
    required this.shelf,
    required this.name,
    required this.writing,
  });

  final VaultBoard board;
  final Shelf shelf;

  /// The vault that is changed; null for a new one.
  final String? name;
  final ValueNotifier<bool> writing;

  @override
  State<_Editor> createState() => _EditorState();
}

class _EditorState extends State<_Editor> {
  final _name = TextEditingController();
  List<VaultProvider>? _providers;

  /// The vault as it is kept, with a placeholder for what is not shown.
  VaultForm? _stored;
  String? _provider;
  FormModel? _model;
  String? _unlockWith;

  /// The paths of the settings that are kept and not shown.
  var _kept = const <String>[];

  /// Which content of the file the change is made from.
  late String _revision = widget.board.revision;
  Future<VaultUses>? _finding;
  VaultUses? _uses;
  var _move = true;
  var _problems = const <String, String>{};
  String? _said;

  bool get _busy => widget.writing.value;

  @override
  void initState() {
    super.initState();
    _name.addListener(_followName);
    unawaited(_load());
  }

  @override
  void dispose() {
    _model?.dispose();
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
        _provider =
            stored?.provider ??
            providers.where((each) => each.available).firstOrNull?.id;
        _name.text = stored?.name ?? _suggested();
        _name.selection = TextSelection(
          baseOffset: 0,
          extentOffset: _name.text.length,
        );
        _unlockWith = stored?.unlockWith;
        _revision = stored?.revision ?? _revision;
        _makeForm();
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

  /// What the file that the setting [key] names is called when it is new.
  String _fileName(String key) {
    final typed = _name.text.trim().replaceAll(
      RegExp(r'[^\p{L}\p{N}_.-]+', unicode: true),
      '-',
    );
    final name = typed.isEmpty ? 'passwords' : typed;
    return storesOf(_chosen?.settings).contains(key)
        ? '$name.vault'
        : '$name.$key';
  }

  /// That file in the app's own folder, where the system has no dialog that answers with a path.
  String? _ownFile(String key) {
    final file = widget.board.file;
    final end = file.lastIndexOf('/');
    return pickersGivePaths || end < 0
        ? null
        : '${file.substring(0, end)}/${_fileName(key)}';
  }

  /// The files of the app's own folder that were put into the form, by their settings.
  final _offered = <String, String>{};

  /// A file nobody changed goes by the vault's name, so that two vaults do not get one file.
  void _followName() {
    final model = _model;
    if (model == null) return;
    for (final MapEntry(:key, value: was) in _offered.entries.toList()) {
      final now = _ownFile(key);
      if (now == null || now == was) continue;
      if (model.text(memberPath('', key)) == was) {
        model.setText(memberPath('', key), now);
      }
      _offered[key] = now;
    }
  }

  Future<String?> _pickPath(String key, PathKind kind) async {
    if (!pickersGivePaths) {
      if (kind == PathKind.newFile) {
        if (_ownFile(key) case final own?) return _offered[key] = own;
      }
      ShellNotices.maybeOf(context)
          ?.show('This device names no place for it: type its path.');
      return null;
    }
    switch (kind) {
      case PathKind.file:
        final picked = await pickFiles(context, multiple: false);
        return picked is PickedFiles ? picked.files.firstOrNull?.path : null;
      case PathKind.folder:
        final picked = await pickFolder(context);
        return picked is PickedFolder ? picked.path : null;
      case PathKind.newFile:
        final picked = await pickExistingOrNewFile(
          context,
          name: _fileName(key),
        );
        return picked is PickedNewFile ? picked.path : null;
    }
  }

  VaultProvider? get _chosen =>
      _providers?.where((each) => each.id == _provider).firstOrNull;

  /// The form of the chosen provider's settings, with what is kept when it is the provider of the vault.
  void _makeForm() {
    if (_model case final done?) {
      // What was typed for it holds for whichever kind is chosen.
      _unlockWith = done.text(unlockSetting);
      WidgetsBinding.instance.addPostFrameCallback((_) => done.dispose());
    }
    _model = null;
    _kept = const [];
    _problems = const {};
    final chosen = _chosen;
    if (chosen == null) return;
    final stored = _stored;
    final same = stored != null && stored.provider == _provider;
    if (same) _kept = _held(stored.settings, stored.placeholder);
    _offered.clear();
    if (!same) {
      for (final key in storesOf(chosen.settings)) {
        if (_ownFile(key) case final own?) _offered[key] = own;
      }
    }
    _model = FormModel(
      schema: formOfVault(chosen.settings),
      value: {
        ...same
            ? (stored.settings as Map<Object?, Object?>? ?? const {})
            : offeredToNew(chosen.settings, files: _offered),
        unlockSetting: ?_unlockWith,
      },
      held: _kept,
      words: const VaultWords(),
    );
  }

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

  Future<void> _save() async {
    if (_busy || _provider == null) return;
    final stored = _stored;
    final model = _model;
    final placeholder = stored?.placeholder;
    final problems =
        model?.check(placeholder: placeholder) ?? const <String, String>{};
    if (problems.isNotEmpty) {
      setState(() {
        _problems = problems;
        _said = 'Some settings are not right.';
      });
      return;
    }
    final board = widget.board;
    final name = _name.text.trim();
    final was = stored?.name;
    final writeWhole = !board.toml;
    if (writeWhole && !await mayWriteWhole(context, board.file)) return;
    if (!mounted) return;
    final notices = ShellNotices.maybeOf(context);
    final given = {...?model?.value(placeholder: placeholder)};
    final unlockWith = given.remove(unlockSetting) as String?;
    setState(() {
      widget.writing.value = true;
      _problems = const {};
      _said = null;
    });
    try {
      // Found before the name is gone from the file.
      final uses = was != null && was != name && _move ? await _finding : null;
      await board.vaults.save(
        VaultSaving(
          was: was,
          name: name,
          provider: _provider!,
          settings: given,
          unlockWith: unlockWith,
          revision: _revision,
          writeWhole: writeWhole,
        ),
      );
      if (uses != null) {
        final left = await moveUses(
          widget.shelf,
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
      widget.writing.value = false;
      if (mounted) Navigator.of(context).pop(name);
    } on VaultRefusal catch (refusal) {
      // What was typed stays; a file that changed is read again, so that it can be saved once more.
      if (refusal.changed) {
        await board.read();
        _revision = board.revision;
        if (was != null) _find(was);
      }
      widget.writing.value = false;
      if (!mounted) return;
      setState(() {
        _said = refusal.changed
            ? 'The file changed meanwhile, and was read again. What you typed is still here: save it once more.'
            : sentence(refusal.words);
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final providers = _providers;
    final muted = Theme.of(context).textTheme.bodySmall
        ?.copyWith(color: look.muted);
    final adding = widget.name == null;
    return ShellDialog(
      title: adding ? 'Add a vault' : 'Edit ${widget.name}',
      body: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        spacing: look.gap,
        children: [
          if (providers != null) ...[
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                _FirstField(controller: _name, onSubmitted: _save),
                _renaming(context),
              ],
            ),
            _kinds(context, providers, muted),
            if (_model case final model?)
              IntakeFormView(
                key: ValueKey(_provider),
                model: model,
                problems: _problems,
                onSubmitted: (_) => unawaited(_save()),
                onPickPath: (path, _, kind) => _pickPath(path, kind),
                fieldBuilder: _field,
              ),
          ] else if (_said == null)
            const LinearProgressIndicator(minHeight: 2),
          if (_said case final said?)
            Semantics(
              liveRegion: true,
              child: Text(said, style: TextStyle(color: look.danger)),
            ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: _busy ? null : () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _busy || _provider == null
              ? null
              : () => unawaited(_save()),
          child: Text(adding ? 'Add' : 'Save'),
        ),
      ],
    );
  }

  /// The choice of a provider, and why one of them cannot run here.
  Widget _kinds(
    BuildContext context,
    List<VaultProvider> providers,
    TextStyle? muted,
  ) => Column(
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
        onChanged: (id) => setState(() {
          _provider = id;
          _makeForm();
        }),
      ),
      for (final each in providers)
        if (!each.available)
          Text(
            '${each.name} cannot be used here: ${each.why ?? 'it is not there'}.',
            style: muted,
          ),
    ],
  );

  /// A setting that is a secret takes only where the secret is kept.
  Widget _field(BuildContext context, FormFieldSlot slot, Widget standard) {
    final unlock = slot.path == unlockSetting;
    final secret =
        slot.sensitive && slot.schema.isText && !slot.schema.isObject;
    if (!unlock && !secret) return standard;
    return Padding(
      // Its note would touch the next box.
      padding: const EdgeInsets.only(bottom: 12),
      child: SecretPlaceField(
        key: ValueKey('$_provider ${slot.path}'),
        label: slot.required ? '${slot.title} *' : slot.title,
        about: slot.help.isEmpty ? null : slot.help,
        takes: unlock ? 'secret:vault/item#field' : null,
        initial: _place(slot),
        placeholder: _stored?.placeholder,
        problem: slot.problem,
        enabled: slot.enabled,
        onChanged: slot.setText,
      ),
    );
  }

  /// What the field of [slot] starts with. The model has no text for what is kept and not shown.
  String? _place(FormFieldSlot slot) {
    final typed = slot.model.text(slot.path);
    final kept = (typed ?? '').isEmpty && _kept.contains(slot.path);
    return kept ? _stored?.placeholder : typed;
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
  const _FirstField({required this.controller, required this.onSubmitted});

  final TextEditingController controller;
  final Future<void> Function() onSubmitted;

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
    onSubmitted: (_) => unawaited(widget.onSubmitted()),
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
