import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../collection/shelf.dart';
import '../core/core.dart';
import 'own_terminal.dart';
import 'reaches.dart';
import 'search.dart';
import 'secret_address.dart';
import 'session.dart';
import 'sharing.dart';

/// The tabs, in the order they are drawn, and the one shown.
class Sessions extends ChangeNotifier {
  Sessions(this.core, {this.ownTerminal}) {
    _heard = core.news.listen(
      (event) {
        final id = event.session;
        for (final each in _all) {
          if (each.id == id) {
            each.take(event);
            return;
          }
        }
        for (final each in _searches.values) {
          if (each.id == id) {
            each.take(event);
            return;
          }
        }
        for (final each in [..._addresses]) {
          if (each.id == id) {
            each.take(event);
            return;
          }
        }
        if (sharing.take(event)) return;
        _reaches?.take(event);
      },
      onError: (Object error, StackTrace stack) {
        FlutterError.reportError(
          FlutterErrorDetails(
            exception: error,
            stack: stack,
            library: 'bohio_app',
          ),
        );
      },
    );
  }

  final Core core;

  /// The terminal program of this computer; null where there is none, as on a phone.
  final OwnTerminal? ownTerminal;

  /// Counts how often every vault was locked at once.
  final vaultLocks = ValueNotifier(0);

  /// Locks every vault, as the computer is locked or goes to sleep, unless the person chose otherwise.
  Future<void> lockVaults() async {
    if (!(shelf.choices.lockWithSystem ?? true)) return;
    final vaults = core.vaults;
    Future<void> lock(String name) async {
      try {
        await vaults.lock(name);
      } on VaultRefusal catch (why) {
        // One that nothing locks, such as the system's own.
        debugPrint('the vault $name was not locked: ${why.words}');
      }
    }

    try {
      final all = await vaults.outline();
      await Future.wait([for (final vault in all.vaults) lock(vault.name)]);
      vaultLocks.value++;
    } on VaultRefusal catch (why) {
      debugPrint('the vaults were not locked: ${why.words}');
    }
  }

  /// What the person keeps.
  late final shelf = Shelf(core);

  /// What other apps use of it.
  late final sharing = Sharing(core, shelf);

  /// Whether the machines of what is kept answer.
  Reaches get reaches => _reaches ??= Reaches(core, shelf);
  Reaches? _reaches;
  late final StreamSubscription<NewsEventsItem> _heard;
  final _all = <Session>[];
  final _searches = <String, Search>{};
  final _addresses = <SecretAddress>{};

  /// Begins to read the address of the kept [connection] with its password. Throws a [GuatiaoException] that says why when
  /// it has none to give.
  Future<SecretAddress> addressWithPassword(Connection connection) async {
    final reads = SecretAddress(
      core,
      await core.addressWithPassword(connection.id),
    );
    _addresses.add(reads);
    unawaited(reads.address.whenComplete(() => _addresses.remove(reads)));
    return reads;
  }

  /// The search with [provider], or with the kept [source], as it was left.
  Search searchFor(String provider, [String? source]) => _searches.putIfAbsent(
    '$provider/${source ?? ''}',
    () => Search(core, provider, source: source),
  );

  Session? _shown;

  List<Session> get all => List.unmodifiable(_all);

  /// The tab in front; null while the form for a new one is.
  Session? get shown => _shown;

  /// Whether closing the app would end something.
  bool get busy => _all.any((each) => each.stage != Stage.over);

  /// Opens [request] in a new tab and shows it.
  Session open(Open request) {
    final surface = core.spoken.surfaceOf(request.address, request.surface);
    return _show(
      Session(
        core,
        Open(
          address: request.address,
          node: request.node,
          username: request.username,
          settings: request.settings,
          surface: surface,
        ),
      ),
    );
  }

  /// Opens the kept [connection] in a new tab and shows it, or shows the tab it is open in.
  Future<Session> openKept(Connection connection) async {
    Session? front() {
      final open = sessionOf(connection.id);
      if (open != null) {
        show(open);
        if (open.stage == Stage.over) unawaited(open.start());
      }
      return open;
    }

    if (front() case final open?) return open;
    final resolved = await shelf.resolve(connection);
    // Opened meanwhile, as by a second tap.
    return front() ??
        _show(
          Session(
            core,
            requestFor(resolved, connection.name, core.spoken),
            kept: connection,
          ),
        );
  }

  /// Opens [connection] in a new tab without keeping it, and shows it.
  Future<Session> openOnce(Connection connection) async => _show(
    Session(
      core,
      requestFor(await shelf.resolve(connection), connection.name, core.spoken),
      once: connection,
    ),
  );

  /// The tab of the kept connection [id].
  Session? sessionOf(String id) {
    for (final each in _all) {
      if (each.kept?.id == id) return each;
    }
    return null;
  }

  Session _show(Session session) {
    session.addListener(notifyListeners);
    _all.add(session);
    _shown = session;
    unawaited(session.start());
    return session;
  }

  /// Shows [session]; null shows the form for a new one.
  void show(Session? session) {
    if (_shown == session) return;
    _shown = session;
    notifyListeners();
  }

  /// Shows the tab [by] places after the one in front, around the end.
  void step(int by) {
    if (_all.isEmpty) return;
    final at = _shown == null ? 0 : _all.indexOf(_shown!) + by;
    show(_all[at % _all.length]);
  }

  /// Moves [session] to [place], counted without it.
  void move(Session session, int place) {
    _all
      ..remove(session)
      ..insert(place, session);
    notifyListeners();
  }

  /// Ends [session] and takes its tab away; its neighbour is shown if it was in front.
  void close(Session session) {
    final at = _all.indexOf(session);
    if (at < 0) return;
    _all.removeAt(at);
    if (_shown == session) {
      _shown = _all.isEmpty ? null : _all[at.clamp(0, _all.length - 1)];
    }
    session.close();
    notifyListeners();
    // What draws it is gone after the next frame.
    WidgetsBinding.instance
      ..addPostFrameCallback((_) => session.dispose())
      ..ensureVisualUpdate();
  }

  @override
  void dispose() {
    unawaited(_heard.cancel());
    for (final each in _all) {
      each.dispose();
    }
    for (final each in _searches.values) {
      each.dispose();
    }
    for (final each in _addresses) {
      each.stop();
    }
    _reaches?.dispose();
    sharing.dispose();
    super.dispose();
  }
}

/// What [resolved] opens, as far as it is drawn before it is open: where it is, or [name] with no address, and what of it.
Open requestFor(Resolved resolved, String name, Spoken spoken) {
  final port = resolved.port?.value;
  final address = resolved.address?.value ?? name;
  final node = resolved.scheme == 'bohio';
  final place = port == null
      ? address
      : '${address.contains(':') ? '[$address]' : address}:$port';
  final whole = node ? place : '${resolved.scheme}://$place';
  final show = spoken.hasBoth(whole) ? resolved.options['show']?.value : null;
  return Open(
    address: whole,
    surface: spoken.surfaceOf(
      whole,
      show == null ? spoken.usualOf(whole) : OpenSurface.fromDart(show),
    ),
  );
}

extension on NewsEventsItem {
  int get session => switch (this) {
    NewsEventsItemAsked(:final session) ||
    NewsEventsItemWithdrawn(:final session) ||
    NewsEventsItemOpened(:final session) ||
    NewsEventsItemOutput(:final session) ||
    NewsEventsItemPicture(:final session) ||
    NewsEventsItemCopied(:final session) ||
    NewsEventsItemClipboardChanged(:final session) ||
    NewsEventsItemPointer(:final session) ||
    NewsEventsItemScreen(:final session) ||
    NewsEventsItemSound(:final session) ||
    NewsEventsItemBell(:final session) ||
    NewsEventsItemNotice(:final session) ||
    NewsEventsItemFound(:final session) ||
    NewsEventsItemGone(:final session) ||
    NewsEventsItemLooked(:final session) ||
    NewsEventsItemChecked(:final session) ||
    NewsEventsItemVisited(:final session) ||
    NewsEventsItemEnded(:final session) => session.toInt(),
    NewsEventsItemKnocked() => 0,
  };
}
