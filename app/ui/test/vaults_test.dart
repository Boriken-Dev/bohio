// The vaults in the settings, over vaults the test plays.
import 'dart:async';
import 'dart:io';

import 'package:bohio_app/main.dart';
import 'package:bohio_app/src/core/core.dart';
import 'package:bohio_app/src/core/native_core.dart';
import 'package:bohio_app/src/screens/question_view.dart';
import 'package:bohio_app/src/screens/settings_page.dart';
import 'package:bohio_app/src/screens/vault_secret_field.dart';
import 'package:bohio_app/src/sessions/sessions.dart';
import 'package:caney/caney.dart';
import 'package:caney/testing.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'home_test.dart' show PlayedCore;
import 'played_vaults.dart';

void main() {
  /// The collection of the app's native file, which says what a form is made of.
  late Collection real;
  setUpAll(() async {
    final folder = Directory.systemTemp.createTempSync('bohio-app');
    File('${folder.path}/bohio-app.cfg').writeAsStringSync('');
    final core = await NativeCore.start(
      '${folder.path}/client.key',
      collection: '${folder.path}/collection.sqlite3',
      config: '${folder.path}/bohio-app.cfg',
    );
    real = await core.collection();
    addTearDown(() async {
      await core.close();
      folder.deleteSync(recursive: true);
    });
  });

  late PlayedCore core;
  late Sessions sessions;
  late PlayedVaults vaults;

  const attic = Connection(
    id: 'a',
    name: 'Attic',
    scheme: 'ssh',
    address: 'attic.local',
    // The played core opens a saved connection only where it says what to show.
    options: {
      'show': {'surface': 'terminal'},
    },
    secrets: {'password': 'secret:home/attic#password'},
  );

  /// A few frames, where something turns for as long as it waits and nothing ever settles.
  Future<void> frames(WidgetTester tester) async {
    for (var each = 0; each < 6; each++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  Future<void> start(
    WidgetTester tester, {
    void Function(PlayedCore core)? first,
    bool television = false,
    bool settings = true,
    void Function(Sessions sessions)? opens,
  }) async {
    tester.view
      ..physicalSize = const Size(1300, 2000)
      ..devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    core = PlayedCore();
    vaults = core.vaults;
    first?.call(core);
    sessions = Sessions(core);
    await sessions.shelf.ready;
    opens?.call(sessions);
    final store = MemoryLayoutStore();
    if (settings) {
      final layout = ShellLayout(store: store)..select('settings');
      await layout.flush();
      layout.dispose();
    }
    await tester.pumpWidget(
      WindowsHost.wrap(
        BohioUi(sessions: sessions, layout: store, television: television),
        windows: InlineWindows(),
      ),
    );
    await frames(tester);
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox());
      sessions.dispose();
    });
  }

  /// Two vaults: one that is locked, one of the system's that is open.
  void two(PlayedCore core) {
    core.vaults.table['home'] = Played();
    core.vaults.table['work'] = Played(
      provider: 'system',
      state: VaultState.unlocked,
      takesSecret: false,
      canLock: false,
      fixed: '/etc/bohio-app.cfg',
    );
    core.kept.put(attic);
  }

  Finder row(String name) => find.byKey(ValueKey('vault $name'));
  Finder inRow(String name, String text) =>
      find.descendant(of: row(name), matching: find.text(text));
  final dialog = find.byType(ShellDialog);
  Finder inDialog(Finder what) => find.descendant(of: dialog, matching: what);
  Finder button(String label) => inDialog(
    find.ancestor(
      of: find.text(label),
      matching: find.byWidgetPredicate((w) => w is ButtonStyleButton),
    ),
  );
  Finder field(String label) => inDialog(
    find.byWidgetPredicate(
      (w) =>
          w is TextField &&
          (w.decoration?.labelText?.startsWith(label) ?? false),
    ),
  );
  final password = find.descendant(
    of: dialog,
    matching: find.byType(TextField),
  );

  Future<void> tap(WidgetTester tester, Finder what) async {
    await tester.ensureVisible(what);
    await tester.pumpAndSettle();
    await tester.tap(what);
    await tester.pumpAndSettle();
  }

  testWidgets('each vault says how it stands, and where it is set', (
    tester,
  ) async {
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.table['odd'] = Played(
          state: VaultState.broken,
          why: 'there is no provider of that name',
        );
        core.vaults.table['open'] = Played(
          state: VaultState.unlocked,
          locksIn: 600,
        );
      },
    );
    expect(inRow('home', 'Locked. A password opens it'), findsOne);
    expect(inRow('home', 'File'), findsOne);
    expect(inRow('home', 'Open'), findsOne);
    expect(inRow('work', 'Open'), findsOne);
    expect(inRow('work', 'Keys of the system'), findsOne);
    expect(
      find.descendant(
        of: row('work'),
        matching: find.textContaining('/etc/bohio-app.cfg'),
      ),
      findsOne,
    );
    expect(inRow('work', 'Edit'), findsNothing);
    expect(inRow('work', 'Remove'), findsNothing);
    expect(inRow('odd', 'Cannot be used'), findsOne);
    expect(inRow('odd', 'There is no provider of that name'), findsOne);
    expect(inRow('open', 'Open. It locks itself in 10 minutes'), findsOne);
    expect(inRow('open', 'Lock'), findsOne);
    // The section is between the connections and the shortcuts.
    double top(String title) => tester.getTopLeft(find.text(title).last).dy;
    expect(top('Vaults'), greaterThan(top('Connections')));
    expect(top('Vaults'), lessThan(top('Shortcuts')));
  });

  testWidgets('a slow vault is shown as asked and holds up no other', (
    tester,
  ) async {
    final answers = Completer<void>();
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.slow['home'] = answers;
      },
    );
    expect(inRow('home', 'Being asked…'), findsOne);
    expect(inRow('home', 'Edit'), findsOne);
    expect(inRow('work', 'Open'), findsOne);
    answers.complete();
    await tester.pumpAndSettle();
    expect(inRow('home', 'Being asked…'), findsNothing);
    expect(inRow('home', 'Locked. A password opens it'), findsOne);
  });

  testWidgets('the vaults are locked with the computer, unless that is off', (
    tester,
  ) async {
    final person = TestPersonHere();
    addTearDown(person.dispose);
    await start(tester, first: two);
    vaults.table['home']!.state = VaultState.unlocked;
    person.tell(PersonEvent.locked);
    await tester.pumpAndSettle();
    expect(vaults.asked, contains('lock home'));
    expect(inRow('home', 'Locked. A password opens it'), findsOne);

    person.tell(PersonEvent.unlocked);
    await tap(tester, find.text('Lock them with the computer'));
    expect(core.kept.chosen.lockWithSystem, isFalse);
    vaults.asked.clear();
    person.tell(PersonEvent.locked);
    await tester.pumpAndSettle();
    expect(vaults.asked, isNot(contains('lock home')));
  });

  testWidgets('a system that tells of no lock is said to', (tester) async {
    final person = TestPersonHere(reach: PersonHereReach.nothing);
    addTearDown(person.dispose);
    await start(tester, first: two);
    expect(find.textContaining('nothing locks them here'), findsOne);
  });

  testWidgets('a vault is opened with its password, and locked', (
    tester,
  ) async {
    await start(tester, first: two);
    await tap(tester, inRow('home', 'Open'));
    expect(tester.widget<TextField>(password).obscureText, isTrue);
    // What is typed next is the password.
    expect(tester.testTextInput.hasAnyClients, isTrue);
    await tester.enterText(password, 'wrong');
    await tap(tester, button('Open'));
    expect(
      inDialog(find.text('The password does not open the file')),
      findsOne,
    );
    await tester.enterText(password, vaults.password);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(dialog, findsNothing);
    expect(inRow('home', 'Open'), findsOne);
    await tap(tester, inRow('home', 'Lock'));
    expect(vaults.asked, contains('lock home'));
    expect(inRow('home', 'Locked. A password opens it'), findsOne);
  });

  testWidgets(
    'a password is kept from the menu, in a vault that is opened for it',
    (tester) async {
      await start(
        tester,
        settings: false,
        first: (core) {
          two(core);
          core.vaults.table.remove('work');
          core.kept.put(
            const Connection(
              id: 'b',
              name: 'Barn',
              scheme: 'ssh',
              username: 'ana',
            ),
          );
        },
      );
      await tap(tester, find.byTooltip('More for Barn'));
      await tap(tester, find.text('Keep a password for it'));
      await tester.enterText(password, 'one');
      await tester.pumpAndSettle();
      await tap(tester, button('Keep it'));
      // Its vault asks for its own over it.
      await tester.enterText(password.last, vaults.password);
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(vaults.asked, contains('keep Barn ana one'));
      expect(dialog, findsNothing);
      final barn = core.kept.records['b']!.record as Connection;
      expect(barn.secrets?['password'], startsWith('secret:home/'));

      await tap(tester, find.byTooltip('More for Barn'));
      expect(find.text('Change its kept password'), findsOne);
    },
  );

  const box = VaultLogin(
    reference: 'secret:home/work%2F1#password',
    title: 'The barn of Ana',
    account: 'ana',
    hosts: ['barn'],
    vault: 'work',
  );

  /// A vault that leads to others and is open, with two logins.
  void leads(PlayedCore core) {
    core.vaults.table['home'] = Played(
      provider: 'remote',
      state: VaultState.unlocked,
      places: ['home/attic', 'home/work'],
    );
    core.vaults.holds['home'] = const [
      VaultLogin(
        reference: 'secret:home/attic%2F1#password',
        title: 'Another',
        hosts: [],
        vault: 'attic',
      ),
      box,
    ].toList();
  }

  testWidgets('a locked vault hides nothing of the open ones beside it', (
    tester,
  ) async {
    await start(
      tester,
      settings: false,
      first: (core) {
        leads(core);
        core.vaults.shut['home'] = const [
          VaultShut(name: 'cellar', state: VaultState.locked),
        ];
        core.vaults.holds['home']!.insert(
          0,
          const VaultLogin(
            reference: 'secret:home/attic%2Fother:a#password',
            title: 'A program of its own',
            hosts: [],
            vault: 'attic',
            foreign: true,
          ),
        );
        core.kept.put(
          const Connection(id: 'b', name: 'B', scheme: 'ssh', address: 'x'),
        );
      },
    );
    await tap(tester, find.byTooltip('More for B'));
    await tap(tester, find.text('Use a login from a vault'));
    final titles = tester.widgetList<ListTile>(inDialog(find.byType(ListTile)));
    expect(titles, hasLength(3));
    expect((titles.last.title! as Text).data, 'A program of its own');
    expect(inDialog(find.textContaining('cellar of home is locked')), findsOne);
  });

  testWidgets('the vault for new passwords is chosen in the settings', (
    tester,
  ) async {
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.table['work']!.places = ['work/den'];
        core.vaults.table['local'] = notMade()..places = ['local'];
      },
    );
    expect(inRow('local', 'New passwords are kept here.'), findsOne);
    await tap(tester, inRow('work', 'Keep new passwords in den'));
    expect(core.kept.chosen.keepIn, 'work/den');
    expect(inRow('work', 'New passwords are kept here, in den.'), findsOne);
    await tap(tester, inRow('local', 'Keep new passwords here'));
    expect(core.kept.chosen.keepIn, isNull);
  });

  testWidgets('a login that a vault holds is chosen from the menu', (
    tester,
  ) async {
    await start(
      tester,
      settings: false,
      first: (core) {
        leads(core);
        core.kept.put(
          const Connection(
            id: 'b',
            name: 'Barn',
            scheme: 'ssh',
            address: 'barn',
          ),
        );
      },
    );
    await tap(tester, find.byTooltip('More for Barn'));
    await tap(tester, find.text('Use a login from a vault'));
    // The one for this machine is first.
    final titles = tester.widgetList<ListTile>(inDialog(find.byType(ListTile)));
    expect((titles.first.title! as Text).data, box.title);
    expect(titles, hasLength(2));
    await tester.enterText(inDialog(find.byType(EditableText)), 'another');
    await tester.pumpAndSettle();
    expect(inDialog(find.text(box.title)), findsNothing);
    await tester.enterText(inDialog(find.byType(EditableText)), 'ana barn');
    await tester.pumpAndSettle();
    expect(vaults.asked.where((each) => each == 'logins home'), hasLength(1));
    await tap(tester, inDialog(find.text(box.title)));
    expect(dialog, findsNothing);
    final barn = core.kept.records['b']!.record as Connection;
    expect(barn.secrets?['password'], box.reference);
    expect(barn.username, 'ana');

    // A new password goes where the one before is.
    await tap(tester, find.byTooltip('More for Barn'));
    await tap(tester, find.text('Change its kept password'));
    await tester.enterText(password, 'one');
    await tester.pumpAndSettle();
    await tap(tester, button('Keep it'));
    expect(vaults.asked, contains('in home/work'));
  });

  testWidgets('the form of a host says which password it uses', (tester) async {
    await start(
      tester,
      settings: false,
      first: (core) {
        leads(core);
        core.kept
          ..filling = real
          ..put(
            const Folder(
              id: 'f',
              name: 'Farm',
              secrets: {'password': 'secret:home/attic%2F1#password'},
            ),
          )
          ..put(
            const Host(id: 'b', name: 'Barn', address: 'barn', parent: 'f'),
          );
      },
    );
    Host barn() => core.kept.records['b']!.record as Host;
    Future<void> edit() async {
      await tap(tester, find.byTooltip('More for Barn'));
      await tap(tester, find.text('Edit'));
    }

    Future<void> turnTo(String from, String to) async {
      await tap(tester, find.text(from));
      await tap(tester, find.text(to).last);
    }

    const inherited = 'The same as the folder Farm';
    await edit();
    expect(find.textContaining('with its kept password'), findsOne);
    // Thinking better of it leaves it as it was.
    await turnTo(inherited, 'A saved login');
    await tap(tester, find.text('Cancel').last);
    expect(find.text(inherited), findsOne);
    await turnTo(inherited, 'A saved login');
    await tap(tester, find.text(box.title));
    expect(find.text('${box.title} · ana, in home/work'), findsOne);
    expect(field('User name'), findsNothing);
    await tap(tester, button('Keep'));
    expect(barn().secrets, {'password': box.reference});
    expect(barn().username, 'ana');

    // Opened again, it finds what the login is called.
    await edit();
    expect(find.text('${box.title} · ana, in home/work'), findsOne);
    await turnTo('A saved login', 'A user name and password typed here');
    expect(find.text('None: you are asked when you connect'), findsOne);
    expect(field('User name'), findsOne);
    await turnTo('A user name and password typed here', inherited);
    await tap(tester, button('Keep'));
    expect(barn().secrets?['password'], isNull);
    expect(barn().username, isNull);
  });

  testWidgets('a second step is asked in the same dialog', (tester) async {
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.second = {
          'type': 'object',
          'properties': {
            'code': {'type': 'string', 'title': 'Code'},
          },
          'required': ['code'],
        };
      },
    );
    await tap(tester, inRow('home', 'Open'));
    await tester.enterText(password, vaults.password);
    await tap(tester, button('Open'));
    expect(inDialog(find.text('A code was sent to you')), findsOne);
    await tester.enterText(field('Code'), '4711');
    await tap(tester, button('Open'));
    expect(dialog, findsNothing);
    expect(vaults.asked, contains('unlock home {input: {code: 4711}}'));
  });

  testWidgets("a provider's action is done, after what it asks for", (
    tester,
  ) async {
    await start(
      tester,
      first: (core) {
        core.vaults.table['new'] = notMade();
        core.vaults.table['tidy'] = Played(
          state: VaultState.unlocked,
          actions: const [VaultAction(name: 'sweep', title: 'Sweep it')],
        );
      },
    );
    expect(inRow('new', 'Not ready yet'), findsOne);
    await tap(tester, inRow('new', 'Make the file'));
    await tap(tester, button('Make the file'));
    // Nothing was typed, so nothing was done.
    expect(vaults.asked.where((each) => each.startsWith('act')), isEmpty);
    await tester.enterText(password, 'first');
    await tap(tester, button('Make the file'));
    expect(dialog, findsNothing);
    expect(vaults.asked, contains('act new set_up {password: first}'));
    await tap(tester, inRow('tidy', 'Sweep it'));
    expect(dialog, findsNothing);
    expect(vaults.asked, contains('act tidy sweep'));
  });

  testWidgets('a vault is added, and its store is led to at once', (
    tester,
  ) async {
    await start(tester, first: two);
    await tap(tester, find.widgetWithText(OutlinedButton, 'Add'));
    expect(inDialog(find.text('Add a vault')), findsOne);
    expect(
      inDialog(
        find.text(
          'Keys of the system cannot be used here: no key store runs here.',
        ),
      ),
      findsOne,
    );
    // What few set is folded.
    expect(inDialog(find.byType(SecretPlaceField)), findsNothing);
    await tap(tester, inDialog(find.text('More settings')));
    // A name is offered, and typing replaces it.
    final name = tester.widget<TextField>(field('Name')).controller!;
    expect(name.text, 'passwords');
    expect(name.selection.end - name.selection.start, 'passwords'.length);
    expect(
      inDialog(find.textContaining('Not the secret itself, but where')),
      findsNWidgets(2),
    );
    await tester.enterText(field('File'), '/home/ana/vault');
    await tester.enterText(field('Key'), 'secret:home/key#value');
    await tap(tester, button('Add'));
    final saved = vaults.saved.single;
    expect(
      (saved.was, saved.name, saved.provider),
      (null, 'passwords', 'file'),
    );
    expect(saved.settings, {
      'path': '/home/ana/vault',
      'create': true,
      'key': 'secret:home/key#value',
    });
    expect(saved.unlockWith, isNull);
    expect((saved.settings! as Map).keys, isNot(contains('unlock_with')));
    expect(saved.writeWhole, isFalse);
    // Its file is not there yet.
    expect(inDialog(find.text('Make the file: passwords')), findsOne);
  });

  testWidgets(
    'without a dialog for it, a new vault gets a file of the app that goes by its name',
    (tester) async {
      final files = TestDesktopFiles(pickersGivePaths: false);
      addTearDown(files.dispose);
      await start(tester, first: two);
      await tap(tester, find.widgetWithText(OutlinedButton, 'Add'));
      String path() => tester.widget<TextField>(field('File')).controller!.text;
      expect(path(), '/home/ana/passwords.vault');
      await tester.enterText(field('Name'), 'mis contraseñas');
      await tester.pumpAndSettle();
      expect(path(), '/home/ana/mis-contraseñas.vault');
      // One that was typed stays.
      await tester.enterText(field('File'), '/sdcard/mine');
      await tester.enterText(field('Name'), 'home-2');
      await tester.pumpAndSettle();
      expect(path(), '/sdcard/mine');
      await tap(tester, inDialog(find.byTooltip('Use the proposed path')));
      expect(path(), '/home/ana/home-2.vault');
      await tap(tester, button('Add'));
      expect(
        (vaults.saved.single.settings! as Map)['path'],
        '/home/ana/home-2.vault',
      );
    },
    variant: TargetPlatformVariant.only(TargetPlatform.android),
  );

  testWidgets('on a desktop another file can be chosen for a new vault', (
    tester,
  ) async {
    await start(tester, first: two);
    await tap(tester, find.widgetWithText(OutlinedButton, 'Add'));
    expect(
      tester.widget<TextField>(field('File')).controller!.text,
      '/home/ana/passwords.vault',
    );
    // The system's dialog for a new file would offer to replace the one that is meant.
    await tap(
      tester,
      inDialog(find.byTooltip('Choose where to make the file')),
    );
    expect(find.text(const ShellWords().fileThereAsk), findsOne);
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  testWidgets('a kind of vault keeps what was typed for it', (tester) async {
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.system = true;
      },
    );
    await tap(tester, find.widgetWithText(OutlinedButton, 'Add'));
    await tester.enterText(field('File'), '/home/ana/mine');
    await tap(tester, inDialog(find.text('More settings')));
    await tester.enterText(field('Password kept'), 'secret:work/a#b');
    await tap(tester, inDialog(find.text('Keys of the system')));
    expect(field('File'), findsNothing);
    // This one holds for each kind.
    expect(
      tester.widget<TextField>(field('Password kept')).controller!.text,
      'secret:work/a#b',
    );
    await tap(tester, inDialog(find.text('File')).first);
    expect(
      tester.widget<TextField>(field('File')).controller!.text,
      '/home/ana/mine',
    );
    await tap(tester, button('Add'));
    expect(vaults.saved.single.provider, 'file');
    expect(vaults.saved.single.unlockWith, 'secret:work/a#b');
  });

  testWidgets('a vault that is not saved after all is still there to change', (
    tester,
  ) async {
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.toml = false;
      },
    );
    await tap(tester, inRow('home', 'Edit'));
    await tester.enterText(field('Name'), 'attic');
    // Enter in the name saves as the button does.
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(find.text('Write the whole file?'), findsOne);
    await tap(tester, find.widgetWithText(TextButton, 'Cancel'));
    expect(vaults.saved, isEmpty);
    expect(tester.widget<TextField>(field('Name')).controller!.text, 'attic');
    // A changed name alone is something to lose.
    await tap(tester, button('Close'));
    expect(find.text('Discard changes?'), findsOne);
    await tap(tester, find.text('Keep editing'));
    await tap(tester, button('Save'));
    await tap(tester, find.text('Write it whole'));
    expect(vaults.saved.single.name, 'attic');
    expect(vaults.saved.single.writeWhole, isTrue);
    expect(dialog, findsNothing);
  });

  testWidgets('what is typed for a secret and names no place is hidden', (
    tester,
  ) async {
    await start(tester);
    await tap(tester, find.widgetWithText(OutlinedButton, 'Add'));
    await tap(tester, inDialog(find.text('More settings')));
    TextField key() => tester.widget<TextField>(field('Key'));
    for (final (typed, hidden) in [
      ('s', false),
      ('secret:home/a', false),
      ('file:/k', false),
      ('hunter2', true),
      ('super', true),
    ]) {
      await tester.enterText(field('Key'), typed);
      await tester.pump();
      expect(key().obscureText, hidden, reason: typed);
    }
    expect(find.byType(SecretPlaceField), findsNWidgets(2));
  });

  testWidgets('what few set is folded, and unfolds where something is set', (
    tester,
  ) async {
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.table['other'] = Played(unlockWith: 'secret:home/other');
      },
    );
    await tap(tester, inRow('home', 'Edit'));
    expect(inDialog(find.text('More settings')), findsOne);
    expect(field('File'), findsOne);
    expect(field('Key'), findsNothing);
    expect(field('Password kept'), findsNothing);
    await tap(tester, button('Close'));
    await tap(tester, inRow('other', 'Edit'));
    expect(
      tester.widget<TextField>(field('Password kept')).controller!.text,
      'secret:home/other',
    );
    // Taken out, the vault has none.
    await tester.enterText(field('Password kept'), '');
    await tap(tester, button('Save'));
    expect(vaults.saved.single.unlockWith, isNull);
    expect(vaults.saved.single.settings, {'path': '/vault'});
  });

  testWidgets('a vault is changed, and what is not shown stays', (
    tester,
  ) async {
    await start(
      tester,
      first: (core) => core.vaults.table['home'] = Played(
        settings: {'path': '/vault', 'key': held},
      ),
    );
    await tap(tester, inRow('home', 'Edit'));
    expect(inDialog(find.text('Edit home')), findsOne);
    expect(tester.widget<TextField>(field('Key')).controller!.text, isEmpty);
    expect(
      tester.widget<TextField>(field('Key')).decoration!.hintText,
      startsWith('Kept as it is'),
    );
    // Typed and taken back, it is what it was.
    await tester.enterText(field('Key'), 'secret:a/b');
    await tester.enterText(field('Key'), '');
    await tester.enterText(field('File'), '/elsewhere');
    await tap(tester, button('Save'));
    expect(dialog, findsNothing);
    final saved = vaults.saved.single;
    expect((saved.was, saved.name), ('home', 'home'));
    expect(saved.settings, {'path': '/elsewhere', 'key': held});
  });

  for (final move in [true, false]) {
    testWidgets(
      'a rename ${move ? 'moves' : 'can leave'} what names the vault',
      (tester) async {
        await start(
          tester,
          first: (core) {
            two(core);
            core.vaults.table['other'] = Played(
              unlockWith: 'secret:home/other%20key',
              settings: {'path': '/o', 'key': 'secret:home/key#value'},
            );
          },
        );
        await tap(tester, inRow('home', 'Edit'));
        expect(inDialog(find.textContaining('Attic')), findsNothing);
        await tester.enterText(field('Name'), 'my keys');
        await tester.pumpAndSettle();
        expect(
          inDialog(find.text('A password is kept in it for Attic.')),
          findsOne,
        );
        expect(
          inDialog(find.text('The vault other is opened with what it keeps.')),
          findsOne,
        );
        final box = inDialog(find.byType(CheckboxListTile));
        expect(tester.widget<CheckboxListTile>(box).value, isTrue);
        if (!move) await tap(tester, box);
        await tap(tester, button('Save'));
        expect(dialog, findsNothing);
        expect(vaults.table.keys, containsAll(['my keys', 'other']));
        expect(vaults.table.keys, isNot(contains('home')));
        final named = move ? 'my%20keys' : 'home';
        expect((core.kept.records['a']!.record as Connection).secrets, {
          'password': 'secret:$named/attic#password',
        });
        expect(vaults.table['other']!.unlockWith, 'secret:$named/other%20key');
        expect(
          vaults.table['other']!.settings['key'],
          'secret:$named/key#value',
        );
      },
    );
  }

  testWidgets('a vault is removed after what names it is said', (tester) async {
    await start(tester, first: two);
    await tap(tester, inRow('home', 'Remove'));
    expect(
      inDialog(find.textContaining('Its store, and what is kept in it')),
      findsOne,
    );
    expect(
      inDialog(find.text('A password is kept in it for Attic.')),
      findsOne,
    );
    await tap(tester, button('Keep it'));
    expect(row('home'), findsOne);
    await tap(tester, inRow('home', 'Remove'));
    await tap(tester, button('Remove'));
    expect(dialog, findsNothing);
    expect(row('home'), findsNothing);
    expect(vaults.asked, contains('remove home'));
  });

  testWidgets('a file that is not TOML is written whole only when said', (
    tester,
  ) async {
    await start(
      tester,
      first: (core) {
        two(core);
        core.vaults.toml = false;
      },
    );
    await tap(tester, inRow('home', 'Edit'));
    await tap(tester, button('Save'));
    expect(find.textContaining('loses its comments and layout'), findsOne);
    await tap(tester, find.widgetWithText(TextButton, 'Cancel').last);
    expect(vaults.saved, isEmpty);
    await tap(tester, button('Save'));
    await tap(tester, find.widgetWithText(FilledButton, 'Write it whole'));
    expect(vaults.saved.single.writeWhole, isTrue);

    await tap(tester, inRow('home', 'Remove'));
    await tap(tester, button('Remove'));
    await tap(tester, find.widgetWithText(FilledButton, 'Write it whole'));
    expect(vaults.asked, contains('remove home, written whole'));
  });

  testWidgets('after a change made meanwhile, what was typed is saved again', (
    tester,
  ) async {
    await start(tester, first: two);
    await tap(tester, inRow('home', 'Edit'));
    await tester.enterText(field('File'), '/typed');
    vaults.changed = true;
    await tap(tester, button('Save'));
    expect(
      inDialog(find.textContaining('The file changed meanwhile')),
      findsOne,
    );
    expect(tester.widget<TextField>(field('File')).controller!.text, '/typed');
    await tap(tester, button('Save'));
    expect(dialog, findsNothing);
    expect(vaults.table['home']!.settings['path'], '/typed');
  });

  testWidgets('a refused save says why and keeps the dialog', (tester) async {
    await start(tester, first: two);
    await tap(tester, inRow('home', 'Edit'));
    vaults.refusal = 'a vault named that is there already';
    await tap(tester, button('Save'));
    expect(
      inDialog(find.text('A vault named that is there already')),
      findsOne,
    );
  });

  testWidgets('vaults that cannot be read say why', (tester) async {
    await start(
      tester,
      first: (core) => core.vaults.failure = 'bohio-app.cfg is not readable',
    );
    expect(find.text('The vaults cannot be read'), findsOne);
    expect(find.text('bohio-app.cfg is not readable'), findsOne);
  });

  final line = find.text('No vault can keep it. Set one up in Settings.');

  Map<String, Object?> asks() => {
    'kind': 'password',
    'title': 'Password for ana',
    'schema': {
      'type': 'object',
      'properties': {
        'password': {
          'type': 'string',
          'title': 'Password',
          'x-sensitive': true,
        },
      },
    },
  };

  testWidgets('a password that no vault can keep leads to the vaults', (
    tester,
  ) async {
    await start(
      tester,
      first: (core) => core.kept.put(attic),
      opens: (sessions) => sessions.openKept(attic),
      settings: false,
    );
    core.asks(1, asks(), vaults: ['home']);
    await frames(tester);
    expect(find.byType(QuestionView), findsOne);
    expect(line, findsNothing);
    core.withdraws(1);
    core.asks(2, asks());
    await frames(tester);
    await tester.tap(line);
    await frames(tester);
    expect(find.byType(SettingsPage), findsOne);
    expect(find.text('Vaults'), findsOne);
    // The page stays built: led there again, it reads what has changed.
    await tester.tap(find.byIcon(Icons.tab_outlined));
    await frames(tester);
    core.vaults.table['late'] = Played();
    await tester.tap(line);
    await frames(tester);
    expect(row('late'), findsOne);
  });

  testWidgets('a login that is chosen answers a question', (tester) async {
    await start(
      tester,
      first: leads,
      opens: (sessions) => sessions.open(
        const Open(address: 'barn', surface: OpenSurfaceTerminal()),
      ),
      settings: false,
    );
    core.asks(1, {...asks(), 'machine': 'barn:22'}, fromVault: true);
    await frames(tester);
    await tester.tap(find.text('Use a login from a vault'));
    await frames(tester);
    await frames(tester);
    await tester.tap(find.text(box.title));
    await frames(tester);
    expect(find.byType(QuestionView), findsNothing);
    expect(core.asked.last, contains(box.reference));
  });

  testWidgets('an address that is not kept leads nowhere', (tester) async {
    await start(
      tester,
      opens: (sessions) => sessions.open(
        const Open(address: 'there', surface: OpenSurfaceTerminal()),
      ),
      settings: false,
    );
    core.asks(1, asks());
    await frames(tester);
    expect(find.byType(QuestionView), findsOne);
    expect(line, findsNothing);
  });

  /// Whether the focus is in what [finder] finds.
  bool focusIn(Finder finder) {
    final at = FocusManager.instance.primaryFocus?.context;
    final around = finder.evaluate().single;
    var inside = at == around;
    at?.visitAncestorElements((each) => !(inside = inside || each == around));
    return inside;
  }

  testWidgets('a remote starts in each dialog, presses and goes back', (
    tester,
  ) async {
    await start(tester, first: two, television: true);
    for (final opens in [
      () => inRow('home', 'Open'),
      () => inRow('home', 'Edit'),
      () => inRow('home', 'Remove'),
      () => find.widgetWithText(OutlinedButton, 'Add'),
    ]) {
      await tap(tester, opens());
      expect(dialog, findsOne);
      expect(focusIn(dialog), isTrue);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(dialog, findsNothing);
    }
    // OK presses what has the focus, which in the remove dialog keeps the vault.
    await tap(tester, inRow('home', 'Remove'));
    expect(focusIn(button('Keep it')), isTrue);
    // After a touch the first OK only shows where the focus is.
    for (var press = 0; press < 2; press++) {
      expect(dialog, findsOne);
      await tester.sendKeyEvent(LogicalKeyboardKey.select);
      await tester.pumpAndSettle();
    }
    expect(dialog, findsNothing);
    expect(row('home'), findsOne);
  });
}
