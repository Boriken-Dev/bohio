import 'package:flutter/services.dart';

/// The keys that write no character, as X11 names them (`keysymdef.h`).
final Map<LogicalKeyboardKey, int> _named = {
  LogicalKeyboardKey.backspace: 0xff08,
  LogicalKeyboardKey.tab: 0xff09,
  LogicalKeyboardKey.enter: 0xff0d,
  LogicalKeyboardKey.pause: 0xff13,
  LogicalKeyboardKey.scrollLock: 0xff14,
  LogicalKeyboardKey.escape: 0xff1b,
  LogicalKeyboardKey.home: 0xff50,
  LogicalKeyboardKey.arrowLeft: 0xff51,
  LogicalKeyboardKey.arrowUp: 0xff52,
  LogicalKeyboardKey.arrowRight: 0xff53,
  LogicalKeyboardKey.arrowDown: 0xff54,
  LogicalKeyboardKey.pageUp: 0xff55,
  LogicalKeyboardKey.pageDown: 0xff56,
  LogicalKeyboardKey.end: 0xff57,
  LogicalKeyboardKey.printScreen: 0xff61,
  LogicalKeyboardKey.insert: 0xff63,
  LogicalKeyboardKey.contextMenu: 0xff67,
  LogicalKeyboardKey.numLock: 0xff7f,
  LogicalKeyboardKey.numpadEnter: 0xff8d,
  LogicalKeyboardKey.numpadMultiply: 0xffaa,
  LogicalKeyboardKey.numpadAdd: 0xffab,
  LogicalKeyboardKey.numpadComma: 0xffac,
  LogicalKeyboardKey.numpadSubtract: 0xffad,
  LogicalKeyboardKey.numpadDecimal: 0xffae,
  LogicalKeyboardKey.numpadDivide: 0xffaf,
  LogicalKeyboardKey.numpad0: 0xffb0,
  LogicalKeyboardKey.numpad1: 0xffb1,
  LogicalKeyboardKey.numpad2: 0xffb2,
  LogicalKeyboardKey.numpad3: 0xffb3,
  LogicalKeyboardKey.numpad4: 0xffb4,
  LogicalKeyboardKey.numpad5: 0xffb5,
  LogicalKeyboardKey.numpad6: 0xffb6,
  LogicalKeyboardKey.numpad7: 0xffb7,
  LogicalKeyboardKey.numpad8: 0xffb8,
  LogicalKeyboardKey.numpad9: 0xffb9,
  LogicalKeyboardKey.numpadEqual: 0xffbd,
  LogicalKeyboardKey.shiftLeft: 0xffe1,
  LogicalKeyboardKey.shiftRight: 0xffe2,
  LogicalKeyboardKey.controlLeft: 0xffe3,
  LogicalKeyboardKey.controlRight: 0xffe4,
  LogicalKeyboardKey.capsLock: 0xffe5,
  LogicalKeyboardKey.altLeft: 0xffe9,
  LogicalKeyboardKey.altRight: 0xffea,
  LogicalKeyboardKey.metaLeft: 0xffeb,
  LogicalKeyboardKey.metaRight: 0xffec,
  LogicalKeyboardKey.delete: 0xffff,
  for (final (place, key) in const [
    LogicalKeyboardKey.f1,
    LogicalKeyboardKey.f2,
    LogicalKeyboardKey.f3,
    LogicalKeyboardKey.f4,
    LogicalKeyboardKey.f5,
    LogicalKeyboardKey.f6,
    LogicalKeyboardKey.f7,
    LogicalKeyboardKey.f8,
    LogicalKeyboardKey.f9,
    LogicalKeyboardKey.f10,
    LogicalKeyboardKey.f11,
    LogicalKeyboardKey.f12,
    LogicalKeyboardKey.f13,
    LogicalKeyboardKey.f14,
    LogicalKeyboardKey.f15,
    LogicalKeyboardKey.f16,
    LogicalKeyboardKey.f17,
    LogicalKeyboardKey.f18,
    LogicalKeyboardKey.f19,
    LogicalKeyboardKey.f20,
    LogicalKeyboardKey.f21,
    LogicalKeyboardKey.f22,
    LogicalKeyboardKey.f23,
    LogicalKeyboardKey.f24,
  ].indexed)
    key: 0xffbe + place,
};

/// The X11 keysym of the character [point]; null for a control code.
int? keysymOfCharacter(int point) => switch (point) {
  < 0x20 || (>= 0x7f && < 0xa0) => null,
  // Latin-1 stands for itself.
  < 0x100 => point,
  _ => 0x01000000 + point,
};

/// What [event] is to the other machine, or null for a key it has no name for.
///
/// The character comes before the key, since it carries the layout, Shift and AltGr. Without one, or with a control code (a
/// chord with Control has one on some systems), it is the key's own name.
int? keysymOf(KeyEvent event) {
  final key = event.logicalKey;
  // The keypad's names tell its keys from the row above the letters.
  if (_named[key] case final named?) return named;
  final character = event.character;
  if (character != null && character.isNotEmpty) {
    final keysym = keysymOfCharacter(character.runes.first);
    if (keysym != null) return keysym;
  }
  // The id of a key that writes a character is that character, in lower case.
  final id = key.keyId;
  return id <= 0x10ffff ? keysymOfCharacter(id) : null;
}
