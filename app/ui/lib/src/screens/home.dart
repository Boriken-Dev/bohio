import 'dart:async';

import 'package:caney/caney.dart';
import 'package:desktop_view/desktop_view.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/new_id.dart';
import '../core/core.dart';
import '../look.dart';
import '../sessions/clipboard_link.dart';
import '../sessions/search.dart';
import '../sessions/session.dart';
import '../sessions/sessions.dart';
import '../sessions/sharing.dart';
import '../start.dart';
import 'collection_tree.dart';
import 'connect_form.dart';
import 'history_page.dart';
import 'lives_on.dart';
import 'record_actions.dart';
import 'record_form.dart';
import 'record_page.dart';
import 'records_pane.dart';
import 'search_view.dart';
import 'seekers_pane.dart';
import 'sent_keys.dart';
import 'session_view.dart';
import 'session_window.dart';
import 'settings_page.dart';
import 'sharing_page.dart';
import 'shortcuts.dart';

/// The app's window: the tabs, and the one in front.
class Home extends StatefulWidget {
  const Home({
    super.key,
    required this.sessions,
    required this.layout,
    required this.appearance,
    required this.notices,
    this.fullscreen = WindowFullscreen.of,
    this.window = _mainWindow,
    this.notifier,
    this.starts,
    this.links,
  });

  final Sessions sessions;
  final ShellLayout layout;
  final Appearance appearance;

  /// Where the person is told what happened.
  final ShellNotices notices;

  /// How the window is asked to fill the screen.
  final WindowFullscreen? Function(BuildContext context) fullscreen;

  /// The window this is in; null where it is not the app's own, as on a phone.
  final MainWindowHandle? Function(BuildContext context) window;

  /// What tells the person of something while they do not look at the window; nothing does when absent.
  final AppNotifier? notifier;

  /// The later starts of the app, which this one does the work of.
  final Stream<SecondStart>? starts;

  /// The addresses that other apps ask to open.
  final SystemLinks? links;

  static MainWindowHandle? _mainWindow(BuildContext context) =>
      AppWindows.of(context).main;

  @override
  State<Home> createState() => _HomeState();
}

class _HomeState extends State<Home> {
  final _frame = ShellFrameController();

  /// Where a tab's view is, so that it keeps what it holds as it moves between the frame and the whole screen.
  final _places = <String, GlobalKey>{};
  final _fits = <String, DesktopFit>{};

  /// The tabs whose machines' screens are asked to be as large as the window.
  final _fills = <String>{};

  late final _link = ClipboardLink(
    context: () => mounted && _frame.frame != null ? context : null,
  );

  /// The windows of the sessions that have one of their own, by their tabs. One that is on its way in or out is shown nowhere.
  final _windows = <String, AppWindowHandle>{};
  final _moving = <String>{};

  /// Changes with all that is set here, which those windows show too.
  final _windowed = ValueNotifier(0);

  @override
  void setState(VoidCallback fn) {
    super.setState(fn);
    _windowed.value++;
  }

  /// What the person chose for a tab: whether its screen has the system's keys. With no choice it has them in full screen.
  final _keys = <String, bool>{};
  WindowFullscreen? _full;
  MainWindowHandle? _window;

  /// The kept record whose page is shown while no session is in front.
  String? _chosen;

  /// The settings are to show their vaults as they next come up.
  var _toVaults = false;

  /// The profile and the source whose pages are shown, by their sections.
  final _chosenIn = <String, String>{};

  /// Where the connections, or the other records, are drawn.
  BuildContext? _drawer;

  Sessions get _sessions => widget.sessions;

  late ShortcutTable _shortcuts = shortcutsWith(
    _sessions.shelf.choices.shortcuts,
  );
  late BoundShortcuts _bound = _bind();

  /// Whether nothing can be kept, which some of the frame hangs on.
  bool _refused = false;

  /// Follows the keys the person gave the shortcuts, and whether something can be kept.
  void _takeShortcuts() {
    final table = shortcutsWith(_sessions.shelf.choices.shortcuts);
    final refused = _sessions.shelf.why != null;
    if (refused == _refused &&
        mapEquals(table.overrides, _shortcuts.overrides)) {
      return;
    }
    setState(() {
      _refused = refused;
      _shortcuts = table;
      _bound = _bind();
    });
  }

  /// Where a kept connection is looked for.
  final _finder = FocusNode(debugLabel: 'find a connection');

  void _find() {
    _frame.frame
      ?..select('sessions')
      ..openNavigation();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_finder.context != null) _finder.requestFocus();
    });
    WidgetsBinding.instance.scheduleFrame();
  }

  BoundShortcuts _bind() => _shortcuts.bind({
    'new': _askNew,
    'find': _find,
    'close': () {
      if (_sessions.shown case final shown?) _part(shown);
    },
    'next': () => _sessions.step(1),
    'before': () => _sessions.step(-1),
    'full': _fill,
    'keys': () {
      if (_screen case final screen?) unawaited(_askKeys(screen));
    },
    'secure': () {
      if (_screen case final screen?) sendKeys(screen, secureKeys);
    },
  }, leaveTo: (_) => _screen == null);

  /// The screen in front, where it takes keys.
  DesktopSession? get _screen => switch (_sessions.shown) {
    final DesktopSession shown when shown.takesInput => shown,
    _ => null,
  };

  Future<void> _askKeys(DesktopSession session) => showCommandPalette(
    context,
    items: [
      for (final keys in sentKeys)
        CommandItem(label: keys.name, run: () => sendKeys(session, keys)),
      for (final MapEntry(key: name, value: keysym) in heldKeys.entries)
        CommandItem(
          label: session.held.contains(keysym)
              ? 'Let $name go'
              : 'Hold $name for the next key',
          run: () => session.hold(keysym),
        ),
    ],
  );

  /// The session that has the keyboard's place.
  Session? _typed;

  @override
  void initState() {
    super.initState();
    _sessions
      ..addListener(_giveKeyboard)
      ..addListener(_nameWindow);
    _sessions.shelf.addListener(_takeShortcuts);
    _comesBack = AppLifecycleListener(onResume: _lookAgain);
    systemKeys.addListener(_tellKeys);
    _sessions.sharing
      ..onKnock = _tellKnock
      ..onTrouble = _tellTrouble
      ..onAsked = _tellAsked;
    _giveKeyboard();
  }

  /// Another program may have changed what is kept while this one was behind.
  void _lookAgain() => unawaited(tryFor(widget.notices, _sessions.shelf.look));
  late final AppLifecycleListener _comesBack;

  @override
  void dispose() {
    _comesBack.dispose();
    _livesOn?.dispose();
    unawaited(_starts?.cancel());
    widget.links?.removeListener(_follow);
    for (final window in _windows.values.toList()) {
      window.close();
    }
    _windowed.dispose();
    _link.dispose();
    _finder.dispose();
    _sessions
      ..removeListener(_giveKeyboard)
      ..removeListener(_nameWindow);
    _sessions.shelf.removeListener(_takeShortcuts);
    systemKeys.removeListener(_tellKeys);
    _sessions.sharing
      ..onKnock = null
      ..onTrouble = null
      ..onAsked = null;
    super.dispose();
  }

  void _tellKnock(Knock knock) {
    const words = 'An app that is not let in wants to use your machines';
    _livesOn?.tell('knock', words);
    widget.notices.show(
      words,
      kind: NoticeKind.warning,
      action: NoticeAction(
        label: 'Look',
        onPressed: () => _frame.frame?.select('sharing'),
      ),
    );
  }

  void _tellTrouble(Visit visit, String words) {
    final shelf = _sessions.shelf;
    widget.notices.show(
      '${visitWords(shelf, shelf.shared(), visit)}, which did not work: $words',
      kind: NoticeKind.error,
    );
  }

  /// Says for whom something is asked. The question itself comes when the person wants it: it would take what they type.
  void _tellAsked(Visit visit) {
    if (isAnswered(visit)) return;
    final shelf = _sessions.shelf;
    final words =
        '${visitWords(shelf, shelf.shared(), visit)}, and something is asked of you';
    _livesOn?.tell('visit-${visit.id}', words);
    widget.notices.show(
      words,
      kind: NoticeKind.warning,
      action: NoticeAction(
        label: 'Answer',
        onPressed: () {
          if (mounted) unawaited(answerFor(context, _sessions, visit));
        },
      ),
    );
  }

  /// Names the window for the session in front, so that several are told apart in the taskbar.
  void _nameWindow() {
    for (final MapEntry(key: tab, value: window) in _windows.entries.toList()) {
      final session = _sessions.all
          .where((each) => each.tab == tab)
          .firstOrNull;
      if (session == null) {
        window.close();
      } else if (window.title != session.title) {
        window.setTitle(session.title);
      }
    }
    final name = [?_sessions.shown?.title, brand.name].join(' - ');
    if (_window case final window? when window.title != name) {
      window.setTitle(name);
    }
  }

  /// Puts the keyboard in the session that comes to the front, and in one whose question was answered: what had it before (the
  /// form, a tab, a button) is gone or behind.
  void _giveKeyboard() {
    final shown = _sessions.shown;
    _link.follow(shown, _sessions.all);
    // One in a window of its own has the keyboard when the person goes there.
    final typed = shown?.question == null && !(shown != null && _isAway(shown))
        ? shown
        : null;
    if (typed == _typed) return;
    _typed = typed;
    if (typed == null) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _typed == typed) typed.focus.requestFocus();
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _full = widget.fullscreen(context);
    _window = widget.window(context);
    _nameWindow();
    if (_window case final window?) {
      _livesOn ??= LivesOn(
        sharing: _sessions.sharing,
        window: window,
        attended: AppWindows.of(context).attended,
        notifier: widget.notifier,
      );
    }
    _starts ??= widget.starts?.listen(_startAgain);
    if (!_hearsLinks) {
      _hearsLinks = true;
      widget.links?.addListener(_follow);
      // One the app was started with. The frame is there once this is drawn.
      WidgetsBinding.instance.addPostFrameCallback((_) => _follow());
    }
  }

  bool _hearsLinks = false;

  /// The link that the form for another machine is filled with.
  String? _linked;

  void _follow() {
    final link = mounted ? widget.links?.take() : null;
    if (link == null) return;
    _askNew();
    setState(() => _linked = link);
  }

  LivesOn? _livesOn;
  StreamSubscription<SecondStart>? _starts;

  /// Opens what a later start of the app was to open, and comes to the front.
  Future<void> _startAgain(SecondStart start) async {
    if (!await start.take() || !mounted) return;
    final notices = ShellNotices.maybeOf(context);
    final opened = await openAsked(_sessions, start.args, notices: notices);
    if (!mounted) return;
    if (opened) _frame.frame?.select('sessions');
    await _window?.raise();
  }

  /// Shows the form for another machine.
  void _askNew() {
    setState(() => _chosen = _linked = null);
    _frame.frame?.select('sessions');
    _sessions.show(null);
  }

  /// Brings the session of [record] forward, else its page.
  void _choose(Record record) {
    _closeDrawer();
    setState(() => _chosen = record.id);
    _frame.frame?.select('sessions');
    _sessions.show(_sessions.sessionOf(record.id));
  }

  /// What was chosen in the drawer is covered by it.
  void _closeDrawer() {
    if (_drawer?.mounted ?? false) Scaffold.maybeOf(_drawer!)?.closeDrawer();
  }

  /// A section of the records that are in no folder.
  AppSection _others({
    required String id,
    required String label,
    required IconData icon,
    required String about,
    required List<Record> Function() records,
    required Record Function() make,
  }) {
    RecordActions actions(BuildContext context) =>
        RecordActions(context, _sessions, (record) {
          _closeDrawer();
          setState(() => _chosenIn[id] = record.id);
        });
    Widget whenRead(WidgetBuilder builder) => ListenableBuilder(
      listenable: _sessions.shelf,
      builder: (context, _) => builder(context),
    );
    return AppSection(
      id: id,
      label: label,
      icon: icon,
      sideMin: 200,
      keep: false,
      side: (_) => whenRead((context) {
        _drawer = context;
        return RecordsPane(
          title: label,
          empty: about,
          records: records(),
          make: make,
          selected: _chosenIn[id],
          actions: actions(context),
        );
      }),
      main: (_) => whenRead(
        (context) => switch (_sessions.shelf[_chosenIn[id]]) {
          final record? => RecordPage(
            key: ValueKey(record.id),
            record: record,
            actions: actions(context),
          ),
          null => EmptyState(icon: icon, title: label, body: about),
        },
      ),
    );
  }

  /// Shows the search with the seeker or the kept source [id].
  void _seek(String id) {
    _closeDrawer();
    setState(() => _chosenIn['find'] = id);
  }

  RecordActions _sourceActions(BuildContext context) =>
      RecordActions(context, _sessions, (record) => _seek(record.id));

  Widget _finds(BuildContext context) {
    final chosen = _chosenIn['find'];
    final kept = _sessions.shelf[chosen];
    final provider = kept is Source ? kept.provider : chosen;
    final seeker = _sessions.core.seekers
        .where((each) => each.provider == provider)
        .firstOrNull;
    final actions = _sourceActions(context);
    if (seeker == null) {
      return kept == null
          ? const EmptyState(
              icon: Icons.travel_explore,
              title: 'Find machines',
              body: 'Choose where to look for them.',
            )
          : RecordPage(key: ValueKey(kept.id), record: kept, actions: actions);
    }
    final source = kept is Source ? kept : null;
    return SearchView(
      key: ValueKey(chosen),
      sessions: _sessions,
      search: _sessions.searchFor(seeker.provider, source?.id),
      title: source?.name ?? seeker.name,
      about: source == null ? null : seeker.name,
      tools: [
        if (source != null)
          ToolMenu(
            icon: Icons.more_vert,
            tooltip: 'More for ${source.name}',
            items: () => actions.of(source),
          ),
      ],
      onOpened: () => _frame.frame?.select('sessions'),
      onLeads: !_sessions.shelf.keeps
          ? null
          : (machine, leads) => unawaited(
              actions.edit(
                Source(
                  id: newId(),
                  name: machine.name,
                  provider: 'bohio',
                  options: {'address': leads.address, 'node': ?leads.node},
                ),
              ),
            ),
      onKeep: _sessions.shelf.keeps
          ? (machine, way) =>
                unawaited(_keepFound(context, machine, way, source))
          : null,
      onMoved: _sessions.shelf.keeps
          ? (kept, way) => unawaited(_moveTo(context, kept, way))
          : null,
      onChoose: _choose,
    );
  }

  /// Keeps a way to a machine that was found, with who found it.
  Future<void> _keepFound(
    BuildContext context,
    Machine machine,
    Way way,
    Source? source,
  ) async {
    Connection? made;
    if (!await tryIt(context, () async {
          made = await _sessions.core.connectionOf(
            Open.fromDart(way.open!.toDart()),
          );
        }) ||
        !context.mounted) {
      return;
    }
    final name = await askName(
      context,
      title: 'Keep ${machine.name}',
      action: 'Keep it',
      before: machine.name,
    );
    if (name == null || !context.mounted) return;
    final shelf = _sessions.shelf;
    final beside = source == null
        ? null
        : shelf.all
              .whereType<Connection>()
              .where((it) => it.source == source.id && it.found == machine.id)
              .firstOrNull;
    // With the other ways to it, or in the folder named as what it is part of.
    final group = machine.group?.trim() ?? '';
    Folder? folder;
    var isNew = false;
    if (beside == null && group.isNotEmpty) {
      folder = shelf.all
          .whereType<Folder>()
          .where((it) => it.name == group)
          .firstOrNull;
      isNew = folder == null;
      folder ??= Folder(id: newId(), name: group);
    }
    final kept = made!.changed({
      'name': name,
      'parent': beside?.parent ?? folder?.id,
      if (source != null) ...{'source': source.id, 'found': machine.id},
    });
    if (await tryIt(context, () => shelf.take([if (isNew) folder!, kept])) &&
        context.mounted) {
      final within = shelf[kept.parent]?.name;
      ShellNotices.maybeOf(context)
          ?.show(within == null ? '$name is kept' : '$name is kept in $within');
    }
  }

  /// Gives [kept] the address at which its machine was found now.
  Future<void> _moveTo(BuildContext context, Connection kept, Way way) async {
    final notices = ShellNotices.maybeOf(context);
    if (!await tryFor(notices, () async {
      final found = await _sessions.core.connectionOf(
        Open.fromDart(way.open!.toDart()),
      );
      await _sessions.shelf.save(
        kept.changed({
          'address': found.address,
          'port': found.port,
          'path': found.path,
        }),
      );
    })) {
      return;
    }
    notices?.show('${kept.name} has its new address');
  }

  /// Opens what was typed once the person has set what else it needs.
  Future<void> _openOnce(BuildContext context, Open request) async {
    Connection? made;
    if (!await _try(
          () async => made = await _sessions.core.connectionOf(request),
        ) ||
        !context.mounted) {
      return;
    }
    final filled = await fillIn(
      context,
      _sessions.shelf,
      _sessions.core.vaults,
      made!,
      once: true,
    );
    if (filled is! Connection || !context.mounted) return;
    await _try(() => _sessions.openOnce(filled));
  }

  /// Closes the tab of [session], and offers to keep what was opened once and worked.
  void _part(Session session) {
    final offers = !session.isKept && session.wasOpen && _sessions.shelf.keeps;
    final title = session.title;
    _sessions.close(session);
    if (!offers) return;
    widget.notices.show(
      '$title is not kept',
      action: NoticeAction(
        label: 'Keep it',
        onPressed: () {
          if (mounted) unawaited(_keepSession(context, session));
        },
      ),
    );
  }

  Future<void> _keepSession(BuildContext context, Session session) async {
    if (await _keep(context, session.request, session.once)) {
      session.isKept = true;
      if (mounted) setState(() {});
    }
  }

  /// Keeps what was typed, or what was [filled] in, as a connection under a name. Answers whether it was.
  Future<bool> _keep(
    BuildContext context,
    Open request, [
    Connection? filled,
  ]) async {
    Connection? made = filled;
    if (made == null &&
        !await _try(
          () async => made = await _sessions.core.connectionOf(request),
        )) {
      return false;
    }
    if (!context.mounted) return false;
    final name = await askName(
      context,
      title: 'Keep this connection',
      action: 'Keep it',
      before: made!.name,
    );
    if (name == null || !context.mounted) return false;
    final kept = made!.changed({'name': name});
    if (!await _try(() => _sessions.shelf.save(kept))) return false;
    if (mounted && _sessions.shown == null) _choose(kept);
    return true;
  }

  Future<bool> _try(Future<void> Function() act) => tryFor(widget.notices, act);

  void _fill() => _full?.request(!_full!.value);

  void _showVaults() {
    // A screen that is filled has no way to another page.
    if (_full?.value ?? false) _full!.request(false);
    setState(() => _toVaults = true);
    _frame.frame?.select('settings');
  }

  bool _takesKeys(Session session) =>
      _keys[session.tab] ?? (_full?.value ?? false);

  /// Says who has the system's keys when that becomes a screen: in full screen nothing else shows it, nor the way out.
  void _tellKeys() {
    if (systemKeys.value != SystemKeys.held) return;
    if (_sessions.shown case final shown?) {
      widget.notices.show(
        "This system's keys, like Alt+Tab, go to ${shown.title}. Ctrl+Alt+Shift+Escape gives them back.",
      );
    }
  }

  Session _named(String tab) =>
      _sessions.all.firstWhere((each) => each.tab == tab);

  @override
  Widget build(BuildContext context) => CloseGuard(
    holds: () => _sessions.busy,
    ask: _askToClose,
    child: WhenAway(
      after: null,
      onAway: (_) => unawaited(_sessions.lockVaults()),
      child: _bodyOf(context),
    ),
  );

  Widget _bodyOf(BuildContext context) => CallbackShortcuts(
    bindings: _bound.bindings,
    child: ListenableBuilder(
      listenable: Listenable.merge([
        _sessions,
        _sessions.shelf,
        ?_full,
        systemKeys,
      ]),
      builder: (context, _) {
        for (final of in [_places, _fits, _keys]) {
          of.removeWhere(
            (tab, _) => !_sessions.all.any((each) => each.tab == tab),
          );
        }
        final shown = _sessions.shown;
        final fills = _fillsScreen(shown);
        return ShellFrame(
          controller: _frame,
          layout: widget.layout,
          notices: widget.notices,
          // A few sections need no names beside their icons.
          breakpoints: const ShellBreakpoints(wide: double.infinity),
          topBar: Builder(
            builder: (context) {
              final frame = ShellFrame.of(context);
              if (!frame.hasNavigation) return const SizedBox.shrink();
              return Align(
                alignment: AlignmentDirectional.centerStart,
                child: ToolButton(
                  icon: Icons.menu,
                  tooltip: 'Connections',
                  onPressed: frame.openNavigation,
                ),
              );
            },
          ),
          sections: [
            AppSection(
              id: 'sessions',
              label: 'Sessions',
              icon: Icons.tab_outlined,
              sideMin: 200,
              side: (context) {
                _drawer = context;
                return CollectionTree(
                  sessions: _sessions,
                  selected: _sessions.shown?.kept?.id ?? _chosen,
                  onSelect: _choose,
                  finds: _finder,
                );
              },
              main: (_) => ListenableBuilder(
                listenable: Listenable.merge([
                  _sessions,
                  _sessions.shelf,
                  ?_full,
                  systemKeys,
                ]),
                builder: (context, _) => _tabs(context),
              ),
            ),
            if (_sessions.shelf.why == null)
              _others(
                id: 'profiles',
                label: 'Profiles',
                icon: Icons.rule,
                about: 'A profile gives the same user name, relay or settings to all it applies to.',
                records: () => _sessions.shelf.profiles,
                make: () => Profile(id: newId(), name: ''),
              ),
            AppSection(
              id: 'find',
              label: 'Find',
              icon: Icons.travel_explore,
              sideMin: 200,
              keep: false,
              side: (context) {
                _drawer = context;
                return SeekersPane(
                  seekers: _sessions.core.seekers,
                  shelf: _sessions.shelf,
                  selected: _chosenIn['find'],
                  onSelect: _seek,
                  actions: _sourceActions(context),
                );
              },
              main: (_) => ListenableBuilder(
                listenable: _sessions.shelf,
                builder: (context, _) => _finds(context),
              ),
            ),
            AppSection(
              id: 'history',
              label: 'History',
              icon: Icons.history,
              keep: false,
              main: (_) => HistoryPage(
                sessions: _sessions,
                onOpen: () => _frame.frame?.select('sessions'),
              ),
            ),
            if (_sessions.core.serves)
              AppSection(
                id: 'sharing',
                label: 'Sharing',
                icon: Icons.share_outlined,
                keep: false,
                badge: _sessions.sharing.waiting,
                main: (_) =>
                    SharingPage(sessions: _sessions, livesOn: _window != null),
              ),
            AppSection(
              id: 'settings',
              label: 'Settings',
              icon: Icons.settings_outlined,
              atFoot: true,
              keep: false,
              main: (_) => SettingsPage(
                sessions: _sessions,
                appearance: widget.appearance,
                toVaults: _toVaults,
                onShownVaults: () => setState(() => _toVaults = false),
              ),
            ),
          ],
          over: fills
              ? EdgeBar(
                  hides: true,
                  bar: SessionBar(title: shown!.title, tools: _tools(shown)),
                  child: ColoredBox(
                    color: LookTokens.of(context).bg,
                    child: _view(shown),
                  ),
                )
              : null,
        );
      },
    ),
  );

  Widget _tabs(BuildContext context) {
    final shown = _sessions.shown;
    final fills = _fillsScreen(shown);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (_sessions.all.isNotEmpty)
          TabStrip(
            label: 'Sessions',
            tabs: [for (final each in _sessions.all) _tabOf(each)],
            selected: shown?.tab,
            onSelect: (tab) => _sessions.show(_named(tab)),
            onClose: (tab) => _part(_named(tab)),
            onMove: (tab, place) => _sessions.move(_named(tab), place),
            onAdd: _askNew,
            addTooltip: 'Open another machine',
            trailing: shown == null || _isAway(shown)
                ? const []
                : _tools(shown),
          ),
        Expanded(
          child: Stack(
            fit: StackFit.expand,
            children: [
              if (shown == null)
                switch (_sessions.shelf[_chosen]) {
                  final record? => RecordPage(
                    key: ValueKey(record.id),
                    record: record,
                    actions: RecordActions(context, _sessions, _choose),
                  ),
                  null => ConnectForm(
                    key: ValueKey(('connect', _linked)),
                    address: _linked,
                    core: _sessions.core,
                    isFirst:
                        !_sessions.shelf.reading && _sessions.shelf.all.isEmpty,
                    onOpen: _sessions.open,
                    onKeep: _sessions.shelf.keeps
                        ? (request) => unawaited(_keep(context, request))
                        : null,
                    onSettings: _sessions.shelf.keeps
                        ? (request) => unawaited(_openOnce(context, request))
                        : null,
                  ),
                },
              for (final each in _sessions.all)
                // The one that fills the screen is drawn there.
                if (!(fills && each == shown))
                  KeptAlive(
                    key: ValueKey(each.tab),
                    shown: each == shown,
                    child: _isAway(each) ? _elsewhere(each) : _view(each),
                  ),
            ],
          ),
        ),
      ],
    );
  }

  bool _isAway(Session session) =>
      _windows.containsKey(session.tab) || _moving.contains(session.tab);

  bool _fillsScreen(Session? shown) =>
      shown != null && !_isAway(shown) && (_full?.value ?? false);

  /// In the place of a session that has a window of its own.
  Widget _elsewhere(Session session) {
    final window = _windows[session.tab];
    if (window == null) return const SizedBox.shrink();
    return Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        spacing: LookTokens.of(context).gap,
        children: [
          Text('${session.title} is in a window of its own.'),
          Row(
            mainAxisSize: MainAxisSize.min,
            spacing: LookTokens.of(context).gap,
            children: [
              FilledButton(
                onPressed: window.activate,
                child: const Text('Show the window'),
              ),
              OutlinedButton(
                onPressed: window.close,
                child: const Text('Bring it back here'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  /// Moves [session] to a window of its own. Closing that brings it back.
  void _moveOut(Session session) {
    final tab = session.tab;
    if (_isAway(session)) return;
    setState(() => _moving.add(tab));
    final window = AppWindows.of(context).open(
      WindowRequest(
        kind: 'session',
        title: session.title,
        size: const Size(1100, 760),
        builder: (_) => SessionWindow(
          appearance: widget.appearance,
          changes: Listenable.merge([
            _windowed,
            _sessions,
            _sessions.shelf,
            systemKeys,
          ]),
          title: () => session.title,
          tools: (full) => _tools(session, window: true, full: full),
          view: () => _windows.containsKey(tab) && !_moving.contains(tab)
              ? _view(session)
              : null,
        ),
        onClosed: () => _comeBack(tab),
      ),
    );
    if (window == null || window.isClosed) {
      setState(() => _moving.remove(tab));
      if (window == null) {
        widget.notices.show('This system gives the app no other window');
      }
      return;
    }
    _windows[tab] = window;
    _settle(tab);
  }

  /// The window of [tab] is closed.
  void _comeBack(String tab) {
    if (!mounted || _windows.remove(tab) == null) return;
    setState(() => _moving.add(tab));
    _settle(tab);
  }

  /// Shows [tab] in its new place, once the old one has let go of it.
  void _settle(String tab) {
    WidgetsBinding.instance
      ..addPostFrameCallback((_) {
        if (!mounted) return;
        setState(() => _moving.remove(tab));
        WidgetsBinding.instance.addPostFrameCallback((_) {
          for (final each in _sessions.all) {
            if (mounted && each.tab == tab) each.focus.requestFocus();
          }
        });
      })
      ..scheduleFrame();
  }

  ShellTab _tabOf(Session session) => ShellTab(
    id: session.tab,
    label: session.title,
    icon: switch (session) {
      TerminalSession() => Icons.terminal,
      DesktopSession() => Icons.desktop_windows_outlined,
    },
    mark: switch (session.stage) {
      Stage.opening => const TabMark(label: 'opening'),
      // One that is open can still ask, such as for the password of a vault.
      Stage.asking || Stage.open when session.question != null => TabMark(
        label: 'waits for an answer',
        color: LookTokens.of(context).warning,
        icon: Icons.help_outline,
        urgency: 2,
      ),
      Stage.open when session.isInTheClear => TabMark(
        label: 'not encrypted',
        color: LookTokens.of(context).warning,
        icon: Icons.no_encryption_outlined,
      ),
      Stage.asking || Stage.open => null,
      Stage.over => TabMark(
        label: 'ended',
        color: LookTokens.of(context).muted,
        icon: Icons.link_off,
        urgency: 1,
      ),
    },
  );

  Widget _view(Session session) {
    session.onCopied = (clip) => unawaited(_takeClipboard(session, clip));
    session.onClipboardChanged = () => _link.changedThere(session);
    session.onBell = () => unawaited(SystemSound.play(SystemSoundType.alert));
    session.onNotice = (words) {
      if (_frame.frame != null && mounted) {
        widget.notices.show('${session.title}: $words');
      }
    };
    return SessionView(
      key: _places.putIfAbsent(session.tab, GlobalKey.new),
      session: session,
      onVaults: () {
        _showVaults();
        if (_isAway(session)) unawaited(_window?.raise());
      },
      shelf: _sessions.shelf,
      client: _sessions.core.clientId,
      fit: _fits[session.tab] ?? DesktopFit.whole,
      fillsRoom: _fills.contains(session.tab),
      takesSystemKeys: _takesKeys(session),
      // The app's own keys work in its main window.
      isShortcut: (event) => !_isAway(session) && _bound.specOf(event) != null,
      onClose: () => _part(session),
    );
  }

  /// The tools of [session], in the main window or in one of its own, whose [full] screen it is then.
  List<Widget> _tools(
    Session session, {
    bool window = false,
    WindowFullscreen? full,
  }) {
    final fit = _fits[session.tab] ?? DesktopFit.whole;
    return [
      if (session.stage == Stage.open)
        ToolButton(
          icon: session.takesInput
              ? Icons.visibility_outlined
              : Icons.edit_off_outlined,
          tooltip: !session.controls
              ? 'View only: the other machine takes no input from here'
              : session.viewOnly
              ? 'View only: nothing you type or click is sent. Click to use it again'
              : 'Only watch: send nothing that is typed or clicked',
          selected: !session.takesInput,
          onPressed: session.controls
              ? () => session.watch(!session.viewOnly)
              : null,
        ),
      if (session is TerminalSession &&
          session.stage == Stage.open &&
          session.breaks)
        ToolButton(
          icon: Icons.electrical_services,
          tooltip: 'Send a Break',
          onPressed: session.viewOnly ? null : session.sendBreak,
        ),
      if (session is DesktopSession && session.stage == Stage.open) ...[
        if (session.locks?.caps ?? false)
          const ToolButton(
            icon: Icons.keyboard_capslock,
            tooltip: 'Caps Lock is on there',
            onPressed: null,
          ),
        if (session.locks?.scroll ?? false)
          const ToolButton(
            icon: Icons.swap_vert,
            tooltip: 'Scroll Lock is on there',
            onPressed: null,
          ),
        // The number pad then moves the cursor there and types digits here.
        if (session.locks?.num == false &&
            HardwareKeyboard.instance.lockModesEnabled.contains(
              KeyboardLockMode.numLock,
            ))
          const ToolButton(
            icon: Icons.dialpad,
            tooltip: 'Num Lock is off there',
            onPressed: null,
          ),
        if (session.hasSound)
          ToolButton(
            icon: session.plays ? Icons.volume_up : Icons.volume_off,
            tooltip: session.plays ? 'Mute its sound' : 'Play its sound here',
            selected: session.plays,
            onPressed: () => session.playSound(!session.plays),
          ),
        if (session.clipboard) ...[
          if (clipboardWatch.available && session.takesInput)
            ToolButton(
              icon: Icons.sync_alt,
              tooltip: _link.holds(session)
                  ? 'Keep the clipboards apart'
                  : 'Share one clipboard with it',
              selected: _link.holds(session),
              onPressed: () => setState(() => _link.toggle(session)),
            ),
          ToolButton(
            icon: Icons.content_paste_go,
            tooltip: "Put this machine's clipboard there",
            onPressed: session.viewOnly
                ? null
                : () => unawaited(_giveClipboard(session)),
          ),
          ToolButton(
            icon: Icons.content_copy,
            tooltip: 'Copy what is on its clipboard',
            onPressed: session.askClipboard,
          ),
        ],
        if (session.takesInput && systemKeys.value != SystemKeys.unavailable)
          ToolButton(
            icon: Icons.keyboard_command_key,
            tooltip: systemKeys.value == SystemKeys.held
                ? "Keep this system's keys here (Ctrl+Alt+Shift+Escape)"
                : "Send this system's keys there, like Alt+Tab",
            selected: systemKeys.value == SystemKeys.held,
            onPressed: () => _switchKeys(session),
          ),
        if (session.takesInput && drawsKeyboard)
          ToolButton(
            icon: Icons.keyboard_alt_outlined,
            tooltip: "Bring up this device's keyboard",
            onPressed: () {
              session.focus.requestFocus();
              session.keyboard.raise();
            },
          ),
        if (session.takesInput)
          ToolMenu(
            icon: Icons.keyboard_outlined,
            tooltip: 'Send it keys, like Ctrl+Alt+Delete',
            keys: _shortcuts.keys('keys'),
            items: () => [
              for (final keys in sentKeys)
                ShellMenuItem(
                  label: keys.name,
                  keys: keys == secureKeys ? _shortcuts.keys('secure') : null,
                  onPressed: () => sendKeys(session, keys),
                ),
              const ShellMenuItem.divider(),
              for (final MapEntry(key: name, value: keysym) in heldKeys.entries)
                ShellMenuItem(
                  label: 'Hold $name for the next key',
                  checked: session.held.contains(keysym),
                  onPressed: () => session.hold(keysym),
                ),
            ],
          ),
        ToolButton(
          icon: Icons.crop_free,
          tooltip: 'Pixel on pixel',
          selected: fit == DesktopFit.pixels,
          onPressed: () => setState(
            () => _fits[session.tab] = fit == DesktopFit.pixels
                ? DesktopFit.whole
                : DesktopFit.pixels,
          ),
        ),
        if (session.resizes)
          ToolButton(
            icon: Icons.fit_screen_outlined,
            tooltip: _fills.contains(session.tab)
                ? 'Leave its screen the size it has'
                : 'Make its screen as large as this window',
            selected: _fills.contains(session.tab),
            onPressed: () => setState(() {
              if (!_fills.remove(session.tab)) _fills.add(session.tab);
            }),
          ),
        ToolButton(
          icon: Icons.refresh,
          tooltip: 'Draw it again',
          onPressed: session.refresh,
        ),
      ],
      if (!session.isKept && session.wasOpen && _sessions.shelf.keeps)
        Builder(
          builder: (context) => ToolButton(
            icon: Icons.bookmark_add_outlined,
            tooltip: 'Keep this connection',
            onPressed: () => unawaited(_keepSession(context, session)),
          ),
        ),
      if (window)
        ToolButton(
          icon: Icons.tab,
          tooltip: 'Bring it back as a tab',
          onPressed: _windows[session.tab]?.close,
        )
      else if (AppWindows.maybeOf(context)?.available ?? false)
        ToolButton(
          icon: Icons.open_in_new,
          tooltip: 'Move it to a window of its own',
          onPressed: () {
            if (_full?.value ?? false) _full!.request(false);
            _moveOut(session);
          },
        ),
      if (window ? full : _full case final full?)
        ToolButton(
          icon: full.value ? Icons.fullscreen_exit : Icons.fullscreen,
          tooltip: full.value ? 'Return to the window' : 'Fill the screen',
          keys: window ? null : _shortcuts.keys('full'),
          onPressed: () => full.request(!full.value),
        ),
    ];
  }

  void _switchKeys(Session session) {
    final has = systemKeys.value == SystemKeys.held;
    setState(() => _keys[session.tab] = !has);
    // Keys the person took back go to the screen again only once the keyboard comes back to it, so it leaves first.
    session.focus.unfocus();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _sessions.shown == session) session.focus.requestFocus();
    });
  }

  Future<void> _giveClipboard(DesktopSession session) async {
    final answer = await readClipboard(
      context,
      kinds: clipKinds,
      alsoPrivate: true,
    );
    switch (answer) {
      case ClipboardRead(:final contents) when contents.kinds.isNotEmpty:
        session.giveClipboard(contents);
      case ClipboardRead() || ClipboardIsPrivate():
        widget.notices.show(
          'This machine has nothing to give from its clipboard',
        );
      case ClipboardRefused() || ClipboardUnanswered():
        widget.notices.show('This machine did not give its clipboard');
    }
  }

  Future<void> _takeClipboard(
    Session session,
    NewsEventsItemCopiedClip clip,
  ) async {
    if (!mounted || _link.takes(session, clip)) return;
    if (clip.isEmpty) {
      widget.notices.show(
        '${session.title}: its clipboard has nothing to paste here',
      );
      return;
    }
    final copied = await copyClip(context, clip);
    if (!mounted) return;
    switch (copied) {
      case ClipboardWritten():
        widget.notices.show('Copied from ${session.title}');
      case ClipboardWriteRefused():
        widget.notices.show(
          '${session.title}: this machine did not take what was copied',
          action: NoticeAction(
            label: 'Copy',
            onPressed: () => unawaited(_takeClipboard(session, clip)),
          ),
        );
      case ClipboardWriteUnavailable():
        widget.notices.show(
          '${session.title}: this machine did not take what was copied',
        );
    }
  }

  Future<bool> _askToClose(BuildContext context) async {
    final open = _sessions.all.where((each) => each.stage != Stage.over).length;
    return await showShellDialog<bool>(
          context,
          builder: (context) => ShellDialog(
            title: 'Close Bohío?',
            body: Text(
              open == 1
                  ? 'One session is open and ends with it.'
                  : '$open sessions are open and end with it.',
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.of(context).pop(false),
                child: const Text('Stay'),
              ),
              FilledButton(
                onPressed: () => Navigator.of(context).pop(true),
                child: const Text('Close'),
              ),
            ],
          ),
        ) ??
        false;
  }
}
