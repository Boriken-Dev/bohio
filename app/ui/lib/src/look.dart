import 'package:caney/appearance.dart';
import 'package:flutter/widgets.dart' show Color;

import 'core/core.dart';

/// The app's colours. Cyan is what is chosen, in focus or going on; terracotta needs attention and is no error.
const darkLook = LookTokens(
  bg: Color(0xFF08090A),
  surface: Color(0xFF0D0F11),
  raised: Color(0xFF14171B),
  border: Color(0xFF23272B),
  text: Color(0xFFE6E9EC),
  muted: Color(0xFF99A1A9),
  accent: Color(0xFF22B8CF),
  onAccent: Color(0xFF04191C),
  success: Color(0xFF3FB980),
  warning: Color(0xFFD97757),
  danger: Color(0xFFF2777B),
);

const lightLook = LookTokens(
  bg: Color(0xFFF7F8F9),
  surface: Color(0xFFFFFFFF),
  raised: Color(0xFFF2F3F5),
  border: Color(0xFFD9DDE1),
  text: Color(0xFF14171A),
  muted: Color(0xFF555E67),
  accent: Color(0xFF0A6675),
  onAccent: Color(0xFFFFFFFF),
  success: Color(0xFF1B6B2F),
  warning: Color(0xFF9A4524),
  danger: Color(0xFFB3261E),
);

/// What the app is called; a build may be given another name and accent.
final brand = AppBrand.ofBuild(or: const AppBrand(name: 'Bohío'));

/// The looks a person can choose from, the app's own first.
final looks = [
  AppLook(
    id: 'bohio',
    label: brand.name,
    light: const LookSide(tokens: lightLook),
    dark: const LookSide(tokens: darkLook),
  ),
  // None of them is warm: that is what needs attention.
  _inAccent('indigo', 'Indigo', '#4C6EF5'),
  _inAccent('violet', 'Violet', '#8B5CF6'),
  _inAccent('moss', 'Moss', '#2F9E44'),
  ...BasicLooks.all,
];

/// The app's own look with another accent, moved on each side as far as it takes to read there.
AppLook _inAccent(String id, String name, String accent) => AppLook(
  id: 'bohio-$id',
  label: '${brand.name}, $name',
  light: const LookSide(tokens: lightLook),
  dark: const LookSide(tokens: darkLook),
).branded(AppBrand(name: brand.name, accent: accent));

/// The app's words. Those of caney come in more languages, which are offered once the app has its own in them.
const pack = WordPack(
  strings: {
    'en': {'app.settings': 'Settings'},
  },
  defaultLanguage: 'en',
);

/// What the person chose of it, as it is kept.
AppearanceChoice appearanceIn(Choices choices) =>
    AppearanceChoice.fromMap(choices.toDart());
