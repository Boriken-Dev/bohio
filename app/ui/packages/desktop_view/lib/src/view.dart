import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'keyboard.dart';
import 'keysyms.dart';
import 'picture.dart';
import 'pointer.dart';

/// How the picture lies in the view.
enum DesktopFit {
  /// As large as it is whole, in its own shape.
  whole,

  /// A pixel of it on a pixel of this screen. One larger than the view moves with the pointer, so every part can be reached.
  pixels,
}

/// Shows a [DesktopPicture] and tells what the person does over it.
class DesktopView extends StatefulWidget {
  const DesktopView({
    super.key,
    required this.picture,
    this.label,
    this.fit = DesktopFit.whole,
    this.onKey,
    this.onPointer,
    this.leaves,
    this.focusNode,
    this.autofocus = false,
    this.cursor = SystemMouseCursors.basic,
    this.pointer,
    this.onRoom,
    this.keyboard,
  });

  final DesktopPicture picture;

  /// What a screen reader calls it.
  final String? label;
  final DesktopFit fit;

  /// A key went down (again, for one that repeats) or up: its X11 keysym, and a number that is the same for both. Null: the
  /// keys are not taken.
  final void Function(int keysym, int code, bool down)? onKey;

  /// The pointer is at a pixel of the picture with these [DesktopButtons] down. Null: the pointer is not taken.
  final void Function(int x, int y, int buttons)? onPointer;

  /// Whether a key is the app's own and is not taken. It is asked about every key.
  final bool Function(KeyEvent event)? leaves;
  final FocusNode? focusNode;
  final bool autofocus;

  /// The pointer's shape over the picture.
  final MouseCursor cursor;

  /// The other machine's own pointer, shown in place of [cursor] once it is known.
  final DesktopPointer? pointer;

  /// How much room there is for the picture, in pixels of this screen: at first, and each time it becomes another.
  final void Function(int width, int height)? onRoom;

  /// The keyboard of a phone, whose keys are told as any other's, with 0 for their number. Null: none comes up.
  final DesktopKeyboard? keyboard;

  @override
  State<DesktopView> createState() => _DesktopViewState();
}

class _DesktopViewState extends State<DesktopView> with WidgetsBindingObserver {
  final _wheel = WheelNotches();

  /// What is down on the other machine: the keysym each key was pressed as, by its code.
  final _down = <int, int>{};
  int _buttons = 0;

  /// Where the pointer is in the view, and the pixel last told.
  Offset? _at;
  (int, int)? _pixel;
  Offset _panned = Offset.zero;

  /// The room last told.
  (int, int)? _room;

  /// Where the machine's own pointer is drawn; null while the mouse is somewhere else.
  final _drawn = ValueNotifier<Offset?>(null);

  FocusNode? _own;
  FocusNode get _focus => widget.focusNode ?? (_own ??= FocusNode());

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    widget.keyboard?.addListener(_keyboard);
  }

  DesktopTyping? _typing;

  /// Has the phone's keyboard up, or away, as it should be now.
  void _keyboard() {
    final keyboard = widget.keyboard;
    if (keyboard == null ||
        !keyboard.shown ||
        widget.onKey == null ||
        !_focus.hasFocus) {
      _typing?.detach();
      _typing = null;
      return;
    }
    (_typing ??= DesktopTyping(keyboard, (keysym) {
      widget.onKey?.call(keysym, 0, true);
      widget.onKey?.call(keysym, 0, false);
    })).attach(View.of(context).viewId);
  }

  @override
  void didUpdateWidget(DesktopView old) {
    super.didUpdateWidget(old);
    // What was pressed is let go where it was pressed.
    if (old.onKey != null && widget.onKey == null) _letKeysGo(old.onKey);
    if (old.keyboard != widget.keyboard) {
      old.keyboard?.removeListener(_keyboard);
      widget.keyboard?.addListener(_keyboard);
      _typing?.detach();
      _typing = null;
    }
    if (old.keyboard != widget.keyboard ||
        (old.onKey == null) != (widget.onKey == null)) {
      _keyboard();
    }
  }

  // The focus stays where it is when the person goes to another window or program, and no key-up comes.
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) _letGo();
  }

  @override
  void didChangeViewFocus(ui.ViewFocusEvent event) {
    if (event.state == ui.ViewFocusState.unfocused &&
        event.viewId == View.maybeOf(context)?.viewId) {
      _letGo();
    }
  }

  @override
  void deactivate() {
    _letGo();
    super.deactivate();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    widget.keyboard?.removeListener(_keyboard);
    _typing?.detach();
    _drawn.dispose();
    _own?.dispose();
    super.dispose();
  }

  void _letGo() {
    _letKeysGo(widget.onKey);
    final at = _pixel;
    if (_buttons != 0 && at != null) {
      _buttons = 0;
      widget.onPointer?.call(at.$1, at.$2, 0);
    }
  }

  void _letKeysGo(void Function(int, int, bool)? tell) {
    final held = _down.entries.toList();
    _down.clear();
    for (final MapEntry(:key, :value) in held.reversed) {
      tell?.call(value, key, false);
    }
  }

  static const _control = {0xffe3, 0xffe4};
  static const _alt = {0xffe9, 0xffea};

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    final tell = widget.onKey;
    if (tell == null || (widget.leaves?.call(event) ?? false)) {
      return KeyEventResult.ignored;
    }
    final code = event.physicalKey.usbHidUsage & 0xffffffff;
    if (event is KeyUpEvent) {
      // It is let go as what it was pressed as: Shift may be up by now. One that is not down was let go already.
      if (_down.remove(code) case final keysym?) tell(keysym, code, false);
      return KeyEventResult.handled;
    }
    final keysym = _down[code] ?? keysymOf(event);
    if (keysym == null) return KeyEventResult.handled;
    if (_typedWithAltGr(event)) {
      // Windows presses Control and Alt for AltGr. The character has it in it already, and with those down would be a chord.
      for (final MapEntry(:key, :value) in _down.entries.toList()) {
        if (!_control.contains(value) && !_alt.contains(value)) continue;
        _down.remove(key);
        tell(value, key, false);
      }
    }
    _down[code] = keysym;
    tell(keysym, code, true);
    return KeyEventResult.handled;
  }

  bool _typedWithAltGr(KeyEvent event) {
    final character = event.character;
    return character != null &&
        character.isNotEmpty &&
        character.runes.first >= 0x20 &&
        _down.values.any(_control.contains) &&
        _down.values.any(_alt.contains);
  }

  void _pointer(PointerEvent event) {
    _at = event.localPosition;
    if (event.kind == ui.PointerDeviceKind.mouse) {
      _drawn.value = (Offset.zero & (context.size ?? Size.zero)).contains(_at!)
          ? _at
          : null;
    }
    _buttons = DesktopButtons.of(event.buttons);
    _tell();
    // A picture larger than the view follows the pointer.
    if (widget.fit == DesktopFit.pixels) setState(() {});
  }

  void _pressed(PointerDownEvent event) {
    _focus.requestFocus();
    _pointer(event);
  }

  void _scrolled(PointerEvent event, Offset delta) {
    _at = event.localPosition;
    for (final notch in _wheel.scrolled(delta)) {
      _tell(notch);
      _tell();
    }
  }

  void _tell([int also = 0]) {
    final at = _at;
    final box = context.findRenderObject();
    if (at == null || box is! RenderBox || !box.hasSize) return;
    final pixel = _place(box.size).pixelAt(at);
    if (pixel == null) return;
    _pixel = pixel;
    widget.onPointer?.call(pixel.$1, pixel.$2, _buttons | also);
  }

  void _tellRoom(Size view, double perPixel) {
    if (widget.onRoom == null) {
      _room = null;
      return;
    }
    final room = (
      (view.width * perPixel).round(),
      (view.height * perPixel).round(),
    );
    if (room == _room || room.$1 == 0 || room.$2 == 0) return;
    _room = room;
    // It is being laid out: who hears of it may change what is shown.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _room == room) widget.onRoom?.call(room.$1, room.$2);
    });
  }

  _Placed _place(Size view) => _Placed(
    view: view,
    width: widget.picture.width,
    height: widget.picture.height,
    fit: widget.fit,
    perPixel: MediaQuery.devicePixelRatioOf(context),
    pointer: _at,
  );

  /// Where the mouse is this view's, with the machine's own pointer in place of the usual one once that is known.
  Widget _region({required bool taken, required Widget child}) {
    MouseRegion region(MouseCursor cursor) => MouseRegion(
      cursor: cursor,
      onEnter: (event) => _drawn.value = event.localPosition,
      onExit: (_) => _drawn.value = null,
      child: child,
    );
    final pointer = widget.pointer;
    if (!taken || pointer == null) {
      return region(taken ? widget.cursor : MouseCursor.defer);
    }
    return ListenableBuilder(
      listenable: pointer,
      builder: (context, _) =>
          region(pointer.known ? SystemMouseCursors.none : widget.cursor),
    );
  }

  @override
  Widget build(BuildContext context) {
    final taken = widget.onPointer != null;
    return Semantics(
      label: widget.label,
      container: true,
      child: Focus(
        focusNode: _focus,
        autofocus: widget.autofocus,
        onKeyEvent: _key,
        onFocusChange: (has) {
          if (!has) _letGo();
          _keyboard();
        },
        child: _region(
          taken: taken,
          child: Listener(
            behavior: HitTestBehavior.opaque,
            onPointerDown: taken ? _pressed : (_) => _focus.requestFocus(),
            onPointerMove: taken ? _pointer : null,
            onPointerHover: taken ? _pointer : null,
            onPointerUp: taken ? _pointer : null,
            onPointerCancel: taken ? _pointer : null,
            onPointerSignal: !taken
                ? null
                : (signal) {
                    if (signal is! PointerScrollEvent) return;
                    GestureBinding.instance.pointerSignalResolver.register(
                      signal,
                      (_) => _scrolled(signal, signal.scrollDelta),
                    );
                  },
            onPointerPanZoomStart: taken ? (_) => _panned = Offset.zero : null,
            onPointerPanZoomUpdate: !taken
                ? null
                : (event) {
                    // Fingers that move down pull the page down, as a wheel turned up does.
                    final moved = _panned - event.pan;
                    _panned = event.pan;
                    _scrolled(event, moved);
                  },
            child: LayoutBuilder(
              builder: (context, room) => ListenableBuilder(
                listenable: widget.picture,
                builder: (context, pointer) {
                  final perPixel = MediaQuery.devicePixelRatioOf(context);
                  final placed = _place(room.biggest);
                  _tellRoom(room.biggest, perPixel);
                  return Stack(
                    fit: StackFit.expand,
                    children: [
                      RepaintBoundary(
                        child: CustomPaint(
                          size: room.biggest,
                          painter: _Painter(
                            widget.picture.image,
                            placed,
                            perPixel,
                          ),
                        ),
                      ),
                      if (widget.pointer case final pointer? when taken)
                        CustomPaint(
                          painter: _PointerPainter(
                            pointer,
                            _drawn,
                            // One of a large screen would be too small to see in a small view.
                            math.max(placed.scale, 1 / perPixel),
                          ),
                        ),
                    ],
                  );
                },
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Draws the other machine's pointer where the mouse is.
class _PointerPainter extends CustomPainter {
  _PointerPainter(this.pointer, this.at, this.scale)
    : super(repaint: Listenable.merge([pointer, at]));

  final DesktopPointer pointer;
  final ValueNotifier<Offset?> at;
  final double scale;

  @override
  void paint(Canvas canvas, Size size) {
    final image = pointer.image;
    final at = this.at.value;
    if (image == null || at == null) return;
    final whole = Size(image.width.toDouble(), image.height.toDouble());
    canvas
      ..clipRect(Offset.zero & size)
      ..drawImageRect(
        image,
        Offset.zero & whole,
        (at - pointer.hot * scale) & whole * scale,
        Paint()..filterQuality = FilterQuality.medium,
      );
  }

  @override
  bool shouldRepaint(_PointerPainter old) =>
      old.pointer != pointer || old.at != at || old.scale != scale;
}

/// Where the picture lies in the view.
@immutable
class _Placed {
  const _Placed._(this.scale, this.origin, this.width, this.height);

  factory _Placed({
    required Size view,
    required int width,
    required int height,
    required DesktopFit fit,
    required double perPixel,
    required Offset? pointer,
  }) {
    if (width == 0 || height == 0 || view.isEmpty) {
      return const _Placed._(1, Offset.zero, 0, 0);
    }
    final scale = switch (fit) {
      DesktopFit.whole => math.min(view.width / width, view.height / height),
      DesktopFit.pixels => 1 / perPixel,
    };
    double along(double room, double length, double? at) => length <= room
        ? (room - length) / 2
        : (room - length) * ((at ?? 0) / room).clamp(0, 1);
    return _Placed._(
      scale,
      Offset(
        along(view.width, width * scale, pointer?.dx),
        along(view.height, height * scale, pointer?.dy),
      ),
      width,
      height,
    );
  }

  final double scale;
  final Offset origin;
  final int width, height;

  Rect get rect => origin & Size(width * scale, height * scale);

  /// The pixel under [at]; the nearest one for a place beside the picture, so a drag goes on along its edge.
  (int, int)? pixelAt(Offset at) {
    if (width == 0) return null;
    final place = (at - origin) / scale;
    return (
      place.dx.floor().clamp(0, width - 1),
      place.dy.floor().clamp(0, height - 1),
    );
  }

  @override
  bool operator ==(Object other) =>
      other is _Placed &&
      other.scale == scale &&
      other.origin == origin &&
      other.width == width &&
      other.height == height;

  @override
  int get hashCode => Object.hash(scale, origin, width, height);
}

class _Painter extends CustomPainter {
  const _Painter(this.image, this.placed, this.perPixel);

  final ui.Image? image;
  final _Placed placed;
  final double perPixel;

  @override
  void paint(Canvas canvas, Size size) {
    final image = this.image;
    if (image == null) return;
    final from = Rect.fromLTWH(
      0,
      0,
      image.width.toDouble(),
      image.height.toDouble(),
    );
    // Pixel on pixel is exact only on whole pixels of the screen.
    final exact = (placed.scale * perPixel - 1).abs() < 1e-6;
    final to = exact
        ? Offset(
                (placed.origin.dx * perPixel).round() / perPixel,
                (placed.origin.dy * perPixel).round() / perPixel,
              ) &
              placed.rect.size
        : placed.rect;
    canvas
      ..save()
      ..clipRect(Offset.zero & size)
      ..drawImageRect(
        image,
        from,
        to,
        Paint()
          ..filterQuality = exact ? FilterQuality.none : FilterQuality.medium,
      )
      ..restore();
  }

  @override
  bool shouldRepaint(_Painter old) =>
      old.image != image || old.placed != placed || old.perPixel != perPixel;
}
