import 'package:caney/caney.dart' show ShellNotices;
import 'package:flutter/widgets.dart';

import 'core/core.dart';
import 'screens/record_actions.dart';
import 'sessions/sessions.dart';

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

/// Opens what the app is told to open as it starts; false when that is nothing. What is refused is told in [notices].
///
/// `bohio-app [--config FILE] --id ID`: the kept connection ID.
///
/// `bohio-app [--config FILE] [--screen] [--node ID] ADDRESS`: a terminal of the machine at ADDRESS, or its screen.
Future<bool> openAsked(
  Sessions sessions,
  List<String> arguments, {
  ShellNotices? notices,
}) async {
  if (keptOf(arguments) case final id?) {
    // It may have been kept since the shelf was read.
    await sessions.shelf.look();
    return switch (sessions.shelf[id]) {
      final Connection connection => tryFor(
        notices,
        () => sessions.openKept(connection),
      ),
      _ => false,
    };
  }
  final request = requestOf(arguments);
  if (request == null) return false;
  sessions.open(request);
  return true;
}

/// The address the arguments name, and how it is opened; null without one.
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
      case '--config' || '--id':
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

/// The id of the kept connection that `--id` names; null without one.
String? keptOf(List<String> arguments) => _after('--id', arguments);

/// The `bohio-app.cfg` that `--config` names; null without one.
String? configOf(List<String> arguments) => _after('--config', arguments);

String? _after(String option, List<String> arguments) {
  final at = arguments.indexOf(option) + 1;
  return at > 0 && at < arguments.length ? arguments[at] : null;
}
