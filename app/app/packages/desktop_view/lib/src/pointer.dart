import 'package:flutter/gestures.dart';

/// The bits of the mask a view tells: which buttons are down, and a wheel's notch as a button pressed and let go.
abstract final class DesktopButtons {
  static const left = 1 << 0;
  static const middle = 1 << 1;
  static const right = 1 << 2;
  static const wheelUp = 1 << 3;
  static const wheelDown = 1 << 4;
  static const wheelLeft = 1 << 5;
  static const wheelRight = 1 << 6;
  static const back = 1 << 7;
  static const forward = 1 << 8;

  /// Flutter's [PointerEvent.buttons] in these bits.
  static int of(int buttons) =>
      (buttons & kPrimaryButton != 0 ? left : 0) |
      (buttons & kMiddleMouseButton != 0 ? middle : 0) |
      (buttons & kSecondaryButton != 0 ? right : 0) |
      (buttons & kBackMouseButton != 0 ? back : 0) |
      (buttons & kForwardMouseButton != 0 ? forward : 0);
}

/// Turns what a wheel or a touchpad scrolled into notches.
class WheelNotches {
  double _x = 0, _y = 0;

  /// The buttons to press and let go for having scrolled by [delta], down and right positive.
  List<int> scrolled(Offset delta) {
    final (x, right) = _step(_x, delta.dx);
    final (y, down) = _step(_y, delta.dy);
    _x = x;
    _y = y;
    return [
      for (var each = 0; each < down.abs(); each++)
        down < 0 ? DesktopButtons.wheelUp : DesktopButtons.wheelDown,
      for (var each = 0; each < right.abs(); each++)
        right < 0 ? DesktopButtons.wheelLeft : DesktopButtons.wheelRight,
    ];
  }

  /// A notch of a wheel is 100 on Windows and in browsers and 53 on Linux. Less is a part of one, and adds up.
  static (double, int) _step(double before, double delta) {
    if (delta == 0) return (before, 0);
    final sum = before.sign == -delta.sign ? delta : before + delta;
    final notches = sum ~/ (delta.abs() >= 100 ? 100 : 50);
    return (notches == 0 ? sum : 0, notches);
  }
}
