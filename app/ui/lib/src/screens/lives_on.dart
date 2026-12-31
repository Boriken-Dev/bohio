import 'dart:async';
import 'dart:math' as math;

import 'package:caney/caney.dart';
import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../look.dart';
import '../sessions/sharing.dart';

/// Keeps the app running without its window while other apps are let in: closing the window hides it then, and the app's icon in
/// the tray opens it again and says how many wait for the person.
class LivesOn {
  LivesOn({
    required this.sharing,
    required this.window,
    required ValueListenable<bool> attended,
    AppNotifier? notifier,
  }) : _away = notifier == null
           ? null
           : NotifyWhenAway(notifier: notifier, attended: attended) {
    _opened = notifier?.opened.listen((_) => unawaited(window.raise()));
    sharing.addListener(_follow);
    _follow();
  }

  final Sharing sharing;
  final MainWindowHandle window;
  final NotifyWhenAway? _away;
  StreamSubscription<String>? _opened;

  AppTray? _tray;
  bool _wanted = false;
  int _waiting = 0;

  /// The icon comes and goes one after the other: an app has one at a time.
  Future<void> _turn = Future.value();

  void _follow() {
    final wanted = sharing.served != null;
    if (wanted != _wanted) {
      _wanted = wanted;
      window.closing = wanted ? MainClosing.hides : MainClosing.quits;
      _turn = _turn.then((_) => _settle());
    }
    if (sharing.waiting.value != _waiting) {
      _waiting = sharing.waiting.value;
      _tray?.update(_look);
    }
  }

  Future<void> _settle() async {
    final tray = _tray;
    if (_wanted == (tray != null)) return;
    if (tray != null) {
      _tray = null;
      return tray.remove();
    }
    final shownWith = _waiting;
    final made = _tray = await AppTray.show(
      look: _look,
      menu: _menu,
      onOpen: () => unawaited(window.raise()),
    );
    if (_waiting != shownWith) made.update(_look);
  }

  List<TrayItem> _menu() => [
    TrayItem(
      _waiting == 0
          ? 'Open ${brand.name}'
          : 'Open ${brand.name} ($_waiting waiting)',
      onPressed: () => unawaited(window.raise()),
    ),
    const TrayItem.divider(),
    const TrayItem('Quit', onPressed: quitApp),
  ];

  TrayLook get _look {
    final waiting = _waiting > 0;
    return TrayLook(
      tooltip: waiting
          ? '${brand.name}, $_waiting waiting for you'
          : '${brand.name} lets other apps in',
      paint: (canvas, size, bar) =>
          paintMark(canvas, size, bar, marked: waiting),
    );
  }

  /// Tells the person outside the window, where they do not look at it.
  void tell(String id, String words) =>
      unawaited(_away?.show(AppNotice(id: id, title: brand.name, body: words)));

  void dispose() {
    sharing.removeListener(_follow);
    unawaited(_opened?.cancel());
    _away?.dispose();
    _wanted = false;
    _turn = _turn.then((_) => _settle());
  }
}

/// The app's mark for a small icon: the houses around the plaza. [marked], somebody waits: a dot in a corner, which is seen where
/// the system takes the colours away too.
@visibleForTesting
void paintMark(
  Canvas canvas,
  Size size,
  Brightness bar, {
  required bool marked,
}) {
  final look = bar == Brightness.dark ? darkLook : lightLook;
  final house = Path()
    ..moveTo(0, -228)
    ..lineTo(64, -134)
    ..lineTo(-64, -134)
    ..close();
  final roofs = Paint()..color = look.accent;
  canvas
    ..saveLayer(Offset.zero & size, Paint())
    ..scale(size.width / 512, size.height / 512)
    ..save()
    ..translate(256, 256)
    ..drawCircle(Offset.zero, 92, Paint()..color = look.warning);
  for (var each = 0; each < 6; each++) {
    canvas
      ..drawPath(house, roofs)
      ..rotate(math.pi / 3);
  }
  canvas.restore();
  if (marked) {
    const corner = Offset(392, 392);
    canvas
      ..drawCircle(corner, 150, Paint()..blendMode = BlendMode.clear)
      ..drawCircle(corner, 112, Paint()..color = look.warning);
  }
  canvas.restore();
}
