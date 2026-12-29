import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../core/core.dart';
import '../sessions/reaches.dart';
import '../sessions/session.dart';
import '../sessions/sessions.dart';
import 'first_focus.dart';
import 'record_actions.dart';
import 'words.dart';

/// The folders, hosts and connections that are kept, one inside the other.
class CollectionTree extends StatefulWidget {
  const CollectionTree({
    super.key,
    required this.sessions,
    required this.selected,
    required this.onSelect,
  });

  final Sessions sessions;

  /// The id of the record that is chosen.
  final String? selected;
  final ValueChanged<Record> onSelect;

  @override
  State<CollectionTree> createState() => _CollectionTreeState();
}

/// In what is searched of a record that has all the chosen tags, and in what is looked for: no one types it.
const _tagged = '\uE000';

class _CollectionTreeState extends State<CollectionTree> {
  final _filter = TextEditingController();

  /// Only what has all of these is shown.
  final _tags = <String>{};

  void _turn(String tag) => setState(() => _tags.remove(tag) || _tags.add(tag));

  String _searched(Record record) => [
    searchedIn(record),
    if (_tags.isNotEmpty && tagsOf(record).toSet().containsAll(_tags)) _tagged,
  ].join(' ');

  Shelf get _shelf => widget.sessions.shelf;
  Reaches get _reaches => widget.sessions.reaches;

  @override
  void dispose() {
    _filter.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_shelf, widget.sessions, _reaches, _filter]),
    builder: (context, _) {
      final look = LookTokens.of(context);
      final actions = RecordActions(context, widget.sessions, widget.onSelect);
      final roots = _shelf.inside(null);
      final tags = {for (final each in _shelf.all) ...tagsOf(each)}.toList()
        ..sort();
      _tags.retainAll(tags);
      return SidePane(
        title: 'Connections',
        trailing: _shelf.why == null
            ? Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (_reaches.on)
                    ToolButton(
                      icon: Icons.refresh,
                      tooltip: 'Check again whether they answer',
                      onPressed: _reaches.looking ? null : _reaches.again,
                    ),
                  if (tags.isNotEmpty)
                    ToolMenu(
                      icon: Icons.sell_outlined,
                      tooltip: 'Show what has a tag',
                      items: () => [
                        for (final tag in tags)
                          ShellMenuItem(
                            label: tag,
                            checked: _tags.contains(tag),
                            onPressed: () => _turn(tag),
                          ),
                      ],
                    ),
                  ToolMenu(
                    icon: Icons.add,
                    tooltip: 'Add',
                    items: () => actions.toAdd(null),
                  ),
                ],
              )
            : null,
        aboveDivider: [
          if (_shelf.all.isNotEmpty)
            Padding(
              padding: EdgeInsets.fromLTRB(look.padding, 0, look.padding, 8),
              child: TextField(
                key: const ValueKey('filter'),
                controller: _filter,
                decoration: InputDecoration(
                  isDense: true,
                  hintText: 'Find',
                  prefixIcon: const Icon(Icons.search, size: 18),
                  suffixIcon: _filter.text.isEmpty
                      ? null
                      : IconButton(
                          icon: const Icon(Icons.clear, size: 18),
                          tooltip: 'Show all of them',
                          onPressed: _filter.clear,
                        ),
                  border: const OutlineInputBorder(),
                ),
              ),
            ),
          if (_tags.isNotEmpty)
            Padding(
              padding: EdgeInsets.fromLTRB(look.padding, 0, look.padding, 8),
              child: Wrap(
                spacing: 4,
                runSpacing: 4,
                children: [
                  for (final tag in _tags)
                    InputChip(
                      label: Text(tag),
                      deleteButtonTooltipMessage: 'Not only $tag',
                      onDeleted: () => _turn(tag),
                    ),
                ],
              ),
            ),
        ],
        body: _shelf.why != null
            ? EmptyState(
                problem: true,
                icon: Icons.folder_off_outlined,
                title: 'Nothing can be kept',
                body: _shelf.why,
              )
            : roots.isEmpty
            ? const EmptyState(
                icon: Icons.bookmark_border,
                title: 'Nothing kept yet',
                body: 'Open a machine and keep it, or import what another tool has, or Batey, as this app was called: see the settings.',
              )
            : FirstFocus(
                child: ItemTree<Record>(
                  label: 'Connections',
                  roots: roots,
                  children: (record) => _shelf.inside(record.id),
                  itemId: (record) => record.id,
                  name: (record) => record.name,
                  row: (_, record) => _rowOf(record, actions),
                  selected: widget.selected,
                  onSelect: widget.onSelect,
                  onOpen: (record) {
                    if (record is Connection) actions.open(record);
                  },
                  startsOpen: (record) => record is Folder,
                  filter: [
                    _filter.text,
                    if (_tags.isNotEmpty) _tagged,
                  ].join(' '),
                  searched: _searched,
                  menu: actions.of,
                ),
              ),
      );
    },
  );

  TreeRow _rowOf(Record record, RecordActions actions) => TreeRow(
    leading: Icon(iconOf(record)),
    title: Tooltip(
      message: record.name,
      excludeFromSemantics: true,
      child: Text(record.name),
    ),
    subtitle: switch (record) {
      Connection(:final scheme) => scheme,
      Host(:final address?) => address,
      _ => null,
    },
    trailing: [
      if (record is Connection && _reaches.on)
        _ReachMark(_reaches.of(record.id), asks: _reaches.asks(record.id)),
      if (record case final Connection connection)
        switch (widget.sessions.sessionOf(record.id)) {
          Session(stage: Stage.opening || Stage.asking) => const Padding(
            padding: EdgeInsets.symmetric(horizontal: 6),
            child: SizedBox.square(
              dimension: 16,
              child: CircularProgressIndicator(
                strokeWidth: 2,
                semanticsLabel: 'Opening',
              ),
            ),
          ),
          final Session open when open.stage == Stage.open => ToolButton(
            icon: Icons.stop,
            tooltip: 'End ${record.name}',
            onPressed: () => widget.sessions.close(open),
          ),
          _ => ToolButton(
            icon: Icons.play_arrow,
            tooltip: 'Open ${record.name}',
            onPressed: () => actions.open(connection),
          ),
        },
      ToolMenu(
        icon: Icons.more_vert,
        tooltip: 'More for ${record.name}',
        items: () => actions.of(record),
      ),
    ],
  );
}

/// Whether a machine answered, beside its name.
class _ReachMark extends StatelessWidget {
  const _ReachMark(this.reached, {required this.asks});

  final Reached? reached;
  final bool asks;

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final reached = this.reached;
    final (icon, color, words) = switch (reached) {
      final reached? when !asks => (
        iconOfReach(reached.reach),
        switch (reached.reach) {
          Reach.answers => look.success,
          Reach.unchecked => look.muted,
          _ => look.warning,
        },
        '${wordsOf(reached)}\n${checkedAt(context, reached)}',
      ),
      _ => (Icons.more_horiz, look.muted, 'Being checked'),
    };
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4),
      child: Tooltip(
        message: words,
        child: Icon(icon, size: 16, color: color),
      ),
    );
  }
}

/// When a machine was looked at, for a person.
String checkedAt(BuildContext context, Reached reached) =>
    'Checked at ${TimeOfDay.fromDateTime(reached.when).format(context)}';
