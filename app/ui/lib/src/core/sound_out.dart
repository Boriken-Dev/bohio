import 'dart:typed_data';

/// Plays a session's sound. A page has one that uses the browser; tests have one that keeps nothing.
abstract interface class SoundOut {
  /// Makes or resumes playback. Called from a press or a key, before anything is awaited.
  void ask();

  /// [session] is being played, so a later press or key may resume it.
  void begin(int session);

  /// Plays [samples]: signed, 16 bits, the low byte first, [channels] taking turns, [rate] frames a second.
  void play(int session, int rate, int channels, Uint8List samples);

  /// Stops [session] and drops what it had scheduled.
  void stop(int session);

  /// Stops every session.
  void stopAll();
}

/// Plays nothing.
final class Quiet implements SoundOut {
  const Quiet();

  @override
  void ask() {}

  @override
  void begin(int session) {}

  @override
  void play(int session, int rate, int channels, Uint8List samples) {}

  @override
  void stop(int session) {}

  @override
  void stopAll() {}
}
