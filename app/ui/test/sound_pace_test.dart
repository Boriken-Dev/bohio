import 'package:bohio_app/src/core/sound_pace.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('the first buffer starts a tenth of a second ahead', () {
    final pace = SoundPace();
    final when = pace.place(10, 0.02);
    expect(when.start, 10.1);
    expect(when.rate, 1);
    expect(when.dropped, isFalse);
  });

  test('the next buffer follows, and the rate stays within half a percent', () {
    final pace = SoundPace();
    pace.place(0, 0.1);
    final early = pace.place(0, 0.1);
    expect(early.start, 0.2);
    expect(early.rate, 1.005);
    expect(early.dropped, isFalse);

    final caught = SoundPace();
    caught.place(0, 0.1);
    final slow = caught.place(0.2, 0.1);
    expect(slow.start, 0.2);
    expect(slow.rate, 0.995);
  });

  test('a dry stretch starts a tenth of a second ahead again', () {
    final pace = SoundPace();
    pace.place(0, 0.02);
    final when = pace.place(20, 0.02);
    expect(when.start, 20.1);
    expect(when.rate, 1);
    expect(when.dropped, isFalse);
  });

  test('more than three tenths of a second of wait is left out', () {
    final pace = SoundPace();
    pace.place(0, 1);
    final when = pace.place(0, 0.05);
    expect(when.dropped, isTrue);
    expect(when.start, 0.1);
    expect(when.rate, 1);
  });
}
