// The core of another program, called over guatiao's link as a page calls it: nothing native in this one.
import 'dart:convert';
import 'dart:io';

import 'package:bohio_app/src/core/kinds_remote.g.dart';
import 'package:bohio_app/src/core/news.g.dart';
import 'package:bohio_app/src/core/open.g.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:guatiao/remote.dart';

void main() {
  test(
    'a terminal of a node opens over a link and says what it prints',
    () async {
      // A node and a served core beside it, until its input is closed.
      final helper = await Process.start('cargo', [
        'run',
        '-q',
        '-p',
        'bohio-app-cli',
        '--example',
        'link_node',
      ], workingDirectory: '..');
      addTearDown(() async {
        await helper.stdin.close();
        await helper.exitCode;
      });
      helper.stderr.listen(stderr.add);
      final said = await helper.stdout
          .transform(utf8.decoder)
          .transform(const LineSplitter())
          .first;
      final [url, key, address, node] = said.split(' ');

      final link = await RemoteLink.connect(
        Uri.parse(url),
        security: RemoteSecurity.none,
        key: utf8.encode(key),
      );
      addTearDown(link.close);
      final library = (await link.list()).libraries.single;
      await link.open(library);
      final core = BohioAppCoreClient.of(library.providers.single)!;

      final id = await core.open(
        Open(
          address: address,
          node: node,
          surface: OpenSurfaceTerminal(
            shell: Platform.isWindows ? 'cmd' : 'sh',
          ),
        ).toDart(),
      );
      final typed = Platform.isWindows
          ? 'set /a 40000+2345\r'
          : 'echo \$((40000+2345))\r';
      final printed = StringBuffer();
      BohioAppSessionClient? session;
      while (!printed.toString().contains('42345')) {
        for (final event in News.fromDart(await core.news(100)).events) {
          switch (event) {
            case NewsEventsItemOpened():
              session = await core.session(id);
              await session.write(utf8.encode(typed));
            case NewsEventsItemOutput(:final data):
              printed.write(latin1.decode(data));
              await session?.outputRead(data.length);
            case NewsEventsItemEnded(:final words):
              fail('the session ended: $words');
            default:
          }
        }
      }
      await session!.end();
      session.release();
    },
    // The helper is built here when it is not yet.
    timeout: const Timeout(Duration(minutes: 20)),
  );
}
