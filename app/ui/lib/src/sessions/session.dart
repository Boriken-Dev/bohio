import 'dart:async';
import 'dart:math' as math;

import 'package:caney/terminal.dart' show TerminalScreen;
import 'package:caney/text.dart';
import 'package:caney/window_files.dart' show ClipboardContents;
import 'package:desktop_view/desktop_view.dart';
import 'package:flutter/widgets.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException, Value;

import '../core/core.dart';
import 'asking.dart';

export 'asking.dart' show SessionQuestion;

/// Where a session is.
enum Stage { opening, asking, open, over }

/// How a session ended: [words] for a person, [ending] for what may be done about it.
typedef SessionEnd = ({
  NewsEventsItemEndedEnding ending,
  int? code,
  String words,
});

/// One tab: a terminal or a screen of another machine. It can be opened again after it ended, and what it showed stays.
sealed class Session extends ChangeNotifier with Asking {
  Session._(this.core, this._request, this.kept, this.once);

  /// A session for [request], not opened yet.
  factory Session(
    Core core,
    Open request, {
    Connection? kept,
    Connection? once,
  }) => request.surface is OpenSurfaceDesktop
      ? DesktopSession._(core, request, kept, once)
      : TerminalSession._(core, request, kept, once);

  static int _made = 0;

  /// Its name in the app, which stays when it is opened again.
  final String tab = '${_made++}';

  /// The keyboard's place in it.
  final focus = FocusNode();

  /// The kept connection it is of; null for an address that was typed.
  final Connection? kept;

  /// What was filled in to be opened once and not kept.
  final Connection? once;

  /// Whether the person has it among what is kept: it was, or they kept it since.
  late bool isKept = kept != null;

  @override
  final Core core;
  Open _request;
  int? _id;
  // The number is on its way, and whether it was closed meanwhile.
  bool _starting = false;
  bool _ending = false;
  String? _title;

  Stage _stage = Stage.opening;
  SessionEnd? _end;
  String? _node;
  bool _controls = false;
  bool _clipboard = false;
  bool _breaks = false;
  bool _viewOnly = false;
  bool _resizes = false;
  bool _disposed = false;

  Stage get stage =>
      _stage == Stage.opening && question != null ? Stage.asking : _stage;
  Open get request => _request;

  @override
  int? get id => _id;

  /// What the person calls it, else where it is, after what a program in it calls itself: that can be anything.
  String get title =>
      kept?.name ??
      switch (_request.surface) {
        _ when _title != null => '$_title ($_place)',
        OpenSurfaceDesktop(:final display?) => '$_place ($display)',
        _ => _place,
      };

  /// Whether it is of a node, and not of a machine this app reaches by itself.
  bool get isOfNode => core.spoken.isNode(_request.address);

  /// Whether all that crosses can be read on the way.
  bool get isInTheClear => core.spoken.isInTheClear(_request.address);

  /// The address without the settings behind it.
  String get _place => _request.address.split('?').first;

  /// Whether it was ever open, and so has something to show.
  bool get wasOpen => _wasOpen;
  bool _wasOpen = false;

  /// How it ended, while [stage] is [Stage.over].
  SessionEnd? get end => _end;

  /// The id the node proved; null for a machine without Bohío.
  String? get node => _node;

  /// Whether the node takes the keyboard and the pointer.
  bool get controls => _controls;

  /// Whether the keyboard and the pointer do something there now.
  bool get takesInput => _controls && !_viewOnly && _stage == Stage.open;

  /// Whether the person only watches: nothing typed or clicked is sent.
  bool get viewOnly => _viewOnly;

  /// Only watches from now on, or not any more.
  void watch(bool only) {
    if (_id == null) return;
    // Asked before the size that [_watched] asks for.
    unawaited(act((session) => session.watch(only)));
    _viewOnly = only;
    _watched();
    notifyListeners();
  }

  /// Whether a Break can be sent, as to a serial line.
  bool get breaks => _breaks;

  /// Whether the node shares its clipboard.
  bool get clipboard => _clipboard;

  /// Whether the size of its screen can be asked for.
  bool get resizes => _resizes;

  /// What the node's clipboard holds, which was asked for.
  void Function(NewsEventsItemCopiedClip clip)? onCopied;

  /// Something else was put on its clipboard.
  void Function()? onClipboardChanged;

  /// It rang its bell.
  void Function()? onBell;

  /// Something the person should be told, given to who shows it.
  void Function(String words)? onNotice;

  /// Opens it, again after it ended.
  Future<void> start() async {
    if (_id != null || _starting) return;
    _starting = true;
    _ending = false;
    _stage = Stage.opening;
    dropQuestions();
    _end = null;
    notifyListeners();
    try {
      _id = await switch ((kept, once)) {
        (final kept?, _) => core.openSaved(kept.id),
        (_, final once?) => core.openOnce(once),
        _ => core.open(_request),
      };
    } on GuatiaoException catch (refusal) {
      if (!_disposed) {
        _over((
          ending: NewsEventsItemEndedEnding.failed,
          code: null,
          words: refusal.message,
        ));
      }
      return;
    } finally {
      _starting = false;
    }
    if (_ending) close();
  }

  /// Ends it. What it showed stays until it is disposed.
  void close() {
    _ending = _starting;
    unawaited(act((session) => session.end()));
  }

  /// Puts what [contents] has as text, HTML and a picture on the node's clipboard.
  void giveClipboard(ClipboardContents contents) {
    final clip = Value.sensitive({
      'text': ?contents.text,
      'html': ?contents.html,
      'picture': ?contents.picture,
      'private': contents.isPrivate ?? false,
    });
    unawaited(
      act((session) => session.setClipboard(clip)).whenComplete(clip.close),
    );
  }

  /// Asks for what is on the node's clipboard, for [onCopied].
  void askClipboard() => unawaited(act((session) => session.askClipboard()));

  /// Takes an event of this session.
  void take(NewsEventsItem event) {
    if (_disposed) return;
    switch (event) {
      case NewsEventsItemAsked():
        asked(event);
      case NewsEventsItemWithdrawn(:final number):
        withdrawn(number.toInt());
      case NewsEventsItemOpened():
        dropQuestions();
        _stage = Stage.open;
        _wasOpen = true;
        _node = event.node;
        _controls = event.controls;
        _clipboard = event.clipboard;
        _resizes = event.resizes ?? false;
        _breaks = event.breaks ?? false;
        _viewOnly = event.viewOnly ?? false;
        // Opened again, a node is this one and no other.
        _request = Open(
          address: _request.address,
          node: event.node,
          username: _request.username,
          settings: _request.settings,
          surface: _request.surface,
          viewOnly: _request.viewOnly,
          playSound: _request.playSound,
        );
        _opened();
        notifyListeners();
      case NewsEventsItemOutput(:final data):
        _printed(data);
      case NewsEventsItemPicture():
        _painted(event);
      case NewsEventsItemCopied(:final clip):
        onCopied?.call(clip);
      case NewsEventsItemClipboardChanged():
        onClipboardChanged?.call();
      case NewsEventsItemPointer():
        _pointed(event);
      case NewsEventsItemScreen():
        _named(event);
      case NewsEventsItemSound(:final playing):
        _sounds(playing);
      case NewsEventsItemBell():
        onBell?.call();
      case NewsEventsItemNotice(:final words):
        onNotice?.call(words);
      // Those of a search or a check, and of what other apps do.
      case NewsEventsItemFound() ||
          NewsEventsItemGone() ||
          NewsEventsItemLooked() ||
          NewsEventsItemChecked() ||
          NewsEventsItemKnocked() ||
          NewsEventsItemVisited():
        break;
      case NewsEventsItemEnded():
        _over((ending: event.ending, code: event.code, words: event.words));
    }
  }

  void _over(SessionEnd end) {
    _id = null;
    dropQuestions();
    _stage = Stage.over;
    _end = end;
    _ended();
    notifyListeners();
  }

  void _opened() {}
  void _watched() {}
  void _ended() {}
  void _printed(List<int> data) {}
  void _painted(NewsEventsItemPicture event) {}
  void _pointed(NewsEventsItemPointer event) {}
  void _named(NewsEventsItemScreen event) {}
  void _sounds(bool playing) {}

  @override
  void dispose() {
    close();
    _disposed = true;
    focus.dispose();
    super.dispose();
  }
}

/// What another machine calls itself, in one line and with nothing hidden in it. Null when nothing is left of it.
String? _titleOf(String said) {
  final title = oneLine(said);
  return title.isEmpty ? null : title;
}

/// A terminal of another machine.
class TerminalSession extends Session {
  TerminalSession._(super.core, super.request, super.kept, super.once)
    : super._() {
    screen.addListener(_entitled);
  }

  /// What it shows, which stays when it is opened again.
  late final screen = TerminalScreen(
    takesInput: false,
    onInput: (bytes) => unawaited(act((session) => session.write(bytes))),
    onSize: (columns, rows) {
      _size = (columns, rows);
      _fit();
    },
  );

  /// How large it is shown.
  (int, int)? _size;

  void _fit() {
    if (_size case (final columns, final rows) when !_viewOnly) {
      unawaited(act((session) => session.resize(columns, rows)));
    }
  }

  /// Sends a Break.
  void sendBreak() => unawaited(act((session) => session.sendBreak()));

  @override
  void _watched() {
    screen.takesInput = takesInput;
    _fit();
  }

  StreamController<List<int>>? _output;

  void _entitled() {
    final title = _titleOf(screen.title);
    if (title == _title) return;
    _title = title;
    notifyListeners();
  }

  @override
  void _opened() {
    unawaited(_output?.close());
    final output = _output = StreamController<List<int>>();
    screen
      ..begin()
      ..takesInput = !_viewOnly;
    // The screen pauses it while much is unread, and the machine then waits for what is said to be read.
    unawaited(
      screen.addStream(
        output.stream.map((data) {
          if (identical(output, _output)) {
            unawaited(act((session) => session.outputRead(data.length)));
          }
          return data;
        }),
      ),
    );
  }

  @override
  void _printed(List<int> data) => _output?.add(data);

  @override
  void _ended() {
    // What was printed last is still read.
    unawaited(_output?.close());
    _output = null;
    screen.takesInput = false;
  }

  @override
  void dispose() {
    unawaited(_output?.close());
    super.dispose();
    screen
      ..removeListener(_entitled)
      ..dispose();
  }
}

/// Where a pointer move that was not made yet goes.
class _Move {
  _Move(this.to);
  (int, int) to;
}

/// The screen of another machine.
class DesktopSession extends Session {
  DesktopSession._(super.core, super.request, super.kept, super.once)
    : super._();

  final picture = DesktopPicture();

  /// The machine's own pointer, where it tells what that looks like.
  final ownPointer = DesktopPointer();

  /// The keyboard a phone draws, for this screen.
  final keyboard = DesktopKeyboard();

  /// Which locks of its keyboard are on; null where it does not tell.
  NewsEventsItemScreenLocks? get locks => _locks;
  NewsEventsItemScreenLocks? _locks;

  /// Whether it has sound.
  bool get hasSound => _hasSound;
  bool _hasSound = false;

  /// Whether that is played here.
  bool get plays => _plays;
  bool _plays = false;

  /// Plays its sound here, or stops. A notice says why it does not.
  void playSound(bool on) {
    if (on) core.prepareSound();
    unawaited(act((session) => session.playSound(on)));
  }

  Timer? _sizing;

  /// Asks for its screen to be this large, once the size stays for a moment: a window is pulled through many.
  void size(int width, int height) {
    _sizing?.cancel();
    _sizing = Timer(const Duration(milliseconds: 300), () {
      unawaited(act((session) => session.resizeScreen(width, height)));
    });
  }

  @override
  void _opened() {
    _buttons = 0;
    _move = null;
    _held.clear();
    ownPointer.forget();
    _locks = null;
    _hasSound = _plays = false;
  }

  @override
  void _pointed(NewsEventsItemPointer event) => unawaited(
    ownPointer.show(
      width: event.width,
      height: event.height,
      hot: Offset(event.hotX.toDouble(), event.hotY.toDouble()),
      rgba: event.rgba,
    ),
  );

  @override
  void _named(NewsEventsItemScreen event) {
    if (_titleOf(event.name ?? '') case final name?) _title = name;
    _locks = event.locks;
    _hasSound = event.sound ?? false;
    notifyListeners();
  }

  @override
  void _sounds(bool playing) {
    _plays = playing;
    notifyListeners();
  }

  NewsEventsItemPicture? _waiting;
  bool _reading = false;

  /// The keys like Control that are held for the person until the next other key is let go, by their keysyms.
  Set<int> get held => _held;
  final _held = <int>{};

  /// Holds [keysym] down for the next key, or lets it go again.
  void hold(int keysym) {
    final holds = !_held.remove(keysym);
    if (holds) _held.add(keysym);
    _key(keysym, 0, holds);
    notifyListeners();
  }

  void _letHeldGo() {
    if (_held.isEmpty) return;
    for (final keysym in _held) {
      _key(keysym, 0, false);
    }
    _held.clear();
    notifyListeners();
  }

  /// Whether [keysym] is of a key that does something only with another: Shift, Control, Alt, Super and their like.
  static bool _isHeld(int keysym) => keysym >= 0xffe1 && keysym <= 0xffee;

  /// Presses or lets go a key: its keysym, and a number that is the same for both.
  void key(int keysym, int code, bool down) {
    // The real key takes over from one that is held.
    if (down && _held.remove(keysym)) {
      _key(keysym, 0, false);
      notifyListeners();
    }
    _key(keysym, code, down);
    if (!down && !_isHeld(keysym)) _letHeldGo();
  }

  void _key(int keysym, int code, bool down) =>
      unawaited(act((session) => session.key(keysym, code, down)));

  // Both let go of all that was down there.
  @override
  void _watched() => _held.clear();

  /// The buttons of the last that was asked of the pointer.
  int _buttons = 0;

  /// The move that waits for its turn; null once it is made, or something else was asked after it.
  _Move? _move;

  /// Moves the pointer. While a move waits, a later one with the same buttons takes its place; what presses or lets go a
  /// button is always made.
  void pointer(int x, int y, int buttons) {
    final moves = buttons == _buttons;
    _buttons = buttons;
    if (moves && _move != null) {
      _move!.to = (x, y);
      return;
    }
    final move = _Move((x, y));
    unawaited(
      act((session) {
        if (identical(_move, move)) _move = null;
        return session.pointer(move.to.$1, move.to.$2, buttons);
      }),
    );
    if (moves) _move = move;
  }

  // What is asked after a move stays after it.
  @override
  Future<void> act(Future<void> Function(CoreSession session) what) {
    _move = null;
    return super.act(what);
  }

  /// Asks for the whole picture again.
  void refresh() => unawaited(act((session) => session.refresh()));

  @override
  void _painted(NewsEventsItemPicture event) {
    final before = _waiting;
    // Changes that come while one is being copied are one, the size being the last.
    _waiting =
        before == null ||
            before.width != event.width ||
            before.height != event.height
        ? event
        : _joined(before, event);
    if (!_reading) unawaited(_read());
  }

  static NewsEventsItemPicture _joined(
    NewsEventsItemPicture before,
    NewsEventsItemPicture event,
  ) {
    final (one, two) = (before.changed, event.changed);
    final x = math.min(one.x, two.x), y = math.min(one.y, two.y);
    return NewsEventsItemPicture(
      session: event.session,
      width: event.width,
      height: event.height,
      changed: NewsEventsItemPictureChanged(
        x: x,
        y: y,
        width: math.max(one.x + one.width, two.x + two.width) - x,
        height: math.max(one.y + one.height, two.y + two.height) - y,
      ),
    );
  }

  Future<void> _read() async {
    _reading = true;
    try {
      while (_waiting != null && !_disposed) {
        final event = _waiting!;
        _waiting = null;
        final whole =
            picture.width != event.width || picture.height != event.height;
        final area = whole
            ? NewsEventsItemPictureChanged(
                x: 0,
                y: 0,
                width: event.width,
                height: event.height,
              )
            : event.changed;
        final pixels = await core.picture(event.session.toInt(), area);
        if (pixels == null || _disposed) continue;
        await picture.change(
          width: event.width,
          height: event.height,
          area: Rect.fromLTWH(
            area.x.toDouble(),
            area.y.toDouble(),
            area.width.toDouble(),
            area.height.toDouble(),
          ),
          bgra: pixels,
        );
      }
    } finally {
      _reading = false;
    }
  }

  @override
  void dispose() {
    _sizing?.cancel();
    super.dispose();
    picture.dispose();
    ownPointer.dispose();
    keyboard.dispose();
  }
}
