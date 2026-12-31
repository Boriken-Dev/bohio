import 'dart:js_interop';

import 'package:caney/caney.dart';
import 'package:flutter/widgets.dart';
import 'package:guatiao/guatiao.dart' show loadModule;
import 'package:web/web.dart' as web;

import 'core/sound_web.dart';
import 'page.dart';

/// Starts the app in a page, with the core over the link that its address names.
Future<void> launch(List<String> arguments) async {
  final address = Uri.base;
  // Read, and at once out of the address bar and this page's history: it holds the key.
  final location = web.window.location;
  web.window.history.replaceState(
    null,
    '',
    '${location.pathname}${location.search}',
  );
  // An address pasted over this one changes only what is behind `#`, which loads nothing by itself. This is added before
  // the engine listens, which would take the key for the name of a route.
  web.window.addEventListener(
    'popstate',
    (web.Event event) {
      if (coreAt(Uri.base) == null) return;
      event.stopImmediatePropagation();
      location.reload();
    }.toJS,
  );
  WidgetsFlutterBinding.ensureInitialized();
  WindowsHost.run(
    PageApp(
      core: coreAt(address, sound: WebSound()),
      // What values and forms are made of in a browser; `dart run guatiao_intake:web` writes it.
      prepare: () => loadModule(Uri.parse('guatiao_intake.wasm')),
      layout: browserLayoutStore('bohio.layout'),
    ),
  );
}
