import 'dart:io';

import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'bohio_ui.dart';
import 'core/native_core.dart';
import 'look.dart';
import 'sessions/sessions.dart';
import 'sessions/system_terminal.dart';
import 'start.dart';

/// Starts the app on a system of its own, with the core in its native file.
Future<void> launch(List<String> arguments) async {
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
  final phone = Platform.isAndroid || Platform.isIOS;
  final sessions = Sessions(
    core,
    ownTerminal: phone ? null : SystemTerminal(config: config),
  );
  // What is kept is drawn in the first frame.
  await sessions.shelf.ready;
  await openAsked(sessions, arguments);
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
