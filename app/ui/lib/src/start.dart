import 'package:flutter/widgets.dart';

import 'core/core.dart';

/// The addresses that other apps ask the system to open, such as `ssh://host` in a page.
///
/// Anybody can make such a link, so it is shown to the person and nothing is opened by it.
class SystemLinks extends ChangeNotifier with WidgetsBindingObserver {
  /// Listens from now on. It has to come before the app's own widgets, which would take a link for one of their pages.
  SystemLinks() {
    final binding = WidgetsBinding.instance..addObserver(this);
    _take(Uri.tryParse(binding.platformDispatcher.defaultRouteName));
  }

  static const _schemes = {'ssh', 'vnc', 'rdp', 'telnet'};

  /// The last one that nobody took yet.
  String? take() {
    final link = _link;
    _link = null;
    return link;
  }

  String? _link;

  bool _take(Uri? link) {
    if (link == null || !_schemes.contains(link.scheme)) return false;
    _link = '$link';
    notifyListeners();
    return true;
  }

  @override
  Future<bool> didPushRouteInformation(RouteInformation routeInformation) =>
      Future.value(_take(routeInformation.uri));

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }
}

/// What the app is told to do as it starts.
///
/// `bohio-app [--config FILE] [--screen] [--node ID] ADDRESS`: opens a terminal of the machine at ADDRESS, or its screen.
Open? requestOf(List<String> arguments) {
  String? address, node;
  var screen = false;
  final given = arguments.iterator;
  while (given.moveNext()) {
    switch (given.current) {
      case '--screen':
        screen = true;
      case '--node':
        if (!given.moveNext()) return null;
        node = given.current;
      case '--config':
        if (!given.moveNext()) return null;
      // The systems have words of their own for a program they start.
      case final option when option.startsWith('-'):
        break;
      case final word:
        address ??= word;
    }
  }
  if (address == null) return null;
  return Open(
    address: address,
    node: node,
    surface: screen ? const OpenSurfaceDesktop() : const OpenSurfaceTerminal(),
  );
}

/// The `bohio-app.cfg` that `--config` names; null without one.
String? configOf(List<String> arguments) {
  final at = arguments.indexOf('--config') + 1;
  return at > 0 && at < arguments.length ? arguments[at] : null;
}
