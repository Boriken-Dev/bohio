import 'dart:math';

/// An id no other record has: a random UUID, as the core makes them.
String newId() {
  final random = Random.secure();
  final bytes = List.generate(16, (_) => random.nextInt(256));
  bytes[6] = bytes[6] & 0x0f | 0x40;
  bytes[8] = bytes[8] & 0x3f | 0x80;
  final text = [
    for (final byte in bytes) byte.toRadixString(16).padLeft(2, '0'),
  ].join();
  return [
    for (final (from, to) in const [
      (0, 8),
      (8, 12),
      (12, 16),
      (16, 20),
      (20, 32),
    ])
      text.substring(from, to),
  ].join('-');
}
