import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' show Display;

import 'package:bohio_app/main.dart';
import 'package:bohio_app/src/collection/shelf.dart';
import 'package:bohio_app/src/core/core.dart';
import 'package:bohio_app/src/core/native_core.dart';
import 'package:bohio_app/src/core/protocols.g.dart';
import 'package:bohio_app/src/look.dart';
import 'package:bohio_app/src/screens/collection_tree.dart';
import 'package:bohio_app/src/screens/connect_form.dart';
import 'package:bohio_app/src/screens/home.dart';
import 'package:bohio_app/src/screens/record_actions.dart';
import 'package:bohio_app/src/screens/question_view.dart';
import 'package:bohio_app/src/screens/settings_page.dart';
import 'package:bohio_app/src/screens/record_page.dart';
import 'package:bohio_app/src/sessions/reaches.dart';
import 'package:bohio_app/src/sessions/search.dart' show leadsTo;
import 'package:bohio_app/src/sessions/session.dart';
import 'package:bohio_app/src/sessions/own_terminal.dart';
import 'package:bohio_app/src/sessions/system_terminal.dart';
import 'package:bohio_app/src/sessions/sessions.dart';
import 'package:bohio_app/src/start.dart';
import 'package:caney/caney.dart';
import 'package:caney/terminal.dart';
import 'package:caney/testing.dart';
import 'package:desktop_view/desktop_view.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:guatiao/guatiao.dart' show BadValue, Ref;
import 'package:guatiao_flutter/guatiao_flutter.dart' show IntakeFormView;
import 'package:material_ui/material_ui.dart';

import 'played_collection.dart';
import 'played_vaults.dart';

/// A core the test plays: it keeps what it was asked, and tells what the test says happened.
class PlayedCore implements Core {
  @override
  bool serves = true;

  @override
  bool readsFiles = true;

  @override
  void prepareSound() {}

  final opened = <Open>[];
  final asked = <String>[];

  /// The bytes of output that were said to be read.
  int read = 0;
  final over = <int>{};
  final _news = StreamController<NewsEventsItem>(sync: true);
  final kept = PlayedCollection();

  @override
  final PlayedVaults vaults = PlayedVaults();
  String? refusal;

  /// Why there is no collection.
  String? nothingKept;

  /// How long each answer about a session takes, where the test makes them slow.
  Duration Function()? lag;

  /// What the number of a session or a search is held back by, where the test says.
  Future<void>? holds;

  /// Does [what] once the answer is due.
  Future<void> answers(void Function() what) async {
    if (lag case final lag?) await Future<void>.delayed(lag());
    what();
  }

  @override
  String get clientId => 'the-client';

  @override
  final spoken = Spoken(const [
    ProtocolsProtocolsItem(scheme: 'ssh'),
    ProtocolsProtocolsItem(scheme: 'telnet', inTheClear: true),
    ProtocolsProtocolsItem(scheme: 'serial'),
    ProtocolsProtocolsItem(scheme: 'vnc', screen: true),
    ProtocolsProtocolsItem(scheme: 'nt', screen: true, terminal: true),
  ]);

  @override
  Stream<NewsEventsItem> get news => _news.stream;

  @override
  Future<int> open(Open request) async {
    if (refusal case final words?) throw BadValue(1, words);
    opened.add(request);
    final number = opened.length;
    if (holds case final held?) await held;
    return number;
  }

  @override
  Future<int> openSaved(String id) async {
    final connection = kept.records[id]!.record as Connection;
    asked.add('open $id');
    final options = connection.options ?? const {};
    return open(
      Open(
        address: connection.address ?? 'inherited',
        node: options['node'] as String?,
        surface: OpenSurface.fromDart(options['show']),
      ),
    );
  }

  @override
  Future<int> openOnce(Connection connection) async {
    asked.add('open once ${connection.address}:${connection.port}');
    return open(
      Open(address: connection.address!, surface: const OpenSurfaceTerminal()),
    );
  }

  @override
  Future<Connection> connectionOf(Open request) async => Connection(
    id: 'made ${kept.records.length}',
    name: request.address,
    scheme: 'bohio',
    address: request.address,
    options: {'show': request.surface.toDart()},
  );

  /// What the collection is held back by, where the test says.
  Future<void>? reads;

  @override
  Future<Collection> collection() async {
    if (reads case final held?) await held;
    if (nothingKept case final words?) throw BadValue(1, words);
    return kept;
  }

  @override
  final seekers = const [
    ProtocolsSeekersItem(
      provider: 'mdns',
      name: 'Local network',
      needsSettings: false,
    ),
    ProtocolsSeekersItem(
      provider: 'adb-phones',
      name: 'Android phones',
      needsSettings: false,
    ),
    ProtocolsSeekersItem(
      provider: 'redfish',
      name: 'Redfish',
      needsSettings: true,
    ),
  ];

  /// The searches have numbers of their own here, from 1001.
  int searches = 1000;

  @override
  Future<int> search(String provider, {bool watch = false}) async {
    if (refusal case final words?) throw BadValue(1, words);
    asked.add('look with $provider${watch ? ' on' : ''}');
    final number = ++searches;
    if (holds case final held?) await held;
    return number;
  }

  @override
  Future<int> searchSaved(String id, {bool watch = false}) async {
    asked.add('look with the kept $id${watch ? ' on' : ''}');
    return ++searches;
  }

  @override
  Future<int> check(List<String> ids) async {
    asked.add('check ${ids.join(' ')}');
    return ++searches;
  }

  void hasChecked(String id, Reach reach, [String words = '']) => _news.add(
    NewsEventsItemChecked(session: _search, id: id, reach: reach, words: words),
  );

  /// Why no address is given out with its password.
  String? withholds;

  @override
  Future<int> addressWithPassword(String id) async {
    if (withholds case final why?) throw BadValue(1, why);
    asked.add('read the password of $id');
    return ++searches;
  }

  @override
  Future<String> takeAddress(int number) async {
    asked.add('take $number');
    return 'ssh://ana:hunter2@attic';
  }

  @override
  Future<void> stopSearch(int number) async => asked.add('stop $number');

  BigInt get _search => BigInt.from(searches);

  /// Why nobody is served.
  String? servesNobody;

  @override
  Future<Served> serve(List<String> endpoints, {bool announce = true}) async {
    if (servesNobody case final words?) throw BadValue(1, words);
    asked.add('serve ${endpoints.join(' ')}${announce ? '' : ' quietly'}');
    return Served(
      id: clientId,
      endpoints: endpoints,
      announcedAs: announce ? 'Bohío a1b2c3' : null,
    );
  }

  @override
  Future<void> stopServing() async => asked.add('serve nobody');

  @override
  Future<void> share(Share share) async {
    if (refusal case final words?) throw BadValue(1, words);
    kept
      ..unshare(share.id)
      ..shares.add(share);
  }

  void knocks(String app, {String? from}) =>
      _news.add(NewsEventsItemKnocked(app: app, from: from));

  void visits(String app, String connection, {bool here = true}) => _news.add(
    NewsEventsItemVisited(
      session: BigInt.from(2001),
      app: app,
      connection: connection,
      here: here,
    ),
  );

  void fails(String words) =>
      _news.add(NewsEventsItemNotice(session: BigInt.from(2001), words: words));

  void leavesIt() => _news.add(
    NewsEventsItemEnded(
      session: BigInt.from(2001),
      ending: NewsEventsItemEndedEnding.closed,
      words: '',
    ),
  );

  /// With [names] there is a way for each of them, all to the first of [addresses].
  void finds(
    String id,
    String name,
    List<String> addresses, {
    List<String> names = const [],
    String? leads,
    String? group,
  }) => _news.add(
    NewsEventsItem.fromDart({
      'event': 'found',
      'session': searches,
      'machine': {
        'id': id,
        'name': name,
        'group': ?group,
        'tags': <String>[],
        'ways': [
          for (final (address, name) in [
            if (names.isEmpty)
              for (final address in addresses) (address, null)
            else
              for (final name in names) (addresses.first, name),
          ])
            {
              'address': address,
              'name': ?name,
              if (leads != null)
                'leads': {'address': address, 'node': leads}
              else if (!address.startsWith('rdp'))
                'open': {
                  'address': address,
                  'settings': <String, Object?>{},
                  'surface': {
                    'surface': address.startsWith('vnc') || name == 'Screen'
                        ? 'desktop'
                        : 'terminal',
                  },
                },
            },
        ],
      },
    }),
  );
  void loses(String id) =>
      _news.add(NewsEventsItemGone(session: _search, id: id));
  void hasLooked() => _news.add(NewsEventsItemLooked(session: _search));
  void stopsLooking(NewsEventsItemEndedEnding ending, String words) => _news
      .add(NewsEventsItemEnded(session: _search, ending: ending, words: words));

  @override
  Future<CoreSession?> session(int id) async {
    await answers(() {});
    return over.contains(id) ? null : PlayedSession(this, id);
  }

  @override
  Future<Uint8List?> picture(int id, NewsEventsItemPictureChanged area) async {
    asked.add('$id picture ${area.x},${area.y} ${area.width}x${area.height}');
    return Uint8List(area.width * area.height * 4)
      ..fillRange(0, area.width * area.height * 4, 255);
  }

  @override
  Future<void> close() => _news.close();

  BigInt get _last => BigInt.from(opened.length);

  void isOpen({
    bool controls = true,
    bool resizes = false,
    bool breaks = false,
    bool viewOnly = false,
  }) => _news.add(
    NewsEventsItemOpened(
      session: _last,
      node: 'the-node',
      controls: controls,
      clipboard: true,
      resizes: resizes,
      breaks: breaks,
      viewOnly: viewOnly,
    ),
  );

  void clipboardChanges() =>
      _news.add(NewsEventsItemClipboardChanged(session: _last));

  void rings() => _news.add(NewsEventsItemBell(session: _last));

  void playsSound(bool playing) =>
      _news.add(NewsEventsItemSound(session: _last, playing: playing));

  void says({
    String? name,
    bool caps = false,
    bool number = false,
    bool scroll = false,
    bool sound = false,
  }) => _news.add(
    NewsEventsItemScreen(
      session: _last,
      name: name,
      locks: NewsEventsItemScreenLocks(caps: caps, num: number, scroll: scroll),
      sound: sound,
    ),
  );

  void prints(List<int> data) => _news.add(
    NewsEventsItemOutput(session: _last, data: Uint8List.fromList(data)),
  );

  void paints(int width, int height, NewsEventsItemPictureChanged changed) =>
      _news.add(
        NewsEventsItemPicture(
          session: _last,
          width: width,
          height: height,
          changed: changed,
        ),
      );

  void copied({
    String? text,
    String? html,
    Uint8List? picture,
    bool isPrivate = false,
  }) => _news.add(
    NewsEventsItemCopied(
      session: _last,
      clip: NewsEventsItemCopiedClip(
        text: text,
        html: html,
        picture: picture,
        private: isPrivate,
      ),
    ),
  );

  /// Asks in the last session, or in [search].
  void asks(
    int number,
    Map<String, Object?> question, {
    int? search,
    List<String> vaults = const [],
    bool fromVault = false,
  }) => _news.add(
    NewsEventsItemAsked(
      session: search == null ? _last : BigInt.from(search),
      number: BigInt.from(number),
      question: NewsEventsItemAskedQuestion.fromDart(question),
      keepable: question['identity'] != null && nothingKept == null,
      vaults: vaults,
      fromVault: fromVault,
    ),
  );

  void withdraws(int number) => _news.add(
    NewsEventsItemWithdrawn(session: _last, number: BigInt.from(number)),
  );

  void asksTrust({String algorithm = 'bohio', int? search}) =>
      asks(7, search: search, {
        'kind': 'identity',
        'title': 'Is this the machine you mean?',
        'identity': {
          'machine': 'tcp://there:7620',
          'algorithm': algorithm,
          'fingerprint': 'the-node',
        },
      });

  void asksPassword(
    int number, {
    bool again = false,
    String? said,
    int? search,
    List<String> vaults = const [],
  }) => asks(number, search: search, vaults: vaults, {
    'kind': 'password',
    'title': 'The password of ana',
    'detail': 'attic:22',
    'said': ?said,
    'again': again,
    'schema': {
      'type': 'object',
      'properties': {
        'password': {
          'type': 'string',
          'title': 'Password',
          'x-sensitive': true,
        },
      },
      'required': ['password'],
    },
  });

  void ends(NewsEventsItemEndedEnding ending, {int? code, String words = ''}) {
    over.add(opened.length);
    _news.add(
      NewsEventsItemEnded(
        session: _last,
        ending: ending,
        code: code,
        words: words,
      ),
    );
  }
}

class PlayedSession implements CoreSession {
  PlayedSession(this.core, this.id);
  final PlayedCore core;
  final int id;

  Future<void> _add(String what) =>
      core.answers(() => core.asked.add('$id $what'));

  @override
  Future<void> answer(int number, Ref reply) =>
      _add('answer $number ${reply.toDart()}');
  @override
  Future<void> write(Uint8List data) => _add('write ${utf8.decode(data)}');
  @override
  Future<void> resize(int columns, int rows) => _add('resize $columns $rows');
  @override
  Future<void> outputRead(int bytes) => core.answers(() => core.read += bytes);
  @override
  Future<void> key(int keysym, int code, bool down) =>
      _add('key ${keysym.toRadixString(16)} $down');
  @override
  Future<void> pointer(int x, int y, int buttons) =>
      _add('pointer $x,$y $buttons');
  @override
  Future<void> setClipboard(Ref clip) {
    final held = {...clip.toDart()! as Map<Object?, Object?>};
    final isPrivate = held.remove('private') == true;
    return _add(
      'clipboard ${held.values.join(' ')}${isPrivate ? ' private' : ''}',
    );
  }

  @override
  Future<void> askClipboard() => _add('ask clipboard');
  @override
  Future<void> resizeScreen(int width, int height) =>
      _add('screen ${width}x$height');
  @override
  Future<void> refresh() => _add('refresh');
  @override
  Future<void> playSound(bool on) => _add('sound $on');
  @override
  Future<void> sendBreak() => _add('break');
  @override
  Future<void> watch(bool only) => _add('watch $only');
  @override
  Future<void> end() => _add('end');
}

/// A window that fills the screen when it is asked to.
class PlayedFullscreen extends ValueNotifier<bool> implements WindowFullscreen {
  PlayedFullscreen() : super(false);

  @override
  void request(bool on, {Display? display}) => value = on;
}

/// A window that keeps its name alone.
class PlayedWindow extends Fake implements MainWindowHandle {
  @override
  String title = 'Bohío';

  @override
  void setTitle(String title) => this.title = title;

  @override
  MainClosing closing = MainClosing.quits;

  int raised = 0;

  @override
  Future<bool> raise({String? token}) async {
    raised++;
    return true;
  }
}

/// The layout of a window that was left at the settings.
Future<String?> _settingsOpen() async {
  final store = MemoryLayoutStore();
  final layout = ShellLayout(store: store)..select('settings');
  await layout.flush();
  layout.dispose();
  return store.kept;
}

void main() {
  /// The collection of the app's native file, which is empty.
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

  late TestInput input;
  setUp(() => input = TestInput());
  tearDown(() => input.dispose());

  late PlayedCore core;
  late Sessions sessions;

  const wide = Size(1300, 800);

  Appearance appearance() {
    final made = Appearance(looks: looks, words: pack);
    addTearDown(made.dispose);
    return made;
  }

  Future<void> start(
    WidgetTester tester, {
    void Function(PlayedCore core)? first,
    Size? size,
    LayoutStore? layout,
    Open? opens,
    SystemLinks? links,
    bool television = false,
    bool windows = false,
    OwnTerminal? ownTerminal,
  }) async {
    if (size != null) {
      tester.view
        ..physicalSize = size
        ..devicePixelRatio = 1;
      addTearDown(tester.view.reset);
    }
    core = PlayedCore()..kept.filling = real;
    first?.call(core);
    sessions = Sessions(core, ownTerminal: ownTerminal);
    // One that is held back is drawn while it is being read.
    if (core.reads == null) await sessions.shelf.ready;
    if (opens != null) sessions.open(opens);
    await tester.pumpWidget(
      WindowsHost.wrap(
        BohioUi(
          sessions: sessions,
          layout: layout,
          television: television,
          links: links,
        ),
        windows: windows ? null : InlineWindows(),
      ),
    );
    await tester.pump();
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox());
      sessions.dispose();
    });
  }

  /// Opens [address], and [what] of it where it is a node.
  Future<void> openTo(
    WidgetTester tester,
    String address, [
    String? what,
  ]) async {
    await tester.enterText(find.byKey(const ValueKey('address')), address);
    await tester.pump();
    if (what != null) await tester.tap(find.text(what));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Open'));
    await tester.pump();
  }

  /// A command to copy, drawn a word at a time.
  Finder command(String part) => find.byWidgetPredicate(
    (widget) => widget is CommandLine && widget.command.contains(part),
  );

  String screenOf(Session session) =>
      (session as TerminalSession).screen.text();

  /// Until the terminal in front has read what was printed, which on a slow machine takes it several turns.
  Future<void> untilRead(WidgetTester tester) async {
    await tester.pump();
    final screen = (sessions.shown! as TerminalSession).screen;
    for (var each = 0; each < 1000 && screen.unread > 0; each++) {
      await tester.pump(const Duration(milliseconds: 1));
    }
    expect(screen.unread, 0);
  }

  testWidgets(
    'the address waits for typing only where that opens no keyboard',
    (tester) async {
      await start(tester);
      await tester.pump();
      expect(
        tester.testTextInput.isVisible,
        defaultTargetPlatform != TargetPlatform.android,
      );
    },
    variant: const TargetPlatformVariant({
      TargetPlatform.android,
      TargetPlatform.windows,
    }),
  );

  for (final (chosen, shown) in [
    (null, Brightness.dark),
    ('light', Brightness.light),
  ]) {
    testWidgets('a television that says it is light shows $shown', (
      tester,
    ) async {
      await start(
        tester,
        first: (core) => core.kept.choose(Choices(mode: chosen)),
        television: true,
      );
      final form = tester.element(find.byType(ConnectForm));
      expect(Theme.of(form).brightness, shown);
      expect(ShellReach.of(form).steering, Steering.arrows);
    });
  }

  /// Whether the focus is in what [finder] finds.
  bool focusIn(Finder finder) {
    final at = FocusManager.instance.primaryFocus?.context;
    final around = finder.evaluate().single;
    var inside = at == around;
    at?.visitAncestorElements((each) => !(inside = inside || each == around));
    return inside;
  }

  testWidgets('a remote starts at the first connection that is kept', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) => core.kept.put(
        const Connection(
          id: 'a',
          name: 'Attic',
          scheme: 'ssh',
          address: 'attic.local',
        ),
      ),
      television: true,
    );
    await tester.pump();
    expect(focusIn(find.byType(CollectionTree)), isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.select);
    await tester.pumpAndSettle();
    expect(find.byType(RecordPage), findsOne);
  });

  testWidgets('a remote starts at the address where nothing is kept', (
    tester,
  ) async {
    await start(tester, size: wide, television: true);
    await tester.pump();
    expect(focusIn(find.byKey(const ValueKey('address'))), isTrue);
    expect(tester.testTextInput.isVisible, isFalse);
  });

  testWidgets(
    'a remote answers whether a machine is trusted, and opens it again',
    (tester) async {
      Future<void> press(LogicalKeyboardKey key) async {
        await tester.sendKeyEvent(key);
        await tester.pump();
        await tester.pump();
      }

      bool on(String words) => focusIn(
        find.ancestor(
          of: find.text(words),
          matching: find.bySubtype<ButtonStyleButton>(),
        ),
      );
      // No tap: after a touch the first key only shows where the focus is.
      await start(
        tester,
        size: wide,
        television: true,
        opens: const Open(address: 'there', surface: OpenSurfaceTerminal()),
      );
      core.asksTrust();
      await tester.pump();
      await tester.pump();
      expect(on('No'), isTrue);

      core.ends(NewsEventsItemEndedEnding.unreachable, words: 'no way there');
      await tester.pump();
      await tester.pump();
      expect(on('Open again'), isTrue);
      await press(LogicalKeyboardKey.select);
      expect(core.opened, hasLength(2));
      expect(sessions.shown!.focus.hasFocus, isTrue);

      core.asksTrust();
      await tester.pump();
      await tester.pump();
      // The letters of a test are wide: this one is on a second line.
      await press(LogicalKeyboardKey.arrowDown);
      expect(on('Yes, always'), isTrue);
      await press(LogicalKeyboardKey.select);
      core.isOpen();
      await tester.pump();
      await tester.pump();
      expect(sessions.shown!.focus.hasFocus, isTrue);
    },
  );

  testWidgets(
    'a question takes a remote from the session, and an end leaves it elsewhere',
    (tester) async {
      await start(
        tester,
        size: wide,
        television: true,
        first: (core) => core.kept.put(
          const Connection(
            id: 'a',
            name: 'Attic',
            scheme: 'ssh',
            address: 'attic.local',
          ),
        ),
      );
      final list = find.byType(CollectionTree);
      final no = find.widgetWithText(TextButton, 'No');
      await tester.pump();
      expect(focusIn(list), isTrue);
      final row = FocusManager.instance.primaryFocus!;

      sessions.open(
        const Open(address: 'there', surface: OpenSurfaceTerminal()),
      );
      await tester.pump();
      await tester.pump();
      expect(sessions.shown!.focus.hasFocus, isTrue);
      core.asksTrust();
      await tester.pump();
      await tester.pump();
      expect(focusIn(no), isTrue);

      row.requestFocus();
      await tester.pump();
      expect(focusIn(list), isTrue);
      core.ends(NewsEventsItemEndedEnding.unreachable, words: 'no way there');
      await tester.pump();
      await tester.pump();
      expect(find.text('Open again'), findsOne);
      expect(focusIn(list), isTrue);
    },
  );

  testWidgets('a terminal opens after the person trusts the machine', (
    tester,
  ) async {
    await start(tester);
    expect(command('the-client --add --allow shell'), findsOne);
    await openTo(tester, ' there ', 'Terminal');
    expect(core.opened.single.address, 'there');
    expect(core.opened.single.node, isNull);

    core.asksTrust();
    await tester.pump();
    expect(find.text('the-node'), findsOne);
    await tester.tap(find.text('Yes, always'));
    await tester.pump();
    expect(core.asked, [
      '1 answer 7 {values: {fingerprint: the-node}, always: true}',
    ]);

    core.isOpen();
    // A character cut in two by the parts it comes in.
    final said = utf8.encode('año');
    core
      ..prints(said.sublist(0, 2))
      ..prints(said.sublist(2));
    await untilRead(tester);
    expect(screenOf(sessions.shown!), startsWith('año'));
    expect(core.asked, contains(startsWith('1 resize ')));

    core.asked.clear();
    await tester.sendKeyEvent(LogicalKeyboardKey.keyL, character: 'l');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    expect(core.asked, ['1 write l', '1 write \r']);
  });

  testWidgets('typing keeps its order where answers come slowly and unevenly', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Terminal');
    core.isOpen();
    await untilRead(tester);
    core.asked.clear();

    // The first would come last, were they not asked one after the other.
    const lags = [300, 100, 30, 10];
    var answered = 0;
    core.lag = () => Duration(milliseconds: lags[answered++ % lags.length]);
    for (final (key, character) in [
      (LogicalKeyboardKey.keyL, 'l'),
      (LogicalKeyboardKey.keyS, 's'),
      (LogicalKeyboardKey.enter, null),
    ]) {
      await tester.sendKeyEvent(key, character: character);
    }
    expect(core.asked, isEmpty);
    await tester.pump(const Duration(seconds: 3));
    expect(core.asked, ['1 write l', '1 write s', '1 write \r']);
  });

  testWidgets('what is opened twice before it is answered opens once', (
    tester,
  ) async {
    final first = Completer<void>();
    await start(
      tester,
      size: wide,
      first: (core) => core
        ..kept.put(
          const Connection(
            id: 'c',
            name: 'Shell',
            scheme: 'ssh',
            address: 'attic.local',
            options: {
              'show': {'surface': 'terminal'},
            },
          ),
        )
        ..holds = first.future,
    );
    final shell = sessions.shelf['c']! as Connection;
    unawaited(sessions.openKept(shell));
    unawaited(sessions.openKept(shell));
    await tester.pump();
    expect(sessions.all, hasLength(1));
    expect(core.asked.where((each) => each == 'open c'), hasLength(1));
    first.complete();
    await tester.pump();

    core.ends(NewsEventsItemEndedEnding.lost, words: 'no answer for 30 s');
    await tester.pump();
    final again = Completer<void>();
    core.holds = again.future;
    await tester.tap(find.text('Open again'));
    await tester.tap(find.text('Open again'), warnIfMissed: false);
    await tester.pump();
    expect(core.asked.where((each) => each == 'open c'), hasLength(2));
    again.complete();
    await tester.pump();
  });

  testWidgets('a tab closed before it is answered is ended once it is', (
    tester,
  ) async {
    final held = Completer<void>();
    await start(tester, first: (core) => core.holds = held.future);
    final session = sessions.open(
      const Open(address: 'there', surface: OpenSurfaceTerminal()),
    );
    await tester.pump();
    sessions.close(session);
    await tester.pump();
    expect(core.asked, isNot(contains('1 end')));
    held.complete();
    await tester.pump();
    expect(core.asked, contains('1 end'));
  });

  testWidgets(
    'a session that ended says why, and opens again to the same node',
    (tester) async {
      await start(tester);
      await openTo(tester, 'there', 'Terminal');
      core
        ..isOpen()
        ..prints(utf8.encode('kept'))
        ..ends(NewsEventsItemEndedEnding.lost, words: 'no answer for 30 s');
      await tester.pump();
      expect(find.text('The link was lost: no answer for 30 s'), findsOne);
      expect(sessions.busy, isFalse);

      await tester.tap(find.text('Open again'));
      await tester.pump();
      expect(core.opened, hasLength(2));
      expect(core.opened.last.node, 'the-node');
      core.isOpen();
      await untilRead(tester);
      expect(screenOf(sessions.shown!), startsWith('kept'));
      expect(find.text('Open again'), findsNothing);
    },
  );

  testWidgets('telnet says that nothing of it is encrypted', (tester) async {
    await start(tester);
    final address = find.byKey(const ValueKey('address'));
    await tester.enterText(address, 'telnet://attic');
    await tester.pump();
    expect(
      find.textContaining('Nothing on the way to it is encrypted'),
      findsOne,
    );
    expect(find.byType(CommandLine), findsNothing);
    await openTo(tester, 'telnet://attic');
    core.isOpen();
    await tester.pump();
    expect(find.byIcon(Icons.no_encryption_outlined), findsOne);
  });

  testWidgets('a Windows machine opens its screen, or a terminal when chosen', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'nt://ana@attic');
    expect(core.opened.last.surface, isA<OpenSurfaceDesktop>());
    sessions.show(null);
    await tester.pump();
    await tester.enterText(
      find.byKey(const ValueKey('address')),
      'nt://ana@attic',
    );
    await tester.pump();
    await tester.tap(find.text('Terminal'));
    await openTo(tester, 'nt://ana@attic');
    expect(core.opened.last.surface, isA<OpenSurfaceTerminal>());
  });

  testWidgets('a machine without Bohío opens what its protocol has', (
    tester,
  ) async {
    await start(tester);
    // Of a node the person chooses; the choice is not there for the others.
    await tester.tap(find.text('Screen'));
    await openTo(tester, 'ssh://attic');
    expect(core.opened.last.surface, isA<OpenSurfaceTerminal>());
    expect(sessions.shown, isA<TerminalSession>());
    sessions.show(null);
    await tester.pump();
    await tester.enterText(
      find.byKey(const ValueKey('address')),
      'VNC://attic',
    );
    await tester.pump();
    expect(find.text('Terminal'), findsNothing);
    await openTo(tester, 'VNC://attic');
    expect(core.opened.last.surface, isA<OpenSurfaceDesktop>());
    expect(sessions.shown, isA<DesktopSession>());
  });

  testWidgets('an ssh host asks for the password, again when it was wrong', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'ssh://ana@attic');
    core.asks(1, {
      'kind': 'identity',
      'title': 'Is this the machine that is meant?',
      'identity': {
        'machine': 'attic:22',
        'algorithm': 'ssh-ed25519',
        'fingerprint': 'sha256:0a0b',
        'shown': 'SHA256:Cgs',
      },
    });
    await tester.pump();
    expect(find.text('SHA256:Cgs'), findsOne);
    expect(command('ssh_host_ed25519_key.pub'), findsOne);
    await tester.tap(find.text('Only this time'));
    core.asksPassword(2, said: 'Only for staff');
    await tester.pump();
    expect(find.text('Only for staff'), findsOne);
    await tester.pump();
    // The box has the keyboard, and what is typed cannot be read.
    final box = find.descendant(
      of: find.byType(IntakeFormView),
      matching: find.byType(EditableText),
    );
    tester.testTextInput.enterText('open-sesame');
    await tester.pump();
    expect(tester.widget<EditableText>(box).obscureText, isTrue);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    core.asksPassword(3, again: true);
    await tester.pump();
    expect(tester.widget<EditableText>(box).controller.text, isEmpty);
    await tester.tap(find.text('Do not answer'));
    await tester.pump();
    expect(core.asked, [
      '1 answer 1 {values: {fingerprint: sha256:0a0b}, always: false}',
      '1 answer 2 {values: {password: open-sesame}}',
      '1 answer 3 {}',
    ]);
    core.ends(NewsEventsItemEndedEnding.refused, words: 'no way to log in');
    await tester.pump();
    // It never opened, so there is no empty terminal to look at.
    expect(find.text('no way to log in'), findsOne);
    expect(command('bohio peer approve'), findsNothing);
  });

  testWidgets('a question that is withdrawn goes, and one behind it is shown', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'ssh://ana@attic');
    core
      ..asksPassword(1)
      ..asks(2, {'kind': 'prompts', 'title': 'attic:22 asks'});
    await tester.pump();
    expect(find.text('The password of ana'), findsOne);
    core.withdraws(1);
    await tester.pump();
    expect(find.text('attic:22 asks'), findsOne);
    core.withdraws(2);
    await tester.pump();
    expect(sessions.shown!.stage, Stage.opening);
    expect(core.asked, isEmpty);
  });

  testWidgets('a trusted machine is forgotten in the settings', (tester) async {
    await start(
      tester,
      first: (core) => core.kept.machines.add(
        TrustedMachinesMachinesItem(
          machine: 'ssh://attic:22',
          algorithm: 'ssh-ed25519',
          fingerprint: 'sha256:0a0b',
          at: DateTime.utc(2026),
        ),
      ),
    );
    await tester.pumpWidget(
      WindowsHost.wrap(
        MaterialApp(
          home: Material(
            child: SettingsPage(sessions: sessions, appearance: appearance()),
          ),
        ),
        windows: InlineWindows(),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('SHA256:Cgs'), findsOne);
    final forget = find.descendant(
      of: find.byKey(const ValueKey('ssh://attic:22')),
      matching: find.text('Forget'),
    );
    await tester.ensureVisible(forget);
    await tester.tap(forget);
    await tester.pumpAndSettle();
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.text('Forget it'));
    await tester.pumpAndSettle();
    expect(core.kept.machines, isEmpty);
    expect(find.text('None yet'), findsOne);
  });

  testWidgets('how terminals are is chosen in one, or in the settings', (
    tester,
  ) async {
    await start(tester, size: wide);
    await openTo(tester, 'there', 'Terminal');
    core.isOpen();
    await tester.pump();
    TerminalScreenView terminal() =>
        tester.widget(find.byType(TerminalScreenView, skipOffstage: false));
    expect(terminal().fontSize, 13);
    expect(terminal().controlVPastes, isTrue);
    expect(terminal().asksBeforeLines, isTrue);
    core.asked.clear();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.control);
    await tester.sendKeyEvent(LogicalKeyboardKey.equal, character: '=');
    await tester.sendKeyUpEvent(LogicalKeyboardKey.control);
    await tester.pump();
    expect(core.kept.chosen.terminalSize, 14);
    expect(core.kept.chosen.keepHistory, isTrue);
    expect(terminal().fontSize, 14);
    expect(core.asked.where((each) => each.contains('write')), isEmpty);
    terminal().onAsksNoMore!();
    await tester.pump();
    await tester.pump();
    expect(terminal().asksBeforeLines, isFalse);

    // What another program chose meanwhile stays.
    core.kept.chosen = const Choices(keepHistory: false, linesUnasked: true);
    await tester.tap(find.byKey(SectionRail.entryKey('settings')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    await tester.ensureVisible(find.byTooltip('Larger letters'));
    await tester.pump();
    await tester.tap(find.byTooltip('Larger letters'));
    for (final choice in [
      'Paste with Ctrl+V',
      'Ask before several lines are pasted',
    ]) {
      await tester.ensureVisible(find.text(choice));
      await tester.tap(find.text(choice));
    }
    await tester.pump(const Duration(seconds: 1));
    expect(
      core.kept.chosen,
      const Choices(
        keepHistory: false,
        terminalSize: 15,
        ctrlVTyped: true,
        linesUnasked: false,
      ),
    );
    expect(terminal().fontSize, 15);
    expect(terminal().controlVPastes, isFalse);
    expect(terminal().asksBeforeLines, isTrue);
  });

  testWidgets('a terminal takes no size where nothing can be kept', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) => core.nothingKept = 'bohio-app.cfg: it does not read',
    );
    await openTo(tester, 'there', 'Terminal');
    core.isOpen();
    await tester.pump();
    final terminal = tester.widget<TerminalScreenView>(
      find.byType(TerminalScreenView),
    );
    expect(terminal.onFontSize, isNull);
    expect(terminal.onAsksNoMore, isNull);
  });

  testWidgets('a machine that does not allow it says what its owner can run', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.ends(NewsEventsItemEndedEnding.refused, words: 'gui.view');
    await tester.pump();
    expect(find.text('Not allowed'), findsOne);
    expect(command('approve the-client --add --allow gui.view'), findsOne);
  });

  testWidgets('a request the core does not take is a tab that says so', (
    tester,
  ) async {
    await start(tester);
    core.refusal = 'stdio is no address of another machine';
    await openTo(tester, 'stdio://x', 'Terminal');
    expect(find.text('It did not work'), findsOne);
    expect(find.text(core.refusal!), findsOne);
  });

  testWidgets('a session fills the screen, and is the same one there', (
    tester,
  ) async {
    core = PlayedCore();
    sessions = Sessions(core);
    final full = PlayedFullscreen();
    final window = PlayedWindow();
    final layout = ShellLayout(store: MemoryLayoutStore());
    final notices = ShellNotices();
    await tester.pumpWidget(
      WindowsHost.wrap(
        MaterialApp(
          theme: looks.first.theme(Brightness.light),
          home: Home(
            sessions: sessions,
            layout: layout,
            appearance: appearance(),
            notices: notices,
            fullscreen: (_) => full,
            window: (_) => window,
          ),
        ),
        windows: InlineWindows(),
      ),
    );
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox());
      sessions.dispose();
      full.dispose();
      layout.dispose();
    });
    await openTo(tester, 'there', 'Screen');
    core.asksTrust();
    await tester.pumpAndSettle();
    await tester.tap(find.text('Yes, always'));
    core.isOpen();
    await tester.pumpAndSettle();
    expect(sessions.shown!.focus.hasFocus, isTrue);
    expect(window.title, 'there - Bohío');
    final before = tester.state(find.byType(DesktopView));
    final small = tester.getSize(find.byType(DesktopView));

    await tester.sendKeyEvent(LogicalKeyboardKey.f11);
    await tester.pumpAndSettle();
    expect(full.value, isTrue);
    expect(tester.state(find.byType(DesktopView)), same(before));
    expect(tester.getSize(find.byType(DesktopView)), const Size(800, 600));
    expect(small.height, lessThan(600));
    expect(systemKeys.value, SystemKeys.held);
    expect(
      find
          .textContaining('Ctrl+Alt+Shift+Escape gives them back')
          .hitTestable(),
      findsOne,
    );

    await tester.sendKeyEvent(LogicalKeyboardKey.f11);
    await tester.pumpAndSettle();
    expect(full.value, isFalse);
    expect(systemKeys.value, SystemKeys.free);
    expect(tester.state(find.byType(DesktopView)), same(before));
    expect(tester.getSize(find.byType(DesktopView)), small);

    // A notice still counts its time.
    await tester.pumpWidget(const SizedBox());
    notices.dispose();
  });

  testWidgets('moves that wait are one, and presses and keys are not', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pump();
    final session = sessions.shown! as DesktopSession;
    core
      ..asked.clear()
      ..lag = () => const Duration(milliseconds: 50);
    session
      ..pointer(1, 1, 0)
      ..pointer(2, 2, 0)
      ..pointer(3, 3, 0)
      ..pointer(3, 3, 1)
      ..pointer(4, 4, 1)
      ..pointer(5, 5, 1)
      ..key(0x61, 1, true)
      ..pointer(6, 6, 1)
      ..pointer(6, 6, 0);
    await tester.pump(const Duration(seconds: 1));
    expect(core.asked, [
      '1 pointer 3,3 0',
      '1 pointer 3,3 1',
      '1 pointer 5,5 1',
      '1 key 61 true',
      '1 pointer 6,6 1',
      '1 pointer 6,6 0',
    ]);
    core.lag = null;
  });

  testWidgets('a page says that it reads, and offers only what it has', (
    tester,
  ) async {
    final read = Completer<void>();
    await start(
      tester,
      size: wide,
      first: (core) => core
        ..serves = false
        ..readsFiles = false
        ..reads = read.future,
    );
    expect(find.text('Reading what is kept…'), findsOne);
    expect(find.text('Sharing'), findsNothing);
    read.complete();
    await tester.pump();
    await tester.pump();
    expect(find.text('Reading what is kept…'), findsNothing);
    expect(find.text('Nothing kept yet'), findsOne);
    expect(find.text('Open a machine and keep it.'), findsOne);
    await tester.tap(find.byIcon(Icons.settings_outlined));
    await tester.pumpAndSettle();
    expect(find.text('Export all that is kept'), findsOne);
    expect(find.text('Import connections'), findsNothing);
  });

  testWidgets('a screen is drawn, and has the keyboard and the pointer', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    const all = NewsEventsItemPictureChanged(x: 0, y: 0, width: 40, height: 30);
    const part = NewsEventsItemPictureChanged(x: 5, y: 6, width: 7, height: 8);
    const other = NewsEventsItemPictureChanged(x: 1, y: 9, width: 2, height: 9);
    // Pictures are made in real time, and the sessions run on the test's clock: each has its turn.
    Future<void> until(bool Function() done) async {
      for (var turn = 0; !done(); turn++) {
        expect(turn, lessThan(500), reason: 'it was never drawn');
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 5)),
        );
        await tester.pump();
      }
    }

    // The first news is of a part, but nothing is there yet to put it in. Those that come meanwhile are one.
    core
      ..paints(40, 30, part)
      ..paints(40, 30, part)
      ..paints(40, 30, other);
    final picture = (sessions.shown! as DesktopSession).picture;
    var changes = 0;
    picture.addListener(() => changes++);
    await until(() => changes == 2);
    core.paints(80, 30, part);
    await until(() => picture.width == 80);
    await tester.pump();
    expect(core.asked, [
      '1 picture 0,0 ${all.width}x${all.height}',
      '1 picture 1,6 11x12',
      '1 picture 0,0 80x30',
    ]);

    core.asked.clear();
    final view = find.byType(DesktopView);
    await tester.tapAt(
      tester.getCenter(view),
      kind: PointerDeviceKind.mouse,
      buttons: kSecondaryButton,
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    expect(core.asked, [
      '1 pointer 40,15 4',
      '1 pointer 40,15 0',
      '1 key ff09 true',
      '1 key ff09 false',
    ]);
    expect(find.text('there'), findsOne);
  });

  testWidgets('what was copied there is copied here when it is asked for', (
    tester,
  ) async {
    final files = TestDesktopFiles();
    addTearDown(files.dispose);
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    expect(core.asked, isNot(contains('1 ask clipboard')));
    await tester.tap(find.byTooltip('Copy what is on its clipboard'));
    expect(core.asked, contains('1 ask clipboard'));
    expect(files.written, isNull);

    final picture = Uint8List.fromList([1, 2, 3]);
    core.copied(text: 'there ñ', html: '<b>there</b>', picture: picture);
    await tester.pump();
    await tester.pump();
    final written = files.written!;
    expect(written.text!.value, 'there ñ');
    expect(written.html!.value, '<b>there</b>');
    expect(written.picture!.value, picture);
    expect(written.isPrivate, isFalse);
    expect(find.text('Copied from there'), findsOne);

    core.copied(text: '');
    await tester.pump();
    expect(files.written, same(written));
    core.copied(text: 'a password', isPrivate: true);
    await tester.pump();
    await tester.pump();
    expect(files.written!.isPrivate, isTrue);
    await tester.pumpAndSettle(const Duration(seconds: 6));
  });

  testWidgets('a machine is compared with the tools its kind of key has', (
    tester,
  ) async {
    await start(tester);
    for (final (algorithm, name, tool) in [
      ('ssh-rsa', 'key', 'ssh-keygen -lf /etc/ssh/ssh_host_rsa_key.pub'),
      (
        'ssh-ed25519',
        'key',
        'ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub',
      ),
      ('bohio', 'id', 'bohio id'),
      // A VNC server's own: OpenSSH has nothing to do with these.
      ('rsa', 'key', null),
      ('x509', 'certificate', null),
    ]) {
      await openTo(tester, 'there', 'Screen');
      core.asksTrust(algorithm: algorithm);
      await tester.pumpAndSettle();
      expect(find.textContaining('answered with this $name,'), findsOne);
      expect(
        [
          for (final each in tester.widgetList<CommandLine>(
            find.byType(CommandLine),
          ))
            each.command,
        ],
        [?tool],
      );
      sessions.close(sessions.shown!);
      sessions.show(null);
      await tester.pumpAndSettle();
    }
  });

  testWidgets('a clipboard is shared with a screen only once it is linked', (
    tester,
  ) async {
    final files = TestDesktopFiles();
    addTearDown(files.dispose);
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    files.copy(text: 'before');
    core.clipboardChanges();
    await tester.pumpAndSettle();
    expect(core.asked.where((each) => each.contains('clipboard')), isEmpty);

    core.asked.clear();
    await tester.tap(find.byTooltip('Share one clipboard with it'));
    await tester.pumpAndSettle();
    expect(core.asked, ['1 clipboard before']);
    files.copy(text: 'after');
    await tester.pumpAndSettle();
    files.copy(text: 'a password', isPrivate: true);
    await tester.pumpAndSettle();
    expect(core.asked, ['1 clipboard before', '1 clipboard after']);
    files.copy(text: 'rich', html: '<i>rich</i>');
    await tester.pumpAndSettle();
    expect(core.asked.last, '1 clipboard rich <i>rich</i>');

    // A person who asks for this very one gives what the link leaves alone.
    files.copy(text: 'a password', isPrivate: true);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip("Put this machine's clipboard there"));
    await tester.pumpAndSettle();
    expect(core.asked.last, '1 clipboard a password private');

    core.asked.clear();
    core.clipboardChanges();
    await tester.pump();
    expect(core.asked, ['1 ask clipboard']);
    core.copied(text: 'from there');
    await tester.pumpAndSettle();
    expect(core.asked, ['1 ask clipboard'], reason: 'it is not sent back');
    expect(find.text('Copied from there'), findsNothing);
    expect(files.written!.text!.value, 'from there');

    core.asked.clear();
    await tester.tap(find.byTooltip('Keep the clipboards apart'));
    await tester.pumpAndSettle();
    files.copy(text: 'later');
    core.clipboardChanges();
    await tester.pumpAndSettle();
    expect(core.asked, isEmpty);
  });

  testWidgets('a refusal to give the clipboard is said as one', (tester) async {
    final files = TestDesktopFiles();
    addTearDown(files.dispose);
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    files.copy(text: 'held');
    files.clipboardHeld = true;
    await tester.tap(find.byTooltip("Put this machine's clipboard there"));
    await tester.pumpAndSettle();
    expect(find.text('This machine did not give its clipboard'), findsOne);
    expect(
      find.text('This machine has nothing to give from its clipboard'),
      findsNothing,
    );
    expect(core.asked.where((each) => each.contains('clipboard')), isEmpty);
  });

  testWidgets('a refused copy can be written from a later press', (
    tester,
  ) async {
    final files = TestDesktopFiles();
    addTearDown(files.dispose);
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    files.clipboardHeld = true;
    await tester.tap(find.byTooltip('Copy what is on its clipboard'));
    core.copied(text: 'from there');
    await tester.pump();
    await tester.pump();
    expect(find.textContaining('did not take what was copied'), findsOne);
    expect(files.written, isNull);
    files.clipboardHeld = false;
    await tester.tap(find.widgetWithText(TextButton, 'Copy'));
    await tester.pump();
    await tester.pump();
    expect(files.written?.text?.value, 'from there');
  });

  testWidgets('a clipboard is given to the linked screen in front alone', (
    tester,
  ) async {
    final files = TestDesktopFiles();
    addTearDown(files.dispose);
    await start(tester);
    await openTo(tester, 'one', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Share one clipboard with it'));
    await tester.pumpAndSettle();
    sessions.show(null);
    await tester.pumpAndSettle();
    core.asked.clear();
    files.copy(text: 'meanwhile');
    await tester.pumpAndSettle();
    expect(core.asked.where((each) => each.contains('clipboard')), isEmpty);
    sessions.show(sessions.all.single);
    await tester.pumpAndSettle();
    expect(core.asked, contains('1 clipboard meanwhile'));
  });

  testWidgets('a screen is asked to be as large as its view when told to', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen(resizes: true);
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 1));
    expect(core.asked.where((each) => each.contains(' screen ')), isEmpty);
    await tester.tap(find.byTooltip('Make its screen as large as this window'));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 1));
    final view = tester.getSize(find.byType(DesktopView));
    final scale = tester.view.devicePixelRatio;
    expect(core.asked.where((each) => each.contains(' screen ')), [
      '1 screen ${(view.width * scale).round()}x${(view.height * scale).round()}',
    ]);
  });

  testWidgets('a screen that may not be resized has no such button', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    expect(
      find.byTooltip('Make its screen as large as this window'),
      findsNothing,
    );
  });

  testWidgets('a screen that has sound is played and muted', (tester) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    expect(find.byTooltip('Play its sound here'), findsNothing);
    core.says(sound: true);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Play its sound here'));
    expect(core.asked.last, '1 sound true');
    core.playsSound(true);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Mute its sound'));
    expect(core.asked.last, '1 sound false');
    core.playsSound(false);
    await tester.pumpAndSettle();
    expect(find.byTooltip('Play its sound here'), findsOne);
  });

  testWidgets('a session that is only watched is sent nothing', (tester) async {
    const only = 'Only watch: send nothing that is typed or clicked';
    final again = find.byTooltip(RegExp('^View only: nothing you type'));
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen(viewOnly: true);
    core.paints(
      4,
      2,
      const NewsEventsItemPictureChanged(x: 0, y: 0, width: 4, height: 2),
    );
    await tester.pumpAndSettle();
    core.asked.clear();
    await tester.sendKeyEvent(LogicalKeyboardKey.keyA);
    expect(core.asked.where((what) => what.contains('key')), isEmpty);
    await tester.tap(again);
    await tester.pumpAndSettle();
    expect(core.asked, contains('1 watch false'));
    expect(find.byTooltip(only), findsOne);
    expect(find.byTooltip('Send a Break'), findsNothing);
  });

  testWidgets('a serial line is sent a Break', (tester) async {
    await start(tester);
    await openTo(tester, 'there', 'Terminal');
    core.isOpen(breaks: true);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Send a Break'));
    expect(core.asked, contains('1 break'));
    await tester.tap(
      find.byTooltip('Only watch: send nothing that is typed or clicked'),
    );
    await tester.pumpAndSettle();
    core.asked.clear();
    await tester.tap(find.byTooltip('Send a Break'));
    expect(core.asked, isEmpty);
  });

  testWidgets('a screen names its tab, shows its lock and rings', (
    tester,
  ) async {
    final sounds = <Object?>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'SystemSound.play') sounds.add(call.arguments);
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        null,
      ),
    );
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    expect(find.byTooltip('Caps Lock is on there'), findsNothing);
    core.says(name: 'the attic', caps: true);
    await tester.pumpAndSettle();
    expect(find.text('the attic (there)'), findsOne);
    expect(find.byTooltip('Caps Lock is on there'), findsOne);
    expect(find.byTooltip('Scroll Lock is on there'), findsNothing);
    final apart = find.byTooltip('Num Lock is off there');
    expect(apart, findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.numLock);
    core.says(scroll: true);
    await tester.pumpAndSettle();
    expect(find.byTooltip('Scroll Lock is on there'), findsOne);
    expect(apart, findsOne);
    core.says(number: true);
    await tester.pumpAndSettle();
    expect(apart, findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.numLock);
    sounds.clear();
    core.rings();
    expect(sounds, ['SystemSoundType.alert']);
  });

  testWidgets('a machine that prints without end is told what was read of it', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Terminal');
    core.isOpen();
    final part = utf8.encode('yes\r\n' * 10000);
    for (var each = 0; each < 100; each++) {
      core.prints(part);
    }
    // As far as it is read at once: in a test's time everything that waits its turn has it as soon as any time passes.
    for (var each = 0; each < 1000; each++) {
      await Future<void>.value();
    }
    expect(core.read, greaterThan(0));
    expect(core.read, lessThan(part.length * 100));
    for (var each = 0; each < 10000 && core.read < part.length * 100; each++) {
      await tester.pump(const Duration(milliseconds: 1));
    }
    expect(core.read, part.length * 100);
    core.ends(NewsEventsItemEndedEnding.closed);
    await tester.pumpAndSettle();
  });

  testWidgets('a tab has the place beside what a program calls itself', (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Terminal');
    core
      ..isOpen()
      ..prints(utf8.encode('\x1b]2;the bank\x07'));
    await tester.pumpAndSettle();
    expect(sessions.shown!.title, 'the bank (there)');
  });

  testWidgets('what a machine says hides nothing', (tester) async {
    await start(tester);
    await openTo(tester, 'there', 'Terminal');
    core
      ..isOpen()
      ..prints(utf8.encode('\x1b]2;the \u202ebank\u200b\x07'));
    await tester.pumpAndSettle();
    expect(sessions.shown!.title, 'the bank (there)');
    core.prints(utf8.encode('\x1b]2;\u200b\x07'));
    await tester.pumpAndSettle();
    expect(sessions.shown!.title, 'there');
    core.asksPassword(2, said: 'Only\u202e for staff');
    await tester.pump();
    expect(find.text('Only<U+202E> for staff'), findsOne);
    core.ends(NewsEventsItemEndedEnding.refused, words: 'go\u2066 away');
    await tester.pumpAndSettle();
    expect(find.textContaining('go away'), findsOne);
  });

  testWidgets('a remote begins at the password, and OK brings the keyboard', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      television: true,
      opens: const Open(address: 'there', surface: OpenSurfaceTerminal()),
    );
    core.asksPassword(1, said: 'Only for staff');
    await tester.pumpAndSettle();
    expect(focusIn(find.byType(IntakeFormView)), isTrue);
    expect(tester.testTextInput.isVisible, isFalse);
    await tester.sendKeyEvent(LogicalKeyboardKey.select);
    await tester.pumpAndSettle();
    expect(tester.testTextInput.isVisible, isTrue);
  });

  /// Goes to where machines are looked for, and looks with [what].
  Future<void> lookWith(WidgetTester tester, String what) async {
    await tester.tap(find.byKey(SectionRail.entryKey('find')));
    await tester.pumpAndSettle();
    await tester.tap(find.text(what));
    await tester.pump();
    await tester.pump();
  }

  testWidgets('a look that is left before it is answered is stopped', (
    tester,
  ) async {
    final held = Completer<void>();
    await start(tester, size: wide, first: (core) => core.holds = held.future);
    await lookWith(tester, 'Local network');
    await tester.tap(find.byKey(SectionRail.entryKey('history')));
    await tester.pumpAndSettle();
    expect(core.asked, ['look with mdns on']);
    held.complete();
    await tester.pump();
    expect(core.asked, ['look with mdns on', 'stop 1001']);
  });

  testWidgets('machines are shown as they are found, and opened', (
    tester,
  ) async {
    await start(tester, size: wide);
    await lookWith(tester, 'Local network');
    expect(core.asked, ['look with mdns on']);
    expect(find.text('looking'), findsOne);

    core
      ..finds('attic', 'Attic', ['vnc://attic.local:5900', 'ssh://attic.local'])
      ..finds('shed', 'Shed', ['rdp://shed.local:3389'])
      ..hasLooked();
    await tester.pump();
    expect(find.text('Attic'), findsOne);
    expect(find.text('vnc, ssh'), findsOne);
    expect(find.text('2 machines · looking on'), findsOne);
    // This version has no RDP.
    expect(find.byTooltip('Open Shed'), findsNothing);

    core.loses('shed');
    await tester.pump();
    expect(find.text('Shed'), findsNothing);

    await tester.tap(find.byTooltip('Open Attic'));
    await tester.pump();
    expect(core.opened.single.address, 'vnc://attic.local:5900');
    expect(core.opened.single.surface, isA<OpenSurfaceDesktop>());
    // Nobody sees what it finds.
    expect(core.asked, contains('stop 1001'));
  });

  testWidgets('the page that was open is open again', (tester) async {
    final kept = MemoryLayoutStore()..kept = await _settingsOpen();
    await start(tester, size: wide, layout: kept);
    await tester.pumpAndSettle();
    expect(find.text('Appearance'), findsOne);
  });

  testWidgets('but what the app is started with is shown first', (
    tester,
  ) async {
    final kept = MemoryLayoutStore()..kept = await _settingsOpen();
    const opens = Open(address: 'there', surface: OpenSurfaceTerminal());
    await start(tester, size: wide, layout: kept, opens: opens);
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Appearance'), findsNothing);
    expect(core.opened.single.address, 'there');
  });

  testWidgets('a machine behind another app has a name for each way to it', (
    tester,
  ) async {
    await start(tester, size: wide);
    await lookWith(tester, 'Local network');
    const address = 'tcp://hut.local:7630#box';
    core
      ..finds('box', 'Box', [address], names: ['Terminal', 'Screen'])
      ..hasLooked();
    await tester.pump();
    expect(find.text('Terminal, Screen'), findsOne);

    await tester.tap(find.byTooltip('More for Box'));
    await tester.pumpAndSettle();
    expect(find.text('Copy $address'), findsOne);
    expect(find.text('Keep Screen ($address)'), findsOne);
    await tester.tap(find.text('Open Screen ($address)'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    expect(core.opened.single.address, address);
    expect(core.opened.single.surface, isA<OpenSurfaceDesktop>());

    // No command at that machine lets this app in: the other app decides.
    core.ends(NewsEventsItemEndedEnding.refused, words: 'not shared');
    await tester.pump();
    expect(find.text('not shared'), findsOne);
    expect(find.textContaining('bohio peer approve'), findsNothing);
  });

  test('a machine behind another is not taken for that one', () {
    Connection to(String scheme, {String? path}) => Connection(
      id: 'a',
      name: 'A',
      scheme: scheme,
      address: 'hut.local',
      port: 7630,
      path: path,
    );
    expect(
      leadsTo(to('bohio', path: '#box'), 'tcp://hut.local:7630#box'),
      isTrue,
    );
    expect(
      leadsTo(to('bohio', path: '#box'), 'tcp://hut.local:7630#attic'),
      isFalse,
    );
    expect(leadsTo(to('bohio'), 'tcp://hut.local:7630#box'), isFalse);
    expect(leadsTo(to('bohio'), 'tcp://hut.local:7630'), isTrue);
    expect(leadsTo(to('ssh'), 'tcp://hut.local:7630'), isFalse);
  });

  testWidgets('a password is kept in the vault that is ticked', (tester) async {
    await start(tester, size: wide);
    await openTo(tester, 'ssh://ana@there');
    core.asksPassword(1);
    await tester.pumpAndSettle();
    expect(find.textContaining('Keep it in'), findsNothing);
    core
      ..withdraws(1)
      ..asksPassword(2, vaults: ['home', 'work']);
    await tester.pumpAndSettle();
    final field = find.descendant(
      of: find.byType(QuestionView),
      matching: find.byType(EditableText),
    );
    await tester.enterText(field, 'open-sesame');
    await tester.tap(find.text('Keep it in the vault home'));
    await tester.pump();
    expect(find.text('Keep it in the vault work'), findsNothing);
    await tester.tap(find.text('Keep it in another vault'));
    await tester.pump();
    await tester.tap(find.text('Keep it in the vault work'));
    await tester.pump();
    await tester.tap(find.text('Go on'));
    await tester.pump();
    expect(core.asked.last, contains('keep_in: work'));

    // It is let in, and the vault that is to keep the password asks for its own.
    final waits = find.bySemanticsLabel(RegExp('waits for an answer'));
    core.isOpen();
    await tester.pumpAndSettle();
    expect(waits, findsNothing);
    core.asksPassword(3);
    await tester.pumpAndSettle();
    expect(waits, findsOne);
  });

  testWidgets('a search asks whom to trust and for a password, and goes on', (
    tester,
  ) async {
    await start(tester, size: wide);
    await lookWith(tester, 'Local network');
    core.asksTrust(algorithm: 'x509', search: core.searches);
    await tester.pump();
    expect(find.text('waits for an answer'), findsOne);
    await tester.tap(find.text('Yes, always'));
    await tester.pump();
    expect(core.asked.last, startsWith('1001 answer 7'));

    core.asksPassword(8, search: core.searches);
    await tester.pumpAndSettle();
    await tester.enterText(
      find.descendant(
        of: find.byType(QuestionView),
        matching: find.byType(EditableText),
      ),
      'swordfish',
    );
    await tester.tap(find.text('Go on'));
    await tester.pump();
    expect(core.asked.last, startsWith('1001 answer 8'));

    core
      ..finds('attic', 'Attic', ['vnc://attic.local:5900'])
      ..hasLooked();
    await tester.pump();
    expect(find.text('Attic'), findsOne);

    core.asksPassword(9, search: core.searches);
    await tester.pump();
    await tester.tap(find.text('Stop'));
    await tester.pump();
    expect(find.text('Go on'), findsNothing);
  });

  testWidgets('another app that was found is a source to look with', (
    tester,
  ) async {
    await start(tester, size: wide);
    core.kept.real = real;
    await lookWith(tester, 'Local network');
    core
      ..finds('hut', 'Bohío a1b2c3', ['tcp://192.0.2.7:7630'], leads: 'the-id')
      ..hasLooked();
    await tester.pump();
    expect(find.byTooltip('Open Bohío a1b2c3'), findsNothing);
    await tester.tap(find.byTooltip('Look at the machines of Bohío a1b2c3'));
    await tester.pumpAndSettle();
    expect(find.text('tcp://192.0.2.7:7630'), findsWidgets);
    expect(find.text('the-id'), findsOne);
  });

  testWidgets('a machine that was found is kept under a name', (tester) async {
    await start(tester, size: wide);
    await lookWith(tester, 'Local network');
    core
      ..finds('attic', 'Attic', ['ssh://attic.local:22'])
      ..hasLooked();
    await tester.pump();
    await tester.tap(find.byTooltip('More for Attic'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Keep ssh://attic.local:22'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep it'));
    await tester.pumpAndSettle();
    expect(sessions.shelf.all.single.name, 'Attic');
  });

  testWidgets('a found machine goes in the folder of what it is part of', (
    tester,
  ) async {
    await start(tester, size: wide);
    await lookWith(tester, 'Local network');
    core
      ..finds('attic', 'Attic', ['ssh://attic.local:22'], group: 'House')
      ..finds('shed', 'Shed', ['ssh://shed.local:22'], group: 'House')
      ..hasLooked();
    await tester.pump();
    for (final name in ['Attic', 'Shed']) {
      await tester.tap(find.byTooltip('More for $name'));
      await tester.pumpAndSettle();
      await tester.tap(find.textContaining('Keep ssh://'));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Keep it'));
      await tester.pumpAndSettle();
    }
    final folder = sessions.shelf.all.whereType<Folder>().single;
    expect(folder.name, 'House');
    expect(sessions.shelf.all.whereType<Connection>().map((it) => it.parent), [
      folder.id,
      folder.id,
    ]);
  });

  testWidgets('a kept machine that was found elsewhere gets its new address', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) => core.kept
        ..put(const Source(id: 's', name: 'Rack', provider: 'mdns'))
        ..put(
          const Connection(
            id: 'c',
            name: 'Attic',
            scheme: 'vnc',
            address: '10.0.0.7',
            source: 's',
            found: 'attic',
          ),
        ),
    );
    await lookWith(tester, 'Rack');
    core
      ..finds('attic', 'Attic', ['vnc://10.0.0.9'])
      ..hasLooked();
    await tester.pump();
    await tester.tap(find.byTooltip('More for Attic').last);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Give Attic the address vnc://10.0.0.9'));
    await tester.pumpAndSettle();
    final kept = sessions.shelf['c']! as Connection;
    expect(kept.address, contains('10.0.0.9'));
    expect(kept.found, 'attic');
  });

  testWidgets('a search that fails says why, and what it had found stays', (
    tester,
  ) async {
    await start(tester, size: wide);
    await lookWith(tester, 'Android phones');
    core
      ..finds('one', 'Tablet', ['adb://one'])
      ..hasLooked()
      ..stopsLooking(
        NewsEventsItemEndedEnding.failed,
        "adb's server: it went away",
      );
    await tester.pump();
    expect(find.text('Tablet'), findsOne);
    expect(find.textContaining("adb's server: it went away"), findsOne);

    await tester.tap(find.text('Look again'));
    await tester.pump();
    expect(find.text('found earlier'), findsOne);
    core.hasLooked();
    await tester.pump();
    expect(find.text('Tablet'), findsNothing);
    expect(find.text('Nothing was found'), findsOne);
  });

  testWidgets('what a machine prints does not reach the clipboard', (
    tester,
  ) async {
    final clipboard = <Object?>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') clipboard.add(call.arguments);
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        null,
      ),
    );
    await start(tester);
    await openTo(tester, 'there', 'Terminal');
    core.isOpen();
    await tester.pumpAndSettle();
    // The view answers this sequence only while it has the keyboard.
    expect(sessions.shown!.focus.hasFocus, isTrue);
    core.prints(utf8.encode('one \x1b]52;c;aGk=\x07two'));
    await tester.pumpAndSettle();
    expect(screenOf(sessions.shown!), startsWith('one two'));
    expect(clipboard, isEmpty);
  });

  testWidgets("a screen in a window has the system's keys when it is told to", (
    tester,
  ) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    expect(systemKeys.value, SystemKeys.free);

    await tester.tap(
      find.byTooltip("Send this system's keys there, like Alt+Tab"),
    );
    await tester.pumpAndSettle();
    expect(systemKeys.value, SystemKeys.held);

    // Taken back, they go there again by the same button.
    input.wayOut();
    await tester.pumpAndSettle();
    expect(systemKeys.value, SystemKeys.free);
    await tester.tap(
      find.byTooltip("Send this system's keys there, like Alt+Tab"),
    );
    await tester.pumpAndSettle();
    expect(systemKeys.value, SystemKeys.held);

    // Another tab has not been told to.
    sessions.show(null);
    await tester.pumpAndSettle();
    expect(systemKeys.value, SystemKeys.free);
    sessions.show(sessions.all.single);
    await tester.pumpAndSettle();
    expect(systemKeys.value, SystemKeys.held);

    core.ends(NewsEventsItemEndedEnding.closed);
    await tester.pumpAndSettle(const Duration(seconds: 6));
    expect(systemKeys.value, SystemKeys.free);
  });

  testWidgets('keys this system keeps for itself are sent to a screen', (
    tester,
  ) async {
    const secure = [
      '1 key ffe3 true',
      '1 key ffe9 true',
      '1 key ffff true',
      '1 key ffff false',
      '1 key ffe9 false',
      '1 key ffe3 false',
    ];
    Future<void> press(LogicalKeyboardKey key) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
      core.asked.clear();
      await tester.sendKeyEvent(key);
      await tester.pumpAndSettle();
    }

    Future<void> letGo() async {
      await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    }

    await start(tester, size: const Size(1400, 900));
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    core.asked.clear();
    await tester.tap(find.byTooltip(RegExp('^Send it keys')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Ctrl+Alt+Delete'));
    await tester.pumpAndSettle();
    expect(core.asked, secure);

    await press(LogicalKeyboardKey.end);
    expect(core.asked, secure);
    await letGo();

    await press(LogicalKeyboardKey.keyM);
    await letGo();
    expect(find.byType(CommandPalette), findsOne);
    await tester.enterText(find.byType(TextField).last, 'print');
    await tester.pumpAndSettle();
    core.asked.clear();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(core.asked, ['1 key ff61 true', '1 key ff61 false']);
    expect(sessions.shown!.focus.hasFocus, isTrue);

    // Keys the person gave it work at once, and the standard ones are the machine's again.
    await sessions.shelf.choose('shortcuts', {'secure': 'Ctrl+Alt+K'});
    await tester.pumpAndSettle();
    await press(LogicalKeyboardKey.keyK);
    expect(core.asked, secure);
    await letGo();
    await press(LogicalKeyboardKey.end);
    expect(core.asked, ['1 key ff57 true', '1 key ff57 false']);
    await letGo();
  });

  testWidgets('a key is held for the next one, until the real one comes', (
    tester,
  ) async {
    await start(tester, size: const Size(1400, 900));
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    core.asked.clear();
    Future<void> hold(String name) async {
      await tester.tap(find.byTooltip(RegExp('^Send it keys')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Hold $name for the next key'));
      await tester.pumpAndSettle();
    }

    await hold('Ctrl');
    expect(core.asked, ['1 key ffe3 true']);
    await tester.sendKeyEvent(LogicalKeyboardKey.end);
    await tester.pump();
    expect(core.asked.skip(1), [
      '1 key ff57 true',
      '1 key ff57 false',
      '1 key ffe3 false',
    ]);

    await hold('Ctrl');
    core.asked.clear();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.end);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    expect(core.asked, [
      '1 key ffe3 false',
      '1 key ffe3 true',
      '1 key ff57 true',
      '1 key ff57 false',
      '1 key ffe3 false',
    ]);
  });

  testWidgets('a shortcut gets the keys that are pressed for it', (
    tester,
  ) async {
    final kept = MemoryLayoutStore()..kept = await _settingsOpen();
    await start(tester, size: const Size(1400, 2400), layout: kept);
    await tester.pumpAndSettle();
    final row = find.byKey(const ValueKey('full'));
    await tester.tap(find.descendant(of: row, matching: find.text('F11')));
    await tester.pumpAndSettle();
    await tester.sendKeyEvent(LogicalKeyboardKey.f10);
    await tester.pumpAndSettle();
    expect(core.kept.chosen.shortcuts, {'full': 'F10'});
    expect(find.descendant(of: row, matching: find.text('F10')), findsOne);
  });

  testWidgets('a screen that is only shown takes nothing', (tester) async {
    await start(tester);
    await openTo(tester, 'there', 'Screen');
    core.isOpen(controls: false);
    await tester.pump();
    await tester.tap(find.byType(DesktopView));
    await tester.sendKeyEvent(LogicalKeyboardKey.keyA, character: 'a');
    expect(core.asked, isEmpty);
  });

  testWidgets("the app's keys work inside a session, and its tabs end it", (
    tester,
  ) async {
    await start(tester);
    for (final surface in const [OpenSurfaceTerminal(), OpenSurfaceDesktop()]) {
      final session = sessions.open(Open(address: 'there', surface: surface));
      core.isOpen();
      await tester.pump();
      core.asked.clear();
      expect(find.byType(TabStrip), findsOne);

      final keys = [
        LogicalKeyboardKey.controlLeft,
        LogicalKeyboardKey.shiftLeft,
        LogicalKeyboardKey.keyW,
      ];
      for (final key in keys) {
        await tester.sendKeyDownEvent(key);
      }
      for (final key in keys.reversed) {
        await tester.sendKeyUpEvent(key);
      }
      await tester.pump();
      expect(sessions.all, isEmpty, reason: '$surface');
      expect(core.asked, contains('${core.opened.length} end'));
      expect(core.asked.where((asked) => asked.contains('write')), isEmpty);
      // The letter was never pressed there; Control and Shift were, and are let go.
      expect(core.asked.where((asked) => asked.contains('key 57')), isEmpty);
      expect(
        core.asked.where((asked) => asked.endsWith('true')).length,
        core.asked.where((asked) => asked.endsWith('false')).length,
      );
      expect(session.id, isNotNull);
    }
    expect(find.text('Open another machine'), findsOne);
  });

  testWidgets('a shortcut acts once, whatever has the keyboard', (
    tester,
  ) async {
    await start(tester);
    for (final surface in const [OpenSurfaceTerminal(), OpenSurfaceDesktop()]) {
      final tabs = [
        for (var count = 0; count < 3; count++)
          sessions.open(Open(address: 'there $count', surface: surface)),
      ];
      sessions.show(tabs.first);
      await tester.pump();
      core.isOpen();
      await tester.pump();
      expect(tabs.first.focus.hasFocus, isTrue, reason: '$surface');
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.pageDown);
      await tester.pump();
      expect(sessions.shown, tabs[1], reason: '$surface');
      await tester.sendKeyEvent(LogicalKeyboardKey.keyW);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pump();
      expect(sessions.all, [tabs[0], tabs[2]], reason: '$surface');
      for (final each in sessions.all) {
        sessions.close(each);
      }
      await tester.pump();
    }
  });

  const terminal = {'surface': 'terminal'};
  Finder tree(String text) => find.descendant(
    of: find.byType(CollectionTree),
    matching: find.text(text),
  );
  void fill(PlayedCore core) {
    core.kept
      ..put(const Folder(id: 'f', name: 'Home'))
      ..put(
        const Host(id: 'h', name: 'Attic', address: '10.0.0.7', parent: 'f'),
      )
      ..put(
        const Connection(
          id: 'c',
          name: 'Shell',
          scheme: 'bohio',
          parent: 'h',
          options: {'show': terminal},
        ),
      )
      ..put(
        const Connection(
          id: 'lost',
          name: 'Lost',
          scheme: 'bohio',
          address: 'far',
          parent: 'gone',
          options: {'show': terminal},
        ),
      );
  }

  testWidgets('the settings say how much is kept, and where', (tester) async {
    final kept = MemoryLayoutStore()..kept = await _settingsOpen();
    await start(
      tester,
      size: const Size(1400, 2600),
      layout: kept,
      first: fill,
    );
    await tester.pumpAndSettle();
    expect(find.text('/home/ana/collection.sqlite3'), findsOne);
    expect(find.textContaining('One host, 0 profiles'), findsOne);
  });

  testWidgets('a kept connection is looked for from a session', (tester) async {
    await start(tester, size: wide, first: fill);
    sessions.open(const Open(address: 'there', surface: OpenSurfaceTerminal()));
    await tester.pump();
    core.isOpen();
    await tester.pump();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();
    final filter = find.descendant(
      of: find.byKey(const ValueKey('filter')),
      matching: find.byType(EditableText),
    );
    expect(tester.widget<EditableText>(filter).focusNode.hasFocus, isTrue);
  });

  testWidgets('whether machines answer is shown once it is asked for', (
    tester,
  ) async {
    await start(tester, size: wide, first: fill);
    expect(find.byTooltip('Check again whether they answer'), findsNothing);
    expect(core.asked, isEmpty);

    await tester.tap(find.byKey(SectionRail.entryKey('settings')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Check whether machines answer'));
    await tester.pumpAndSettle();
    expect(core.asked, ['check c lost']);
    await tester.tap(find.byKey(SectionRail.entryKey('sessions')));
    await tester.pumpAndSettle();
    expect(find.byTooltip('Being checked'), findsOne);

    core
      ..hasChecked('lost', Reach.silent, 'timed out')
      ..hasChecked('c', Reach.answers)
      ..stopsLooking(NewsEventsItemEndedEnding.exited, '');
    await tester.pumpAndSettle();
    expect(find.byTooltip(RegExp('^No answer\nChecked at ')), findsOne);
    await tester.tap(tree('Lost'));
    await tester.pumpAndSettle();
    expect(find.text('Whether it answers'), findsOne);
    expect(find.text('No answer'), findsOne);

    sessions.reaches.turn(on: false);
    await tester.pumpAndSettle();
    expect(find.byTooltip(RegExp('^No answer')), findsNothing);
    expect(find.text('Whether it answers'), findsNothing);
    expect(core.opened, isEmpty);
  });

  test('a machine is asked again when it may be another answer', () async {
    final core = PlayedCore();
    fill(core);
    final shelf = Shelf(core);
    await shelf.ready;
    var time = DateTime(2026);
    final reaches = Reaches(core, shelf, now: () => time);
    final heard = core.news.listen(reaches.take);
    addTearDown(heard.cancel);
    // The number of a check comes a turn after it is asked for.
    Future<void> numbered() => Future<void>.delayed(Duration.zero);
    Future<void> tells(Map<String, Reach> all) async {
      await numbered();
      all.forEach(core.hasChecked);
      core.stopsLooking(NewsEventsItemEndedEnding.exited, '');
    }

    reaches
      ..again()
      ..turn(on: true);
    expect(core.asked, ['check c lost']);
    expect(reaches.asks('c'), isTrue);
    // While they are asked nobody asks them a second time.
    reaches.again();
    expect(core.asked, hasLength(1));
    await tells({'c': Reach.answers, 'lost': Reach.refused});
    expect(reaches.looking, isFalse);
    expect(reaches.of('lost')!.reach, Reach.refused);

    time = time.add(const Duration(seconds: 29));
    reaches.again();
    expect(core.asked, hasLength(1));
    time = time.add(const Duration(seconds: 2));
    reaches.again();
    expect(core.asked.last, 'check c lost');
    await tells({'c': Reach.answers, 'lost': Reach.refused});

    // Another name leads to the same machine, another address of its host does not.
    core.asked.clear();
    final connection = shelf['c']! as Connection;
    await shelf.save(connection.changed({'name': 'Other'}));
    expect(core.asked, isEmpty);
    await shelf.save(shelf['h']!.changed({'address': '10.0.0.8'}));
    expect(core.asked, ['check c']);
    // What the first check tells after a second change is of a place it does not lead to any more.
    await shelf.save(shelf['h']!.changed({'address': '10.0.0.9'}));
    expect(core.asked, ['check c', 'check c']);
    await shelf.remove(shelf['lost']!);
    await numbered();
    expect(reaches.of('lost'), isNull);

    reaches.turn(on: false);
    expect(core.asked.where((each) => each.startsWith('stop')), hasLength(2));
    expect(reaches.of('c'), isNull);
    reaches.dispose();
  });

  testWidgets('what was opened once and worked can be kept as it goes', (
    tester,
  ) async {
    await start(tester, size: wide);
    core.kept.real = real;
    // One that never opened is not offered.
    await openTo(tester, 'nowhere', 'Terminal');
    core.ends(NewsEventsItemEndedEnding.unreachable);
    await tester.pump();
    expect(find.byTooltip('Keep this connection'), findsNothing);
    sessions.close(sessions.shown!);
    await tester.pumpAndSettle();

    await tester.enterText(find.byKey(const ValueKey('address')), 'there');
    await tester.pump();
    await tester.tap(find.widgetWithText(OutlinedButton, 'Settings'));
    await tester.pumpAndSettle();
    expect(find.text('Open once'), findsOne);
    await tester.enterText(find.widgetWithText(TextField, 'Port'), '7443');
    await tester.pump();
    await tester.tap(
      find.descendant(
        of: find.byType(ShellDialog),
        matching: find.widgetWithText(FilledButton, 'Open'),
      ),
    );
    // Its page turns a wheel while it opens, once the form has gone.
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(core.asked, contains('open once there:7443'));
    expect(core.kept.records, isEmpty);
    core.isOpen();
    await tester.pumpAndSettle();

    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyW);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();
    expect(sessions.all, isEmpty);
    expect(find.textContaining('is not kept'), findsOne);
    await tester.tap(find.text('Keep it'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const ValueKey('name')), 'My shell');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep it'));
    await tester.pumpAndSettle();
    final kept = core.kept.records.values.single.record as Connection;
    expect((kept.name, kept.port), ('My shell', 7443));
  });

  testWidgets('what is typed is kept, and opens again', (tester) async {
    await start(tester, size: wide);
    expect(find.text('Nothing kept yet'), findsOne);
    await tester.enterText(find.byKey(const ValueKey('address')), 'there');
    await tester.pump();
    await tester.tap(find.widgetWithText(OutlinedButton, 'Keep'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const ValueKey('name')), 'My shell');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep it'));
    await tester.pumpAndSettle();
    expect(tree('My shell'), findsOne);
    expect(find.text('What it opens'), findsOne);
    expect(core.opened, isEmpty);

    await tester.tap(find.byTooltip('Open My shell'));
    await tester.pump();
    expect(core.asked, ['open made 0']);
    // While it opens there is nothing to press a second time.
    expect(find.byTooltip('Open My shell'), findsNothing);
    core.asksTrust();
    await tester.pump();
    await tester.tap(find.text('Yes, always'));
    core.isOpen();
    await tester.pumpAndSettle();
    expect(sessions.shown!.title, 'My shell');

    await tester.tap(find.byTooltip('End My shell'));
    await tester.pumpAndSettle();
    expect(sessions.all, isEmpty);
    await tester.tap(find.byTooltip('Open My shell'));
    await tester.pump();
    expect(core.asked.last, 'open made 0');
  });

  testWidgets('the tree shows all that is kept, and finds what is closed', (
    tester,
  ) async {
    await start(tester, size: wide, first: fill);
    expect(tree('Home'), findsOne);
    expect(tree('Attic'), findsOne);
    // A host is closed at first; what has lost its place is at the top.
    expect(tree('Shell'), findsNothing);
    expect(tree('Lost'), findsOne);

    await tester.enterText(find.byKey(const ValueKey('filter')), 'shell');
    await tester.pumpAndSettle();
    expect(tree('Shell'), findsOne);
    expect(tree('Home'), findsOne);
    expect(tree('Lost'), findsNothing);
    await tester.enterText(find.byKey(const ValueKey('filter')), '10.0.0');
    await tester.pumpAndSettle();
    expect(tree('Attic'), findsOne);
    expect(tree('Shell'), findsOne);
    await tester.enterText(find.byKey(const ValueKey('filter')), 'nowhere');
    await tester.pumpAndSettle();
    expect(find.text('Nothing matches'), findsOne);
    await tester.tap(find.byTooltip('Clear the search'));
    await tester.pumpAndSettle();
    expect(tree('Shell'), findsNothing);

    // Choosing a connection opens nothing, and says where its address is from.
    await tester.tap(find.bySemanticsLabel('Open Attic'));
    await tester.pumpAndSettle();
    await tester.tap(tree('Shell'));
    await tester.pumpAndSettle();
    expect(core.opened, isEmpty);
    expect(find.text('from the host Attic'), findsOne);
    expect(find.text('in Home / Attic'), findsOne);

    // The right button has the menu of the row, and a second press opens it.
    await tester.tap(tree('Shell'), buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    expect(find.text('Copy its address'), findsOne);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    await tester.tap(tree('Shell'));
    await tester.pump(kDoubleTapMinTime);
    await tester.tap(tree('Shell'));
    await tester.pump();
    expect(core.asked, ['open c']);
  });

  testWidgets('the tree is narrowed to what has the chosen tags', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) {
        for (final (id, tags) in [
          ('One', ['prod']),
          ('Two', ['prod', 'web']),
          ('Three', ['production']),
        ]) {
          core.kept.put(
            Connection(
              id: id,
              name: id,
              scheme: 'ssh',
              address: id,
              tags: tags,
            ),
          );
        }
      },
    );
    await tester.pumpAndSettle();
    List<String> shown() => [
      for (final name in ['One', 'Two', 'Three'])
        if (tree(name).evaluate().isNotEmpty) name,
    ];
    Future<void> choose(String tag) async {
      await tester.tap(find.byTooltip('Show what has a tag'));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(TextButton, tag));
      await tester.pumpAndSettle();
    }

    expect(shown(), ['One', 'Two', 'Three']);
    await choose('prod');
    expect(shown(), ['One', 'Two']);
    await choose('web');
    expect(shown(), ['Two']);
    await tester.tap(find.byTooltip('Not only prod'));
    await tester.tap(find.byTooltip('Not only web'));
    await tester.pumpAndSettle();
    expect(shown(), ['One', 'Two', 'Three']);
  });

  testWidgets('a record is renamed, moved, copied and removed from its menu', (
    tester,
  ) async {
    await start(tester, size: wide, first: fill);
    Record at(String id) => core.kept.records[id]!.record;
    Future<void> choose(String name, String what) async {
      await tester.tap(find.byTooltip('More for $name'));
      await tester.pumpAndSettle();
      await tester.tap(find.text(what).last);
      await tester.pumpAndSettle();
    }

    await choose('Lost', 'Rename');
    await tester.enterText(find.byKey(const ValueKey('name')), 'Found');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Rename'));
    await tester.pumpAndSettle();
    expect(at('lost').name, 'Found');

    await choose('Found', 'Move');
    await tester.tap(find.text('In a new folder'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const ValueKey('name')), 'Lab');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Make it'));
    await tester.pumpAndSettle();
    final lab = core.kept.records.values
        .map((each) => each.record)
        .firstWhere((each) => each.name == 'Lab');
    expect(at('lost').parent, lab.id);
    await choose('Found', 'Move');
    await tester.tap(find.text('Home / Attic'));
    await tester.pumpAndSettle();
    expect(at('lost').parent, 'h');

    // A folder is not offered itself, nor what is in it.
    await choose('Home', 'Move');
    expect(find.text('Home / Attic'), findsNothing);
    expect(find.text('At the top'), findsOne);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    await choose('Attic', 'Copy');
    expect(tree('Attic (copy)'), findsOne);

    await choose('Attic', 'Remove');
    expect(find.text('What is in it is removed too: Found, Shell.'), findsOne);
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.widgetWithText(FilledButton, 'Remove'));
    await tester.pumpAndSettle();
    expect(core.kept.records.keys, isNot(contains('h')));
    expect(core.kept.records.keys, isNot(contains('c')));

    core.kept.refusal = 'the disk is full';
    await choose('Home', 'Copy');
    expect(find.text('the disk is full'), findsOne);
    expect(tree('Home (copy)'), findsNothing);
  });

  /// The box of a field in the form.
  Finder box(String path) => find.descendant(
    of: find.byKey(Key('form-field-$path')),
    matching: find.byType(TextField),
    matchRoot: true,
  );

  testWidgets('a connection is made in a host, and takes what it leaves out', (
    tester,
  ) async {
    await start(tester, size: wide, first: fill);
    core.kept.real = real;
    await tester.tap(find.byTooltip('More for Attic'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New connection').last);
    await tester.pumpAndSettle();
    expect(find.text('New connection'), findsOne);
    // It begins with the name.
    final name = find.descendant(
      of: box('name'),
      matching: find.byType(EditableText),
    );
    expect(tester.widget<EditableText>(name).focusNode.hasFocus, isTrue);
    // The host's address is what it gets, said before it is kept.
    expect(
      find.textContaining('10.0.0.7, from the host Attic', findRichText: true),
      findsOne,
    );

    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await tester.pumpAndSettle();
    expect(core.kept.records, hasLength(4), reason: 'it has no name yet');
    await tester.enterText(box('name'), 'Console');
    await tester.enterText(box('port'), '70000');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await tester.pumpAndSettle();
    expect(core.kept.records, hasLength(4), reason: 'no such port');
    await tester.enterText(box('port'), '7650');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await tester.pumpAndSettle();
    final made = core.kept.records.values.last.record as Connection;
    expect(made.name, 'Console');
    expect(made.scheme, 'bohio');
    expect(made.port, 7650);
    expect(made.parent, 'h');
    expect(made.address, isNull);
    // Its page is shown.
    expect(find.text('What it opens'), findsOne);
  });

  testWidgets('a whole address goes to its boxes, and is given out again', (
    tester,
  ) async {
    final clipboard = <Object?>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') clipboard.add(call.arguments);
        return null;
      },
    );
    await start(tester, size: wide);
    core.kept.real = real;
    await tester.tap(find.byTooltip('Add'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New connection').last);
    await tester.pumpAndSettle();
    await tester.enterText(box('name'), 'Shed');
    await tester.enterText(box('address'), 'ssh://shed:123456');
    await tester.pump();
    await tester.tap(box('name'));
    await tester.pumpAndSettle();
    expect(find.textContaining('the port is no number up to 65535'), findsOne);
    await tester.enterText(
      box('address'),
      'ssh://root:hunter2@shed:2222/srv?compression=yes',
    );
    await tester.pump();
    await tester.tap(box('name'));
    await tester.pumpAndSettle();
    expect(find.textContaining('the port is no number'), findsNothing);
    expect(
      find.textContaining('to sign in: password', findRichText: true),
      findsOne,
    );
    expect(find.textContaining('hunter2', findRichText: true), findsNothing);
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await tester.pumpAndSettle();
    final made = core.kept.records.values.single.record as Connection;
    expect(made.scheme, 'ssh');
    expect(made.address, 'shed');
    expect(made.port, 2222);
    expect(made.path, '/srv?compression=yes');
    expect(made.username, 'root');

    await tester.tap(find.byTooltip('More for Shed'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Copy its address').last);
    await tester.pumpAndSettle();
    expect(clipboard, [
      {'text': 'ssh://root@shed:2222/srv?compression=yes'},
    ]);
  });

  testWidgets('a connection with a terminal opens in that of this computer', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      ownTerminal: SystemTerminal(
        system: 'linux',
        environment: {},
        beside: '/no',
      ),
      first: (core) => core.kept
        ..put(
          const Connection(
            id: 'c',
            name: 'Attic',
            scheme: 'ssh',
            address: 'attic',
          ),
        )
        ..put(
          const Connection(
            id: 'v',
            name: 'Barn',
            scheme: 'vnc',
            address: 'barn',
          ),
        ),
    );
    await tester.tap(tree('Barn'), buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    expect(find.text('Open in the terminal of this computer'), findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    await tester.tap(tree('Attic'), buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Open in the terminal of this computer'));
    await tester.pumpAndSettle();
    expect(find.textContaining('there is no bohio-app-cli in /no'), findsOne);
  });

  testWidgets('a connection lets go of its kept password', (tester) async {
    await start(
      tester,
      size: wide,
      first: (core) => core.kept.put(
        const Connection(
          id: 'c',
          name: 'Attic',
          scheme: 'ssh',
          address: 'attic',
          secrets: {'password': 'secret:home/attic', 'token': 'secret:home/t'},
        ),
      ),
    );
    Future<void> ask() async {
      await tester.tap(tree('Attic'), buttons: kSecondaryButton);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Stop using its kept password'));
      await tester.pumpAndSettle();
      expect(find.textContaining('It stays in its vault.'), findsOne);
    }

    Map<String, String>? secrets() =>
        (core.kept.records['c']!.record as Connection).secrets;

    await ask();
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(secrets(), hasLength(2));
    await ask();
    // The button is held back at first.
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.text('Stop using it'));
    await tester.pumpAndSettle();
    expect(secrets(), {'token': 'secret:home/t'});
  });

  testWidgets('an address is copied with its password once its vault is open', (
    tester,
  ) async {
    final files = TestDesktopFiles();
    addTearDown(files.dispose);
    await start(
      tester,
      size: wide,
      first: (core) => core.kept
        ..put(
          const Connection(
            id: 'c',
            name: 'Attic',
            scheme: 'ssh',
            address: 'attic',
            secrets: {'password': 'secret:home/attic'},
          ),
        )
        ..put(
          const Connection(
            id: 'd',
            name: 'Shed',
            scheme: 'ssh',
            address: 'shed',
          ),
        ),
    );
    Future<void> copy() async {
      await tester.tap(tree('Attic'), buttons: kSecondaryButton);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Copy its address with the password'));
      await tester.pump();
    }

    await tester.tap(tree('Shed'), buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    expect(find.text('Copy its address with the password'), findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    await copy();
    expect(core.asked, ['read the password of c']);
    core.asksPassword(3, search: 1001);
    await tester.pumpAndSettle();
    expect(find.text('The password of Attic'), findsOne);
    await tester.enterText(find.byType(TextField).last, 'the vault');
    await tester.tap(find.text('Go on'));
    await tester.pump();
    core.stopsLooking(NewsEventsItemEndedEnding.exited, '');
    await tester.pumpAndSettle();
    expect(find.text('The password of Attic'), findsNothing);
    expect(core.asked.last, 'take 1001');
    expect(find.textContaining('hunter2', findRichText: true), findsNothing);
    expect(find.text('Copied with its password, for 30 seconds'), findsOne);
    expect(files.written?.text?.value, 'ssh://ana:hunter2@attic');
    expect(files.written?.isPrivate, isTrue);
    await tester.pump(const Duration(seconds: 30));
    expect(files.written, isNull);

    // Leaving the question copies nothing.
    core.asked.clear();
    await copy();
    core.asksPassword(4, search: 1002);
    await tester.pumpAndSettle();
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(core.asked, ['read the password of c', 'stop 1002']);
    core.stopsLooking(NewsEventsItemEndedEnding.closed, '');
    await tester.pumpAndSettle();
    expect(core.asked, hasLength(2));

    core.withholds = 'its password is inherited';
    await copy();
    await tester.pumpAndSettle();
    expect(find.textContaining('its password is inherited'), findsOne);
  });

  testWidgets('Tab goes through a whole form before its buttons', (
    tester,
  ) async {
    await start(tester, size: wide);
    core.kept.real = real;
    await tester.tap(find.byTooltip('Add'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New connection').last);
    await tester.pumpAndSettle();
    await tester.enterText(box('name'), 'Shed');
    await tester.enterText(box('address'), 'ssh://shed');
    await tester.tap(box('name'));
    await tester.pumpAndSettle();
    bool inBody() =>
        FocusManager.instance.primaryFocus!.context!
            .findAncestorWidgetOfExactType<IntakeFormView>() !=
        null;
    final went = <bool>[];
    do {
      went.add(inBody());
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
    } while (went.length < 80 && (went.last || !inBody()));
    // All of its fields, more than the window holds, then Cancel and Keep.
    expect(went.length, greaterThan(14));
    expect(went.indexOf(false), went.length - 2);
  });

  testWidgets('an address that names a carrier is taken apart as it is kept', (
    tester,
  ) async {
    await start(tester, size: wide);
    core.kept.real = real;
    await tester.tap(find.byTooltip('Add'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New connection').last);
    await tester.pumpAndSettle();
    await tester.enterText(box('name'), 'Hut');
    await tester.enterText(box('address'), 'wss://hut.example/node');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await tester.pumpAndSettle();
    final made = core.kept.records.values.single.record as Connection;
    expect(made.scheme, 'bohio');
    expect(made.address, 'hut.example');
    expect(made.path, '/node');
    expect(made.options, {'carrier': 'wss'});
  });

  testWidgets('a form keeps what it does not draw, and what it cannot open', (
    tester,
  ) async {
    const secret = {'password': 'elsewhere:1'};
    await start(
      tester,
      size: wide,
      first: (core) => core.kept
        ..put(const Folder(id: 'f', name: 'Home', username: 'root'))
        ..put(
          const Connection(
            id: 'c',
            name: 'Old',
            scheme: 'gopher',
            address: 'far',
            parent: 'f',
            secrets: secret,
            source: 's',
            options: {
              'quality': 7,
              'deep': {'er': true},
            },
          ),
        ),
    );
    core.kept.real = real;
    Connection old() => core.kept.records['c']!.record as Connection;
    await tester.tap(tree('Old'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Edit'));
    await tester.pumpAndSettle();
    expect(
      find.textContaining('does not open gopher', findRichText: true),
      findsOne,
    );
    await tester.enterText(box('address'), 'near');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await tester.pumpAndSettle();
    expect(old().address, 'near');
    expect(old().secrets, secret);
    expect(old().source, 's');
    expect(old().options, {
      'quality': 7,
      'deep': {'er': true},
    });

    // Leaving with something typed asks first.
    await tester.tap(find.byTooltip('Edit'));
    await tester.pumpAndSettle();
    await tester.enterText(box('address'), 'nowhere');
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.widgetWithText(FilledButton, 'Discard'));
    await tester.pumpAndSettle();
    expect(find.byType(ShellDialog), findsNothing);
    expect(old().address, 'near');
  });

  testWidgets('an inherited user name is shown, and can be refused', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) => core.kept
        ..put(const Folder(id: 'f', name: 'Home', username: 'root'))
        ..put(const Host(id: 'h', name: 'Attic', parent: 'f')),
    );
    core.kept.real = real;
    Host attic() => core.kept.records['h']!.record as Host;
    Future<void> edit() async {
      await tester.tap(tree('Attic'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Edit'));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
    }

    Future<void> press(String what) async {
      await tester.ensureVisible(find.text(what));
      await tester.pumpAndSettle();
      await tester.tap(find.text(what));
      await tester.pumpAndSettle();
    }

    Future<void> turnTo(String what) async {
      await press('The same as the folder Home');
      await tester.tap(find.text(what).last);
      await tester.pumpAndSettle();
    }

    await edit();
    expect(find.textContaining('User name root'), findsOne);
    await turnTo('A user name and password typed here');
    expect(
      find.textContaining('root, from the folder Home', findRichText: true),
      findsOne,
    );
    await press('Use none instead');
    await press('Keep');
    expect(attic().username, '');
    await edit();
    await press('Use what is inherited');
    await press('Keep');
    expect(attic().username, isNull);
  });

  testWidgets('a session moves to a window of its own and back', (
    tester,
  ) async {
    await start(tester, size: const Size(1400, 900), windows: true);
    await openTo(tester, 'there', 'Screen');
    core.isOpen();
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Move it to a window of its own'));
    await tester.pumpAndSettle();
    expect(find.text('there is in a window of its own.'), findsOne);
    expect(find.byType(DesktopView, skipOffstage: false), findsOne);
    expect(find.byTooltip('Bring it back as a tab'), findsOne);
    core.asked.clear();
    await tester.sendKeyEvent(LogicalKeyboardKey.end);
    expect(core.asked, ['1 key ff57 true', '1 key ff57 false']);

    await tester.tap(find.text('Bring it back here'));
    await tester.pumpAndSettle();
    expect(find.text('there is in a window of its own.'), findsNothing);
    expect(find.byTooltip('Bring it back as a tab'), findsNothing);
    expect(find.byType(DesktopView), findsOne);
    expect(sessions.all, hasLength(1));

    // It goes with its session.
    await tester.tap(find.byTooltip('Move it to a window of its own'));
    await tester.pumpAndSettle();
    sessions.close(sessions.all.single);
    await tester.pumpAndSettle();
    expect(find.byType(DesktopView, skipOffstage: false), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('a link of another app is shown, and opens nothing by itself', (
    tester,
  ) async {
    tester.platformDispatcher.defaultRouteNameTestValue = 'vnc://attic.local';
    addTearDown(tester.platformDispatcher.clearDefaultRouteNameTestValue);
    final links = SystemLinks();
    addTearDown(links.dispose);
    await start(tester, size: wide, links: links);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(find.text('vnc://attic.local'), findsOne);
    for (final (link, shown) in [
      ('ssh://root@shed.local:2222', true),
      ('shell:///?program=x', false),
    ]) {
      await tester.binding.handlePushRoute(link);
      await tester.pumpAndSettle();
      expect(find.text(link), shown ? findsOne : findsNothing);
      tester.takeException();
    }
    expect(core.opened, isEmpty);
  });

  testWidgets('a relay is a node or an ssh machine, and is named', (
    tester,
  ) async {
    Connection to(String id, String scheme, [String? via]) => Connection(
      id: id,
      name: id.toUpperCase(),
      scheme: scheme,
      address: '$id.local',
      via: via,
    );
    await start(
      tester,
      size: wide,
      first: (core) => core.kept
        ..put(to('gate', 'ssh'))
        ..put(to('inner', 'bohio', 'gate'))
        ..put(to('desk', 'vnc', 'inner')),
    );
    core.kept.real = real;
    List<String> offered(String id) => [
      for (final each in relaysFor(sessions.shelf, sessions.shelf[id]!))
        each.id,
    ];
    expect(offered('desk'), ['gate', 'inner']);
    // Not itself, nor what goes through it.
    expect(offered('gate'), isEmpty);
    expect(offered('inner'), ['gate']);

    await tester.tap(tree('DESK'));
    await tester.pumpAndSettle();
    expect(find.text('Goes through'), findsWidgets);
    expect(find.text('INNER'), findsNWidgets(2));
    await tester.tap(find.byTooltip('More for GATE'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove').last);
    await tester.pumpAndSettle();
    expect(find.textContaining('go through it'), findsOne);
    expect(find.textContaining('DESK, INNER'), findsOne);
  });

  testWidgets('a profile is made, and says what it applies to', (tester) async {
    await start(tester, size: wide, first: fill);
    core.kept.real = real;
    await tester.tap(find.byKey(SectionRail.entryKey('profiles')));
    await tester.pumpAndSettle();
    expect(find.text('None yet'), findsOne);
    await tester.tap(find.byTooltip('Add'));
    await tester.pumpAndSettle();
    expect(find.text('New profile'), findsOne);
    await tester.enterText(box('name'), 'Lab');
    await tester.enterText(box('matches.host'), '10.0.*');
    await tester.enterText(box('username'), 'admin');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await tester.pumpAndSettle();
    final made = core.kept.records.values.last.record as Profile;
    expect(made.name, 'Lab');
    expect(made.username, 'admin');
    expect(made.matches?.host, '10.0.*');
    // In the list, and on its page.
    expect(find.text('What is on 10.0.*'), findsNWidgets(2));
    expect(find.text('Move'), findsNothing);
  });

  testWidgets('what must know where to look is set up first, and kept', (
    tester,
  ) async {
    await start(tester, size: wide);
    core.kept.real = real;
    await tester.tap(find.byKey(SectionRail.entryKey('find')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Redfish'));
    await tester.pumpAndSettle();
    expect(core.asked, isEmpty);
    await tester.enterText(box('name'), 'The rack');
    await tester.enterText(box('options.host'), 'bmc.example');
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    // It looks at once, and shows that without an end.
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    final made = core.kept.records.values.last.record as Source;
    expect(made.provider, 'redfish');
    expect(made.options, {'host': 'bmc.example'});
    expect(core.asked.single, startsWith('look with'));
  });

  testWidgets('what another program changed is there when the app comes back', (
    tester,
  ) async {
    await start(tester, size: wide, first: fill);
    core.kept.put(const Folder(id: 'g', name: 'Garden'));
    await tester.pumpAndSettle();
    expect(tree('Garden'), findsNothing);
    for (final state in const [
      AppLifecycleState.inactive,
      AppLifecycleState.resumed,
    ]) {
      tester.binding.handleAppLifecycleStateChanged(state);
    }
    await tester.pumpAndSettle();
    expect(tree('Garden'), findsOne);
  });

  testWidgets('a narrow window has the connections behind a button', (
    tester,
  ) async {
    await start(tester, first: fill);
    expect(tree('Home'), findsNothing);
    await tester.tap(find.byTooltip('Connections'));
    await tester.pumpAndSettle();
    await tester.tap(tree('Lost'));
    await tester.pumpAndSettle();
    expect(find.text('What it opens').hitTestable(), findsOne);
  });

  testWidgets('without a collection sessions open all the same', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) => core.nothingKept = 'bohio-app.cfg: it does not read',
    );
    expect(find.text('bohio-app.cfg: it does not read'), findsOne);
    expect(find.text('Keep'), findsNothing);
    await openTo(tester, 'there', 'Terminal');
    expect(core.opened, hasLength(1));
  });

  testWidgets('what was opened is listed, opened again and forgotten', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) {
        fill(core);
        core.kept.openings.add(
          HistoryOpeningsItem(
            id: 'o',
            connection: 'c',
            name: 'Shell',
            scheme: 'bohio',
            address: '10.0.0.7',
            at: DateTime.utc(2026, 12, 26, 12),
            outcome: 'unreachable',
          ),
        );
      },
    );
    await tester.tap(find.byKey(SectionRail.entryKey('history')));
    await tester.pumpAndSettle();
    expect(find.text('Not reached'), findsOne);
    await tester.tap(find.byTooltip('Open Shell'));
    await tester.pump();
    expect(core.asked, ['open c']);
    await tester.pump(const Duration(seconds: 1));
    expect(sessions.shown!.title, 'Shell');

    await tester.tap(find.byKey(SectionRail.entryKey('settings')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.text('Remember what is opened'));
    await tester.pump(const Duration(seconds: 1));
    expect(core.kept.chosen.keepHistory, isFalse);
    await tester.tap(find.text('Forget'));
    await tester.pump(const Duration(seconds: 1));
    expect(core.kept.openings, hasLength(1));
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.text('Forget them'));
    await tester.pump(const Duration(seconds: 1));
    expect(core.kept.openings, isEmpty);
    expect(find.text('Nothing is remembered.'), findsOne);
  });

  test('every look can be read, light and dark', () {
    expect(
      {for (final look in looks) look.id: checkLook(look.branded(brand))},
      {for (final look in looks) look.id: isEmpty},
    );
  });

  testWidgets('the look and the mode are chosen, kept and followed', (
    tester,
  ) async {
    await start(
      tester,
      size: wide,
      first: (core) => core.kept.chosen = const Choices(mode: 'dark'),
    );
    Color ground() => LookTokens.of(tester.element(find.byType(Home))).bg;
    expect(ground(), darkLook.bg);
    await tester.tap(find.byKey(SectionRail.entryKey('settings')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Paper'));
    await tester.pumpAndSettle();
    expect(core.kept.chosen, const Choices(look: 'paper', mode: 'dark'));
    final paper = BasicLooks.paper;
    expect(ground(), paper.dark.tokens.bg);
    await tester.tap(find.text('Light'));
    await tester.pumpAndSettle();
    expect(core.kept.chosen, const Choices(look: 'paper', mode: 'light'));
    expect(ground(), paper.light.tokens.bg);

    // What cannot be kept is not in force either.
    core.kept.refusal = 'the disk is full';
    await tester.tap(find.text('Dark'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('the disk is full'), findsOne);
    expect(ground(), paper.light.tokens.bg);
    core.kept.refusal = null;

    // Another program's choice is followed.
    core.kept.chosen = const Choices();
    sessions.shelf.look();
    await tester.pumpAndSettle();
    expect(ground(), lightLook.bg);
  });

  group('sharing', () {
    Future<void> toSharing(WidgetTester tester) async {
      await tester.tap(find.byIcon(Icons.share_outlined).first);
      await tester.pumpAndSettle();
    }

    void keepsBox(PlayedCore core) => core.kept
      ..put(const Folder(id: 'lab', name: 'Lab'))
      ..put(
        const Connection(
          id: 'box',
          name: 'Box',
          scheme: 'ssh',
          address: 'attic',
          parent: 'lab',
        ),
      );

    Guest guest() =>
        Guest(id: 'sha256:aa', name: 'Helper', at: DateTime.utc(2026, 12, 28));

    testWidgets('nobody is let in before it is turned on, here first', (
      tester,
    ) async {
      await start(tester, size: wide);
      await toSharing(tester);
      expect(core.asked, isEmpty);
      await tester.tap(
        find.text('Let other apps use what you share with them'),
      );
      await tester.pumpAndSettle();
      expect(core.asked, ['serve pipe://bohio-app']);
      expect(find.textContaining('pipe://bohio-app\nthe-client'), findsOne);
      await tester.tap(find.text('Also from other computers'));
      await tester.pumpAndSettle();
      expect(core.asked.last, 'serve pipe://bohio-app tcp://0.0.0.0:7630');
      expect(find.textContaining('Bohío a1b2c3'), findsOne);
      await tester.tap(find.text('Say so on the local network'));
      await tester.pumpAndSettle();
      expect(
        core.asked.last,
        'serve pipe://bohio-app tcp://0.0.0.0:7630 quietly',
      );
      expect(core.kept.chosen.announce, isFalse);
      expect(find.textContaining('Bohío a1b2c3'), findsNothing);
      await tester.tap(
        find.text('Let other apps use what you share with them'),
      );
      await tester.pumpAndSettle();
      expect(core.asked.last, 'serve nobody');
      expect(core.kept.chosen.shareAt, isNull);
    });

    testWidgets('the app lives on in the tray while it lets others in', (
      tester,
    ) async {
      tester.view
        ..physicalSize = wide
        ..devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final tray = TestTray();
      addTearDown(tray.dispose);
      final one = TestOneApp();
      addTearDown(one.dispose);
      final first = await OneApp.claim(app: 'test') as OneAppFirst;
      core = PlayedCore();
      sessions = Sessions(core);
      final window = PlayedWindow();
      final notices = ShellNotices();
      final layout = ShellLayout(store: MemoryLayoutStore());
      await tester.pumpWidget(
        WindowsHost.wrap(
          MaterialApp(
            theme: looks.first.theme(Brightness.light),
            home: Home(
              sessions: sessions,
              layout: layout,
              appearance: appearance(),
              notices: notices,
              window: (_) => window,
              starts: first.starts,
            ),
          ),
          windows: InlineWindows(),
        ),
      );
      addTearDown(() async {
        await tester.pumpWidget(const SizedBox());
        sessions.dispose();
        layout.dispose();
        notices.dispose();
      });
      await tester.pumpAndSettle();
      expect(tray.there, isFalse);

      sessions.sharing.turn(on: true);
      await tester.pumpAndSettle();
      expect(window.closing, MainClosing.hides);
      expect(tray.openMenu().lines, ['Open Bohío', '-', 'Quit']);
      await toSharing(tester);
      expect(find.text('Closing the window leaves Bohío running'), findsOne);

      core.knocks('sha256:bb');
      await tester.pumpAndSettle();
      expect(tray.look?.tooltip, 'Bohío, 1 waiting for you');
      tray.openMenu().choose('Open Bohío (1 waiting)');
      expect(window.raised, 1);

      expect(await one.start(['there']), isA<OneAppHandedOver>());
      // The session goes on connecting, so nothing settles.
      await tester.pump();
      expect(sessions.all, hasLength(1));
      expect(window.raised, 2);

      sessions.sharing.turn(on: false);
      await tester.pump(const Duration(seconds: 1));
      expect(window.closing, MainClosing.quits);
      expect(tray.there, isFalse);
    });

    testWidgets('it goes on as it was left, and says why it cannot', (
      tester,
    ) async {
      await start(
        tester,
        size: wide,
        first: (core) => core
          ..servesNobody = 'the name is taken'
          ..kept.chosen = const Choices(shareAt: ['pipe://bohio-app']),
      );
      await toSharing(tester);
      expect(find.text('the name is taken'), findsOne);
      core.servesNobody = null;
      await tester.tap(find.text('Try again'));
      await tester.pumpAndSettle();
      expect(core.asked, ['serve pipe://bohio-app']);
      expect(find.text('the name is taken'), findsNothing);
    });

    testWidgets('an app that came is let in under a name, and given a folder', (
      tester,
    ) async {
      await start(tester, size: wide, first: keepsBox);
      core.knocks('sha256:aa', from: '10.0.0.7:4000');
      await tester.pumpAndSettle();
      await tester.tap(find.text('Look'));
      await tester.pumpAndSettle();
      expect(find.text('From 10.0.0.7:4000'), findsOne);
      expect(find.text('sha256:aa'), findsOne);
      await tester.tap(find.text('Let in'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byKey(const ValueKey('name')), 'Helper');
      await tester.pump();
      await tester.tap(find.widgetWithText(FilledButton, 'Let it in'));
      await tester.pumpAndSettle();
      expect(core.kept.guests.single.name, 'Helper');
      expect(core.kept.shares, isEmpty);
      expect(find.text('From 10.0.0.7:4000'), findsNothing);

      await tester.tap(find.widgetWithText(OutlinedButton, 'Choose'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Lab').last);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Choose').last);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Run commands'));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Keep it'));
      await tester.pumpAndSettle();
      final share = core.kept.shares.single;
      expect((share.guest, share.record), ('sha256:aa', 'lab'));
      expect(share.rights, ['machine.see', 'info', 'exec']);
      expect(find.text('It may run commands.'), findsOne);

      // Another look at the same folder changes that share, and does not add one.
      await tester.tap(find.byTooltip('Change what Helper may do'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Nothing'));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Keep it'));
      await tester.pumpAndSettle();
      expect(core.kept.shares.single.denied, isTrue);
      expect(core.kept.shares.single.rights, ['machine.see']);
      expect(find.text('It is kept from this.'), findsOne);
      await tester.tap(find.byTooltip('Take it back from Helper'));
      await tester.pumpAndSettle();
      expect(core.kept.shares, isEmpty);
    });

    testWidgets('what a machine asks for an app is asked in its name', (
      tester,
    ) async {
      await start(
        tester,
        size: wide,
        first: (core) {
          keepsBox(core);
          core.kept.letIn(guest());
        },
      );
      core.visits('sha256:aa', 'box');
      core.asks(7, search: 2001, {
        'kind': 'identity',
        'title': 'Is this the machine you mean?',
        'identity': {
          'machine': 'attic:22',
          'algorithm': 'ssh-ed25519',
          'fingerprint': 'sha256:00',
        },
      });
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      expect(find.textContaining('Helper opens Box'), findsOne);
      await tester.tap(find.text('Answer'));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      expect(find.text('Helper opens Box'), findsOne);
      await tester.tap(find.text('Yes, always'));
      await tester.pump();
      expect(core.asked.last, startsWith('2001 answer 7'));

      // The next question comes to the same place, and no notice tells of it.
      core.asksPassword(8, search: 2001);
      await tester.pump(const Duration(seconds: 1));
      await tester.enterText(find.byType(TextField).last, 'hunter2');
      await tester.pump();
      await tester.tap(find.text('Go on'));
      await tester.pump();
      expect(core.asked.last, startsWith('2001 answer 8'));
      await tester.pump(const Duration(seconds: 4));
      await tester.pumpAndSettle();
      expect(find.text('Helper opens Box'), findsNothing);

      await toSharing(tester);
      expect(find.text('It has Box open'), findsOne);
      core.visits('sha256:aa', 'box', here: false);
      await tester.pumpAndSettle();
      expect(find.text('It has nothing open'), findsOne);
      core.fails('attic is known by another key');
      await tester.pump(const Duration(seconds: 1));
      expect(find.textContaining('attic is known by another key'), findsOne);
      core.leavesIt();
      await tester.pumpAndSettle();
      expect(sessions.sharing.visits, isEmpty);
      // The last app may be told of after the machine is.
      core.visits('sha256:aa', 'box', here: false);
      await tester.pumpAndSettle();
      expect(sessions.sharing.visits, isEmpty);
    });

    testWidgets('an app is turned away once the person has read what ends', (
      tester,
    ) async {
      await start(
        tester,
        size: wide,
        first: (core) {
          keepsBox(core);
          core.kept
            ..letIn(guest())
            ..shares.add(
              const Share(id: 's', guest: 'sha256:aa', rights: ['viewer']),
            );
        },
      );
      await toSharing(tester);
      expect(find.text('Everything'), findsOne);
      await tester.tap(find.byTooltip('More for Helper'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Let it in no longer'));
      await tester.pumpAndSettle();
      expect(core.kept.guests, hasLength(1));
      await tester.pump(const Duration(milliseconds: 500));
      await tester.tap(
        find.widgetWithText(FilledButton, 'Let it in no longer'),
      );
      await tester.pumpAndSettle();
      expect(core.kept.guests, isEmpty);
      expect(core.kept.shares, isEmpty);
    });
  });

  test('the app is told what to open as it starts', () {
    expect(requestOf([]), isNull);
    expect(requestOf(['--screen']), isNull);
    expect(requestOf(['--config', 'my.cfg']), isNull);
    expect(configOf(['--config', 'my.cfg', 'there']), 'my.cfg');
    expect(configOf(['there', '--config']), isNull);
    expect(
      requestOf(['--screen', '--node', 'n', 'there:1']),
      const Open(address: 'there:1', node: 'n', surface: OpenSurfaceDesktop()),
    );
    expect(
      requestOf(['-psn_0_1', 'there']),
      const Open(address: 'there', surface: OpenSurfaceTerminal()),
    );
    expect(keptOf(['--config', 'my.cfg', '--id', 'box']), 'box');
    expect(requestOf(['--id', 'box']), isNull);
  });
}
