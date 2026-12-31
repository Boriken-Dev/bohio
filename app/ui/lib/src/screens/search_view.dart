import 'dart:async';

import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import '../sessions/search.dart';
import '../sessions/sessions.dart';
import 'question_view.dart';
import 'record_actions.dart';

/// What a search finds, as it finds it, and what can be done with it.
class SearchView extends StatefulWidget {
  const SearchView({
    super.key,
    required this.sessions,
    required this.search,
    required this.title,
    required this.onOpened,
    required this.onKeep,
    required this.onLeads,
    required this.onMoved,
    required this.onChoose,
    this.about,
    this.tools = const [],
  });

  final Sessions sessions;
  final Search search;
  final String title;

  /// A line about it.
  final String? about;

  /// The app's own entries at its head.
  final List<Widget> tools;

  /// Told when a machine was opened.
  final VoidCallback onOpened;

  /// Keeps a way to a machine; null while nothing can be kept.
  final void Function(Machine machine, Way way)? onKeep;

  /// Looks at the machines that one leads to; null while nothing can be kept.
  final void Function(Machine machine, WayLeads leads)? onLeads;

  /// Gives a connection that is kept the address its machine has now; null while nothing can be kept.
  final void Function(Connection kept, Way way)? onMoved;

  /// Shows a connection that is kept.
  final ValueChanged<Connection> onChoose;

  @override
  State<SearchView> createState() => _SearchViewState();
}

class _SearchViewState extends State<SearchView> {
  Search get _search => widget.search;

  @override
  void initState() {
    super.initState();
    // Told once the page is drawn, and not while it is being built.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _search.start();
    });
  }

  @override
  void dispose() {
    // It holds sockets, and nobody sees what it finds.
    _search.stop();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_search, widget.sessions.shelf]),
    builder: (context, _) {
      final look = LookTokens.of(context);
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: EdgeInsets.all(look.padding),
            child: Row(
              spacing: look.padding,
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        widget.title,
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                      Semantics(
                        liveRegion: true,
                        child: Text(
                          _state,
                          style: TextStyle(
                            color: _search.failed ? look.danger : look.muted,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
                ...widget.tools,
                if (_search.looking)
                  OutlinedButton(
                    onPressed: _search.stop,
                    child: const Text('Stop'),
                  )
                else
                  FilledButton(
                    onPressed: _search.start,
                    child: const Text('Look again'),
                  ),
              ],
            ),
          ),
          if (_search.looking && !_search.looked && _search.question == null)
            const LinearProgressIndicator(minHeight: 2),
          Expanded(
            child: switch (_search.question) {
              final question? => QuestionView(
                session: _search,
                question: question,
              ),
              null => _table(context),
            },
          ),
        ],
      );
    },
  );

  String get _state {
    final count = _search.machines.length;
    final found = switch (count) {
      0 => null,
      1 => '1 machine',
      _ => '$count machines',
    };
    return [
      ?found,
      if (_search.why case final why?)
        why
      else if (_search.question != null)
        'waits for an answer'
      else if (_search.looking)
        _search.looked ? 'looking on' : 'looking',
      if (!_search.looking && !_search.failed && !_search.looked) 'stopped',
      ?widget.about,
    ].join(' · ');
  }

  Widget _table(BuildContext context) {
    final look = LookTokens.of(context);
    return ItemTable<Machine>(
      rows: _search.machines,
      rowId: (row) => row.id,
      rowName: (row) => oneLine(row.name),
      onOpen: (row) {
        if (_first(row) case final way?) _open(way);
      },
      menu: _menu,
      empty: _search.looking && !_search.looked
          ? null
          : EmptyState(
              icon: Icons.travel_explore,
              problem: _search.failed,
              title: _search.failed ? 'It could not look' : 'Nothing was found',
              body: _search.why,
            ),
      columns: [
        ItemColumn(
          id: 'name',
          label: 'Name',
          flex: 3,
          cell: (_, row) => Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(oneLine(row.name)),
              if (row.advice ?? _about(row) case final about?)
                Text(about, style: TextStyle(color: look.muted)),
            ],
          ),
        ),
        ItemColumn(
          id: 'ways',
          label: 'Reached by',
          flex: 2,
          leaves: 1,
          cell: (_, row) => Text(_waysOf(row).join(', ')),
        ),
        ItemColumn(
          id: 'state',
          label: 'State',
          leaves: 0,
          cell: (_, row) => Text(
            [
              if (row.state case final state?) oneLine(state),
              if (_keptOf(row) != null) 'kept',
              if (_search.isOld(row)) 'found earlier',
            ].join(', '),
          ),
        ),
        ItemColumn(
          id: 'do',
          label: 'Open',
          width: 96,
          actions: true,
          cell: (_, row) => Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (_first(row) case final way?)
                ToolButton(
                  icon: Icons.play_arrow,
                  tooltip: 'Open ${oneLine(row.name)}',
                  onPressed: () => _open(way),
                )
              else if ((widget.onLeads, _leads(row)) case (
                final look?,
                final leads?,
              ))
                ToolButton(
                  icon: Icons.manage_search,
                  tooltip: 'Look at the machines of ${oneLine(row.name)}',
                  onPressed: () => look(row, leads),
                ),
              ToolMenu(
                icon: Icons.more_vert,
                tooltip: 'More for ${oneLine(row.name)}',
                items: () => _menu(row),
              ),
            ],
          ),
        ),
      ],
    );
  }

  static String? _about(Machine row) {
    final said = [?row.group, ?row.detail, ...?row.tags];
    return said.isEmpty ? null : said.map(oneLine).join(' · ');
  }

  /// The protocols it is reached by, each once.
  static Iterable<String> _waysOf(Machine row) => {
    for (final way in row.ways ?? const <Way>[])
      oneLine(way.name ?? schemeOf(way.address)),
  };

  /// The way in words, for a machine that may have several.
  static String _nameOf(Way way) => switch (way.name) {
    final name? => '${oneLine(name)} (${showHidden(way.address)})',
    null => showHidden(way.address),
  };

  static Way? _first(Machine row) =>
      (row.ways ?? const []).where((way) => way.open != null).firstOrNull;

  static WayLeads? _leads(Machine row) =>
      (row.ways ?? const []).map((way) => way.leads).nonNulls.firstOrNull;

  /// The connection that is kept of it.
  Connection? _keptOf(Machine row) {
    final source = _search.source;
    for (final each in widget.sessions.shelf.all) {
      if (each is! Connection) continue;
      if (source != null && each.source == source && each.found == row.id) {
        return each;
      }
      if ((row.ways ?? const []).any((way) => leadsTo(each, way.address))) {
        return each;
      }
    }
    return null;
  }

  /// Whether [kept] is of [row] and states another place than the one this [way] has now.
  static bool _isNewPlace(Connection kept, Machine row, Way way) =>
      way.open != null &&
      kept.found == row.id &&
      kept.address != null &&
      kept.scheme == schemeOf(way.address) &&
      !leadsTo(kept, way.address);

  void _open(Way way) {
    final open = way.open;
    if (open == null) return;
    if (tryIt(
      context,
      () => widget.sessions.open(Open.fromDart(open.toDart())),
    )) {
      widget.onOpened();
    }
  }

  List<ShellMenuItem> _menu(Machine row) {
    final ways = row.ways ?? const <Way>[];
    final kept = _keptOf(row);
    return [
      for (final way in ways)
        if (way.leads case final leads?)
          ShellMenuItem(
            label: 'Look at its machines through ${_nameOf(way)}',
            icon: Icons.manage_search,
            onPressed: switch (widget.onLeads) {
              final look? => () => look(row, leads),
              null => null,
            },
          )
        else
          ShellMenuItem(
            label: way.open == null
                ? '${_nameOf(way)} cannot be opened by this version'
                : 'Open ${_nameOf(way)}',
            icon: Icons.play_arrow,
            onPressed: way.open == null ? null : () => _open(way),
          ),
      if (ways.isNotEmpty) const ShellMenuItem.divider(),
      if (kept != null)
        ShellMenuItem(
          label: 'Show ${kept.name}, which is kept',
          icon: Icons.bookmark_outlined,
          onPressed: () => widget.onChoose(kept),
        ),
      if (widget.onMoved case final moved? when kept != null)
        for (final way in ways)
          if (_isNewPlace(kept, row, way))
            ShellMenuItem(
              label: 'Give ${kept.name} the address ${showHidden(way.address)}',
              icon: Icons.sync,
              onPressed: () => moved(kept, way),
            ),
      if (widget.onKeep case final keep?)
        for (final way in ways)
          if (way.open != null)
            ShellMenuItem(
              label: 'Keep ${_nameOf(way)}',
              icon: Icons.bookmark_add_outlined,
              onPressed: () => keep(row, way),
            ),
      for (final address in {for (final way in ways) way.address})
        ShellMenuItem(
          label: 'Copy ${showHidden(address)}',
          icon: Icons.link,
          onPressed: () =>
              unawaited(copyAndSay(context, address, done: 'Address copied')),
        ),
    ];
  }
}
