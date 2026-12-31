import 'dart:async';
import 'dart:io';

import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'src/collection/shelf.dart';
import 'src/core/core.dart';
import 'src/look.dart';
import 'src/screens/home.dart';
import 'src/screens/record_actions.dart';
import 'src/sessions/sessions.dart';
import 'src/start.dart';

Future<void> main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  final (folder, config) = await _places(configOf(arguments));
  // One window for one folder and settings. Where the first cannot be reached, this one opens beside it and does without what only one may have.
  final claim = await OneApp.claim(
    app: 'dev.boriken.bohio',
    key: [folder, ?config].join('\n'),
    args: arguments,
  );
  if (claim is OneAppHandedOver) exit(0);
  final core = await NativeCore.start(
    '$folder/client.key',
    collection: '$folder/collection.sqlite3',
    config: config,
    vaults: true,
  );
  final sessions = Sessions(core);
  if (requestOf(arguments) case final request?) sessions.open(request);
  final phone = Platform.isAndroid || Platform.isIOS;
  final links = phone ? SystemLinks() : null;
  final notifier = phone ? null : AppNotifier(appName: brand.name);
  WindowsHost.run(
    BohioUi(
      sessions: sessions,
      layout: fileLayoutStore('$folder/layout.json'),
      television: arguments.contains('--television'),
      notifier: notifier,
      starts: claim is OneAppFirst ? claim.starts : null,
      links: links,
    ),
    mainWindow: phone
        ? null
        : MainWindow(
            size: const Size(1200, 800),
            title: brand.name,
            // A notice that is left would open nothing.
            lastWork: () async => notifier?.dispose(),
          ),
    places: phone ? null : WindowPlaces(fileLayoutStore('$folder/window.json')),
  );
}

/// The folder the app keeps what is its own in, and the `bohio-app.cfg` it reads in place of the system's and the
/// user's.
///
/// `BOHIO_APP_HOME` names the folder, and then nothing outside of it is read. `--config`, else `BOHIO_APP_CONFIG`, names the
/// `bohio-app.cfg`.
Future<(String, String?)> _places(String? named) async {
  String? said(String name) => switch (Platform.environment[name]) {
    null || '' => null,
    final text => text,
  };
  final home = said('BOHIO_APP_HOME');
  final folder =
      await (home == null
              ? await getApplicationSupportDirectory()
              : Directory(home))
          .create(recursive: true);
  var config = named == null
      ? said('BOHIO_APP_CONFIG')
      : File(named).absolute.path;
  if (config == null && home != null) {
    final own = File('${folder.path}/bohio-app.cfg');
    if (!own.existsSync()) {
      own.writeAsStringSync("# collection = 'collection.sqlite3'\n");
    }
    config = own.path;
  }
  return (folder.path, config);
}

class BohioUi extends StatefulWidget {
  const BohioUi({
    super.key,
    required this.sessions,
    this.layout,
    this.television = false,
    this.notifier,
    this.starts,
    this.links,
  });

  final Sessions sessions;

  /// Where the arrangement of the window is kept; for as long as the app runs when absent.
  final LayoutStore? layout;

  /// Seen from across a room and steered with a remote. It is dark there until the person says otherwise: a television
  /// says that it is light whatever its person likes.
  final bool television;

  /// What tells the person of something while they do not look at the window.
  final AppNotifier? notifier;

  /// The later starts of the app.
  final Stream<SecondStart>? starts;

  /// The addresses that other apps ask to open.
  final SystemLinks? links;

  @override
  State<BohioUi> createState() => _BohioUiState();
}

class _BohioUiState extends State<BohioUi> {
  late final _layout = ShellLayout(store: widget.layout ?? MemoryLayoutStore());
  final _notices = ShellNotices();
  late final _appearance = Appearance(
    looks: looks,
    brand: brand,
    words: pack,
    choice: appearanceIn(_shelf.choices),
    onChanged: _keep,
    defaultMode: widget.television ? ThemeMode.dark : ThemeMode.system,
  );

  Shelf get _shelf => widget.sessions.shelf;

  @override
  void initState() {
    super.initState();
    _shelf.addListener(_follow);
    // What the app was started to open is shown, whatever page was left open the last time.
    if (widget.sessions.shown != null) _layout.select('sessions');
    unawaited(_layout.load());
  }

  /// Another program may have chosen something else.
  void _follow() {
    final kept = appearanceIn(_shelf.choices);
    if (_appearance.choice != kept) _appearance.choice = kept;
  }

  void _keep(AppearanceChoice choice) {
    // With nowhere to keep it, it holds for as long as the app runs.
    if (_shelf.why != null) return;
    final chosen = {
      for (final MapEntry(:key, :value) in choice.toMap().entries)
        key: value.isEmpty ? null : value,
    };
    if (!tryFor(_notices, () => _shelf.chooseAll(chosen))) _follow();
  }

  @override
  void dispose() {
    _shelf.removeListener(_follow);
    _appearance.dispose();
    _notices.dispose();
    _layout.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AppearanceBuilder(
    appearance: _appearance,
    builder: (context, look) => MaterialApp(
      title: brand.name,
      debugShowCheckedModeBanner: false,
      theme: look.theme,
      darkTheme: look.darkTheme,
      highContrastTheme: look.highContrastTheme,
      highContrastDarkTheme: look.highContrastDarkTheme,
      themeMode: look.themeMode,
      locale: look.locale,
      supportedLocales: look.supportedLocales,
      localizationsDelegates: look.localizationsDelegates,
      builder: (context, child) => widget.television
          ? ShellReachScope(
              reach: const ShellReach.television(),
              child: look.builder(context, child),
            )
          : look.builder(context, child),
      home: Home(
        sessions: widget.sessions,
        layout: _layout,
        appearance: _appearance,
        notices: _notices,
        notifier: widget.notifier,
        starts: widget.starts,
        links: widget.links,
      ),
    ),
  );
}
