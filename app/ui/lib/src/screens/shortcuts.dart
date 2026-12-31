import 'package:caney/caney.dart';

/// The app's shortcuts, with the person's own [keys] over the standard ones.
///
/// A session has every key but those of the reserved ones; the others are for a screen alone.
ShortcutTable shortcutsWith(Map<String, String>? keys) => ShortcutTable(const [
  ShortcutSpec(
    id: 'new',
    what: 'Open another machine',
    keys: 'Mod+Shift+T',
    reserved: true,
  ),
  ShortcutSpec(
    id: 'find',
    what: 'Find a kept connection',
    keys: 'Mod+Shift+F',
    reserved: true,
  ),
  ShortcutSpec(
    id: 'close',
    what: 'Close the tab',
    keys: 'Mod+Shift+W',
    reserved: true,
  ),
  ShortcutSpec(
    id: 'next',
    what: 'The next tab',
    keys: 'Mod+Shift+PageDown',
    reserved: true,
  ),
  ShortcutSpec(
    id: 'before',
    what: 'The tab before',
    keys: 'Mod+Shift+PageUp',
    reserved: true,
  ),
  ShortcutSpec(
    id: 'full',
    what: 'Fill the screen, or return',
    keys: 'F11',
    reserved: true,
  ),
  ShortcutSpec(
    id: 'keys',
    what: 'Choose keys to send to a screen',
    keys: 'Ctrl+Alt+M',
    repeats: false,
  ),
  ShortcutSpec(
    id: 'secure',
    what: 'Send Ctrl+Alt+Delete to a screen',
    keys: 'Ctrl+Alt+End',
    repeats: false,
  ),
], overrides: keys ?? const {});
