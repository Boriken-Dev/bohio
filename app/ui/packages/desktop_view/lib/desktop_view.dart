/// A view of another machine's screen: its picture, and what the person's keyboard and pointer do there.
///
/// It knows no protocol. A [DesktopPicture] is given the parts that changed, and a [DesktopView] tells what was pressed in
/// X11 keysyms and in one mask of buttons.
library;

export 'src/keyboard.dart' show DesktopKeyboard;
export 'src/keysyms.dart' show keysymOf;
export 'src/picture.dart' show DesktopPicture, DesktopPointer;
export 'src/pointer.dart' show DesktopButtons;
export 'src/view.dart' show DesktopFit, DesktopView;
