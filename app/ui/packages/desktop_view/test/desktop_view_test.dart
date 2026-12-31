import 'package:desktop_view/desktop_view.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

Uint8List filled(int width, int height, List<int> bgra) => Uint8List.fromList([
  for (var each = 0; each < width * height; each++) ...bgra,
]);

const blue = [255, 0, 0, 255];
const red = [0, 0, 255, 255];

Future<DesktopPicture> screen(
  WidgetTester tester,
  int width,
  int height,
) async {
  final picture = DesktopPicture();
  addTearDown(picture.dispose);
  await tester.runAsync(
    () => picture.change(
      width: width,
      height: height,
      area: Rect.fromLTWH(0, 0, width.toDouble(), height.toDouble()),
      bgra: filled(width, height, blue),
    ),
  );
  return picture;
}

Widget shown(Widget view) =>
    Directionality(textDirection: TextDirection.ltr, child: view);

void main() {
  testWidgets('a part that changed goes in its place', (tester) async {
    final picture = await screen(tester, 4, 2);
    await tester.runAsync(() async {
      await picture.change(
        width: 4,
        height: 2,
        area: const Rect.fromLTWH(2, 1, 2, 1),
        bgra: filled(2, 1, red),
      );
      final bytes = (await picture.image!.toByteData())!;
      List<int> at(int x, int y) => [
        for (var each = 0; each < 4; each++)
          bytes.getUint8((y * 4 + x) * 4 + each),
      ];
      expect(at(0, 0), [0, 0, 255, 255]);
      expect(at(1, 1), [0, 0, 255, 255]);
      expect(at(2, 1), [255, 0, 0, 255]);
      expect(at(3, 1), [255, 0, 0, 255]);
      await expectLater(
        picture.change(
          width: 8,
          height: 2,
          area: const Rect.fromLTWH(0, 0, 1, 1),
          bgra: filled(1, 1, red),
        ),
        throwsStateError,
      );
    });
  });

  testWidgets("the machine's own pointer is drawn where the mouse is", (
    tester,
  ) async {
    final picture = await screen(tester, 400, 100);
    final pointer = DesktopPointer();
    addTearDown(pointer.dispose);
    final whole = GlobalKey();
    await tester.pumpWidget(
      shown(
        RepaintBoundary(
          key: whole,
          child: DesktopView(
            picture: picture,
            pointer: pointer,
            onPointer: (_, _, _) {},
          ),
        ),
      ),
    );
    MouseCursor cursor() =>
        RendererBinding.instance.mouseTracker.debugDeviceActiveCursor(1)!;
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: const Offset(100, 300));
    await tester.pump();
    expect(cursor(), SystemMouseCursors.basic);

    Future<List<int>> at(int x, int y) async {
      final boundary =
          whole.currentContext!.findRenderObject()! as RenderRepaintBoundary;
      return (await tester.runAsync(() async {
        final image = await boundary.toImage();
        final bytes = (await image.toByteData())!;
        image.dispose();
        return [
          for (var each = 0; each < 3; each++)
            bytes.getUint8((y * 800 + x) * 4 + each),
        ];
      }))!;
    }

    // Four by four pixels of red, twice as large in the view, that point with their middle.
    await tester.runAsync(
      () => pointer.show(
        width: 4,
        height: 4,
        hot: const Offset(2, 2),
        rgba: filled(4, 4, [255, 0, 0, 255]),
      ),
    );
    await tester.pump();
    expect(cursor(), SystemMouseCursors.none);
    expect(await at(98, 298), [255, 0, 0]);
    expect(await at(102, 302), [255, 0, 0]);
    expect(await at(110, 300), [0, 0, 255]);
    await mouse.moveTo(const Offset(110, 300));
    await tester.pump();
    expect(await at(98, 298), [0, 0, 255]);
    expect(await at(110, 300), [255, 0, 0]);

    await tester.runAsync(
      () => pointer.show(
        width: 0,
        height: 0,
        hot: Offset.zero,
        rgba: Uint8List(0),
      ),
    );
    await tester.pump();
    expect(cursor(), SystemMouseCursors.none, reason: 'it is hidden there');
    expect(await at(110, 300), [0, 0, 255]);
  });

  testWidgets('the room is told at first and when it is another', (
    tester,
  ) async {
    final picture = await screen(tester, 4, 2);
    final rooms = <(int, int)>[];
    Widget sized(double width, {bool told = true}) => shown(
      MediaQuery(
        data: const MediaQueryData(devicePixelRatio: 1.5),
        child: Center(
          child: SizedBox(
            width: width,
            height: 100,
            child: DesktopView(
              picture: picture,
              onRoom: told
                  ? (width, height) => rooms.add((width, height))
                  : null,
            ),
          ),
        ),
      ),
    );
    await tester.pumpWidget(sized(200, told: false));
    await tester.pumpWidget(sized(200));
    await tester.pumpWidget(sized(200));
    await tester.pumpWidget(sized(300));
    expect(rooms, [(300, 150), (450, 150)]);
  });

  testWidgets(
    'the pointer is told in the pixels of the picture, with every button',
    (tester) async {
      final told = <(int, int, int)>[];
      final picture = await screen(tester, 400, 100);
      // The view is 800 by 600: the picture is twice its size, 200 from the top.
      await tester.pumpWidget(
        shown(
          DesktopView(
            picture: picture,
            onPointer: (x, y, buttons) => told.add((x, y, buttons)),
          ),
        ),
      );
      for (final (button, bit) in [
        (kPrimaryButton, DesktopButtons.left),
        (kSecondaryButton, DesktopButtons.right),
        (kMiddleMouseButton, DesktopButtons.middle),
        (kBackMouseButton, DesktopButtons.back),
        (kForwardMouseButton, DesktopButtons.forward),
      ]) {
        told.clear();
        final press = await tester.startGesture(
          const Offset(400, 300),
          kind: PointerDeviceKind.mouse,
          buttons: button,
        );
        await press.moveTo(const Offset(100, 10));
        await press.up();
        // Above the picture is its first row.
        expect(told, [(200, 50, bit), (50, 0, bit), (50, 0, 0)]);
      }
    },
  );

  testWidgets('a wheel turns by notches, on Linux too', (tester) async {
    final told = <int>[];
    final picture = await screen(tester, 800, 600);
    await tester.pumpWidget(
      shown(
        DesktopView(
          picture: picture,
          onPointer: (_, _, buttons) => told.add(buttons),
        ),
      ),
    );
    final mouse = TestPointer(1, PointerDeviceKind.mouse)
      ..hover(const Offset(5, 5));
    for (final delta in const [
      Offset(0, 100),
      Offset(0, -53),
      Offset(0, 300),
      Offset(100, 0),
      Offset(0, 20),
      Offset(0, 35),
    ]) {
      await tester.sendEventToBinding(mouse.scroll(delta));
    }
    const down = DesktopButtons.wheelDown;
    expect(told.where((buttons) => buttons != 0), [
      down,
      DesktopButtons.wheelUp,
      ...[down, down, down],
      DesktopButtons.wheelRight,
      down,
    ]);
  });

  testWidgets('every corner of a picture larger than the view is reached', (
    tester,
  ) async {
    final told = <(int, int)>[];
    final picture = await screen(tester, 3000, 2000);
    await tester.pumpWidget(
      shown(
        DesktopView(
          picture: picture,
          fit: DesktopFit.pixels,
          onPointer: (x, y, _) => told.add((x, y)),
        ),
      ),
    );
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    await mouse.moveTo(const Offset(1, 1));
    await mouse.moveTo(Offset.zero);
    expect(told.last, (0, 0));
    await mouse.moveTo(const Offset(799.99, 599.99));
    expect(told.last, (2999, 1999));
  });

  testWidgets('a button is let go when the view goes away', (tester) async {
    final told = <(int, int, int)>[];
    final picture = await screen(tester, 800, 600);
    await tester.pumpWidget(
      shown(
        DesktopView(
          picture: picture,
          onPointer: (x, y, buttons) => told.add((x, y, buttons)),
        ),
      ),
    );
    await tester.startGesture(
      const Offset(7, 9),
      kind: PointerDeviceKind.mouse,
    );
    await tester.pumpWidget(const SizedBox());
    expect(told, [(7, 9, DesktopButtons.left), (7, 9, 0)]);
  });

  group('keys', () {
    late List<(int, bool)> told;
    Future<void> show(
      WidgetTester tester, {
      bool Function(KeyEvent)? leaves,
      FocusNode? focus,
      DesktopKeyboard? keyboard,
    }) async {
      told = [];
      final picture = await screen(tester, 8, 6);
      await tester.pumpWidget(
        shown(
          DesktopView(
            picture: picture,
            autofocus: true,
            focusNode: focus,
            leaves: leaves,
            keyboard: keyboard,
            onKey: (keysym, _, down) => told.add((keysym, down)),
          ),
        ),
      );
      await tester.pump();
    }

    testWidgets('a key is let go as what it was pressed as', (tester) async {
      await show(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyR, character: 'R');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyR);
      expect(told, [
        (0xffe1, true),
        (0x52, true),
        (0xffe1, false),
        (0x52, false),
      ]);
    });

    testWidgets('a chord names its key, whatever character comes with it', (
      tester,
    ) async {
      await show(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyC, character: '\x03');
      expect(told.last, (0x63, true));
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyC);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    });

    testWidgets('characters past Latin-1 and named keys have their keysyms', (
      tester,
    ) async {
      await show(tester);
      for (final (key, character, keysym) in [
        (LogicalKeyboardKey.keyE, '€', 0x010020ac),
        (LogicalKeyboardKey.keyA, 'Ā', 0x01000100),
        (LogicalKeyboardKey.keyN, 'ñ', 0xf1),
        (LogicalKeyboardKey.enter, '\r', 0xff0d),
        (LogicalKeyboardKey.f12, null, 0xffc9),
        (LogicalKeyboardKey.arrowLeft, null, 0xff51),
        (LogicalKeyboardKey.numpad7, '7', 0xffb7),
      ]) {
        await tester.sendKeyDownEvent(key, character: character);
        expect(told.last, (keysym, true));
        await tester.sendKeyUpEvent(key);
        expect(told.last, (keysym, false));
      }
    });

    testWidgets('a character typed with AltGr is no chord', (tester) async {
      await show(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.altRight);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyQ, character: '@');
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyQ);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.altRight);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      expect(told, [
        (0xffe3, true),
        (0xffea, true),
        (0xffe3, false),
        (0xffea, false),
        (0x40, true),
        (0x40, false),
      ]);
    });

    testWidgets('nothing stays down when the person goes elsewhere', (
      tester,
    ) async {
      final focus = FocusNode();
      addTearDown(focus.dispose);
      await show(tester, focus: focus);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      expect(told, [(0xffe9, true), (0xffe9, false)]);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      // Its key-up, when it does come, is of a key that is not down.
      await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
      expect(told, hasLength(2));

      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyA, character: 'a');
      focus.unfocus();
      await tester.pump();
      expect(told.skip(2), [(0x61, true), (0x61, false)]);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
    });

    testWidgets('what a phone\'s keyboard types is pressed and let go', (
      tester,
    ) async {
      final keyboard = DesktopKeyboard();
      addTearDown(keyboard.dispose);
      final focus = FocusNode();
      addTearDown(focus.dispose);
      await show(tester, focus: focus, keyboard: keyboard);
      expect(tester.testTextInput.isVisible, isFalse);
      keyboard.raise();
      expect(tester.testTextInput.isVisible, isTrue);

      void type(String text, [TextRange composing = TextRange.empty]) =>
          tester.testTextInput.updateEditingValue(
            TextEditingValue(text: text, composing: composing),
          );
      final empty = tester.testTextInput.editingState!['text'] as String;
      List<int> pressed() {
        final keys = [
          for (final (keysym, down) in told)
            if (down) keysym,
        ];
        expect(told.length, keys.length * 2);
        told.clear();
        return keys;
      }

      type('${empty}aé');
      expect(pressed(), [0x61, 0xe9]);
      type('${empty}a');
      expect(pressed(), [0xff08]);
      // Put together from several keys, it is typed once.
      type(
        '${empty}ak',
        TextRange(start: empty.length + 1, end: empty.length + 2),
      );
      expect(pressed(), isEmpty);
      type('${empty}aか');
      expect(pressed(), [0x0100304b]);
      await tester.testTextInput.receiveAction(TextInputAction.send);
      expect(pressed(), [0xff0d]);
      // There is always something left to take away.
      type('');
      expect(pressed(), everyElement(0xff08));
      expect(tester.testTextInput.editingState!['text'], empty);

      focus.unfocus();
      await tester.pump();
      expect(tester.testTextInput.isVisible, isFalse);
      focus.requestFocus();
      await tester.pump();
      expect(tester.testTextInput.isVisible, isTrue);
      tester.testTextInput.closeConnection();
      expect(keyboard.shown, isFalse);
    });

    testWidgets("the app's own keys are left to it", (tester) async {
      await show(
        tester,
        leaves: (event) => event.logicalKey == LogicalKeyboardKey.f11,
      );
      expect(await tester.sendKeyEvent(LogicalKeyboardKey.f11), isFalse);
      expect(await tester.sendKeyEvent(LogicalKeyboardKey.f10), isTrue);
      expect(told, [(0xffc7, true), (0xffc7, false)]);
    });
  });
}
