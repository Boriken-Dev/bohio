// What the app asks of a core, which holds for the one in its native file and for one reached over a link.
import 'dart:io';

import 'package:bohio_app/src/collection/shelf.dart';
import 'package:bohio_app/src/collection/vault_uses.dart';
import 'package:bohio_app/src/core/core.dart';
import 'package:bohio_app/src/sessions/reaches.dart';
import 'package:bohio_app/src/sessions/sessions.dart' show requestFor;
import 'package:flutter_test/flutter_test.dart';
import 'package:guatiao/guatiao.dart' show BadValue, GuatiaoException;

/// A core that keeps what is its own in [folder]: the key in `client.key`, the collection in `collection.sqlite3`, the
/// settings in `bohio-app.cfg`, with its vaults in use.
typedef Starts = Future<Core> Function(Directory folder);

/// [folder] is a new one for each test.
void coreTests(Starts start, Directory Function() at) {
  late Directory folder;
  setUp(() {
    folder = at();
    File('${folder.path}/bohio-app.cfg').writeAsStringSync('');
  });

  test('what becomes of a session comes as news, and the id stays', () async {
    // A port nothing listens on: taken and given back.
    final taken = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final port = taken.port;
    await taken.close();

    var core = await start(folder);
    final client = core.clientId;
    final news = core.news.asBroadcastStream();
    final id = await core.open(
      Open(address: '127.0.0.1:$port', surface: const OpenSurfaceTerminal()),
    );
    final event = await news.first.timeout(const Duration(seconds: 30));
    expect(event, isA<NewsEventsItemEnded>());
    final ended = event as NewsEventsItemEnded;
    expect(ended.session.toInt(), id);
    expect(ended.ending, NewsEventsItemEndedEnding.unreachable);
    expect(ended.words, isNotEmpty);
    expect(await core.session(id), isNull);
    expect(
      await core.picture(
        id,
        const NewsEventsItemPictureChanged(x: 0, y: 0, width: 1, height: 1),
      ),
      isNull,
    );
    await core.close();

    core = await start(folder);
    expect(core.clientId, client);
    await core.close();
  });

  test('what is kept is there the next time, and opens', () async {
    var core = await start(folder);
    final shelf = Shelf(core);
    await shelf.ready;
    expect(shelf.why, isNull);
    const host = Host(id: 'h', name: 'Attic', address: '127.0.0.1');
    await shelf.save(host);
    final made = await core.connectionOf(
      const Open(address: 'there:1', surface: OpenSurfaceDesktop()),
    );
    expect((made.address, made.port), ('there', 1));
    await shelf.save(
      made.changed({'name': 'Screen', 'address': null, 'parent': 'h'}),
    );
    final kept = shelf[made.id]! as Connection;
    final resolved = await shelf.resolve(kept);
    expect(resolved.address!.value, '127.0.0.1');
    expect(resolved.address!.by.id, 'h');
    expect(
      requestFor(resolved, kept.name, core.spoken).surface,
      isA<OpenSurfaceDesktop>(),
    );

    final ended = core.news.firstWhere((each) => each is NewsEventsItemEnded);
    await core.openSaved(kept.id);
    await ended.timeout(const Duration(seconds: 30));
    await shelf.glance();
    expect(shelf.history().single.outcome, 'unreachable');

    // Somebody else's change is refused until it is read, and then it is not.
    final other = Shelf(core);
    await other.ready;
    await other.save(host.changed({'name': 'Cellar'}));
    expect(other['h']!.name, 'Cellar');
    await expectLater(
      shelf.save(host.changed({'name': 'Roof'})),
      throwsA(isA<GuatiaoException>()),
    );
    await shelf.look();
    await shelf.save(shelf['h']!.changed({'name': 'Roof'}));
    await core.close();

    core = await start(folder);
    final again = Shelf(core);
    await again.ready;
    expect(again.inside(null).single.name, 'Roof');
    expect(again.inside('h').single.name, 'Screen');
    await again.remove(again['h']!, withContents: true);
    expect(again.all, isEmpty);
    await core.close();
  });

  test('whether a kept machine answers comes as news', () async {
    final there = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(there.close);
    final core = await start(folder);
    addTearDown(core.close);
    final shelf = Shelf(core);
    await shelf.ready;
    await shelf.save(
      Connection(
        id: 'c',
        name: 'Shell',
        scheme: 'ssh',
        address: '127.0.0.1',
        port: there.port,
      ),
    );
    final number = await core.check(['c']);
    final events = await core.news.take(2).toList();
    final checked = events.first as NewsEventsItemChecked;
    expect(checked.session.toInt(), number);
    expect((checked.id, checked.reach), ('c', Reach.answers));
    expect(
      (events.last as NewsEventsItemEnded).ending,
      NewsEventsItemEndedEnding.exited,
    );
  });

  test(
    'an address that would act on this machine is refused at once',
    () async {
      final core = await start(folder);
      await expectLater(
        core.open(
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
      final core = await start(folder);
      addTearDown(core.close);
      final vaults = core.vaults;
      final shelf = Shelf(core);
      await shelf.ready;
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

      await shelf.save(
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
