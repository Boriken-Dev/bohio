import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart'
    show Busy, Gone, GuatiaoException, Ref, Status, Unsupported;
import 'package:guatiao/remote.dart' show RemoteLink, RemoteSecurity;

import 'core.dart';
import 'kinds_remote.g.dart';
import 'protocols.g.dart';
import 'sound.g.dart';
import 'sound_out.dart';
import 'trusted.g.dart';

/// The core of another program, reached over guatiao's link: a page has this one.
///
/// Each link has a core of its own there, which ends with it and its sessions. This object stays: [connect] brings it a
/// new one.
class RemoteCore implements Core {
  RemoteCore(this.url, String key, {SoundOut? sound})
    : _key = utf8.encode(key),
      _sound = sound ?? const Quiet();

  /// Where the link is.
  final Uri url;
  final List<int> _key;
  final SoundOut _sound;

  /// The sessions whose sound is being read, and the run that reads each.
  final _hearing = <int, int>{};
  var _generation = 0;

  /// How long one wait for news takes at most: a lost link's sessions end there once this one returns.
  static const _waitMs = 250;

  /// What a session that was open says when the link to it is gone.
  static const _lostWords = 'Bohío itself can no longer be reached.';

  /// Why the link is lost, while it is; null while it is up.
  ValueListenable<String?> get lost => _lost;
  final _lost = ValueNotifier<String?>(null);

  RemoteLink? _link;
  BohioAppCoreClient? _there;
  final _news = StreamController<NewsEventsItem>();
  final _handles = <int, Future<BohioAppSessionClient>>{};

  // The numbers whose end the news is still to tell, and the calls that are about to answer one.
  final _live = <int>{};
  final _asked = <Future<void>>{};
  var _spoken = Spoken(const []);
  var _seekers = const <ProtocolsSeekersItem>[];
  var _clientId = '';

  @override
  String get clientId => _clientId;

  @override
  Spoken get spoken => _spoken;

  @override
  List<ProtocolsSeekersItem> get seekers => _seekers;

  @override
  bool get serves => false;

  @override
  bool get readsFiles => false;

  @override
  void prepareSound() => _sound.ask();

  @override
  Stream<NewsEventsItem> get news => _news.stream;

  /// Links to a new core. Refused with a [GuatiaoException] when the link cannot be made, as with a key that is not the
  /// other side's.
  Future<void> connect() async {
    final link = await RemoteLink.connect(
      url,
      security: url.isScheme('wss')
          ? RemoteSecurity.serverTls
          : RemoteSecurity.none,
      key: _key,
      // A call to a vault may take as long as the person does.
      timeout: null,
    );
    final BohioAppCoreClient there;
    try {
      final library = (await link.list()).libraries.single;
      await link.open(library);
      there = BohioAppCoreClient.of(library.providers.single)!;
      final said = await Future.wait([there.clientId(), there.protocols()]);
      final protocols = Protocols.fromDart(said[1]);
      _clientId = said[0]! as String;
      _spoken = Spoken(protocols.protocols);
      _seekers = protocols.seekers ?? const [];
    } on Object {
      await link.close();
      rethrow;
    }
    _link = link;
    _there = there;
    _lost.value = null;
    unawaited(link.done.then((why) => _lose(link, why)));
    unawaited(_hear(link, there));
  }

  Future<void> _hear(RemoteLink link, BohioAppCoreClient there) async {
    try {
      while (identical(link, _link)) {
        final news = News.fromDart(await there.news(_waitMs));
        if (news.events.isEmpty) continue;
        // These may be of a number that a call has yet to answer, and whoever asked has to know it first.
        await Future.wait(_asked.toList());
        await Future<void>.delayed(Duration.zero);
        if (!identical(link, _link)) return;
        news.events.forEach(_tell);
      }
    } on GuatiaoException catch (refusal) {
      _lose(link, refusal.message);
    }
  }

  void _tell(NewsEventsItem event) {
    if (event is NewsEventsItemEnded) {
      final id = event.session.toInt();
      _live.remove(id);
      _handles.remove(id)?.then((session) => session.release()).ignore();
      _hearing.remove(id);
      _sound.stop(id);
    } else if (event is NewsEventsItemSound) {
      _hearSound(event.session.toInt(), event.playing);
    }
    _news.add(event);
  }

  void _hearSound(int id, bool playing) {
    if (!playing || _link == null) {
      _hearing.remove(id);
      _sound.stop(id);
      return;
    }
    if (_hearing.containsKey(id)) return;
    final generation = ++_generation;
    _hearing[id] = generation;
    _sound.begin(id);
    unawaited(_followSound(id, generation, _link));
  }

  Future<void> _followSound(int id, int generation, RemoteLink? link) async {
    while (_hearing[id] == generation && identical(_link, link)) {
      final session = await _sessionThere(id);
      if (_hearing[id] != generation || !identical(_link, link)) break;
      if (session == null) break;
      final Object? raw;
      try {
        raw = await session.sound(250);
      } on GuatiaoException {
        break;
      }
      if (_hearing[id] != generation || !identical(_link, link)) break;
      if (raw == null) continue;
      final sound = Sound.fromDart(raw);
      if (sound.rate == 0 || sound.channels == 0 || sound.samples.isEmpty) {
        continue;
      }
      _sound.play(id, sound.rate, sound.channels, sound.samples);
    }
    if (_hearing[id] == generation) {
      _hearing.remove(id);
      _sound.stop(id);
    }
  }

  void _lose(RemoteLink link, String why) {
    if (!identical(link, _link)) return;
    _hearing.clear();
    _sound.stopAll();
    _link = null;
    _there = null;
    _handles.clear();
    unawaited(link.close());
    for (final id in _live) {
      _news.add(
        NewsEventsItemEnded(
          session: BigInt.from(id),
          ending: NewsEventsItemEndedEnding.lost,
          words: _lostWords,
        ),
      );
    }
    _live.clear();
    _lost.value = why;
  }

  Future<T> _ask<T>(Future<T> Function(BohioAppCoreClient there) ask) async {
    final there = _there;
    if (there == null) throw Gone(Status.gone.code, _lostWords);
    return ask(there);
  }

  /// A call that answers a number, which is known before any news of it is passed on.
  Future<int> _numbered(Future<int> Function(BohioAppCoreClient there) ask) {
    final answer = _ask(ask);
    final known = answer.then<void>(_live.add, onError: (Object _) {});
    _asked.add(known);
    unawaited(known.whenComplete(() => _asked.remove(known)));
    return answer;
  }

  @override
  Future<int> open(Open request) =>
      _numbered((there) => there.open(request.toDart()));

  @override
  Future<int> openSaved(String id) => _numbered((there) => there.openSaved(id));

  @override
  Future<int> openOnce(Connection connection) =>
      _numbered((there) => there.openOnce(connection.toDart()));

  @override
  Future<int> search(String provider, {bool watch = false}) =>
      _numbered((there) => there.search(provider, watch));

  @override
  Future<int> searchSaved(String id, {bool watch = false}) =>
      _numbered((there) => there.searchSaved(id, watch));

  @override
  Future<int> check(List<String> ids) => _numbered((there) => there.check(ids));

  @override
  Future<int> addressWithPassword(String id) =>
      _numbered((there) => there.addressWithPassword(id));

  @override
  Future<String> takeAddress(int number) async =>
      await _ask((there) => there.takeAddress(number)) as String;

  @override
  Future<void> stopSearch(int number) =>
      _ask((there) => there.stopSearch(number));

  @override
  Future<Connection> connectionOf(Open request) async {
    final answer = await _ask((there) => there.connectionOf(request.toDart()));
    return Connection.fromDart({
      ...answer! as Map<String, Object?>,
      'kind': 'connection',
    });
  }

  @override
  Future<Collection> collection() async =>
      _RemoteCollection(await _ask((there) => there.collection()));

  @override
  late final Vaults vaults = _RemoteVaults(this);

  @override
  Future<Served> serve(List<String> endpoints, {bool announce = true}) async =>
      throw Unsupported(
        Status.unsupported.code,
        'A page does not serve other apps.',
      );

  @override
  Future<void> stopServing() => _ask((there) => there.stopServing());

  @override
  Future<void> share(Share share) =>
      _ask((there) => there.share(share.toDart()));

  @override
  Future<CoreSession?> session(int id) async {
    final remote = await _sessionThere(id);
    return remote == null ? null : _RemoteSession(remote);
  }

  Future<BohioAppSessionClient?> _sessionThere(int id) async {
    final handle = _handles[id] ??= _ask((there) => there.session(id));
    try {
      return await handle;
    } on GuatiaoException {
      _handles.remove(id)?.ignore();
      return null;
    }
  }

  @override
  Future<Uint8List?> picture(int id, NewsEventsItemPictureChanged area) async {
    final session = await _sessionThere(id);
    if (session == null) return null;
    final pixels = Uint8List(area.width * area.height * 4);
    try {
      await session.readPicture(
        area.x,
        area.y,
        area.width,
        area.height,
        area.width * 4,
        pixels,
      );
    } on GuatiaoException {
      // The screen has another size by now, and news of it is on its way.
      return null;
    }
    return pixels;
  }

  @override
  Future<void> close() async {
    _hearing.clear();
    _sound.stopAll();
    final link = _link;
    _link = null;
    _there = null;
    _handles.clear();
    await link?.close();
    // With no listener its future would never come.
    unawaited(_news.close());
  }
}

class _RemoteSession implements CoreSession {
  const _RemoteSession(this._there);

  final BohioAppSessionClient _there;

  @override
  Future<void> answer(int number, Ref reply) =>
      _there.answer(number, reply.toDart());

  @override
  Future<void> write(Uint8List data) => _there.write(data);

  @override
  Future<void> resize(int columns, int rows) => _there.resize(columns, rows);

  @override
  Future<void> sendBreak() => _there.sendBreak();

  @override
  Future<void> watch(bool only) => _there.watch(only);

  @override
  Future<void> outputRead(int bytes) => _there.outputRead(bytes);

  @override
  Future<void> key(int keysym, int code, bool down) =>
      _there.key(keysym, code, down);

  @override
  Future<void> pointer(int x, int y, int buttons) =>
      _there.pointer(x, y, buttons);

  @override
  Future<void> setClipboard(Ref clip) => _there.setClipboard(clip.toDart());

  @override
  Future<void> askClipboard() => _there.askClipboard();

  @override
  Future<void> refresh() => _there.refresh();

  @override
  Future<void> resizeScreen(int width, int height) =>
      _there.resizeScreen(width, height);

  @override
  Future<void> playSound(bool on) => _there.playSound(on);

  @override
  Future<void> end() => _there.end();
}

class _RemoteCollection implements Collection {
  const _RemoteCollection(this._there);

  final BohioAppCollectionClient _there;

  @override
  Future<Contents> contents() async =>
      Contents.fromDart(await _there.contents());

  @override
  Future<int> changes() => _there.changes();

  @override
  Future<void> save(Record record, {int? revision}) =>
      _there.save(record.toDart(), revision);

  @override
  Future<void> remove(Record record, {bool withContents = false}) =>
      _there.remove(record.kind, record.id, withContents);

  @override
  Future<Resolved> resolve(Connection connection) async =>
      Resolved.fromDart(await _there.resolve(bareOf(connection)));

  @override
  Future<Forms> forms() async => Forms.fromDart(await _there.forms());

  @override
  Future<Typed> typed(String text) async =>
      Typed.fromDart(await _there.typed(text));

  @override
  Future<String> uri(Connection connection) => _there.uri(bareOf(connection));

  @override
  Future<List<HistoryOpeningsItem>> history() async =>
      History.fromDart(await _there.history()).openings;

  @override
  Future<void> clearHistory() => _there.clearHistory();

  @override
  Future<List<TrustedMachinesMachinesItem>> trusted() async =>
      TrustedMachines.fromDart(await _there.trusted()).machines;

  @override
  Future<void> forget(String machine) => _there.forget(machine);

  @override
  Future<Shared> shared() async => Shared.fromDart(await _there.shared());

  @override
  Future<void> letIn(Guest guest) => _there.letIn(guest.toDart());

  @override
  Future<void> turnAway(String id) => _there.turnAway(id);

  @override
  Future<void> unshare(String id) => _there.unshare(id);

  @override
  Future<Choices> choices() async => Choices.fromDart(await _there.choices());

  @override
  Future<void> choose(Choices choices) => _there.choose(choices.toDart());

  @override
  Future<String> location() => _there.location();

  @override
  Future<String> export() => _there.export_();

  // It would read the files of where the core runs, not of where the page is.
  @override
  Future<Found> look(String? file) async => throw Unsupported(
    Status.unsupported.code,
    'A page reads no file of this computer.',
  );

  @override
  Future<void> take(List<Record> records) =>
      _there.take([for (final each in records) each.toDart()]);
}

class _RemoteVaults implements Vaults {
  _RemoteVaults(this._core);

  final RemoteCore _core;

  Future<T> _ask<T>(Future<T> Function(BohioAppVaultsClient vaults) ask) async {
    try {
      final vaults = await _core._ask((there) => there.vaults());
      try {
        return await ask(vaults);
      } finally {
        vaults.release();
      }
    } on GuatiaoException catch (refused) {
      throw VaultRefusal(refused.message, changed: refused is Busy);
    }
  }

  @override
  Future<VaultProviders> providers() =>
      _ask((vaults) async => VaultProviders.fromDart(await vaults.providers()));

  @override
  Future<VaultList> outline() =>
      _ask((vaults) async => VaultList.fromDart(await vaults.outline()));

  @override
  Future<VaultRow> vault(String name) =>
      _ask((vaults) async => VaultRow.fromDart(await vaults.vault(name)));

  @override
  Future<VaultForm> settings(String name) =>
      _ask((vaults) async => VaultForm.fromDart(await vaults.settings(name)));

  @override
  Future<void> save(VaultSaving saving) =>
      _ask((vaults) => vaults.save(saving.toDart()));

  @override
  Future<void> remove(
    String name, {
    required String revision,
    bool writeWhole = false,
  }) => _ask((vaults) => vaults.remove(name, revision, writeWhole));

  @override
  Future<VaultAnswer> unlock(String name, VaultUnlocking unlocking) => _ask(
    (vaults) async =>
        VaultAnswer.fromDart(await vaults.unlock(name, unlocking.toDart())),
  );

  @override
  Future<VaultAnswer> act(String name, VaultActing acting) => _ask(
    (vaults) async =>
        VaultAnswer.fromDart(await vaults.act(name, acting.toDart())),
  );

  @override
  Future<VaultLogins> logins(String name) =>
      _ask((vaults) async => VaultLogins.fromDart(await vaults.logins(name)));

  @override
  Future<String> keep(String name, VaultKeeping keeping) =>
      _ask((vaults) => vaults.keep(name, keeping.toDart()));

  @override
  Future<VaultRow> lock(String name) =>
      _ask((vaults) async => VaultRow.fromDart(await vaults.lock(name)));
}
