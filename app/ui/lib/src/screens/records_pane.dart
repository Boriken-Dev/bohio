import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'record_actions.dart';
import 'words.dart';

/// The records of one kind that are in no folder: the profiles, or the sources.
class RecordsPane extends StatelessWidget {
  const RecordsPane({
    super.key,
    required this.title,
    required this.empty,
    required this.records,
    required this.make,
    required this.selected,
    required this.actions,
  });

  final String title;

  /// What they are for, said while there is none.
  final String empty;
  final List<Record> records;

  /// A new one.
  final Record Function() make;
  final String? selected;
  final RecordActions actions;

  @override
  Widget build(BuildContext context) => SidePane(
    title: title,
    trailing: ToolButton(
      icon: Icons.add,
      tooltip: 'Add',
      onPressed: actions.sessions.shelf.reading
          ? null
          : () => actions.edit(make()),
    ),
    body: actions.sessions.shelf.reading
        ? const EmptyState(title: 'Reading what is kept…')
        : records.isEmpty
        ? EmptyState(title: 'None yet', body: empty)
        : ListView(
            children: [
              for (final record in records)
                SideRow(
                  key: ValueKey(record.id),
                  leading: Icon(iconOf(record)),
                  title: record.name,
                  subtitle: aboutOf(record),
                  selected: record.id == selected,
                  onTap: () => actions.onSelect(record),
                  trailing: [
                    ToolMenu(
                      icon: Icons.more_vert,
                      tooltip: 'More for ${record.name}',
                      items: () => actions.of(record),
                    ),
                  ],
                ),
            ],
          ),
  );
}
