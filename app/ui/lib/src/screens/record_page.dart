import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../core/core.dart';
import 'collection_tree.dart' show checkedAt;
import 'record_actions.dart';
import 'words.dart';

/// What a kept record says, and for a connection what will happen when it is opened and who said so.
class RecordPage extends StatelessWidget {
  const RecordPage({super.key, required this.record, required this.actions});

  final Record record;
  final RecordActions actions;

  Shelf get _shelf => actions.sessions.shelf;

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final record = this.record;
    final above = _shelf.above(record);
    final inside = _shelf.inside(record.id);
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
              Row(
                spacing: look.padding,
                children: [
                  Icon(iconOf(record), color: look.muted),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          record.name,
                          style: Theme.of(context).textTheme.headlineSmall,
                        ),
                        if (above.isNotEmpty)
                          Text(
                            'in ${above.map((each) => each.name).join(' / ')}',
                            style: TextStyle(color: look.muted),
                          ),
                      ],
                    ),
                  ),
                  if (record case final Connection connection)
                    FilledButton.icon(
                      icon: const Icon(Icons.play_arrow),
                      label: const Text('Open'),
                      onPressed: () => actions.open(connection),
                    ),
                  ToolButton(
                    icon: Icons.tune,
                    tooltip: 'Edit',
                    onPressed: () => actions.edit(record),
                  ),
                  ToolMenu(
                    icon: Icons.more_vert,
                    tooltip: 'More',
                    items: () => actions.of(record),
                  ),
                ],
              ),
              if (record case final Connection connection)
                _opens(connection)
              else
                _states(record),
              if (inside.isNotEmpty)
                SettingsGroup(
                  title: 'In it',
                  children: [
                    for (final each in inside)
                      SideRow(
                        leading: Icon(iconOf(each)),
                        title: each.name,
                        onTap: () => actions.onSelect(each),
                      ),
                  ],
                ),
            ],
          ),
        ),
      ),
    );
  }

  /// What a connection opens with, each with whose it is.
  Widget _opens(Connection connection) {
    final Resolved resolved;
    try {
      resolved = _shelf.resolve(connection);
    } on GuatiaoException catch (refusal) {
      return SettingsGroup(
        children: [_Fact('It cannot be read', refusal.message)],
      );
    }
    String from(String kind, String id) {
      if (id == connection.id) return 'its own';
      final name = _shelf[id]?.name;
      return name == null ? 'from a $kind' : 'from the $kind $name';
    }

    final address = resolved.address;
    final port = resolved.port;
    final path = resolved.path;
    final user = resolved.username;
    final via = resolved.via;
    final driver = resolved.driver;
    final reaches = actions.sessions.reaches;
    return ListenableBuilder(
      listenable: reaches,
      builder: (context, _) => SettingsGroup(
        title: 'What it opens',
        children: [
          if (reaches.on)
            switch (reaches.of(connection.id)) {
              final reached? when !reaches.asks(connection.id) => _Fact(
                'Whether it answers',
                wordsOf(reached),
                from: checkedAt(context, reached),
              ),
              _ => const _Fact('Whether it answers', 'Being checked'),
            },
          _Fact('Protocol', resolved.scheme),
          if (address == null)
            const _Fact('Address', 'None yet, so it cannot be opened')
          else
            _Fact(
              'Address',
              address.value,
              from: from(address.by.kind.wire, address.by.id),
            ),
          if (port != null)
            _Fact(
              'Port',
              '${port.value}',
              from: from(port.by.kind.wire, port.by.id),
            ),
          if (path != null)
            _Fact(
              'Path',
              path.value,
              from: from(path.by.kind.wire, path.by.id),
            ),
          if (user != null)
            _Fact(
              'User name',
              user.value.isEmpty ? 'None' : user.value,
              from: from(user.by.kind.wire, user.by.id),
            ),
          for (final MapEntry(:key, :value) in resolved.secrets.entries)
            _Fact(
              labelOf(key),
              'Kept elsewhere',
              from: from(value.by.kind.wire, value.by.id),
            ),
          if (via != null)
            _Fact(
              'Goes through',
              via.value.isEmpty
                  ? 'Nothing: it connects directly'
                  : _shelf[via.value]?.name ??
                        'A relay that is not kept any more',
              from: from(via.by.kind.wire, via.by.id),
            ),
          if (driver != null)
            _Fact(
              'Opened by',
              driver.value,
              from: from(driver.by.kind.wire, driver.by.id),
            ),
          for (final MapEntry(:key, :value) in resolved.options.entries)
            _Fact(
              labelOf(key),
              textOf(value.value),
              from: from(value.by.kind.wire, value.by.id),
            ),
          if (connection.tags case final tags? when tags.isNotEmpty)
            _Fact('Tags', tags.join(', ')),
          if (_shelf[connection.source] case final source?)
            _Fact('Found by', source.name),
        ],
      ),
    );
  }

  /// What a folder or a host gives to what is in it, a profile to what it applies to, and what a source is.
  Widget _states(Record record) {
    final facts = <Widget>[
      for (final MapEntry(:key, :value) in record.toDart().entries)
        if (!const {'kind', 'id', 'name', 'parent'}.contains(key))
          ...switch ((key, value)) {
            ('matches', _) => [
              _Fact(labelOf(key), matchOf((record as Profile).matches)),
            ],
            ('secrets', final Map<Object?, Object?> secrets) => [
              for (final name in secrets.keys)
                _Fact(labelOf('$name'), 'Kept elsewhere'),
            ],
            ('options', final Map<Object?, Object?> options) => [
              for (final option in options.entries)
                _Fact(labelOf('${option.key}'), textOf(option.value)),
            ],
            (_, '') => [_Fact(labelOf(key), 'None')],
            (_, []) => const <Widget>[],
            _ => [_Fact(labelOf(key), textOf(value))],
          },
    ];
    if (facts.isEmpty) return const SizedBox.shrink();
    return SettingsGroup(title: 'What it says', children: facts);
  }
}

class _Fact extends StatelessWidget {
  const _Fact(this.what, this.text, {this.from});

  final String what;
  final String text;

  /// Whose word it is.
  final String? from;

  @override
  Widget build(BuildContext context) => SettingsRow(
    title: what,
    note: from == null
        ? null
        : Text(from!, style: TextStyle(color: LookTokens.of(context).muted)),
    content: SelectableText(text),
  );
}
