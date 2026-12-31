import 'dart:async';
import 'dart:isolate';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart'
    show Busy, GuatiaoException, Instance, Ref, Registry, Value;

import 'collection.dart';
import 'kinds.g.dart';
import 'news.g.dart';
import 'open.g.dart';
import 'protocols.dart';
import 'protocols.g.dart';
import 'served.g.dart';
import 'serving.g.dart';
import 'settings.g.dart';
import 'vaults.dart';

export 'collection.dart';
export 'news.g.dart';
export 'open.g.dart';
export 'protocols.dart';
export 'reply.g.dart';
export 'served.g.dart';
export 'vaults.dart';

/// What the app asks of the core, which may be a link away: each answer comes later, and no call waits for another machine.
/// The number a call answers is known before any news of it.
abstract interface class Core {
  /// The id nodes know this app by.
  String get clientId;

  /// The protocols of machines without Bohío that [open] takes.
  Spoken get spoken;

  /// What happens in the sessions, in order.
  Stream<NewsEventsItem> get news;

  /// What looks for machines here.
  List<ProtocolsSeekersItem> get seekers;

  /// Begins to look for machines with [provider], on and on with [watch], and answers the search's number. What it finds
  /// is in the [news].
  Future<int> search(String provider, {bool watch = false});

  /// Begins to look with the kept source [id].
  Future<int> searchSaved(String id, {bool watch = false});

  /// Begins to look whether the machines of the kept connections [ids] answer, and answers the check's number. How each is
  /// comes in the [news]. A TCP connection is opened to each and closed again with nothing sent.
  Future<int> check(List<String> ids);

  /// Begins to read the password of the kept connection [id], to be given out in its address, and answers a number. The
  /// person may be asked to unlock its vault. Once it has ended well, [takeAddress] has the address.
  Future<int> addressWithPassword(String id);

  /// The address with its password that [number] was for, once.
  Future<String> takeAddress(int number);

  /// Ends the search or the check [number].
  Future<void> stopSearch(int number);

  /// Begins to open a session and answers its number. What becomes of it is in the [news].
  Future<int> open(Open request);

  /// Begins to open the kept connection [id] with all it inherits, as [open] does.
  Future<int> openSaved(String id);

  /// Begins to open [connection], which is not kept, with all it would inherit, and answers the session's number.
  Future<int> openOnce(Connection connection);

  /// A connection that opens what [request] does, to be kept.
  Future<Connection> connectionOf(Open request);

  /// What the person keeps. Refused with the reason when it cannot be used, while sessions open all the same.
  Future<Collection> collection();

  /// The vaults passwords are kept in.
  Vaults get vaults;

  /// Lets other apps see and open what is shared with them, at each of [endpoints]; what was served before ends first. An
  /// app that is not let in is told of in the [news].
  Future<Served> serve(List<String> endpoints, {bool announce = true});

  /// Ends what [serve] began, and all that other apps have open.
  Future<void> stopServing();

  /// Keeps what is shared with an app that is let in: a new share, or a change to the one with its id.
  Future<void> share(Share share);

  /// The session [id], to act on; null once it is over.
  Future<CoreSession?> session(int id);

  /// A part of the picture of session [id], in rows of BGRA with nothing between them; null when it has no such part any more.
  Future<Uint8List?> picture(int id, NewsEventsItemPictureChanged area);

  /// Ends what is open. Nothing is asked of it afterwards.
  Future<void> close();
}

/// A session, a search or another work of the core's, to act on by its number. A call may be refused with a
/// [GuatiaoException], as one is for what has ended.
abstract interface class CoreSession {
  Future<void> answer(int number, Ref reply);
  Future<void> write(Uint8List data);
  Future<void> resize(int columns, int rows);
  Future<void> sendBreak();
  Future<void> watch(bool only);
  Future<void> outputRead(int bytes);
  Future<void> key(int keysym, int code, bool down);
  Future<void> pointer(int x, int y, int buttons);
  Future<void> setClipboard(Ref clip);
  Future<void> askClipboard();
  Future<void> refresh();
  Future<void> resizeScreen(int width, int height);
  Future<void> playSound(bool on);
  Future<void> end();
}

/// The core in the app's own native file.
///
/// Isolates share no objects, but the core gives those of one process that name the same settings one and the same core. So one
/// isolate waits for the news and one copies pictures, and the app's own never waits.
class NativeCore implements Core {
  NativeCore._(_Opened opened, Settings settings)
    : this._of(opened, settings, _protocolsOf(opened.core));

  NativeCore._of(this._opened, this._settings, Protocols protocols)
    : clientId = _opened.core.clientId(),
      spoken = Spoken(protocols.protocols),
      seekers = protocols.seekers ?? const [];

  /// The core whose key is in [keyFile], which is made on first use. What is kept is in the file [collection], unless the
  /// `bohio-app.cfg` in [config], or without it the system's and the user's, names another place.
  ///
  /// With [vaults], passwords are read from and kept in the vaults `bohio-app.cfg` names.
  static Future<NativeCore> start(
    String keyFile, {
    String? collection,
    String? config,
    bool vaults = false,
  }) async {
    final settings = Settings(
      keyFile: keyFile,
      collection: collection,
      config: config,
      vaults: vaults,
    );
    final core = NativeCore._(_Opened(settings), settings);
    await core._begin();
    return core;
  }

  final _Opened _opened;
  final Settings _settings;
  final _news = StreamController<NewsEventsItem>();
  final _told = ReceivePort();
  final _handles = <int, BohioAppSessionRemote>{};
  final _reads = <int, Completer<Uint8List?>>{};
  final _over = Completer<void>();
  late final SendPort _waiter, _reader;
  int _read = 0;
  int _running = 0;

  @override
  final String clientId;

  @override
  final Spoken spoken;

  @override
  final List<ProtocolsSeekersItem> seekers;

  static Protocols _protocolsOf(BohioAppCoreRemote core) {
    final answer = core.protocols();
    try {
      return Protocols.fromValue(answer);
    } finally {
      answer.close();
    }
  }

  @override
  Stream<NewsEventsItem> get news => _news.stream;

  Future<void> _begin() async {
    final waiter = Completer<SendPort>(), reader = Completer<SendPort>();
    _told.listen((message) {
      switch (message) {
        case _Ready(:final reads, :final port):
          (reads ? reader : waiter).complete(port);
        case final List<NewsEventsItem> events:
          for (final event in events) {
            if (event is NewsEventsItemEnded) {
              _handles.remove(event.session.toInt())?.destroy();
            }
            _news.add(event);
          }
        case _Pixels(:final read, :final data):
          _reads.remove(read)?.complete(data?.materialize().asUint8List());
        case null:
          _running--;
          if (_running == 0 && !_over.isCompleted) _over.complete();
        // An isolate that fails says so in a list of texts, and ends.
        case [final String error, final String? stack]:
          final failure = RemoteError(error, stack ?? '');
          for (final waits in [waiter, reader]) {
            if (!waits.isCompleted) waits.completeError(failure);
          }
          _news.addError(failure, failure.stackTrace);
      }
    });
    for (final (work, name) in [(_wait, 'news'), (_copy, 'pictures')]) {
      await Isolate.spawn(
        work,
        (_settings, _told.sendPort),
        debugName: name,
        onError: _told.sendPort,
        onExit: _told.sendPort,
      );
      _running++;
    }
    _waiter = await waiter.future;
    _reader = await reader.future;
  }

  @override
  Future<int> open(Open request) async => _opened.core.open(request.toDart());

  @override
  Future<int> openSaved(String id) async => _opened.core.openSaved(id);

  @override
  Future<int> openOnce(Connection connection) async =>
      _opened.core.openOnce(connection.toDart());

  @override
  Future<int> search(String provider, {bool watch = false}) async =>
      _opened.core.search(provider, watch);

  @override
  Future<int> searchSaved(String id, {bool watch = false}) async =>
      _opened.core.searchSaved(id, watch);

  @override
  Future<int> check(List<String> ids) async => _opened.core.check(ids);

  @override
  Future<int> addressWithPassword(String id) async =>
      _opened.core.addressWithPassword(id);

  @override
  Future<String> takeAddress(int number) async {
    final answer = _opened.core.takeAddress(number);
    try {
      return answer.toDart()! as String;
    } finally {
      answer.close();
    }
  }

  @override
  Future<void> stopSearch(int number) async => _opened.core.stopSearch(number);

  @override
  Future<Connection> connectionOf(Open request) async {
    final answer = _opened.core.connectionOf(request.toDart());
    try {
      final fields = answer.toDart()! as Map<String, Object?>;
      return Connection.fromDart({...fields, 'kind': 'connection'});
    } finally {
      answer.close();
    }
  }

  BohioAppCollectionRemote? _collection;

  @override
  Future<Collection> collection() async =>
      NativeCollection(_collection ??= _opened.core.collection());

  @override
  late final Vaults vaults = _NativeVaults(_settings);

  @override
  Future<Served> serve(List<String> endpoints, {bool announce = true}) async {
    final answer = _opened.core.serve(
      Serving(endpoints: endpoints, announce: announce).toDart(),
    );
    try {
      return Served.fromValue(answer);
    } finally {
      answer.close();
    }
  }

  @override
  Future<void> stopServing() async => _opened.core.stopServing();

  @override
  Future<void> share(Share share) async => _opened.core.share(share.toDart());

  @override
  Future<CoreSession?> session(int id) async {
    try {
      return _NativeSession(_handles[id] ??= _opened.core.session(id));
    } on GuatiaoException {
      return null;
    }
  }

  @override
  Future<Uint8List?> picture(int id, NewsEventsItemPictureChanged area) {
    final answer = Completer<Uint8List?>();
    final read = _read++;
    _reads[read] = answer;
    _reader.send(_Read(read, id, area.x, area.y, area.width, area.height));
    return answer.future;
  }

  @override
  Future<void> close() async {
    for (final handle in _handles.values) {
      handle
        ..end()
        ..destroy();
    }
    _handles.clear();
    _collection?.destroy();
    _collection = null;
    _waiter.send(null);
    _reader.send(null);
    await _over.future;
    for (final read in _reads.values) {
      read.complete(null);
    }
    _reads.clear();
    _told.close();
    _opened.close();
    // With no listener its future would never come.
    unawaited(_news.close());
  }
}

/// Each call is made when it is asked for, so calls take effect in the order they were made.
class _NativeSession implements CoreSession {
  const _NativeSession(this._remote);

  final BohioAppSessionRemote _remote;

  @override
  Future<void> answer(int number, Ref reply) async =>
      _remote.answer(number, reply);

  @override
  Future<void> write(Uint8List data) async => _remote.write(data);

  @override
  Future<void> resize(int columns, int rows) async =>
      _remote.resize(columns, rows);

  @override
  Future<void> sendBreak() async => _remote.sendBreak();

  @override
  Future<void> watch(bool only) async => _remote.watch(only);

  @override
  Future<void> outputRead(int bytes) async => _remote.outputRead(bytes);

  @override
  Future<void> key(int keysym, int code, bool down) async =>
      _remote.key(keysym, code, down);

  @override
  Future<void> pointer(int x, int y, int buttons) async =>
      _remote.pointer(x, y, buttons);

  @override
  Future<void> setClipboard(Ref clip) async => _remote.setClipboard(clip);

  @override
  Future<void> askClipboard() async => _remote.askClipboard();

  @override
  Future<void> refresh() async => _remote.refresh();

  @override
  Future<void> resizeScreen(int width, int height) async =>
      _remote.resizeScreen(width, height);

  @override
  Future<void> playSound(bool on) async => _remote.playSound(on);

  @override
  Future<void> end() async => _remote.end();
}

/// Each call is made on an isolate of its own, which waits for the vault in the place of the app's.
class _NativeVaults implements Vaults {
  _NativeVaults(this._settings);

  final Settings _settings;

  @override
  Future<VaultProviders> providers() => _askVaults(
    _settings,
    (vaults) => _answer(vaults.providers(), VaultProviders.fromValue),
  );

  @override
  Future<VaultList> outline() => _askVaults(
    _settings,
    (vaults) => _answer(vaults.outline(), VaultList.fromValue),
  );

  @override
  Future<VaultRow> vault(String name) => _askVaults(
    _settings,
    (vaults) => _answer(vaults.vault(name), VaultRow.fromValue),
  );

  @override
  Future<VaultForm> settings(String name) => _askVaults(
    _settings,
    (vaults) => _answer(vaults.settings(name), VaultForm.fromValue),
  );

  @override
  Future<void> save(VaultSaving saving) =>
      _askVaults(_settings, (vaults) => _given(saving.toDart(), vaults.save));

  @override
  Future<void> remove(
    String name, {
    required String revision,
    bool writeWhole = false,
  }) => _askVaults(
    _settings,
    (vaults) => vaults.remove(name, revision, writeWhole),
  );

  @override
  Future<VaultAnswer> unlock(String name, VaultUnlocking unlocking) =>
      _askVaults(
        _settings,
        (vaults) => _given(
          unlocking.toDart(),
          (value) => _answer(vaults.unlock(name, value), VaultAnswer.fromValue),
        ),
      );

  @override
  Future<VaultAnswer> act(String name, VaultActing acting) => _askVaults(
    _settings,
    (vaults) => _given(
      acting.toDart(),
      (value) => _answer(vaults.act(name, value), VaultAnswer.fromValue),
    ),
  );

  @override
  Future<String> keep(String name, VaultKeeping keeping) => _askVaults(
    _settings,
    (vaults) => _given(keeping.toDart(), (value) => vaults.keep(name, value)),
  );

  @override
  Future<VaultRow> lock(String name) => _askVaults(
    _settings,
    (vaults) => _answer(vaults.lock(name), VaultRow.fromValue),
  );
}

Future<T> _askVaults<T>(
  Settings settings,
  T Function(BohioAppVaultsRemote vaults) ask,
) async {
  final (answer, refusal) = await Isolate.run<(T?, VaultRefusal?)>(() {
    final opened = _Opened(settings);
    try {
      final vaults = opened.core.vaults();
      try {
        return (ask(vaults), null);
      } finally {
        vaults.destroy();
      }
    } on GuatiaoException catch (refused) {
      return (null, VaultRefusal(refused.message, changed: refused is Busy));
    } finally {
      opened.close();
    }
  });
  if (refusal != null) throw refusal;
  return answer as T;
}

T _answer<T>(Value answer, T Function(Ref value) read) {
  try {
    return read(answer);
  } finally {
    answer.close();
  }
}

/// [plain] may hold a password, so the value made of it is wiped once it was given.
T _given<T>(Map<String, Object?> plain, T Function(Value value) give) {
  final value = Value.sensitive(plain);
  try {
    return give(value);
  } finally {
    value.close();
  }
}

/// This isolate's own way to the core.
class _Opened {
  _Opened(Settings settings) {
    // The core is in the app's one native file, with guatiao.
    _registry.registerCore();
    final key = _registry.best(BohioAppCore.kind.name)['key']! as String;
    _instance = _registry.create(key, settings.toDart());
    core = _instance.bind(BohioAppCore.kind);
  }

  final _registry = Registry('bohio-app', '0');
  late final Instance _instance;
  late final BohioAppCoreRemote core;

  void close() {
    _instance.close();
    _registry.close();
  }
}

/// An isolate is ready to be spoken to at [port].
class _Ready {
  const _Ready(this.port, {required this.reads});
  final SendPort port;
  final bool reads;
}

class _Read {
  const _Read(this.read, this.session, this.x, this.y, this.width, this.height);
  final int read, session, x, y, width, height;
}

class _Pixels {
  const _Pixels(this.read, this.data);
  final int read;
  final TransferableTypedData? data;
}

/// How long one wait for news takes at most, and so how long closing may.
const _waitMs = 250;

Future<void> _wait((Settings, SendPort) given) async {
  final (settings, tell) = given;
  final opened = _Opened(settings);
  var over = false;
  final asked = ReceivePort()..listen((_) => over = true);
  tell.send(_Ready(asked.sendPort, reads: false));
  while (!over) {
    final value = opened.core.news(_waitMs);
    final News news;
    try {
      news = News.fromValue(value);
    } finally {
      value.close();
    }
    if (news.events.isNotEmpty) tell.send(news.events);
    // The port is heard between two waits.
    await Future<void>.delayed(Duration.zero);
  }
  asked.close();
  opened.close();
}

Future<void> _copy((Settings, SendPort) given) async {
  final (settings, tell) = given;
  final opened = _Opened(settings);
  final asked = ReceivePort();
  tell.send(_Ready(asked.sendPort, reads: true));
  await for (final message in asked) {
    if (message is! _Read) break;
    tell.send(_Pixels(message.read, _pixels(opened.core, message)));
  }
  asked.close();
  opened.close();
}

TransferableTypedData? _pixels(BohioAppCoreRemote core, _Read read) {
  final BohioAppSessionRemote session;
  try {
    session = core.session(read.session);
  } on GuatiaoException {
    return null;
  }
  try {
    final pixels = Uint8List(read.width * read.height * 4);
    session.readPicture(
      read.x,
      read.y,
      read.width,
      read.height,
      read.width * 4,
      pixels,
    );
    return TransferableTypedData.fromList([pixels]);
  } on GuatiaoException {
    // The screen has another size by now, and news of it is on its way.
    return null;
  } finally {
    session.destroy();
  }
}
