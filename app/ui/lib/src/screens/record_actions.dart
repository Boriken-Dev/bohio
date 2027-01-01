import 'dart:async';

import 'package:caney/caney.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;
import 'package:material_ui/material_ui.dart';

import '../collection/new_id.dart';
import '../collection/shelf.dart';
import '../core/core.dart';
import '../sessions/secret_address.dart';
import '../sessions/sessions.dart';
import 'import_dialog.dart';
import 'choose_login.dart';
import 'keep_password.dart';
import 'question_view.dart';
import 'record_form.dart';
import 'sharing_page.dart';
import 'words.dart';

/// What can be done with a record, from its row and from its page.
class RecordActions {
  RecordActions(this.context, this.sessions, this.onSelect);

  final BuildContext context;
  final Sessions sessions;
  final ValueChanged<Record> onSelect;

  Shelf get _shelf => sessions.shelf;

  void open(Connection connection) =>
      unawaited(_try(() => sessions.openKept(connection)));

  Future<void> openInOwnTerminal(Connection connection) async {
    final notices = ShellNotices.maybeOf(context);
    final why = await sessions.ownTerminal!.open(connection.id);
    if (why != null) notices?.show(why, kind: NoticeKind.error);
  }

  /// What can be made in [parent], or at the top.
  List<ShellMenuItem> toAdd(Record? parent) => [
    ShellMenuItem(
      label: 'New connection',
      icon: Icons.add_link,
      onPressed: () => _fill(
        Connection(id: newId(), name: '', scheme: 'bohio', parent: parent?.id),
      ),
    ),
    if (parent is! Host) ...[
      ShellMenuItem(
        label: 'New folder',
        icon: Icons.create_new_folder_outlined,
        onPressed: () =>
            _fill(Folder(id: newId(), name: '', parent: parent?.id)),
      ),
      ShellMenuItem(
        label: 'New host',
        icon: Icons.dns_outlined,
        onPressed: () => _fill(Host(id: newId(), name: '', parent: parent?.id)),
      ),
      if (sessions.core.readsFiles)
        ShellMenuItem(
          label: 'Import connections',
          icon: Icons.move_to_inbox_outlined,
          onPressed: () =>
              unawaited(importInto(context, _shelf, parent as Folder?)),
        ),
    ],
  ];

  List<ShellMenuItem> of(Record record) => [
    if (record case final Connection connection)
      ShellMenuItem(
        label: 'Open',
        icon: Icons.play_arrow,
        onPressed: () => open(connection),
      ),
    if (record case final Connection connection
        when sessions.ownTerminal != null &&
            sessions.core.spoken.hasTerminal('${connection.scheme}://'))
      ShellMenuItem(
        label: 'Open in the terminal of this computer',
        icon: Icons.terminal,
        onPressed: () => unawaited(openInOwnTerminal(connection)),
      ),
    if (record is Folder || record is Host) ...toAdd(record),
    if (record is Folder || record is Host) const ShellMenuItem.divider(),
    ShellMenuItem(
      label: 'Edit',
      icon: Icons.tune,
      onPressed: () => edit(record),
    ),
    ShellMenuItem(
      label: 'Rename',
      icon: Icons.edit_outlined,
      onPressed: () => rename(record),
    ),
    if (record is! Profile && record is! Source)
      ShellMenuItem(
        label: 'Move',
        icon: Icons.drive_file_move_outlined,
        onPressed: () => move(record),
      ),
    ShellMenuItem(
      label: 'Copy',
      icon: Icons.copy_all_outlined,
      onPressed: () => copy(record),
    ),
    if (record case final Connection connection)
      ShellMenuItem(
        label: 'Copy its address',
        icon: Icons.link,
        onPressed: () => unawaited(copyAddress(connection)),
      ),
    if (record case final Connection connection when _hasPassword(connection))
      ShellMenuItem(
        label: 'Copy its address with the password',
        icon: Icons.key_outlined,
        onPressed: () => unawaited(copyWithPassword(connection)),
      ),
    ShellMenuItem(
      label: _secrets(record).containsKey('password')
          ? 'Change its kept password'
          : 'Keep a password for it',
      icon: Icons.password,
      onPressed: () => unawaited(keep(record)),
    ),
    ShellMenuItem(
      label: 'Use a login from a vault',
      icon: Icons.vpn_key_outlined,
      onPressed: () => unawaited(choose(record)),
    ),
    for (final name in _secrets(record).keys)
      ShellMenuItem(
        label: 'Stop using its kept ${labelOf(name).toLowerCase()}',
        icon: Icons.key_off_outlined,
        onPressed: () => unawaited(letGo(record, name)),
      ),
    if (sessions.core.serves && record is! Profile && record is! Source)
      for (final guest in _shelf.shared().guests)
        ShellMenuItem(
          label: 'Share with ${guest.name}',
          icon: Icons.share_outlined,
          onPressed: () =>
              unawaited(shareWith(context, sessions, guest, record)),
        ),
    const ShellMenuItem.divider(),
    ShellMenuItem(
      label: 'Remove',
      icon: Icons.delete_outline,
      onPressed: () => remove(record),
    ),
  ];

  Future<void> edit(Record record) => _fill(record);

  Future<void> _fill(Record record) async {
    final kept = await fillIn(context, _shelf, record);
    if (kept != null) onSelect(kept);
  }

  Future<void> rename(Record record) async {
    final name = await askName(
      context,
      title: 'Rename ${record.name}',
      action: 'Rename',
      before: record.name,
    );
    if (name != null) await _save(record, {'name': name});
  }

  Future<void> copy(Record record) async {
    final copy = record.changed({
      'id': newId(),
      'name': '${record.name} (copy)',
    });
    if (await _try(() => _shelf.save(copy)) && context.mounted) onSelect(copy);
  }

  Future<void> copyAddress(Connection connection) async {
    String? address;
    if (!await _try(() async => address = await _shelf.uri(connection))) return;
    if (!context.mounted) return;
    await copyAndSay(context, address!, done: 'Address copied');
  }

  /// The references to secrets that [record] itself holds, by what each is for.
  Map<String, Object?> _secrets(Record record) =>
      switch (record.toDart()['secrets']) {
        final Map<Object?, Object?> secrets => secrets.cast(),
        _ => const {},
      };

  /// Keeps a password for [record] in a vault. One that another record uses too is left as it is.
  Future<void> keep(Record record) async {
    final held = _secrets(record)['password'] as String?;
    final shared = _shelf.all.any(
      (each) => each.id != record.id && _secrets(each).values.contains(held),
    );
    final kept = await keepPassword(
      context,
      sessions.core.vaults,
      name: record.name,
      account: record.toDart()['username'] as String?,
      replaces: shared ? null : held,
    );
    if (kept == null || kept == held) return;
    // It may have been changed while the vault was asked.
    final now = _shelf[record.id] ?? record;
    await _save(now, {
      'secrets': {..._secrets(now), 'password': kept},
    });
  }

  /// Has [record] use a login that a vault holds: its password, and its user name when [record] has none.
  Future<void> choose(Record record) async {
    final chosen = await chooseLogin(
      context,
      sessions.core.vaults,
      near: record.toDart()['address'] as String?,
    );
    if (chosen == null) return;
    final now = _shelf[record.id] ?? record;
    final user = now.toDart()['username'] as String? ?? '';
    await _save(now, {
      'secrets': {..._secrets(now), 'password': chosen.reference},
      if (user.isEmpty && record is! Source) 'username': ?chosen.account,
    });
  }

  /// Takes the reference to the secret [name] out of [record]. The vault keeps the secret.
  Future<void> letGo(Record record, String name) async {
    final what = labelOf(name).toLowerCase();
    final sure = await confirmRemoval(
      context,
      title: 'Stop using the kept $what of ${record.name}?',
      body: 'You are asked for it at the next opening, unless a folder, a host or a profile gives one. It stays in its vault.',
      action: 'Stop using it',
    );
    if (sure) {
      await _save(record, {
        'secrets': {..._secrets(record)}..remove(name),
      });
    }
  }

  bool _hasPassword(Connection connection) =>
      _shelf.resolvedOf(connection.id)?.secrets['password'] != null;

  /// Copies the address with the password in it, which is taken off the clipboard again after a while.
  Future<void> copyWithPassword(Connection connection) async {
    final notices = ShellNotices.maybeOf(context);
    String? why;
    final answer = await copySecret(context, () async {
      final SecretAddress reads;
      try {
        reads = await sessions.addressWithPassword(connection);
      } on GuatiaoException catch (refusal) {
        why = refusal.message;
        return null;
      }
      if (!context.mounted) {
        reads.stop();
        return null;
      }
      final closes = _askFor(reads, connection.name);
      final address = await reads.address;
      closes();
      why = reads.why;
      return address;
    });
    final name = connection.name;
    switch (answer) {
      case SecretCopied(clearing: SecretClearing.never):
        notices?.show(
          'Copied with its password, which stays on the clipboard until something else is copied',
          kind: NoticeKind.warning,
        );
      case SecretCopied(:final after):
        notices?.show(
          'Copied with its password, for ${after?.inSeconds ?? 0} seconds',
          kind: NoticeKind.warning,
        );
      case SecretNotGiven():
        if (why case final why? when why.isNotEmpty) {
          notices?.show('$name was not copied: $why', kind: NoticeKind.error);
        }
      case SecretFetchFailed() || SecretCopyRefused():
        notices?.show('$name was not copied', kind: NoticeKind.error);
    }
  }

  /// Puts what [reads] asks before the person as it comes. Answers how to take it away again.
  VoidCallback _askFor(SecretAddress reads, String name) {
    NavigatorState? shown;
    void follow() {
      if (shown != null || reads.question == null || !context.mounted) return;
      shown = Navigator.of(context, rootNavigator: true);
      unawaited(
        showShellDialog<void>(
          context,
          builder: (_) => ShellDialog(
            title: 'The password of $name',
            body: ListenableBuilder(
              listenable: reads,
              builder: (_, _) => switch (reads.question) {
                final question? => QuestionView(
                  session: reads,
                  question: question,
                ),
                null => const LinearProgressIndicator(minHeight: 2),
              },
            ),
          ),
        ).whenComplete(() {
          shown = null;
          // The person closed it: nothing is copied behind their back.
          reads.stop();
        }),
      );
    }

    reads.addListener(follow);
    follow();
    return () {
      reads.removeListener(follow);
      if (shown case final shown? when shown.mounted) shown.pop();
    };
  }

  /// Asks where [record] goes, by the whole way to each place.
  Future<void> move(Record record) async {
    final places = placesFor(_shelf, record);
    await showCommandPalette(
      context,
      items: [
        CommandItem(
          label: 'At the top',
          icon: Icons.vertical_align_top,
          run: () => unawaited(_put(record, null)),
        ),
        CommandItem(
          label: 'In a new folder',
          icon: Icons.create_new_folder_outlined,
          run: () => unawaited(_moveToNew(record)),
        ),
        for (final place in places)
          CommandItem(
            id: place.id,
            label: _shelf.pathOf(place),
            icon: place is Host ? Icons.dns_outlined : Icons.folder_outlined,
            run: () => unawaited(_put(record, place.id)),
          ),
      ],
    );
  }

  Future<void> _moveToNew(Record record) async {
    final name = await askName(context, title: 'New folder', action: 'Make it');
    if (name == null || !context.mounted) return;
    final folder = Folder(id: newId(), name: name);
    final notices = ShellNotices.maybeOf(context);
    if (await tryFor(notices, () => _shelf.save(folder))) {
      await _put(record, folder.id, notices);
    }
  }

  /// Puts [record] in [parent], and says when another machine is opened there: an address may be that of its host.
  Future<void> _put(Record record, String? parent, [ShellNotices? told]) async {
    final notices = told ?? ShellNotices.maybeOf(context);
    final before = await _opens(record);
    if (!await tryFor(
      notices,
      () => _shelf.save(record.changed({'parent': parent})),
    )) {
      return;
    }
    final after = await _opens(_shelf[record.id]);
    if (before == after) return;
    notices?.show(
      after == null
          ? '${record.name} has no address there'
          : '${record.name} opens $after now',
      kind: NoticeKind.warning,
    );
  }

  /// The address a connection opens; null for one without, and for any other record.
  Future<String?> _opens(Record? record) async {
    if (record is! Connection) return null;
    try {
      return await _shelf.uri(record);
    } on GuatiaoException {
      return null;
    }
  }

  /// Removes [record] once the person has read what goes with it.
  Future<void> remove(Record record) async {
    final inside = _shelf.inside(record.id);
    final names = inside.map((each) => each.name).join(', ');
    final using = record is Profile || record is Source
        ? _shelf.using(record)
        : const <Connection>[];
    final through = record is Connection
        ? _shelf.through(record)
        : const <Connection>[];
    // A connection inside a host is a way into it, and means nothing without it.
    final goes = record is Host;
    final sure = await confirmRemoval(
      context,
      title: 'Remove ${record.name}?',
      body: using.isNotEmpty
          ? 'What they take from it is gone from: ${_some(using)}.'
          : through.isNotEmpty
          ? 'These go through it, and cannot be opened without it: ${_some(through)}.'
          : inside.isEmpty
          ? 'It is not kept any more. An open session stays open.'
          : goes
          ? 'What is in it is removed too: $names.'
          : 'What is in it moves out of it: $names.',
      action: 'Remove',
    );
    if (sure) {
      await _try(() => _shelf.remove(record, withContents: goes));
    }
  }

  /// The names of the first of [records], and how many more there are.
  static String _some(List<Record> records) {
    final names = records.take(5).map((each) => each.name).join(', ');
    final more = records.length - 5;
    return more > 0 ? '$names and $more more' : names;
  }

  Future<bool> _save(Record record, Map<String, Object?> fields) =>
      _try(() => _shelf.save(record.changed(fields)));

  Future<bool> _try(Future<void> Function() act) => tryIt(context, act);
}

/// Where [record] can be: a folder, or a host for a connection, and nothing that is in it. By the way to each.
List<Record> placesFor(Shelf shelf, Record record) => [
  for (final each in shelf.all)
    if (each is Folder || each is Host && record is Connection)
      if (each.id != record.id &&
          !shelf.above(each).any((above) => above.id == record.id))
        each,
]..sort((one, two) => shelf.pathOf(one).compareTo(shelf.pathOf(two)));

/// What [record] can go through: a node of Bohío or an ssh machine that does not itself go through it. By name.
List<Connection> relaysFor(Shelf shelf, Record record) {
  final through = record is Connection
      ? {for (final each in shelf.through(record)) each.id}
      : const <String>{};
  return [
    for (final each in shelf.all.whereType<Connection>())
      if (const {'bohio', 'ssh'}.contains(each.scheme) &&
          each.id != record.id &&
          !through.contains(each.id))
        each,
  ]..sort((one, two) => shelf.pathOf(one).compareTo(shelf.pathOf(two)));
}

/// Does [act], and tells the person why when it is refused.
Future<bool> tryIt(BuildContext context, Future<void> Function() act) =>
    tryFor(ShellNotices.maybeOf(context), act);

/// [tryIt], told in [notices].
Future<bool> tryFor(ShellNotices? notices, Future<void> Function() act) async {
  try {
    await act();
    return true;
  } on GuatiaoException catch (refusal) {
    notices?.show(refusal.message, kind: NoticeKind.error);
    return false;
  }
}

/// Asks for a name; null when the person thought better of it.
Future<String?> askName(
  BuildContext context, {
  required String title,
  required String action,
  String before = '',
}) => showShellDialog<String>(
  context,
  maxWidth: 420,
  builder: (_) => _Name(title: title, action: action, before: before),
);

class _Name extends StatefulWidget {
  const _Name({
    required this.title,
    required this.action,
    required this.before,
  });

  final String title;
  final String action;
  final String before;

  @override
  State<_Name> createState() => _NameState();
}

class _NameState extends State<_Name> {
  late final _name = TextEditingController(text: widget.before)
    ..selection = TextSelection(
      baseOffset: 0,
      extentOffset: widget.before.length,
    );

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  void _done() {
    final name = _name.text.trim();
    if (name.isNotEmpty) Navigator.of(context).pop(name);
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _name,
    builder: (context, _) => ShellDialog(
      title: widget.title,
      body: TextField(
        key: const ValueKey('name'),
        controller: _name,
        autofocus: true,
        onSubmitted: (_) => _done(),
        decoration: const InputDecoration(
          labelText: 'Name',
          border: OutlineInputBorder(),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _name.text.trim().isEmpty ? null : _done,
          child: Text(widget.action),
        ),
      ],
    ),
  );
}
