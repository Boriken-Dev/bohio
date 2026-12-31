import 'open.g.dart';
import 'protocols.g.dart';

/// The protocols of machines without Bohío that the core opens. Any other address is one of a node.
class Spoken {
  Spoken(Iterable<ProtocolsProtocolsItem> protocols)
    : _by = {for (final each in protocols) each.scheme: each};

  final Map<String, ProtocolsProtocolsItem> _by;

  ProtocolsProtocolsItem? _of(String address) {
    final end = address.indexOf('://');
    return end < 0 ? null : _by[address.substring(0, end).trim().toLowerCase()];
  }

  /// Whether [address] is one of a node, and not of a machine this app reaches by itself.
  bool isNode(String address) => _of(address) == null;

  /// Whether a machine at [address] has a screen and a terminal, of which one is opened: a node, or one that has both.
  bool hasBoth(String address) => switch (_of(address)) {
    null => true,
    final protocol => _shows(protocol) && (protocol.terminal ?? false),
  };

  /// Whether a machine at [address] gives a terminal: all but one that shows only a screen.
  bool hasTerminal(String address) => switch (_of(address)) {
    null => true,
    final protocol => !_shows(protocol) || (protocol.terminal ?? false),
  };

  static bool _shows(ProtocolsProtocolsItem protocol) =>
      protocol.screen ?? false;

  /// Whether all that crosses to [address] can be read on the way.
  bool isInTheClear(String address) => _of(address)?.inTheClear ?? false;

  /// What to open at [address]: [chosen] where there is a choice, else what its protocol has.
  OpenSurface surfaceOf(String address, OpenSurface chosen) =>
      switch (_of(address)) {
        null => chosen,
        _ when hasBoth(address) => chosen,
        final protocol
            when _shows(protocol) == (chosen is OpenSurfaceDesktop) =>
          chosen,
        final protocol => _usual(protocol),
      };

  /// What a machine at [address] shows when nothing else is said.
  OpenSurface usualOf(String address) => switch (_of(address)) {
    null => const OpenSurfaceTerminal(),
    final protocol => _usual(protocol),
  };

  static OpenSurface _usual(ProtocolsProtocolsItem protocol) => _shows(protocol)
      ? const OpenSurfaceDesktop()
      : const OpenSurfaceTerminal();
}
