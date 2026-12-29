import 'package:caney/shell.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/new_id.dart';
import '../collection/shelf.dart';
import '../core/core.dart';
import '../core/protocols.g.dart';
import 'record_actions.dart';
import 'words.dart';

/// Where machines can be looked for: with what the app has, and with the sources the person set up.
class SeekersPane extends StatelessWidget {
  const SeekersPane({
    super.key,
    required this.seekers,
    required this.shelf,
    required this.selected,
    required this.onSelect,
    required this.actions,
  });

  final List<ProtocolsSeekersItem> seekers;
  final Shelf shelf;

  /// The provider or the source that is shown.
  final String? selected;
  final ValueChanged<String> onSelect;
  final RecordActions actions;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: shelf,
    builder: (context, _) => SidePane(
      title: 'Find machines',
      trailing: shelf.why != null
          ? null
          : ToolButton(
              icon: Icons.add,
              tooltip: 'Add a source',
              onPressed: () => _add(''),
            ),
      body: ListView(
        children: [
          for (final each in seekers)
            SideRow(
              key: ValueKey(each.provider),
              leading: Icon(iconOfSeeker(each.provider)),
              title: each.name,
              subtitle: each.needsSettings ? 'Say where to look' : null,
              selected: each.provider == selected,
              onTap: () => each.needsSettings
                  ? _add(each.provider)
                  : onSelect(each.provider),
            ),
          for (final source in shelf.sources)
            SideRow(
              key: ValueKey(source.id),
              leading: Icon(iconOfSeeker(source.provider)),
              title: source.name,
              subtitle: _nameOf(source.provider),
              selected: source.id == selected,
              onTap: () => onSelect(source.id),
              trailing: [
                ToolMenu(
                  icon: Icons.more_vert,
                  tooltip: 'More for ${source.name}',
                  items: () => actions.of(source),
                ),
              ],
            ),
        ],
      ),
    ),
  );

  /// Asks for the settings of a new source, which is kept.
  void _add(String provider) =>
      actions.edit(Source(id: newId(), name: '', provider: provider));

  String _nameOf(String provider) =>
      seekers
          .where((each) => each.provider == provider)
          .map((each) => each.name)
          .firstOrNull ??
      provider;
}
