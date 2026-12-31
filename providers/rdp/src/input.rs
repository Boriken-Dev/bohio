//! What a person does at the desktop, as the fast-path input of RDP (MS-RDPBCGR 2.2.8.1.2).
//!
//! A key goes by its scan code (PC, set 1), so the far side's own keyboard layout says what it types. A keysym names the
//! key as the US layout has it, and a character no key there makes goes as itself; with a command held it goes by the
//! scan code beside it, so Ctrl+C is that on a Greek keyboard too.

use std::collections::{BTreeMap, BTreeSet};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::InputModel;
use bohio_api::vocab::input;
use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags};
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::input::mouse_x::PointerXFlags;
use ironrdp_pdu::input::{MousePdu, MouseXPdu};

use crate::refuse;
use crate::screen::DISPLAY;

/// How many clicks or notches one event makes, at most.
const MANY: u64 = 100;

/// The longest text one event types, in bytes.
const TEXT: usize = 64 * 1024;

/// How far one notch of a wheel turns.
const NOTCH: i16 = 120;

const PAUSE: u16 = 0xE11D;
const ENTER: u16 = 0x1C;
const TAB: u16 = 0x0F;
/// Control, Alt and the Windows key, on either side: with one of them held a key is a command and not a letter.
const COMMANDS: [u16; 6] = [0x1D, 0xE01D, 0x38, 0xE038, 0xE05B, 0xE05C];
const SHIFTS: [u16; 2] = [0x2A, 0x36];

/// The buttons, in the order of [`Hands::buttons`].
const BUTTONS: [&str; 5] = ["left", "middle", "right", "back", "forward"];

/// The keys that write a character, as the US layout has them: scan code, what it writes, what it writes with Shift.
const WRITES: [(u16, char, char); 48] = [
    (0x02, '1', '!'),
    (0x03, '2', '@'),
    (0x04, '3', '#'),
    (0x05, '4', '$'),
    (0x06, '5', '%'),
    (0x07, '6', '^'),
    (0x08, '7', '&'),
    (0x09, '8', '*'),
    (0x0A, '9', '('),
    (0x0B, '0', ')'),
    (0x0C, '-', '_'),
    (0x0D, '=', '+'),
    (0x10, 'q', 'Q'),
    (0x11, 'w', 'W'),
    (0x12, 'e', 'E'),
    (0x13, 'r', 'R'),
    (0x14, 't', 'T'),
    (0x15, 'y', 'Y'),
    (0x16, 'u', 'U'),
    (0x17, 'i', 'I'),
    (0x18, 'o', 'O'),
    (0x19, 'p', 'P'),
    (0x1A, '[', '{'),
    (0x1B, ']', '}'),
    (0x1E, 'a', 'A'),
    (0x1F, 's', 'S'),
    (0x20, 'd', 'D'),
    (0x21, 'f', 'F'),
    (0x22, 'g', 'G'),
    (0x23, 'h', 'H'),
    (0x24, 'j', 'J'),
    (0x25, 'k', 'K'),
    (0x26, 'l', 'L'),
    (0x27, ';', ':'),
    (0x28, '\'', '"'),
    (0x29, '`', '~'),
    (0x2B, '\\', '|'),
    (0x2C, 'z', 'Z'),
    (0x2D, 'x', 'X'),
    (0x2E, 'c', 'C'),
    (0x2F, 'v', 'V'),
    (0x30, 'b', 'B'),
    (0x31, 'n', 'N'),
    (0x32, 'm', 'M'),
    (0x33, ',', '<'),
    (0x34, '.', '>'),
    (0x35, '/', '?'),
    (0x39, ' ', ' '),
];

/// The keys that write nothing: keysym and scan code, `0xE000` added for an extended key.
const NAMED: [(u32, u16); 54] = [
    (0xFF08, 0x0E),   // BackSpace
    (0xFF09, TAB),    // Tab
    (0xFF0D, ENTER),  // Return
    (0xFF13, PAUSE),  // Pause
    (0xFF14, 0x46),   // Scroll_Lock
    (0xFF1B, 0x01),   // Escape
    (0xFF50, 0xE047), // Home
    (0xFF51, 0xE04B), // Left
    (0xFF52, 0xE048), // Up
    (0xFF53, 0xE04D), // Right
    (0xFF54, 0xE050), // Down
    (0xFF55, 0xE049), // Page Up
    (0xFF56, 0xE051), // Page Down
    (0xFF57, 0xE04F), // End
    (0xFF61, 0xE037), // Print
    (0xFF63, 0xE052), // Insert
    (0xFF67, 0xE05D), // Menu
    (0xFF7F, 0x45),   // Num_Lock
    (0xFF8D, 0xE01C), // Keypad Enter
    (0xFFAA, 0x37),   // Keypad *
    (0xFFAB, 0x4E),   // Keypad +
    (0xFFAD, 0x4A),   // Keypad -
    (0xFFAE, 0x53),   // Keypad .
    (0xFFAF, 0xE035), // Keypad /
    (0xFFB0, 0x52),   // Keypad 0 to 9
    (0xFFB1, 0x4F),
    (0xFFB2, 0x50),
    (0xFFB3, 0x51),
    (0xFFB4, 0x4B),
    (0xFFB5, 0x4C),
    (0xFFB6, 0x4D),
    (0xFFB7, 0x47),
    (0xFFB8, 0x48),
    (0xFFB9, 0x49),
    (0xFFE1, 0x2A),   // Shift_L
    (0xFFE2, 0x36),   // Shift_R
    (0xFFE3, 0x1D),   // Control_L
    (0xFFE4, 0xE01D), // Control_R
    (0xFFE5, 0x3A),   // Caps_Lock
    (0xFFE7, 0xE05B), // Meta_L
    (0xFFE8, 0xE05C), // Meta_R
    (0xFFE9, 0x38),   // Alt_L
    (0xFFEA, 0xE038), // Alt_R
    (0xFFEB, 0xE05B), // Super_L
    (0xFFEC, 0xE05C), // Super_R
    (0xFE03, 0xE038), // AltGr
    (0xFFFF, 0xE053), // Delete
    (0xFF95, 0x47),   // Keypad Home, Left, Up, Right, Down
    (0xFF96, 0x4B),
    (0xFF97, 0x48),
    (0xFF98, 0x4D),
    (0xFF99, 0x50),
    (0xFF9E, 0x52), // Keypad Insert
    (0xFF9F, 0x53), // Keypad Delete
];

/// F1 to F24.
const FUNCTIONS: [u16; 24] = [
    0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, 0x64, 0x65, 0x66, 0x67,
    0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x76,
];

/// How a key goes over the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stroke {
    /// By its place on the keyboard.
    Scan(u16),
    /// As the character it is.
    Character(char),
}

/// Where the pointer is, and everything that is held down.
#[derive(Debug, Default, Clone)]
pub(crate) struct Hands {
    at: (u16, u16),
    buttons: [bool; BUTTONS.len()],
    keys: BTreeSet<u16>,
    letters: BTreeSet<u16>,
    /// How each key that is down went, by what named it: what else is held may be another as it is let go.
    down: BTreeMap<KeyName, Stroke>,
}

/// What an event names a key by: its place, or else its keysym or its name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum KeyName {
    Place(u64),
    Sym(u64),
    Name(String),
}

impl KeyName {
    fn of(event: &InputModel) -> Option<Self> {
        let place = event.scan_code.map(Self::Place);
        let sym = || event.keysym.map(Self::Sym);
        place
            .or_else(sym)
            .or_else(|| event.key.clone().map(Self::Name))
    }
}

fn scan(code: u16, down: bool) -> Vec<FastPathInputEvent> {
    let mut flags = if down {
        KeyboardFlags::empty()
    } else {
        KeyboardFlags::RELEASE
    };
    // Pause is two keys in one: a prefixed Control and Num Lock.
    if code == PAUSE {
        return vec![
            FastPathInputEvent::KeyboardEvent(flags | KeyboardFlags::EXTENDED1, 0x1D),
            FastPathInputEvent::KeyboardEvent(flags, 0x45),
        ];
    }
    if code >= 0xE000 {
        flags |= KeyboardFlags::EXTENDED;
    }
    let low = code.to_le_bytes()[0];
    vec![FastPathInputEvent::KeyboardEvent(flags, low)]
}

fn unit(unit: u16, down: bool) -> FastPathInputEvent {
    let flags = if down {
        KeyboardFlags::empty()
    } else {
        KeyboardFlags::RELEASE
    };
    FastPathInputEvent::UnicodeKeyboardEvent(flags, unit)
}

/// The scan code a request names, when it is one a keyboard has.
fn named_scan(code: u64) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    let [low, high] = code.to_le_bytes();
    (low != 0 && matches!(high, 0 | 0xE0 | 0xE1)).then_some(if high == 0xE1 { PAUSE } else { code })
}

fn mouse(flags: PointerFlags, turn: i16, (x, y): (u16, u16)) -> FastPathInputEvent {
    FastPathInputEvent::MouseEvent(MousePdu {
        flags,
        number_of_wheel_rotation_units: turn,
        x_position: x,
        y_position: y,
    })
}

fn button(button: usize, down: bool, at: (u16, u16)) -> FastPathInputEvent {
    let pressed = |flags: PointerFlags| {
        let down = if down {
            PointerFlags::DOWN
        } else {
            PointerFlags::empty()
        };
        mouse(flags | down, 0, at)
    };
    // The two buttons of the side have a message of their own.
    let side = |flags: PointerXFlags| {
        let down = if down {
            PointerXFlags::DOWN
        } else {
            PointerXFlags::empty()
        };
        FastPathInputEvent::MouseEventEx(MouseXPdu {
            flags: flags | down,
            x_position: at.0,
            y_position: at.1,
        })
    };
    match button {
        0 => pressed(PointerFlags::LEFT_BUTTON),
        1 => pressed(PointerFlags::MIDDLE_BUTTON_OR_WHEEL),
        2 => pressed(PointerFlags::RIGHT_BUTTON),
        3 => side(PointerXFlags::BUTTON1),
        _ => side(PointerXFlags::BUTTON2),
    }
}

impl Hands {
    fn holds(&self, any: &[u16]) -> bool {
        any.iter().any(|code| self.keys.contains(code))
    }

    /// How the key with `keysym` goes, as things are held.
    fn stroke(&self, keysym: u32) -> Option<Stroke> {
        if let Some((_, code)) = NAMED.iter().find(|(sym, _)| *sym == keysym) {
            return Some(Stroke::Scan(*code));
        }
        if let Some(function) = keysym.checked_sub(0xFFBE)
            && let Some(code) = FUNCTIONS.get(usize::try_from(function).ok()?)
        {
            return Some(Stroke::Scan(*code));
        }
        let letter = xkeysym::Keysym::new(keysym)
            .key_char()
            .filter(|c| !c.is_control())?;
        let held = self.holds(&COMMANDS);
        for (code, plain, shifted) in WRITES {
            // With Shift or a command held a shifted character means its key; alone it is the character.
            if letter == plain || (letter == shifted && (held || self.holds(&SHIFTS))) {
                return Some(Stroke::Scan(code));
            }
        }
        Some(Stroke::Character(letter))
    }

    /// How the key of `event` goes as it is pressed.
    fn pressed_as(&self, event: &InputModel) -> Option<Stroke> {
        let place = event.scan_code.and_then(named_scan).map(Stroke::Scan);
        let keysym = match (event.keysym, event.key.as_deref()) {
            (Some(keysym), _) => u32::try_from(keysym).ok(),
            (None, Some(name)) if place.is_none() => bohio_x11::keysym_of(name),
            (None, _) => None,
        };
        match keysym.and_then(|keysym| self.stroke(keysym)) {
            Some(Stroke::Character(_)) if self.holds(&COMMANDS) && place.is_some() => place,
            named => named.or(place),
        }
    }

    fn key(&mut self, stroke: Stroke, down: bool, out: &mut Vec<FastPathInputEvent>) {
        match stroke {
            Stroke::Scan(code) => {
                if down {
                    self.keys.insert(code);
                } else {
                    self.keys.remove(&code);
                }
                out.extend(scan(code, down));
            }
            Stroke::Character(character) => {
                for each in character.encode_utf16(&mut [0; 2]) {
                    if down {
                        self.letters.insert(*each);
                    } else {
                        self.letters.remove(each);
                    }
                    out.push(unit(*each, down));
                }
            }
        }
    }

    fn click(&mut self, stroke: Stroke, out: &mut Vec<FastPathInputEvent>) {
        self.key(stroke, true, out);
        self.key(stroke, false, out);
    }

    /// Moves the pointer to where `event` has it, on a desktop of `size`. Answers whether that is elsewhere.
    fn point(&mut self, event: &InputModel, size: (usize, usize)) -> bool {
        let on = |at: Option<i64>, before: u16, room: usize| {
            at.map_or(before, |at| {
                let last = i64::try_from(room.saturating_sub(1)).unwrap_or(0);
                u16::try_from(at.clamp(0, last)).unwrap_or(u16::MAX)
            })
        };
        let to = (
            on(event.x, self.at.0, size.0),
            on(event.y, self.at.1, size.1),
        );
        std::mem::replace(&mut self.at, to) != to
    }

    fn press(&mut self, which: usize, down: bool, out: &mut Vec<FastPathInputEvent>) {
        self.buttons[which] = down;
        out.push(button(which, down, self.at));
    }

    /// Adds to `out` what `event` is on the wire, on a desktop of `size`.
    pub(crate) fn apply(
        &mut self,
        event: &InputModel,
        size: (usize, usize),
        out: &mut Vec<FastPathInputEvent>,
    ) -> Result<(), ProviderError> {
        if let Some(display) = event.display.as_deref().filter(|name| *name != DISPLAY) {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_NOT_FOUND,
                &format!("there is no display {display}"),
            ));
        }
        let action = event.action.as_deref().unwrap_or("click");
        if !["press", "release", "click"].contains(&action) {
            return Err(refuse("an action is press, release or click"));
        }
        let moved = self.point(event, size);
        // The pointer is brought where it acts before it acts there.
        if moved || event.kind == input::MOVE {
            out.push(mouse(PointerFlags::MOVE, 0, self.at));
        }
        match event.kind.as_str() {
            input::MOVE => {}
            input::BUTTON => {
                let name = event.button.as_deref().unwrap_or("left");
                let which = BUTTONS
                    .iter()
                    .position(|each| *each == name)
                    .ok_or_else(|| ProviderError::unsupported("RDP has no such button"))?;
                match action {
                    "press" => self.press(which, true, out),
                    "release" => self.press(which, false, out),
                    _ => {
                        for _ in 0..event.count.unwrap_or(1).min(MANY) {
                            self.press(which, true, out);
                            self.press(which, false, out);
                        }
                    }
                }
            }
            input::SCROLL => {
                // A positive `dy` goes down, which turns the wheel towards the person; a positive `dx` goes right.
                for (notches, wheel, turn) in [
                    (event.dy, PointerFlags::VERTICAL_WHEEL, -NOTCH),
                    (event.dx, PointerFlags::HORIZONTAL_WHEEL, NOTCH),
                ] {
                    let turn = if notches < 0 { -turn } else { turn };
                    for _ in 0..notches.unsigned_abs().min(MANY) {
                        out.push(mouse(wheel, turn, self.at));
                    }
                }
            }
            input::KEY => {
                let name = KeyName::of(event).ok_or_else(|| refuse("no such key"))?;
                let held = self.down.remove(&name);
                let stroke = held.or_else(|| self.pressed_as(event));
                let stroke = stroke.ok_or_else(|| refuse("no such key"))?;
                if action != "release" {
                    self.key(stroke, true, out);
                }
                if action == "press" {
                    self.down.insert(name, stroke);
                }
                if action != "press" {
                    self.key(stroke, false, out);
                }
            }
            input::TEXT => {
                let text = event.text.as_deref().unwrap_or_default();
                if text.len() > TEXT {
                    return Err(refuse("the text is too long to be typed at once"));
                }
                for letter in text.replace("\r\n", "\n").chars() {
                    let stroke = match letter {
                        '\n' | '\r' => Stroke::Scan(ENTER),
                        '\t' => Stroke::Scan(TAB),
                        c if c.is_control() => {
                            return Err(refuse("a character of the text has no key"));
                        }
                        c => Stroke::Character(c),
                    };
                    self.click(stroke, out);
                }
            }
            _ => return Err(ProviderError::unsupported("no such input")),
        }
        Ok(())
    }

    /// Lets go of every key and button that is down.
    pub(crate) fn let_go(&mut self) -> Vec<FastPathInputEvent> {
        let mut out = Vec::new();
        self.down.clear();
        for (which, down) in std::mem::take(&mut self.buttons).into_iter().enumerate() {
            if down {
                out.push(button(which, false, self.at));
            }
        }
        for code in std::mem::take(&mut self.keys) {
            out.extend(scan(code, false));
        }
        for each in std::mem::take(&mut self.letters) {
            out.push(unit(each, false));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: KeyboardFlags = KeyboardFlags::empty();
    const UP: KeyboardFlags = KeyboardFlags::RELEASE;

    fn event(kind: &str, change: impl FnOnce(&mut InputModel)) -> InputModel {
        let mut event = InputModel {
            kind: kind.to_owned(),
            ..InputModel::default()
        };
        change(&mut event);
        event
    }

    fn sent(hands: &mut Hands, event: InputModel) -> Vec<FastPathInputEvent> {
        let mut out = Vec::new();
        hands.apply(&event, (800, 600), &mut out).unwrap();
        out
    }

    fn key(name: &str, action: &str) -> InputModel {
        event(input::KEY, |e| {
            e.key = Some(name.to_owned());
            e.action = Some(action.to_owned());
        })
    }

    fn keysym(sym: char, action: &str) -> InputModel {
        event(input::KEY, |e| {
            e.keysym = Some(u64::from(u32::from(sym)));
            e.action = Some(action.to_owned());
        })
    }

    fn pressed(flags: KeyboardFlags, code: u8) -> FastPathInputEvent {
        FastPathInputEvent::KeyboardEvent(flags, code)
    }

    #[test]
    fn a_key_goes_by_its_scan_code_and_says_when_it_is_extended() {
        let mut hands = Hands::default();
        let by_code = event(input::KEY, |e| {
            e.scan_code = Some(0xE048);
            e.key = Some("a".to_owned());
        });
        let extended = KeyboardFlags::EXTENDED;
        assert_eq!(
            sent(&mut hands, by_code),
            [pressed(extended, 0x48), pressed(extended | UP, 0x48)]
        );
        assert_eq!(
            sent(&mut hands, key("enter", "click")),
            [pressed(DOWN, 0x1C), pressed(UP, 0x1C)]
        );
        assert_eq!(sent(&mut hands, key("f12", "press")), [pressed(DOWN, 0x58)]);
    }

    #[test]
    fn what_no_key_makes_alone_goes_as_the_character_itself() {
        let mut hands = Hands::default();
        let character = |c| FastPathInputEvent::UnicodeKeyboardEvent(DOWN, c);
        assert_eq!(sent(&mut hands, keysym('A', "press")), [character(0x41)]);
        assert_eq!(sent(&mut hands, keysym('é', "press")), [character(0xE9)]);
        sent(&mut hands, key("control", "press"));
        // With a command held the letter is a key.
        assert_eq!(
            sent(&mut hands, keysym('C', "press")),
            [pressed(DOWN, 0x2E)]
        );
    }

    #[test]
    fn a_letter_no_command_has_goes_by_its_place_and_is_let_go_as_it_was_pressed() {
        let mut hands = Hands::default();
        // The key that is C on a US keyboard, on a Greek one.
        let psi = |action: &str| InputModel {
            scan_code: Some(0x2E),
            keysym: Some(0x0100_03C8),
            ..key("", action)
        };
        let character = |flags| FastPathInputEvent::UnicodeKeyboardEvent(flags, 0x3C8);
        assert_eq!(sent(&mut hands, psi("press")), [character(DOWN)]);
        assert_eq!(sent(&mut hands, psi("release")), [character(UP)]);
        sent(&mut hands, key("control", "press"));
        assert_eq!(sent(&mut hands, psi("press")), [pressed(DOWN, 0x2E)]);
        sent(&mut hands, key("control", "release"));
        assert_eq!(sent(&mut hands, psi("release")), [pressed(UP, 0x2E)]);
        assert!(hands.let_go().is_empty());
    }

    #[test]
    fn text_goes_as_it_is_with_its_lines_and_tabs_as_keys() {
        let mut hands = Hands::default();
        let typed = event(input::TEXT, |e| e.text = Some("a\n😀".to_owned()));
        let out = sent(&mut hands, typed);
        let units: Vec<u16> = out
            .iter()
            .filter_map(|each| match each {
                FastPathInputEvent::UnicodeKeyboardEvent(flags, unit) if flags.is_empty() => {
                    Some(*unit)
                }
                _ => None,
            })
            .collect();
        assert_eq!(units, [0x61, 0xD83D, 0xDE00]);
        assert!(out.contains(&pressed(DOWN, 0x1C)));
        assert!(hands.let_go().is_empty());
    }

    #[test]
    fn the_pointer_moves_before_it_presses_and_stays_on_the_desktop() {
        let mut hands = Hands::default();
        let press = event(input::BUTTON, |e| {
            e.action = Some("press".to_owned());
            (e.x, e.y) = (Some(9000), Some(-3));
        });
        let left = PointerFlags::LEFT_BUTTON | PointerFlags::DOWN;
        assert_eq!(
            sent(&mut hands, press),
            [
                mouse(PointerFlags::MOVE, 0, (799, 0)),
                mouse(left, 0, (799, 0))
            ]
        );
        let scroll = event(input::SCROLL, |e| (e.dx, e.dy) = (-1, 2));
        let out = sent(&mut hands, scroll);
        assert_eq!(
            out,
            [
                mouse(PointerFlags::VERTICAL_WHEEL, -120, (799, 0)),
                mouse(PointerFlags::VERTICAL_WHEEL, -120, (799, 0)),
                mouse(PointerFlags::HORIZONTAL_WHEEL, -120, (799, 0)),
            ]
        );
    }

    #[test]
    fn everything_that_is_down_is_let_go_of() {
        let mut hands = Hands::default();
        sent(&mut hands, key("shift", "press"));
        sent(&mut hands, keysym('é', "press"));
        let back = event(input::BUTTON, |e| {
            e.button = Some("back".to_owned());
            e.action = Some("press".to_owned());
        });
        sent(&mut hands, back);
        let out = hands.let_go();
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(out.contains(&pressed(UP, 0x2A)));
        assert!(out.contains(&FastPathInputEvent::UnicodeKeyboardEvent(UP, 0xE9)));
        assert!(hands.let_go().is_empty());
    }

    #[test]
    fn a_burst_is_bounded() {
        let mut hands = Hands::default();
        let clicks = event(input::BUTTON, |e| e.count = Some(u64::MAX));
        assert_eq!(sent(&mut hands, clicks).len(), 200);
    }
}
