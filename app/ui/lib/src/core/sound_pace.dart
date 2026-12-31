/// When one buffer is played: [start] on the context's clock, at [rate], and
/// whether what was already scheduled is left out.
class PlayWhen {
  const PlayWhen(this.start, this.rate, {required this.dropped});

  /// Seconds on the context's clock.
  final double start;

  /// How fast it plays. 1 is the rate the samples were made at.
  final double rate;

  /// The wait had grown past what is kept, so what was scheduled is left out.
  final bool dropped;
}

/// Where the next buffer of one session starts, so the wait stays near a tenth of a second.
///
/// The first buffer, and the one after a dry stretch, starts a tenth of a second ahead. More than about three tenths of
/// a second of wait is left out and it starts there again. The rate moves by half a percent at most, toward that tenth.
class SoundPace {
  static const lead = 0.1;
  static const most = 0.3;
  static const stretch = 0.005;

  double? _next;

  /// Forgets where the next buffer would have started.
  void reset() => _next = null;

  /// Where [seconds] of sound plays, [now] being the context's clock.
  PlayWhen place(double now, double seconds) {
    var start = _next;
    var dropped = false;
    if (start == null || start < now) {
      start = now + lead;
    } else if (start - now > most) {
      start = now + lead;
      dropped = true;
    }
    final wait = start - now;
    final off = ((wait - lead) / lead).clamp(-1.0, 1.0);
    final rate = 1.0 + off * stretch;
    _next = start + seconds / rate;
    return PlayWhen(start, rate, dropped: dropped);
  }
}
