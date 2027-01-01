import 'dart:async';
import 'dart:isolate';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart'
    show Busy, GuatiaoException, Instance, Ref, Registry, Value;

import 'core.dart';
import 'found.g.dart' as g;
import 'kinds.g.dart';
import 'protocols.g.dart';
import 'serving.g.dart';
import 'settings.g.dart';
import 'trusted.g.dart';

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
  bool get serves => true;

  @override
  bool get readsFiles => true;

  @override
  void prepareSound() {}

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
  Future<VaultLogins> logins(String name) => _askVaults(
    _settings,
    (vaults) => _answer(vaults.logins(name), VaultLogins.fromValue),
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

/// The collection of the core in the app's native file.
class NativeCollection implements Collection {
  const NativeCollection(this._remote);

  final BohioAppCollectionRemote _remote;

  @override
  Future<Contents> contents() async =>
      _read(_remote.contents(), Contents.fromValue);

  @override
  Future<int> changes() async => _remote.changes();

  @override
  Future<void> save(Record record, {int? revision}) async =>
      _remote.save(record.toDart(), revision);

  @override
  Future<void> remove(Record record, {bool withContents = false}) async =>
      _remote.remove(record.kind, record.id, withContents);

  @override
  Future<Resolved> resolve(Connection connection) async =>
      _read(_remote.resolve(bareOf(connection)), Resolved.fromValue);

  @override
  Future<Typed> typed(String text) async =>
      _read(_remote.typed(text), Typed.fromValue);

  @override
  Future<String> uri(Connection connection) async =>
      _remote.uri(bareOf(connection));

  @override
  Future<Forms> forms() async => _read(_remote.forms(), Forms.fromValue);

  @override
  Future<List<HistoryOpeningsItem>> history() async =>
      _read(_remote.history(), History.fromValue).openings;

  @override
  Future<void> clearHistory() async => _remote.clearHistory();

  @override
  Future<List<TrustedMachinesMachinesItem>> trusted() async =>
      _read(_remote.trusted(), TrustedMachines.fromValue).machines;

  @override
  Future<void> forget(String machine) async => _remote.forget(machine);

  @override
  Future<Shared> shared() async => _read(_remote.shared(), Shared.fromValue);

  @override
  Future<void> letIn(Guest guest) async => _remote.letIn(guest.toDart());

  @override
  Future<void> turnAway(String id) async => _remote.turnAway(id);

  @override
  Future<void> unshare(String id) async => _remote.unshare(id);

  @override
  Future<Choices> choices() async =>
      _read(_remote.choices(), Choices.fromValue);

  @override
  Future<void> choose(Choices choices) async =>
      _remote.choose(choices.toDart());

  @override
  Future<String> location() async => _remote.location();

  @override
  Future<String> export() async => _remote.export_();

  @override
  Future<Found> look(String? file) async {
    final found = _read(_remote.look(file), g.Found.fromValue);
    // The same records, which each schema has a type of its own for.
    return (
      ours: found.tool == g.FoundTool.app,
      records: [
        for (final each in found.records) Record.fromDart(each.toDart()),
      ],
      leftovers: found.leftovers,
    );
  }

  @override
  Future<void> take(List<Record> records) async =>
      _remote.take([for (final each in records) each.toDart()]);
}

T _read<T>(Value answer, T Function(Ref value) read) {
  try {
    return read(answer);
  } finally {
    answer.close();
  }
}
