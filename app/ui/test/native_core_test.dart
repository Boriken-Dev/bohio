// The app's own native file, reached as the app reaches it.
import 'dart:io';

import 'package:bohio_app/src/collection/findings.dart';
import 'package:bohio_app/src/collection/shelf.dart';
import 'package:bohio_app/src/collection/vault_uses.dart';
import 'package:bohio_app/src/core/core.dart';
import 'package:bohio_app/src/sessions/reaches.dart';
import 'package:bohio_app/src/sessions/sessions.dart' show requestFor;
import 'package:flutter_test/flutter_test.dart';
import 'package:guatiao/guatiao.dart' show BadValue, GuatiaoException;

void main() {
  late Directory folder;

  setUp(() => folder = Directory.systemTemp.createTempSync('bohio-app'));
  tearDown(() => folder.deleteSync(recursive: true));

  test('what becomes of a session comes as news, and the id stays', () async {
    final key = '${folder.path}/client.key';
    // A port nothing listens on: taken and given back.
    final taken = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final port = taken.port;
    await taken.close();

    var core = await NativeCore.start(key);
    final client = core.clientId;
    final news = core.news.asBroadcastStream();
    final id = core.open(
      Open(address: '127.0.0.1:$port', surface: const OpenSurfaceTerminal()),
    );
    final event = await news.first.timeout(const Duration(seconds: 30));
    expect(event, isA<NewsEventsItemEnded>());
    final ended = event as NewsEventsItemEnded;
    expect(ended.session.toInt(), id);
    expect(ended.ending, NewsEventsItemEndedEnding.unreachable);
    expect(ended.words, isNotEmpty);
    expect(core.session(id), isNull);
    expect(
      await core.picture(
        id,
        const NewsEventsItemPictureChanged(x: 0, y: 0, width: 1, height: 1),
      ),
      isNull,
    );
    await core.close();

    core = await NativeCore.start(key);
    expect(core.clientId, client);
    await core.close();
  });

  test('what is kept is there the next time, and opens', () async {
    final home = folder.path;
    final config = '$home/bohio-app.cfg';
    File(config).writeAsStringSync('');
    Future<NativeCore> start() => NativeCore.start(
      '$home/client.key',
      collection: '$home/collection.sqlite3',
      config: config,
    );
    var core = await start();
    final shelf = Shelf(core);
    expect(shelf.why, isNull);
    const host = Host(id: 'h', name: 'Attic', address: '127.0.0.1');
    shelf.save(host);
    final made = core.connectionOf(
      const Open(address: 'there:1', surface: OpenSurfaceDesktop()),
    );
    expect((made.address, made.port), ('there', 1));
    shelf.save(
      made.changed({'name': 'Screen', 'address': null, 'parent': 'h'}),
    );
    final kept = shelf[made.id]! as Connection;
    final resolved = shelf.resolve(kept);
    expect(resolved.address!.value, '127.0.0.1');
    expect(resolved.address!.by.id, 'h');
    expect(
      requestFor(resolved, kept.name, core.spoken).surface,
      isA<OpenSurfaceDesktop>(),
    );

    final ended = core.news.firstWhere((each) => each is NewsEventsItemEnded);
    core.openSaved(kept.id);
    await ended.timeout(const Duration(seconds: 30));
    expect(shelf.history().single.outcome, 'unreachable');

    // Somebody else's change is refused until it is read, and then it is not.
    final other = Shelf(core)..save(host.changed({'name': 'Cellar'}));
    expect(other['h']!.name, 'Cellar');
    expect(
      () => shelf.save(host.changed({'name': 'Roof'})),
      throwsA(isA<GuatiaoException>()),
    );
    shelf
      ..look()
      ..save(shelf['h']!.changed({'name': 'Roof'}));
    await core.close();

    core = await start();
    final again = Shelf(core);
    expect(again.inside(null).single.name, 'Roof');
    expect(again.inside('h').single.name, 'Screen');
    again.remove(again['h']!, withContents: true);
    expect(again.all, isEmpty);
    await core.close();
  });

  test('whether a kept machine answers comes as news', () async {
    final there = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(there.close);
    File('${folder.path}/bohio-app.cfg').writeAsStringSync('');
    final core = await NativeCore.start(
      '${folder.path}/client.key',
      collection: '${folder.path}/collection.sqlite3',
      config: '${folder.path}/bohio-app.cfg',
    );
    addTearDown(core.close);
    Shelf(core).save(
      Connection(
        id: 'c',
        name: 'Shell',
        scheme: 'ssh',
        address: '127.0.0.1',
        port: there.port,
      ),
    );
    final number = core.check(['c']);
    final events = await core.news.take(2).toList();
    final checked = events.first as NewsEventsItemChecked;
    expect(checked.session.toInt(), number);
    expect((checked.id, checked.reach), ('c', Reach.answers));
    expect(
      (events.last as NewsEventsItemEnded).ending,
      NewsEventsItemEndedEnding.exited,
    );
  });

  test('other apps are served, and what is shared with them is kept', () async {
    File('${folder.path}/bohio-app.cfg').writeAsStringSync('');
    Future<NativeCore> start() => NativeCore.start(
      '${folder.path}/client.key',
      collection: '${folder.path}/collection.sqlite3',
      config: '${folder.path}/bohio-app.cfg',
    );
    var core = await start();
    var shelf = Shelf(core);
    final served = core.serve(['tcp://127.0.0.1:0']);
    expect(served.id, core.clientId);
    expect(Uri.parse(served.endpoints.single).port, isNot(0));
    expect(() => core.serve(['nowhere']), throwsA(isA<GuatiaoException>()));
    core.stopServing();

    shelf
      ..save(const Folder(id: 'lab', name: 'Lab'))
      ..chooseAll({
        'share_at': ['tcp://127.0.0.1:0'],
      })
      ..letIn(Guest(id: 'one', name: 'Helper', at: DateTime.utc(2026)))
      ..share(
        const Share(id: 's', guest: 'one', record: 'lab', rights: ['viewer']),
      );
    expect(
      () => shelf.share(const Share(id: 't', guest: 'one', rights: ['fly'])),
      throwsA(isA<GuatiaoException>()),
    );
    await core.close();

    core = await start();
    addTearDown(core.close);
    shelf = Shelf(core);
    expect(shelf.choices.shareAt, ['tcp://127.0.0.1:0']);
    final shared = shelf.shared();
    expect(shared.guests.single.name, 'Helper');
    expect(shared.shares.single.rights, ['viewer']);
    shelf.unshare('s');
    shelf.turnAway('one');
    expect(shelf.shared().guests, isEmpty);
  });

  test('an earlier file is taken over, and only read', () async {
    final old = File('${folder.path}/config.toml')
      ..writeAsStringSync('''
[[connections]]
id = "one"
name = "Router"
scheme = "ssh"
address = "10.0.0.1"
port = 2222
username = "root"
''');
    final before = old.readAsStringSync();
    File('${folder.path}/bohio-app.cfg').writeAsStringSync('');
    final core = await NativeCore.start(
      '${folder.path}/client.key',
      collection: '${folder.path}/collection.sqlite3',
      config: '${folder.path}/bohio-app.cfg',
    );
    final shelf = Shelf(core);
    final imported = shelf.import(old.path);
    expect(imported.leftovers, isEmpty);
    final router = shelf.all.single as Connection;
    expect(
      (router.name, router.scheme, router.port, router.username),
      ('Router', 'ssh', 2222, 'root'),
    );
    expect(shelf.import(old.path).new_, BigInt.zero);
    expect(old.readAsStringSync(), before);
    await core.close();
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
      final found = shelf.found(file.path);
      expect(shelf.all, isEmpty);
      expect(found.leftovers.single.field, 'Password');
      final findings = Findings(shelf, [found]);
      final web = findings.connections.last;
      expect(web.tags, ['imported']);
      shelf.take(findings.chosen({web.id}));
      final lab = shelf.inside(null).single;
      expect(lab.name, 'lab');
      expect(shelf.inside(lab.id).single.name, 'web');
      expect(shelf.resolve(web).username!.value, 'root');
      // Looked at again, it is known, and so is its folder.
      final again = Findings(shelf, [shelf.found(file.path)]);
      expect(again.kept, hasLength(1));
      expect(again.chosen({again.connections.first.id}).single.parent, lab.id);
      expect(
        () => shelf.found('${folder.path}/bohio-app.cfg'),
        throwsA(isA<GuatiaoException>()),
      );
      await core.close();
    },
  );

  test(
    'an address that would act on this machine is refused at once',
    () async {
      final core = await NativeCore.start('${folder.path}/client.key');
      expect(
        () => core.open(
          const Open(address: 'stdio://calc', surface: OpenSurfaceTerminal()),
        ),
        throwsA(isA<BadValue>()),
      );
      await core.close();
    },
  );

  test(
    'a vault kept in a file is added, opened, renamed and removed',
    () async {
      final home = folder.path;
      final config = '$home/bohio-app.cfg';
      File(config).writeAsStringSync('# Kept by hand.\n');
      final core = await NativeCore.start(
        '$home/client.key',
        collection: '$home/collection.sqlite3',
        config: config,
        vaults: true,
      );
      addTearDown(core.close);
      final vaults = core.vaults;
      final shelf = Shelf(core);
      final file = (await vaults.providers()).providers.singleWhere(
        (each) => each.id == 'file',
      );
      expect(file.available, isTrue);
      expect((file.settings! as Map)['properties'], contains('create'));

      var outline = await vaults.outline();
      expect(outline.vaults, isEmpty);
      VaultSaving saving(String? was, String name, String revision) =>
          VaultSaving(
            was: was,
            name: name,
            provider: 'file',
            settings: {'path': '$home/store', 'create': true},
            revision: revision,
          );
      await vaults.save(saving(null, 'home', outline.revision));
      // Made from a file that has changed since: refused as such.
      await expectLater(
        vaults.save(saving(null, 'more', outline.revision)),
        throwsA(
          isA<VaultRefusal>().having((e) => e.changed, 'changed', isTrue),
        ),
      );

      var row = await vaults.vault('home');
      expect((row.state, row.takesSecret), (VaultState.locked, false));
      final make = row.actions.single;
      expect(make.form, isNotNull);
      var answer = await vaults.act(
        'home',
        VaultActing(action: make.name, input: {'password': 'open sesame'}),
      );
      expect(answer.outcome, VaultOutcome.done);
      expect(answer.vault.state, VaultState.unlocked);
      row = await vaults.lock('home');
      expect((row.state, row.takesSecret), (VaultState.locked, true));
      answer = await vaults.unlock('home', const VaultUnlocking(secret: 'no'));
      expect(answer.outcome, VaultOutcome.refused);
      answer = await vaults.unlock(
        'home',
        const VaultUnlocking(secret: 'open sesame'),
      );
      expect(answer.outcome, VaultOutcome.done);

      shelf.save(
        const Connection(
          id: 'c',
          name: 'Attic',
          scheme: 'ssh',
          address: 'attic.local',
          secrets: {'password': 'secret:home/attic#password'},
        ),
      );
      outline = await vaults.outline();
      final uses = await usesOf(shelf, vaults, outline.vaults, 'home');
      expect(uses.records.single.name, 'Attic');
      expect(uses.vaults, isEmpty);
      final form = await vaults.settings('home');
      await vaults.save(
        VaultSaving(
          was: 'home',
          name: 'my keys',
          provider: form.provider,
          settings: form.settings,
          revision: form.revision,
        ),
      );
      expect(await moveUses(shelf, vaults, uses, 'home', 'my keys'), isEmpty);
      expect((shelf['c']! as Connection).secrets, {
        'password': 'secret:my%20keys/attic#password',
      });

      outline = await vaults.outline();
      expect(outline.vaults.single.name, 'my keys');
      await vaults.remove('my keys', revision: outline.revision);
      expect((await vaults.outline()).vaults, isEmpty);
      expect(File('$home/store').existsSync(), isTrue);
      expect(File(config).readAsStringSync(), contains('# Kept by hand.'));
    },
  );
}
