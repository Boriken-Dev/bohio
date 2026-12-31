import 'dart:async';

import 'package:bohio_app/src/collection/findings.dart';
import 'package:bohio_app/src/collection/shelf.dart';
import 'package:bohio_app/src/core/core.dart';
import 'package:bohio_app/src/screens/import_dialog.dart';
import 'package:caney/shell.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'played_collection.dart';

typedef Matches = ContentsRecordsItemRecordProfileMatches;

/// One that opens ssh and nothing else.
class _Kept extends PlayedCollection {
  /// What a look is held back by, where the test says.
  Future<void>? holds;

  @override
  Future<Found> look(String? file) async {
    await holds;
    return super.look(file);
  }

  @override
  Future<Forms> forms() async => Forms.fromDart(const {
    'records': <String, Object?>{},
    'settings': {
      'ssh': {'schema': <String, Object?>{}, 'form': <String, Object?>{}},
    },
  });
}

class _Core implements Core {
  _Core(this.kept);
  final PlayedCollection kept;

  @override
  Future<Collection> collection() async => kept;

  @override
  Object? noSuchMethod(Invocation call) => super.noSuchMethod(call);
}

Connection ssh(String id, String name, {String? parent}) => Connection(
  id: id,
  name: name,
  scheme: 'ssh',
  address: '$name.lan',
  parent: parent,
);

FoundLeftoversItem left(String section, String field, String words) =>
    FoundLeftoversItem(section: section, entry: 1, field: field, words: words);

List<String> names(Iterable<Record> records) => [
  for (final each in records) each.name,
];

void main() {
  late _Kept kept;
  late Shelf shelf;

  setUp(() => kept = _Kept());

  // In the test's own zone: what it waits for later is then done as the test pumps.
  Future<void> read() async {
    shelf = Shelf(_Core(kept));
    await shelf.ready;
  }

  Found of(List<Record> records, {bool ours = false}) =>
      (ours: ours, records: records, leftovers: const []);

  test('a folder that several files have, or the person, is one', () async {
    await read();
    await shelf.save(const Folder(id: 'mine', name: 'lab'));
    final findings = Findings(shelf, [
      of([
        const Folder(id: 'a', name: 'lab'),
        const Folder(id: 'b', name: 'rack', parent: 'a'),
        ssh('1', 'one', parent: 'b'),
      ]),
      of([
        const Folder(id: 'c', name: 'lab'),
        const Folder(id: 'd', name: 'rack', parent: 'c'),
        ssh('2', 'two', parent: 'd'),
        // What it hands on is not the same.
        const Folder(id: 'e', name: 'lab', username: 'root'),
        ssh('3', 'three', parent: 'e'),
      ]),
    ]);
    final taken = findings.chosen({'1', '2', '3'});
    expect(names(taken), ['rack', 'lab', 'one', 'two', 'three']);
    expect(taken.first.parent, 'mine');
    expect([for (final each in taken.skip(2)) each.parent], ['b', 'b', 'e']);
  });

  test('a folder whose connections all stay behind does too', () async {
    await read();
    final findings = Findings(shelf, [
      of([
        const Folder(id: 'a', name: 'taken'),
        const Folder(id: 'b', name: 'left'),
        const Folder(id: 'c', name: 'empty'),
        const Folder(id: 'd', name: 'empty in left', parent: 'b'),
        ssh('1', 'one', parent: 'a'),
        ssh('2', 'two', parent: 'b'),
      ]),
    ]);
    expect(names(findings.chosen({'1'})), ['taken', 'empty', 'one']);
    expect(findings.folderOf(findings.connections.last), 'left');
  });

  test('what is imported into a folder is in it', () async {
    await read();
    await shelf.save(const Folder(id: 'mine', name: 'lab'));
    final findings = Findings(shelf, [
      of([const Folder(id: 'a', name: 'rack'), ssh('1', 'one')]),
    ], into: 'mine');
    expect(findings.chosen({'1'}).map((each) => each.parent), ['mine', 'mine']);
  });

  test('an exported file is put back beside what is kept of it', () async {
    await read();
    const host = Host(id: 'h', name: 'box', address: 'box.lan', parent: 'f');
    const shell = Connection(
      id: 'c',
      name: 'shell',
      scheme: 'ssh',
      parent: 'h',
    );
    const files = Connection(
      id: 'd',
      name: 'files',
      scheme: 'ssh',
      parent: 'h',
    );
    const all = [
      Folder(id: 'f', name: 'home'),
      host,
      shell,
      files,
      Profile(
        id: 'p',
        name: 'all',
        matches: Matches(scheme: 'ssh'),
      ),
      Source(id: 's', name: 'phones', provider: 'adb-phones'),
    ];
    final fresh = Findings(shelf, [of(all, ours: true)]);
    expect(fresh.kept, isEmpty);
    expect(fresh.folderOf(fresh.connections.first), 'home / box');
    expect(names(fresh.extras), ['all', 'phones']);
    expect(names(fresh.chosen({'c'})), ['home', 'box', 'shell']);

    // The host was renamed since, and one of its connections removed.
    await shelf.save(const Folder(id: 'f', name: 'home'));
    await shelf.save(host.changed({'name': 'old box'}));
    await shelf.save(shell);
    await shelf.save(all[4]);
    final again = Findings(shelf, [of(all, ours: true)]);
    final [first, second] = again.connections;
    expect(again.kept, {first.id});
    expect(first.id, isNot('c'));
    expect((second.id, second.parent), ('d', 'h'));
    expect(names(again.chosen({'d'})), ['files']);
    expect(names(again.extras), ['phones']);
  });

  Future<void> open(WidgetTester tester, Size size) async {
    tester.view
      ..physicalSize = size
      ..devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      MaterialApp(
        home: Material(
          child: Builder(
            builder: (context) => TextButton(
              onPressed: () => importInto(context, shelf, null),
              child: const Text('begin'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('begin'));
    await tester.pumpAndSettle();
  }

  for (final size in const [Size(1200, 800), Size(360, 640)]) {
    testWidgets('what is ticked is kept, at ${size.width}', (tester) async {
      await read();
      await shelf.save(ssh('there', 'one'));
      kept.found[null] = (
        ours: false,
        records: [
          ssh('1', 'one'),
          ssh('2', 'two'),
          ssh('3', 'three').changed(const {'scheme': 'rdp'}),
        ],
        leftovers: [
          left('two', 'ProxyPassword', 'passwords are not taken over'),
          left('three', 'ProxyPassword', 'passwords are not taken over'),
          left('four', 'Protocol', 'the protocol rlogin is not taken over'),
        ],
      );
      await open(tester, size);
      await tester.tap(find.text('Look there'));
      await tester.pumpAndSettle();
      expect(find.text('3 connections were found'), findsOne);
      expect(find.text('You have this one already.'), findsOne);
      // The one that is there already is not ticked.
      expect(find.text('Import 2'), findsOne);
      await tester.scrollUntilVisible(
        find.textContaining('does not open rdp'),
        80,
        scrollable: find.descendant(
          of: find.byType(ItemTable<Connection>),
          matching: find.byType(Scrollable),
        ),
      );
      await tester.tap(find.text('three'));
      await tester.pumpAndSettle();

      // Where both do not fit beside each other they are in a menu.
      if (find.text('Left out (3)').evaluate().isEmpty) {
        await tester.tap(find.text('Connections (3)'));
        await tester.pumpAndSettle();
      }
      await tester.tap(find.text('Left out (3)'));
      await tester.pumpAndSettle();
      final lost = find.text('The protocol rlogin is not taken over');
      final secrets = find.text('Passwords are not taken over');
      expect(
        tester.getTopLeft(lost).dy,
        lessThan(tester.getTopLeft(secrets).dy),
      );
      expect(find.text('four, entry 1, Protocol'), findsOne);

      await tester.tap(find.text('Import 1'));
      await tester.pumpAndSettle();
      expect(find.byType(ImportDialog), findsNothing);
      expect(names(shelf.all), ['one', 'two']);
    }, variant: _desktop);
  }

  testWidgets('a file that does not read is told beside one that does', (
    tester,
  ) async {
    await read();
    kept.found['good'] = of([ssh('1', 'one')]);
    await open(tester, const Size(1200, 800));
    final dialog = tester.state<ImportDialogState>(find.byType(ImportDialog));
    dialog.look([('good.reg', 'good'), ('bad.xml', 'bad')]);
    await tester.pumpAndSettle();
    expect(find.text('One connection was found'), findsOne);
    await tester.tap(find.text('Left out (1)'));
    await tester.pumpAndSettle();
    expect(find.text('It does not read'), findsOne);
    expect(find.text('bad.xml'), findsOne);

    // What cannot be kept leaves the dialog as it was.
    kept.refusal = 'the disk is full';
    await tester.tap(find.text('Import 1'));
    await tester.pumpAndSettle();
    expect(find.byType(ImportDialog), findsOne);
    expect(shelf.all, isEmpty);

    dialog.look([('bad.xml', 'bad')]);
    await tester.pumpAndSettle();
    expect(find.text('No connections were found'), findsOne);
    expect(find.text('bad.xml'), findsOne);
  });

  testWidgets('what comes along beside the connections can stay behind', (
    tester,
  ) async {
    await read();
    kept.found['all'] = of(const [
      Profile(
        id: 'p',
        name: 'all',
        matches: Matches(scheme: 'ssh'),
      ),
      Source(id: 's', name: 'phones', provider: 'adb-phones'),
    ], ours: true);
    await open(tester, const Size(1200, 800));
    final dialog = tester.state<ImportDialogState>(find.byType(ImportDialog));
    dialog.look([('bohio-app.json', 'all')]);
    await tester.pumpAndSettle();
    final words = find.text(
      'Also one profile, which applies to every connection it matches, and '
      'one place to look for machines',
    );
    await tester.tap(words);
    await tester.pumpAndSettle();
    final button = find.widgetWithText(FilledButton, 'Import');
    expect(tester.widget<FilledButton>(button).onPressed, isNull);
    await tester.tap(words);
    await tester.pumpAndSettle();
    await tester.tap(button);
    await tester.pumpAndSettle();
    expect(names(shelf.all), ['all', 'phones']);
  });

  testWidgets('a computer without sessions says so', (tester) async {
    await read();
    kept.found[null] = of(const []);
    await open(tester, const Size(1200, 800));
    await tester.tap(find.text('Look there'));
    await tester.pumpAndSettle();
    expect(find.text('Nothing is saved there'), findsOne);
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();
    expect(find.byType(ImportDialog), findsNothing);
  }, variant: _desktop);

  testWidgets('what is found once the dialog is gone does nothing', (
    tester,
  ) async {
    await read();
    final held = Completer<void>();
    kept
      ..holds = held.future
      ..found[null] = of([ssh('1', 'one')]);
    await open(tester, const Size(1200, 800));
    await tester.tap(find.text('Look there'));
    await tester.pump();
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    held.complete();
    await tester.pumpAndSettle();
    expect(find.byType(ImportDialog), findsNothing);
    expect(tester.takeException(), isNull);
  }, variant: _desktop);

  testWidgets('a phone has no PuTTY to look into', (tester) async {
    await read();
    await open(tester, const Size(360, 640));
    expect(find.text('Choose files'), findsOne);
    expect(find.text('Look there'), findsNothing);
  });
}

final _desktop = TargetPlatformVariant.only(TargetPlatform.windows);
