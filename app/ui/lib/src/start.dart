import 'core/core.dart';

/// What the app is told to do as it starts.
///
/// `bohio-app [--screen] [--node ID] ADDRESS`: opens a terminal of the machine at ADDRESS, or its screen.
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
