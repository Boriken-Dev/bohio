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

  /// Whether all that crosses to [address] can be read on the way.
  bool isInTheClear(String address) => _of(address)?.inTheClear ?? false;

  /// What to open at [address]: what its protocol has, or [chosen] of a node.
  OpenSurface surfaceOf(String address, OpenSurface chosen) =>
      switch (_of(address)) {
        null => chosen,
        final protocol =>
          (protocol.screen ?? false) == (chosen is OpenSurfaceDesktop)
              ? chosen
              : protocol.screen ?? false
              ? const OpenSurfaceDesktop()
              : const OpenSurfaceTerminal(),
      };
}
