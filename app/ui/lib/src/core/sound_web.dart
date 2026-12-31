import 'dart:js_interop';
import 'dart:typed_data';

import 'package:web/web.dart' as web;

import 'sound_out.dart';
import 'sound_pace.dart';

/// Plays with the Web Audio API, one context, each session's buffers one after another.
///
/// A browser plays nothing until a press or a key, so the context is made in that press. What arrives while it is not
/// running is left out: it would be late by the time the browser allows it.
final class WebSound implements SoundOut {
  WebSound() {
    final pressed = _pressed.toJS;
    web.window.addEventListener('pointerdown', pressed);
    web.window.addEventListener('keydown', pressed);
  }

  web.AudioContext? _context;
  var _asked = false;
  final _wanted = <int>{};
  final _runs = <int, _Run>{};

  void _pressed(web.Event _) {
    if (_asked || _wanted.isNotEmpty) _resume();
  }

  web.AudioContext _open() {
    final current = _context;
    if (current == null || current.state == 'closed') {
      return _context = web.AudioContext();
    }
    return current;
  }

  void _resume() {
    final context = _open();
    if (context.state == 'running') return;
    _dropLate();
    context.resume().toDart.ignore();
  }

  void _dropLate() {
    for (final run in _runs.values) {
      for (final queued in run.queued) {
        queued.end();
      }
      run.queued.clear();
      run.pace.reset();
    }
  }

  @override
  void ask() {
    _asked = true;
    _resume();
  }

  @override
  void begin(int session) {
    _wanted.add(session);
    _runs.putIfAbsent(session, _Run.new);
  }

  @override
  void play(int session, int rate, int channels, Uint8List samples) {
    final context = _context;
    final run = _runs[session];
    if (context == null || context.state != 'running' || run == null) {
      run?.pace.reset();
      return;
    }
    final frame = channels * 2;
    if (rate <= 0 || channels <= 0 || frame <= 0) return;
    final frames = samples.length ~/ frame;
    if (frames == 0) return;
    final when = run.pace.place(context.currentTime, frames / rate);
    if (when.dropped) {
      for (final queued in run.queued) {
        queued.end();
      }
      run.queued.clear();
    }
    final buffer = context.createBuffer(channels, frames, rate);
    for (var channel = 0; channel < channels; channel++) {
      final out = buffer.getChannelData(channel).toDart;
      var at = channel * 2;
      for (var i = 0; i < frames; i++) {
        final value = samples[at] | (samples[at + 1] << 8);
        out[i] = (value >= 0x8000 ? value - 0x10000 : value) / 32768.0;
        at += frame;
      }
    }
    final source = context.createBufferSource();
    source.buffer = buffer;
    source.playbackRate.value = when.rate;
    source.connect(context.destination);
    source.start(when.start);
    run.queued.add(_Queued(source, when.start + (frames / rate) / when.rate));
    final now = context.currentTime;
    run.queued.removeWhere((queued) => queued.ends <= now);
  }

  @override
  void stop(int session) {
    _wanted.remove(session);
    final run = _runs.remove(session);
    if (run == null) return;
    for (final queued in run.queued) {
      queued.end();
    }
  }

  @override
  void stopAll() {
    final ids = _wanted.toList();
    for (final id in ids) {
      stop(id);
    }
  }
}

final class _Run {
  final pace = SoundPace();
  final queued = <_Queued>[];
}

final class _Queued {
  _Queued(this.source, this.ends);

  final web.AudioBufferSourceNode source;

  /// When it has finished, on the context's clock.
  final double ends;

  /// Ends it. A source that has already ended refuses another stop.
  void end() {
    try {
      source.stop();
    } on Object {
      // Already ended.
    }
  }
}
