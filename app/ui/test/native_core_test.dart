// The app's own native file, reached as the app reaches it.
import 'dart:io';

import 'package:bohio_app/src/collection/findings.dart';
import 'package:bohio_app/src/collection/shelf.dart';
import 'package:bohio_app/src/core/core.dart';
import 'package:bohio_app/src/core/native_core.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import 'core_tests.dart';

void main() {
  late Directory folder;

  setUp(() => folder = Directory.systemTemp.createTempSync('bohio-app'));
  tearDown(() => folder.deleteSync(recursive: true));

  coreTests(
    (folder) => NativeCore.start(
      '${folder.path}/client.key',
      collection: '${folder.path}/collection.sqlite3',
      config: '${folder.path}/bohio-app.cfg',
      vaults: true,
    ),
    () => folder,
  );

  test('other apps are served, and what is shared with them is kept', () async {
    File('${folder.path}/bohio-app.cfg').writeAsStringSync('');
    Future<NativeCore> start() => NativeCore.start(
      '${folder.path}/client.key',
      collection: '${folder.path}/collection.sqlite3',
      config: '${folder.path}/bohio-app.cfg',
    );
    var core = await start();
    var shelf = Shelf(core);
    final served = await core.serve(['tcp://127.0.0.1:0']);
    expect(served.id, core.clientId);
    expect(Uri.parse(served.endpoints.single).port, isNot(0));
    await expectLater(
      core.serve(['nowhere']),
      throwsA(isA<GuatiaoException>()),
    );
    await core.stopServing();

    await shelf.ready;
    await shelf.save(const Folder(id: 'lab', name: 'Lab'));
    await shelf.chooseAll({
      'share_at': ['tcp://127.0.0.1:0'],
    });
    await shelf.letIn(Guest(id: 'one', name: 'Helper', at: DateTime.utc(2026)));
    await shelf.share(
      const Share(id: 's', guest: 'one', record: 'lab', rights: ['viewer']),
    );
    await expectLater(
      shelf.share(const Share(id: 't', guest: 'one', rights: ['fly'])),
      throwsA(isA<GuatiaoException>()),
    );
    await core.close();

    core = await start();
    addTearDown(core.close);
    shelf = Shelf(core);
    await shelf.ready;
    expect(shelf.choices.shareAt, ['tcp://127.0.0.1:0']);
    final shared = shelf.shared();
    expect(shared.guests.single.name, 'Helper');
    expect(shared.shares.single.rights, ['viewer']);
    await shelf.unshare('s');
    await shelf.turnAway('one');
    expect(shelf.shared().guests, isEmpty);
  });

  test(
    "another tool's file is looked at, and what is chosen is kept",
    () async {
      final file = File('${folder.path}/confCons.xml')
        ..writeAsStringSync('''
<Connections>
<Node Name="lab" Type="Container" Username="root">
<Node Name="switch" Type="Connection" Hostname="switch.lan" Protocol="Telnet" Port="23" />
<Node Name="web" Type="Connection" Hostname="web.lan" Protocol="SSH2" InheritUsername="true" Password="c2VjcmV0" />
</Node>
</Connections>
''');
      File('${folder.path}/bohio-app.cfg').writeAsStringSync('');
      final core = await NativeCore.start(
        '${folder.path}/client.key',
        collection: '${folder.path}/collection.sqlite3',
        config: '${folder.path}/bohio-app.cfg',
      );
      final shelf = Shelf(core);
      await shelf.ready;
      final found = await shelf.found(file.path);
      expect(shelf.all, isEmpty);
      expect(found.leftovers.single.field, 'Password');
      final findings = Findings(shelf, [found]);
      final web = findings.connections.last;
      expect(web.tags, ['imported']);
      await shelf.take(findings.chosen({web.id}));
      final lab = shelf.inside(null).single;
      expect(lab.name, 'lab');
      expect(shelf.inside(lab.id).single.name, 'web');
      expect((await shelf.resolve(web)).username!.value, 'root');
      // Looked at again, it is known, and so is its folder.
      final again = Findings(shelf, [await shelf.found(file.path)]);
      expect(again.kept, hasLength(1));
      expect(again.chosen({again.connections.first.id}).single.parent, lab.id);
      await expectLater(
        shelf.found('${folder.path}/bohio-app.cfg'),
        throwsA(isA<GuatiaoException>()),
      );
      await core.close();
    },
  );
}
