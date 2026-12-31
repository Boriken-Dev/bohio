import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'keysyms.dart';

/// The keyboard a phone draws on its own screen, for a `DesktopView`: [raise] brings it up once the view has the focus.
class DesktopKeyboard extends ChangeNotifier {
  /// Whether it is asked for. It is away while something else has the focus, and comes back with it.
  bool get shown => _shown;
  bool _shown = false;

  /// Brings it up, also when the person put it away in a way that is not told.
  void raise() {
    _shown = true;
    notifyListeners();
  }

  void hide() {
    if (!_shown) return;
    _shown = false;
    notifyListeners();
  }
}

/// Turns what is typed on that keyboard, which edits a text, into keys that are pressed and let go.
class DesktopTyping with TextInputClient {
  DesktopTyping(this.keyboard, this.press);

  final DesktopKeyboard keyboard;

  /// Presses the key of this keysym and lets it go.
  final void Function(int keysym) press;

  static const _return = 0xff0d;
  static const _backspace = 0xff08;

  /// What the keyboard is told stands there, so that it has something to take away.
  static const _filler = TextEditingValue(
    text: '        ',
    selection: TextSelection.collapsed(offset: 8),
  );

  /// How long the text may get before it is begun anew.
  static const _long = 200;

  TextInputConnection? _connection;
  TextEditingValue _value = _filler;

  void attach(int view) {
    if (_connection case final connection? when connection.attached) {
      connection.show();
      return;
    }
    _value = _filler;
    _connection =
        TextInput.attach(
            this,
            TextInputConfiguration(
              viewId: view,
              // The one kind for which keyboards neither suggest nor hold back a word until it is whole.
              inputType: TextInputType.visiblePassword,
              inputAction: TextInputAction.send,
              autocorrect: false,
              enableSuggestions: false,
              enableIMEPersonalizedLearning: false,
            ),
          )
          ..setEditingState(_value)
          ..show();
  }

  void detach() {
    _connection?.close();
    _connection = null;
  }

  @override
  void updateEditingValue(TextEditingValue value) {
    // A character that is still being put together is typed once it is whole.
    if (value.isComposingRangeValid && !value.composing.isCollapsed) return;
    final before = _value.text;
    final after = value.text;
    var same = 0;
    while (same < before.length &&
        same < after.length &&
        before.codeUnitAt(same) == after.codeUnitAt(same)) {
      same++;
    }
    // Half of a character is none.
    if (same > 0 && (before.codeUnitAt(same - 1) & 0xfc00) == 0xd800) same--;
    _value = value;
    for (final _ in before.substring(same).runes) {
      press(_backspace);
    }
    for (final point in after.substring(same).runes) {
      final keysym = point == 0x0a ? _return : keysymOfCharacter(point);
      if (keysym != null) press(keysym);
    }
    if (after.length < 2 || after.length > _long) {
      _value = _filler;
      _connection?.setEditingState(_value);
    }
  }

  @override
  void performAction(TextInputAction action) => press(_return);

  // The person put it away.
  @override
  void connectionClosed() {
    _connection?.connectionClosedReceived();
    _connection = null;
    keyboard.hide();
  }

  @override
  TextEditingValue get currentTextEditingValue => _value;

  @override
  AutofillScope? get currentAutofillScope => null;

  @override
  void performPrivateCommand(String action, Map<String, dynamic> data) {}

  @override
  void updateFloatingCursor(RawFloatingCursorPoint point) {}

  @override
  void showAutocorrectionPromptRect(int start, int end) {}
}
