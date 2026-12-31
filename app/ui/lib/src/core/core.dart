import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show Ref;

import 'collection.dart';
import 'news.g.dart';
import 'open.g.dart';
import 'protocols.dart';
import 'protocols.g.dart';
import 'served.g.dart';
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
  /// Whether it can let other apps see and open what is kept.
  bool get serves;

  /// Whether it reads the files of the computer the person is at, as to import what another tool keeps.
  bool get readsFiles;

  /// Lets sound begin from a press or a key. A page's browser allows it only then, so this is called before anything is
  /// awaited.
  void prepareSound();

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
