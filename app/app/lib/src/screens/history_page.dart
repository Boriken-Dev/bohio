import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import '../sessions/sessions.dart';
import 'record_actions.dart';
import 'words.dart';

/// What was opened, the newest first.
class HistoryPage extends StatelessWidget {
  const HistoryPage({super.key, required this.sessions, required this.onOpen});

  final Sessions sessions;

  /// Told when something was opened again.
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    // An opening is written as its session begins, and again once it is known how that went.
    listenable: Listenable.merge([sessions, sessions.shelf]),
    builder: (context, _) {
      final shelf = sessions.shelf;
      return ItemTable<HistoryOpeningsItem>(
        rows: shelf.history(),
        rowId: (row) => row.id,
        rowName: _nameOf,
        empty: const EmptyState(
          icon: Icons.history,
          title: 'Nothing was opened yet',
        ),
        columns: [
          ItemColumn(
            id: 'name',
            label: 'Name',
            flex: 2,
            cell: (_, row) => Text(_nameOf(row)),
          ),
          ItemColumn(
            id: 'address',
            label: 'Address',
            flex: 2,
            leaves: 1,
            cell: (_, row) => Text(row.address),
          ),
          ItemColumn(
            id: 'scheme',
            label: 'Protocol',
            leaves: 0,
            cell: (_, row) => Text(row.scheme),
          ),
          ItemColumn(
            id: 'at',
            label: 'When',
            flex: 2,
            cell: (context, row) => Text(_when(context, row.at.toLocal())),
          ),
          ItemColumn(
            id: 'outcome',
            label: 'How it went',
            flex: 2,
            cell: (_, row) => Text(outcomeOf(row.outcome)),
          ),
          ItemColumn(
            id: 'again',
            label: 'Open again',
            width: 60,
            actions: true,
            cell: (context, row) => switch (shelf[row.connection]) {
              final Connection connection => ToolButton(
                icon: Icons.play_arrow,
                tooltip: 'Open ${connection.name}',
                onPressed: () {
                  if (tryIt(context, () => sessions.openKept(connection))) {
                    onOpen();
                  }
                },
              ),
              _ => null,
            },
          ),
        ],
      );
    },
  );

  static String _nameOf(HistoryOpeningsItem row) =>
      row.name.isEmpty ? row.address : row.name;

  static String _when(BuildContext context, DateTime at) {
    final words = MaterialLocalizations.of(context);
    final time = words.formatTimeOfDay(
      TimeOfDay.fromDateTime(at),
      alwaysUse24HourFormat: MediaQuery.alwaysUse24HourFormatOf(context),
    );
    return '${words.formatShortDate(at)}, $time';
  }
}
