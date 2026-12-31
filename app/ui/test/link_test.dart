// The core of another program, reached over guatiao's link as a page reaches it: nothing native in this one.
// The helper is built by the first run when it is not yet.
@Timeout(Duration(minutes: 20))
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:bohio_app/src/collection/shelf.dart';
import 'package:bohio_app/src/core/core.dart';
import 'package:bohio_app/src/core/remote_core.dart';
import 'package:bohio_app/src/page.dart';
import 'package:bohio_app/src/sessions/session.dart';
import 'package:bohio_app/src/sessions/sessions.dart';
import 'package:caney/caney.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException, Unsupported;
import 'package:material_ui/material_ui.dart' show MaterialBanner;

import 'core_tests.dart';

/// A node and a served core beside it, which keeps its own in a folder, until its input is closed.
class Helper {
  Helper._(this._process, this.url, this.key, this.address, this.node);

  static Future<Helper> start(Directory folder) async {
    final process = await Process.start('cargo', [
      'run',
      '-q',
      '-p',
      'bohio-app-cli',
      '--example',
      'link_node',
      '--',
      folder.path,
    ], workingDirectory: '..');
    process.stderr.listen(stderr.add);
    final said = await process.stdout
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .first;
    final [url, key, address, node] = said.split(' ');
    return Helper._(process, Uri.parse(url), key, address, node);
  }

  final Process _process;
  final Uri url;
  final String key;
  final String address;
  final String node;

  /// A terminal of the node.
  Open get terminal => Open(
    address: address,
    node: node,
    surface: OpenSurfaceTerminal(shell: Platform.isWindows ? 'cmd' : 'sh'),
  );

  Future<void> stop() async {
    await _process.stdin.close();
    await _process.exitCode;
  }
}

/// Passes TCP on to [port], so that a link through it can be cut. The request names that port, since a page's server answers
/// for its own address only.
class Wire {
  Wire._(this._server, this._port) {
    _server.listen((near) async {
      final far = await Socket.connect(InternetAddress.loopbackIPv4, _port);
      _open.addAll([near, far]);
      for (final (from, to) in [(near, far), (far, near)]) {
        var first = from == near;
        from.listen(
          (bytes) {
            to.add(
              first
                  ? latin1.encode(
                      latin1
                          .decode(bytes)
                          .replaceFirst(':${_server.port}', ':$_port'),
                    )
                  : bytes,
            );
            first = false;
          },
          onDone: to.destroy,
          onError: (_) => to.destroy(),
        );
        unawaited(to.done.then((_) {}, onError: (_) {}));
      }
    });
  }

  static Future<Wire> to(int port) async =>
      Wire._(await ServerSocket.bind(InternetAddress.loopbackIPv4, 0), port);

  final ServerSocket _server;
  final int _port;
  final _open = <Socket>[];

  Uri get url => Uri.parse('ws://127.0.0.1:${_server.port}/link');

  void cut() {
    for (final each in _open) {
      each.destroy();
    }
    _open.clear();
  }

  Future<void> close() async {
    cut();
    await _server.close();
  }
}

/// What a terminal prints for what is typed here, and no echo of it holds.
final typed = Platform.isWindows
    ? 'set /a 40000+2345\r'
    : 'echo \$((40000+2345))\r';

Future<void> until(bool Function() done) async {
  for (var turn = 0; !done(); turn++) {
    expect(turn, lessThan(3000), reason: 'it never came');
    await Future<void>.delayed(const Duration(milliseconds: 10));
  }
}

void main() {
  late Directory folder;
  Helper? helper;

  setUp(() => folder = Directory.systemTemp.createTempSync('bohio-app'));
  tearDown(() async {
    await helper?.stop();
    helper = null;
    folder.deleteSync(recursive: true);
  });

  /// A core of its own over a link, as a page that is opened has.
  Future<RemoteCore> linked(Directory folder, {Uri? through}) async {
    final served = helper ??= await Helper.start(folder);
    final core = RemoteCore(through ?? served.url, served.key);
    await core.connect();
    addTearDown(core.close);
    return core;
  }

  coreTests(linked, () => folder);

  /// Opens a terminal of the node in [sessions] and waits until it is open.
  Future<TerminalSession> opened(Sessions sessions) async {
    final session = sessions.open(helper!.terminal) as TerminalSession;
    await until(() => session.stage != Stage.opening);
    expect(session.stage, Stage.open, reason: session.end?.words);
    return session;
  }

  Future<void> prints(Core core, TerminalSession session) async {
    final there = await core.session(session.id!);
    await there!.write(utf8.encode(typed));
    await until(() => session.screen.text().contains('42345'));
  }

  test('a terminal of a node opens and says what it prints', () async {
    final core = await linked(folder);
    final sessions = Sessions(core);
    addTearDown(sessions.dispose);
    await prints(core, await opened(sessions));
  });

  test(
    'a lost link ends what was open, and another brings a new core',
    () async {
      final served = helper = await Helper.start(folder);
      final wire = await Wire.to(served.url.port);
      addTearDown(wire.close);
      final core = await linked(folder, through: wire.url);
      final sessions = Sessions(core);
      addTearDown(sessions.dispose);
      await sessions.shelf.ready;
      await sessions.shelf.save(const Folder(id: 'lab', name: 'Lab'));
      final session = await opened(sessions);

      wire.cut();
      await until(() => session.stage == Stage.over);
      expect(session.end!.ending, NewsEventsItemEndedEnding.lost);
      expect(session.end!.words, 'Bohío itself can no longer be reached.');
      expect(core.lost.value, isNotNull);
      await expectLater(
        core.open(served.terminal),
        throwsA(isA<GuatiaoException>()),
      );

      await core.connect();
      expect(core.lost.value, isNull);
      await sessions.shelf.reopen();
      expect(sessions.shelf['lab']!.name, 'Lab');
      await session.start();
      await until(() => session.stage == Stage.open);
      await prints(core, session);
    },
  );

  test('a key that is not the other side\'s is refused', () async {
    final served = helper = await Helper.start(folder);
    await expectLater(
      RemoteCore(served.url, 'not-the-key').connect(),
      throwsA(isA<GuatiaoException>()),
    );
  });

  test('what a page has not is refused in words', () async {
    final core = await linked(folder);
    expect((core.serves, core.readsFiles), (false, false));
    await expectLater(
      core.serve(['tcp://127.0.0.1:0']),
      throwsA(isA<Unsupported>()),
    );
    final collection = await core.collection();
    await expectLater(collection.look(null), throwsA(isA<Unsupported>()));
  });

  test('one page sees what another changed', () async {
    final one = Shelf(await linked(folder));
    final other = Shelf(await linked(folder));
    await one.ready;
    await other.ready;
    await one.save(const Folder(id: 'lab', name: 'Lab'));
    expect(other['lab'], isNull);
    await other.look();
    expect(other['lab']!.name, 'Lab');
  });

  test('the address of a page names the link and the key', () {
    expect(coreAt(Uri.parse('http://127.0.0.1:8390/')), isNull);
    expect(coreAt(Uri.parse('http://127.0.0.1:8390/#/')), isNull);
    expect(
      coreAt(Uri.parse('http://127.0.0.1:8390/#abc'))!.url,
      Uri.parse('ws://127.0.0.1:8390/link'),
    );
    expect(
      coreAt(Uri.parse('https://there/app/#abc'))!.url,
      Uri.parse('wss://there:443/link'),
    );
  });

  /// The page's window in the test, whose link does its work in real time.
  Future<void> show(WidgetTester tester, RemoteCore? core) async {
    tester.view
      ..physicalSize = const Size(1300, 800)
      ..devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      WindowsHost.wrap(PageApp(core: core), windows: InlineWindows()),
    );
  }

  Future<void> drawn(WidgetTester tester, Finder finder) async {
    for (var turn = 0; finder.evaluate().isEmpty; turn++) {
      expect(turn, lessThan(1000), reason: 'it was never drawn');
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
      await tester.pump(const Duration(milliseconds: 10));
    }
  }

  testWidgets('a page without a key says so', (tester) async {
    await show(tester, null);
    expect(find.text('This page has no key'), findsOne);
  });

  testWidgets('a page says when its link cannot be made, and when it breaks', (
    tester,
  ) async {
    // The test binding answers every request itself.
    HttpOverrides.global = null;
    late Wire wire;
    late RemoteCore core;
    await tester.runAsync(() async {
      final served = helper = await Helper.start(folder);
      wire = await Wire.to(served.url.port);
      core = RemoteCore(wire.url, served.key);
      final nowhere = await Wire.to(served.url.port);
      final closed = nowhere.url;
      await nowhere.close();
      await show(tester, RemoteCore(closed, served.key));
    });
    await drawn(tester, find.text('Bohío could not be reached'));
    expect(find.text('Try again'), findsOne);
    await tester.pumpWidget(const SizedBox());

    await show(tester, core);
    await drawn(tester, find.text('Nothing kept yet'));
    wire.cut();
    await drawn(tester, find.text('Connect again'));
    await tester.tap(find.text('Connect again'));
    for (
      var turn = 0;
      find.byType(MaterialBanner).evaluate().isNotEmpty;
      turn++
    ) {
      expect(turn, lessThan(1000), reason: 'the link never came back');
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
      await tester.pump(const Duration(milliseconds: 10));
    }
    await drawn(tester, find.text('Nothing kept yet'));
    await tester.pumpWidget(const SizedBox());
    await tester.runAsync(wire.close);
    // The closing of a socket gives the other side some seconds.
    await tester.pump(const Duration(seconds: 10));
  });
}
