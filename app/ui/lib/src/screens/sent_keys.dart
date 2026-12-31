import 'package:flutter/foundation.dart';

import '../sessions/session.dart';

const _control = 0xffe3;
const _shift = 0xffe1;
const _alt = 0xffe9;
const _super = 0xffeb;
const _delete = 0xffff;
const _f1 = 0xffbe;

/// Keys that this system or its window takes for itself, as X11 names them, in the order they go down.
typedef SentKeys = ({String name, List<int> keysyms});

const SentKeys secureKeys = (
  name: 'Ctrl+Alt+Delete',
  keysyms: [_control, _alt, _delete],
);

final List<SentKeys> sentKeys = [
  secureKeys,
  (name: 'Ctrl+Shift+Escape', keysyms: const [_control, _shift, 0xff1b]),
  (name: 'Ctrl+Escape', keysyms: const [_control, 0xff1b]),
  (name: 'Alt+Tab', keysyms: const [_alt, 0xff09]),
  (name: 'Alt+F4', keysyms: const [_alt, _f1 + 3]),
  (name: 'Windows or Super key', keysyms: const [_super]),
  (name: 'Print Screen', keysyms: const [0xff61]),
  for (var place = 0; place < 6; place++)
    (name: 'Ctrl+Alt+F${place + 1}', keysyms: [_control, _alt, _f1 + place]),
];

/// Whether this device draws a keyboard on its screen, which nothing but a text field brings up by itself.
bool get drawsKeyboard => switch (defaultTargetPlatform) {
  TargetPlatform.android || TargetPlatform.iOS => true,
  _ => false,
};

/// The keys that can be held for the next one.
const heldKeys = {
  'Ctrl': _control,
  'Alt': _alt,
  'Shift': _shift,
  'Windows or Super': _super,
};

/// Presses [keys] there and lets them go, the last one first.
void sendKeys(DesktopSession session, SentKeys keys) {
  for (final keysym in keys.keysyms) {
    session.key(keysym, 0, true);
  }
  for (final keysym in keys.keysyms.reversed) {
    session.key(keysym, 0, false);
  }
}
