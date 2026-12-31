import 'dart:async';
import 'dart:math' as math;

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:caney/window_files.dart';
import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;
import 'package:material_ui/material_ui.dart';

import '../collection/findings.dart';
import '../collection/shelf.dart';
import '../core/core.dart';
import 'record_actions.dart';
import 'words.dart';

/// Lets the person choose what to keep of the connections of another tool or another Bohío app, and keeps it in [folder] or at
/// the top.
Future<void> importInto(
  BuildContext context,
  Shelf shelf,
  Folder? folder,
) async {
  final kept = await showShellDialog<int>(
    context,
    maxWidth: 760,
    builder: (_) => ImportDialog(shelf: shelf, folder: folder),
  );
  if (kept == null || !context.mounted) return;
  ShellNotices.maybeOf(context)?.show(switch (kept) {
    0 => 'It was imported',
    1 => 'One connection was imported',
    _ => '$kept connections were imported',
  });
}

/// Asks where to look, then shows what is there and what would be left out. Ends with how many connections were kept.
class ImportDialog extends StatefulWidget {
  const ImportDialog({super.key, required this.shelf, this.folder});

  final Shelf shelf;
  final Folder? folder;

  @override
  State<ImportDialog> createState() => ImportDialogState();
}

enum _Shown { connections, leftOut }

@visibleForTesting
class ImportDialogState extends State<ImportDialog> {
  Findings? _findings;
  var _chosen = const <String>{};

  /// Whether the profiles and the sources of a file are kept too.
  var _extras = true;

  /// Whether another tool's file is among them.
  var _others = false;
  var _shown = _Shown.connections;
  late Set<String> _opened;

  /// PuTTY keeps its sessions where another program finds them on these alone.
  static bool get _hasPutty => switch (defaultTargetPlatform) {
    TargetPlatform.windows ||
    TargetPlatform.linux ||
    TargetPlatform.macOS => true,
    _ => false,
  };

  Future<void> _choose() async {
    final picked = await pickFiles(
      context,
      multiple: true,
      accept: const ['.reg', '.xml', '.remmina', '.json'],
    );
    if (picked is! PickedFiles || !mounted) return;
    await look([for (final file in picked.files) (file.name, file.path)]);
  }

  /// Looks into each of [places], a name for a person and a path; no path is this computer's PuTTY.
  Future<void> look(List<(String, String?)> places) async {
    final read = <Found>[];
    for (final (name, path) in places) {
      try {
        read.add(await widget.shelf.found(path));
      } on GuatiaoException catch (refusal) {
        read.add((
          ours: false,
          records: const [],
          leftovers: [
            FoundLeftoversItem(
              section: name,
              entry: 0,
              field: '',
              words: refusal.message,
            ),
          ],
        ));
      }
    }
    if (!mounted) return;
    final findings = Findings(widget.shelf, read, into: widget.folder?.id);
    setState(() {
      _findings = findings;
      _others = read.any((each) => !each.ours && each.records.isNotEmpty);
      _extras = true;
      _opened = {...?_schemes()};
      _chosen = {
        for (final each in findings.connections)
          if (!findings.kept.contains(each.id)) each.id,
      };
      _shown = findings.connections.isEmpty && findings.leftovers.isNotEmpty
          ? _Shown.leftOut
          : _Shown.connections;
    });
  }

  /// The protocols that open here; null when it cannot be told.
  Iterable<String>? _schemes() =>
      widget.shelf.why == null ? widget.shelf.forms().settings.keys : null;

  // Kept once, however often the button is pressed before the answer.
  bool _keeping = false;

  Future<void> _keep() async {
    if (_keeping) return;
    _keeping = true;
    final findings = _findings!;
    final records = [
      ...findings.chosen(_chosen),
      if (_extras) ...findings.extras,
    ];
    if (await tryIt(context, () => widget.shelf.take(records)) && mounted) {
      Navigator.of(context).pop(_chosen.length);
    } else {
      _keeping = false;
    }
  }

  @override
  Widget build(BuildContext context) {
    final findings = _findings;
    final into = switch (widget.folder) {
      null => '',
      final folder => ' into ${folder.name}',
    };
    final cancel = TextButton(
      onPressed: () => Navigator.of(context).pop(),
      child: Text(
        findings != null &&
                findings.connections.isEmpty &&
                findings.extras.isEmpty
            ? 'Close'
            : 'Cancel',
      ),
    );
    if (findings == null) {
      return ShellDialog(
        title: 'Import connections$into',
        body: _start(),
        actions: [cancel],
      );
    }
    final many = findings.connections.length;
    return ShellDialog(
      title: switch (many) {
        0 => 'No connections were found',
        1 => 'One connection was found',
        _ => '$many connections were found',
      },
      scrolls: false,
      body: _found(findings),
      actions: [
        cancel,
        TextButton(
          onPressed: () => setState(() => _findings = null),
          child: const Text('Look elsewhere'),
        ),
        if (many > 0 || findings.extras.isNotEmpty)
          FilledButton(
            onPressed:
                _chosen.isEmpty && !(_extras && findings.extras.isNotEmpty)
                ? null
                : _keep,
            child: Text(
              _chosen.isEmpty ? 'Import' : 'Import ${_chosen.length}$into',
            ),
          ),
      ],
    );
  }

  Widget _start() => SettingsGroup(
    title: 'Where they are',
    children: [
      SettingsRow(
        title: 'In files',
        description:
            'A .reg export of PuTTY, the confCons.xml of mRemoteNG, .remmina '
            'files, or the .json that Bohío exports. They are only read.',
        control: OutlinedButton(
          onPressed: _choose,
          child: const Text('Choose files'),
        ),
      ),
      if (_hasPutty)
        SettingsRow(
          title: 'In PuTTY on this computer',
          description: 'The sessions PuTTY has saved for you.',
          control: OutlinedButton(
            onPressed: () => look([('PuTTY on this computer', null)]),
            child: const Text('Look there'),
          ),
        ),
    ],
  );

  Widget _found(Findings findings) {
    final look = LookTokens.of(context);
    final left = findings.leftovers.length;
    // A few lines need no whole window. A narrow one has cards of several lines.
    final height = MediaQuery.sizeOf(context).width < 600
        ? double.infinity
        : 48.0 * math.max(5, 2 + math.max(findings.connections.length, left));
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        if (findings.connections.isNotEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 20),
            child: Text(
              _others
                  ? 'Passwords are never taken over: you are asked for them. '
                        'Each connection gets the tag "imported".'
                  : 'No password is in an exported file. One that is kept in a '
                        'vault is found where that vault is open too.',
              style: TextStyle(color: look.muted),
            ),
          ),
        if (_wordsOf(findings.extras) case final words?)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: CheckboxListTile(
              controlAffinity: ListTileControlAffinity.leading,
              contentPadding: EdgeInsets.zero,
              dense: true,
              title: Text(words),
              value: _extras,
              onChanged: (on) => setState(() => _extras = on ?? false),
            ),
          ),
        if (findings.connections.isNotEmpty && left > 0)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 20),
            child: SegmentedChoice(
              label: 'Show',
              options: [
                SegmentOption(
                  value: _Shown.connections,
                  label: 'Connections (${findings.connections.length})',
                ),
                SegmentOption(value: _Shown.leftOut, label: 'Left out ($left)'),
              ],
              selected: _shown,
              onChanged: (shown) => setState(() => _shown = shown),
            ),
          ),
        Flexible(
          child: SizedBox(
            height: height,
            child: switch (_shown) {
              _Shown.connections => _connections(findings),
              _Shown.leftOut => _LeftOut(findings.leftovers),
            },
          ),
        ),
      ],
    );
  }

  /// What comes along beside the connections; null for nothing.
  static String? _wordsOf(List<Record> extras) {
    final profiles = extras.whereType<Profile>().length;
    final sources = extras.length - profiles;
    final parts = [
      switch (profiles) {
        0 => null,
        1 => 'one profile, which applies to every connection it matches',
        _ => '$profiles profiles, which apply to every connection they match',
      },
      switch (sources) {
        0 => null,
        1 => 'one place to look for machines',
        _ => '$sources places to look for machines',
      },
    ].nonNulls;
    return parts.isEmpty ? null : 'Also ${parts.join(', and ')}';
  }

  Widget _connections(Findings findings) {
    final muted = TextStyle(color: LookTokens.of(context).muted);
    Widget line(String text) =>
        Text(text, maxLines: 1, overflow: TextOverflow.ellipsis);
    return ItemTable<Connection>(
      rows: findings.connections,
      rowId: (each) => each.id,
      rowName: (each) => each.name,
      selected: _chosen,
      onSelected: (chosen) => setState(() => _chosen = chosen),
      padding: const EdgeInsets.symmetric(horizontal: 20),
      empty: const EmptyState(
        icon: Icons.search_off,
        title: 'Nothing is saved there',
      ),
      columns: [
        ItemColumn(
          id: 'name',
          label: 'Name',
          flex: 3,
          minWidth: 140,
          cell: (_, each) => line(each.name),
        ),
        ItemColumn(
          id: 'scheme',
          label: 'Protocol',
          width: 80,
          cell: (_, each) => line(each.scheme),
        ),
        ItemColumn(
          id: 'address',
          label: 'Address',
          flex: 3,
          minWidth: 140,
          cell: (_, each) => line(_addressOf(each)),
        ),
        if (findings.hasFolders)
          ItemColumn(
            id: 'folder',
            label: 'Folder',
            flex: 2,
            minWidth: 100,
            leaves: 1,
            cell: (_, each) => switch (findings.folderOf(each)) {
              '' => null,
              final folder => line(folder),
            },
          ),
      ],
      below: (_, each) {
        final words = [
          if (findings.kept.contains(each.id)) 'You have this one already.',
          if (_opened.isNotEmpty && !_opened.contains(each.scheme))
            'This version of Bohío does not open ${each.scheme}. It is kept '
                'all the same.',
        ];
        return words.isEmpty ? null : Text(words.join(' '), style: muted);
      },
    );
  }

  static String _addressOf(Connection each) {
    final user = each.username ?? '';
    final host = each.address ?? each.path ?? '';
    return [
      if (user.isNotEmpty) '$user@',
      if (each.port != null && host.contains(':')) '[$host]' else host,
      if (each.port case final port?) ':$port',
    ].join();
  }
}

/// What was not taken over, under why it was not. What is rare is above: a file has a password in every entry, and the one
/// connection that is lost must not drown among them.
class _LeftOut extends StatelessWidget {
  const _LeftOut(this.leftovers);

  final List<FoundLeftoversItem> leftovers;

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final why = <String, List<FoundLeftoversItem>>{};
    for (final each in leftovers) {
      (why[each.words] ??= []).add(each);
    }
    final groups = why.entries.toList()
      ..sort((one, two) => one.value.length.compareTo(two.value.length));
    // One list, so that only the lines in view are built.
    final lines = [
      for (final MapEntry(key: words, value: places) in groups) ...[
        (true, '${words[0].toUpperCase()}${words.substring(1)}'),
        for (final place in places) (false, placeOf(place)),
      ],
    ];
    return ListView.builder(
      padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
      itemCount: lines.length,
      itemBuilder: (_, index) {
        final (heads, text) = lines[index];
        return heads
            ? Padding(
                padding: EdgeInsets.only(top: index == 0 ? 0 : 12, bottom: 2),
                child: Semantics(
                  header: true,
                  child: Text(
                    text,
                    style: const TextStyle(fontWeight: FontWeight.w600),
                  ),
                ),
              )
            : Text(text, style: TextStyle(color: look.muted));
      },
    );
  }
}
