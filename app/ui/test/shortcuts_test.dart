import 'package:bohio_app/src/screens/shortcuts.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('a page uses keys a browser leaves alone', () {
    final page = shortcutsWith(null, page: true);
    final open = page.activator('new')!;
    final close = page.activator('close')!;
    expect(open.alt, isTrue);
    expect(open.shift, isTrue);
    expect(open.control, isFalse);
    expect(open.meta, isFalse);
    expect(open.trigger, LogicalKeyboardKey.keyT);
    expect(close.alt, isTrue);
    expect(close.shift, isTrue);
    expect(close.trigger, LogicalKeyboardKey.keyW);

    final desk = shortcutsWith(null, page: false);
    final there = desk.activator('new')!;
    expect(there.alt, isFalse);
    expect(there.shift, isTrue);
    expect(there.control || there.meta, isTrue);
    expect(there.trigger, LogicalKeyboardKey.keyT);
  });

  test("a person's own keys win on a page", () {
    final own = shortcutsWith({
      'new': 'Mod+Shift+T',
      'close': 'Mod+Shift+W',
    }, page: true);
    final open = own.activator('new')!;
    expect(open.alt, isFalse);
    expect(open.shift, isTrue);
    expect(open.control || open.meta, isTrue);
    final close = own.activator('close')!;
    expect(close.alt, isFalse);
    expect(close.trigger, LogicalKeyboardKey.keyW);
  });
}
