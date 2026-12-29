import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';

/// The other machine's screen as it was last seen.
class DesktopPicture extends ChangeNotifier {
  ui.Image? _image;
  bool _disposed = false;

  /// The picture; null until the first part came. It is this object's: who keeps it clones it.
  ui.Image? get image => _image;

  int get width => _image?.width ?? 0;
  int get height => _image?.height ?? 0;

  /// Puts a part of the screen in its place: [bgra] is [area] in rows with nothing between them, four bytes a pixel.
  ///
  /// The screen is [width] by [height] then. One of another size than before needs all of it. The answer comes when the part
  /// is in the picture; give the next one after it.
  Future<void> change({
    required int width,
    required int height,
    required ui.Rect area,
    required Uint8List bgra,
  }) async {
    final part = await _decode(bgra, area.width.toInt(), area.height.toInt());
    final old = _image;
    if (_disposed) {
      part.dispose();
      return;
    }
    if (part.width == width && part.height == height) {
      _image = part;
    } else if (old == null || old.width != width || old.height != height) {
      part.dispose();
      throw StateError('a screen of another size needs all of its picture');
    } else {
      final recorder = ui.PictureRecorder();
      final copy = ui.Paint()..blendMode = ui.BlendMode.src;
      ui.Canvas(recorder)
        ..drawImage(old, ui.Offset.zero, copy)
        ..drawImage(part, area.topLeft, copy);
      final drawn = recorder.endRecording();
      _image = drawn.toImageSync(width, height);
      drawn.dispose();
      part.dispose();
    }
    old?.dispose();
    notifyListeners();
  }

  static Future<ui.Image> _decode(Uint8List bgra, int width, int height) {
    final done = Completer<ui.Image>();
    ui.decodeImageFromPixels(
      bgra,
      width,
      height,
      ui.PixelFormat.bgra8888,
      done.complete,
    );
    return done.future;
  }

  @override
  void dispose() {
    _disposed = true;
    _image?.dispose();
    _image = null;
    super.dispose();
  }
}

/// The pointer the other machine shows, for as long as it does not draw it into its picture.
class DesktopPointer extends ChangeNotifier {
  ui.Image? _image;
  ui.Offset _hot = ui.Offset.zero;
  bool _known = false;
  bool _disposed = false;
  int _shown = 0;

  /// Whether the machine said what its pointer looks like. Until then the view shows one of this machine's.
  bool get known => _known;

  /// Its picture; null where it is hidden. It is this object's: who keeps it clones it.
  ui.Image? get image => _image;

  /// The pixel of [image] that points.
  ui.Offset get hot => _hot;

  /// It looks like this now: [rgba] is [width] by [height] in rows with nothing between them, with no pixels for one that is
  /// hidden. The colours are as they are, not multiplied by their opacity.
  Future<void> show({
    required int width,
    required int height,
    required ui.Offset hot,
    required Uint8List rgba,
  }) async {
    final turn = ++_shown;
    ui.Image? image;
    if (width > 0 && height > 0) {
      final done = Completer<ui.Image>();
      ui.decodeImageFromPixels(
        _multiplied(rgba),
        width,
        height,
        ui.PixelFormat.rgba8888,
        done.complete,
      );
      image = await done.future;
    }
    // Another one may have come while this one was made ready.
    if (_disposed || turn != _shown) {
      image?.dispose();
      return;
    }
    _image?.dispose();
    _image = image;
    _hot = hot;
    _known = true;
    notifyListeners();
  }

  /// What it looks like is not known any more.
  void forget() {
    _shown++;
    _image?.dispose();
    _image = null;
    _known = false;
    notifyListeners();
  }

  static Uint8List _multiplied(Uint8List rgba) {
    final all = Uint8List.fromList(rgba);
    for (var at = 0; at + 3 < all.length; at += 4) {
      final opacity = all[at + 3];
      if (opacity == 255) continue;
      for (var each = at; each < at + 3; each++) {
        all[each] = all[each] * opacity ~/ 255;
      }
    }
    return all;
  }

  @override
  void dispose() {
    _disposed = true;
    _image?.dispose();
    _image = null;
    super.dispose();
  }
}
