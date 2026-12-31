import 'dart:io';

import 'package:bohio_app/src/sessions/system_terminal.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late Directory folder;
  late List<List<String>> tried;
  setUp(() {
    folder = Directory.systemTemp.createTempSync('bohio-app-test-');
    tried = [];
  });
  tearDown(() => folder.deleteSync(recursive: true));

  SystemTerminal terminal(
    String system, {
    Set<String> installed = const {},
    Map<String, String> environment = const {},
    String? config,
  }) => SystemTerminal(
    system: system,
    environment: environment,
    beside: folder.path,
    config: config,
    starts: (program, arguments) async {
      tried.add([program, ...arguments]);
      if (!installed.contains(program)) {
        throw ProcessException(program, arguments);
      }
    },
  );

  test('Windows Terminal is given the words, else a console', () async {
    final cli = File('${folder.path}\\bohio-app-cli.exe');
    if (!Platform.isWindows) return;
    cli.createSync();
    final command = [cli.path, 'connect', '--terminal', '--id', 'c'];
    expect(await terminal('windows', installed: {'wt.exe'}).open('c'), isNull);
    expect(tried, [
      ['wt.exe', ...command],
    ]);
    tried.clear();
    final console = terminal('windows', installed: {'conhost.exe'});
    expect(await console.open('c'), isNull);
    expect(tried.last, ['conhost.exe', ...command]);
  });

  test(
    'a Unix desktop gives the chosen terminal first, each in its way',
    () async {
      final cli = '${folder.path}/bohio-app-cli';
      File(cli).createSync();
      final command = [
        cli,
        '--config',
        '/etc/a b.cfg',
        'connect',
        '--terminal',
        '--id',
        'c',
      ];
      final own = terminal(
        'linux',
        installed: {'konsole'},
        environment: {'TERMINAL': '/opt/kitty'},
        config: '/etc/a b.cfg',
      );
      expect(await own.open('c'), isNull);
      expect(tried.first, ['/opt/kitty', ...command]);
      expect(tried[2], ['gnome-terminal', '--', ...command]);
      expect(tried.last, ['konsole', '-e', ...command]);
      expect(
        await terminal('linux').open('c'),
        contains('No terminal program was found'),
      );
    },
  );

  test('without the command line it says where that was looked for', () async {
    final why = await terminal('linux', installed: {'xterm'}).open('c');
    expect(why, contains(folder.path));
    expect(tried, isEmpty);
  });
}
