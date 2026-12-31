//! Keysyms and button masks as what is done to a machine.

use bohio_api::model::InputModel;
use bohio_api::vocab;
use bohio_proto::gui::{Button, ButtonAction, DisplayId, InputEvent, KeyAction};
use bohio_x11::source::input_model;

/// The bits of a mask that are buttons. Bits 3 to 6 are the wheel.
const BUTTONS: [(u16, Button); 5] = [
    (1 << 0, Button::Left),
    (1 << 1, Button::Middle),
    (1 << 2, Button::Right),
    (1 << 7, Button::Back),
    (1 << 8, Button::Forward),
];

/// The wheel's bits, as notches right and down.
const WHEEL: [(u16, i32, i32); 4] = [
    (1 << 3, 0, -1),
    (1 << 4, 0, 1),
    (1 << 5, -1, 0),
    (1 << 6, 1, 0),
];

/// Something the person did.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Act {
    /// An X11 keysym, and the USB usage of the key it was pressed with, 0 for none. A node takes keys by name, which not
    /// every one has.
    Key {
        keysym: u32,
        code: u32,
        down: bool,
    },
    Pointer(InputEvent),
}

impl Act {
    /// This, as a node takes it; `None` for a key it has no name for.
    pub(crate) fn for_node(self) -> Option<InputEvent> {
        match self {
            Self::Key { keysym, down, .. } => Some(InputEvent::Key {
                key: key_of(keysym)?,
                action: if down {
                    KeyAction::Press
                } else {
                    KeyAction::Release
                },
            }),
            Self::Pointer(event) => Some(event),
        }
    }

    /// This, as a desktop that is opened here takes it.
    pub(crate) fn for_here(self) -> Option<InputModel> {
        match self {
            Self::Key { keysym, code, down } => Some(InputModel {
                kind: vocab::input::KEY.to_owned(),
                key: key_of(keysym),
                keysym: Some(keysym.into()),
                scan_code: scan_code(code).map(u64::from),
                action: Some(if down { "press" } else { "release" }.to_owned()),
                ..InputModel::default()
            }),
            Self::Pointer(event) => input_model(&event),
        }
    }
}

/// Whether a node has a name for the key of `keysym`.
pub(crate) fn has_name(keysym: u32) -> bool {
    key_of(keysym).is_some()
}

/// What this side holds down on the machine.
#[derive(Debug, Default)]
pub(crate) struct Hands {
    /// The display the pointer is on; the primary one for `None`.
    display: Option<DisplayId>,
    buttons: u16,
    at: Option<(i32, i32)>,
    /// Each held key with the keysym it was pressed by. The code tells its release where the app gave one, since the
    /// keysym changes when Shift is let go first.
    keys: Vec<(Pressed, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pressed {
    Code(u32),
    Sym(u32),
}

impl Hands {
    pub(crate) fn new(display: Option<DisplayId>) -> Self {
        Self {
            display,
            ..Self::default()
        }
    }

    /// Adds a key to `acts`.
    pub(crate) fn key(&mut self, keysym: u32, code: u32, down: bool, acts: &mut Vec<Act>) {
        let pressed = if code == 0 {
            Pressed::Sym(keysym)
        } else {
            Pressed::Code(code)
        };
        let held = self.keys.iter().position(|(key, _)| *key == pressed);
        let keysym = match (held, down) {
            // It repeats.
            (Some(place), true) => self.keys[place].1,
            (Some(place), false) => self.keys.remove(place).1,
            (None, true) => {
                self.keys.push((pressed, keysym));
                keysym
            }
            // It went down somewhere else.
            (None, false) => return,
        };
        acts.push(Act::Key { keysym, code, down });
    }

    /// Adds what a pointer at `at` with `buttons` down does to `acts`.
    pub(crate) fn pointer(&mut self, at: (i32, i32), buttons: u16, acts: &mut Vec<Act>) {
        let changed = self.buttons ^ buttons;
        let pressed = changed & buttons;
        if self.at.replace(at) != Some(at) {
            let moved = InputEvent::Move {
                display: self.display.clone(),
                x: at.0,
                y: at.1,
            };
            // Of moves in a row only the last matters.
            match acts.last_mut() {
                Some(Act::Pointer(last @ InputEvent::Move { .. })) => *last = moved,
                _ => acts.push(Act::Pointer(moved)),
            }
        }
        for (bit, button) in BUTTONS {
            if changed & bit != 0 {
                acts.push(Act::Pointer(InputEvent::Button {
                    button,
                    action: if pressed & bit == 0 {
                        ButtonAction::Release
                    } else {
                        ButtonAction::Press
                    },
                    count: None,
                    display: None,
                    x: None,
                    y: None,
                }));
            }
        }
        for (bit, right, down) in WHEEL {
            if pressed & bit == 0 {
                continue;
            }
            if let Some(Act::Pointer(InputEvent::Scroll { dx, dy, .. })) = acts.last_mut() {
                *dx += right;
                *dy += down;
            } else {
                acts.push(Act::Pointer(InputEvent::Scroll {
                    display: None,
                    x: None,
                    y: None,
                    dx: right,
                    dy: down,
                }));
            }
        }
        self.buttons = buttons;
    }

    /// What leaves nothing down, the last key pressed first.
    pub(crate) fn let_go(&mut self) -> Vec<Act> {
        let mut acts: Vec<Act> = self
            .keys
            .drain(..)
            .rev()
            .map(|(pressed, keysym)| Act::Key {
                keysym,
                code: match pressed {
                    Pressed::Code(code) => code,
                    Pressed::Sym(_) => 0,
                },
                down: false,
            })
            .collect();
        if let Some(at) = self.at {
            self.pointer(at, 0, &mut acts);
        }
        acts
    }
}

/// The PC scan codes (set 1, extended ones with `0xE000`) of the keyboard's USB usages from `0x04`, the A, on.
const PLACES: [u16; 98] = [
    0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19,
    0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
    0x08, 0x09, 0x0A, 0x0B, 0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27,
    0x28, 0x29, 0x33, 0x34, 0x35, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44,
    0x57, 0x58, 0xE037, 0x46, 0xE11D, 0xE052, 0xE047, 0xE049, 0xE053, 0xE04F, 0xE051, 0xE04D,
    0xE04B, 0xE050, 0xE048, 0x45, 0xE035, 0x37, 0x4A, 0x4E, 0xE01C, 0x4F, 0x50, 0x51, 0x4B, 0x4C,
    0x4D, 0x47, 0x48, 0x49, 0x52, 0x53, 0x56, 0xE05D,
];
/// Those of the usages from `0xE0` on: Control, Shift, Alt and the one with a logo, left and right.
const HELD: [u16; 8] = [0x1D, 0x2A, 0x38, 0xE05B, 0xE01D, 0x36, 0xE038, 0xE05C];

/// Where the key of a USB usage is on a PC's keyboard.
fn scan_code(usage: u32) -> Option<u16> {
    let key = usize::try_from(usage.checked_sub(0x0007_0000)?).ok()?;
    let among = |first: usize, all: &[u16]| all.get(key.checked_sub(first)?).copied();
    among(0x04, &PLACES).or_else(|| among(0xE0, &HELD))
}

/// The node's name for the key an X11 keysym stands for: one of its list, or
/// the character.
fn key_of(keysym: u32) -> Option<String> {
    let name = match keysym {
        0x20 | 0xff80 => "space",
        0xff08 => "backspace",
        0xff09 | 0xfe20 | 0xff89 => "tab",
        0xff0d | 0xff8d => "enter",
        0xff1b => "escape",
        0xff50 | 0xff95 => "home",
        0xff51 | 0xff96 => "left",
        0xff52 | 0xff97 => "up",
        0xff53 | 0xff98 => "right",
        0xff54 | 0xff99 => "down",
        0xff55 | 0xff9a => "page_up",
        0xff56 | 0xff9b => "page_down",
        0xff57 | 0xff9c => "end",
        0xff61 => "print_screen",
        0xff63 | 0xff9e => "insert",
        0xff67 => "menu",
        0xff9f | 0xffff => "delete",
        0xffe1 | 0xffe2 => "shift",
        0xffe3 | 0xffe4 => "control",
        0xffe5 => "caps_lock",
        // X11's Meta is on the Alt key; its Super is the one with a logo,
        // which the node calls meta.
        0xffe7..=0xffea => "alt",
        0xffeb | 0xffec => "meta",
        0xffbe..=0xffd5 => return Some(format!("f{}", keysym - 0xffbe + 1)),
        _ => return character_of(keysym).map(String::from),
    };
    Some(name.to_owned())
}

fn character_of(keysym: u32) -> Option<char> {
    let point = match keysym {
        // Latin-1 stands for itself.
        0x21..=0x7e | 0xa0..=0xff => keysym,
        // The keypad's signs and digits, in ASCII's order.
        0xffaa..=0xffb9 => keysym - 0xff80,
        0xffbd => u32::from('='),
        0x0100_0000..=0x0110_ffff => keysym - 0x0100_0000,
        _ => return None,
    };
    char::from_u32(point).filter(|character| !character.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bohio_proto::gui::{KEY_NAMES, is_key};

    fn key(keysym: u32, down: bool) -> Act {
        with(0, keysym, down)
    }

    fn with(code: u32, keysym: u32, down: bool) -> Act {
        Act::Key { keysym, code, down }
    }

    fn button(button: Button, action: ButtonAction) -> Act {
        Act::Pointer(InputEvent::Button {
            button,
            action,
            count: None,
            display: None,
            x: None,
            y: None,
        })
    }

    fn moved(x: i32, y: i32) -> Act {
        Act::Pointer(InputEvent::Move {
            display: None,
            x,
            y,
        })
    }

    #[test]
    fn every_key_that_has_a_name_is_one_the_node_takes() {
        let named: Vec<String> = (0..=0xffff).filter_map(key_of).collect();
        for name in &named {
            assert!(is_key(name), "{name}");
        }
        for wanted in KEY_NAMES {
            assert!(named.iter().any(|name| name == wanted), "{wanted}");
        }
    }

    #[test]
    fn characters_are_themselves() {
        let characters = [
            (0x41, "A"),
            (0xf1, "ñ"),
            (0x0100_20ac, "€"),
            (0x0101_f600, "😀"),
            (0xffb7, "7"),
            (0xffab, "+"),
            (0xffaf, "/"),
        ];
        for (keysym, character) in characters {
            assert_eq!(key_of(keysym).as_deref(), Some(character));
        }
        for nothing in [0, 0x0100_0007, 0x0100_d800, 0xfe03, 0xff14] {
            assert_eq!(key_of(nothing), None, "{nothing:#x}");
        }
    }

    #[test]
    fn a_key_is_let_go_as_what_it_was_pressed_as() {
        let mut hands = Hands::default();
        let mut events = Vec::new();
        for (keysym, code, down) in [
            (0xffe1, 50, true),
            (0x41, 38, true),
            (0xffe1, 50, false),
            (0x61, 38, false),
            // Pressed before the window had the keyboard.
            (0x62, 56, false),
        ] {
            hands.key(keysym, code, down, &mut events);
        }
        assert_eq!(
            events,
            [
                with(50, 0xffe1, true),
                with(38, 0x41, true),
                with(50, 0xffe1, false),
                with(38, 0x41, false),
            ]
        );
    }

    #[test]
    fn a_key_without_a_name_is_still_one_for_a_machine_opened_here() {
        let dead = key(0xfe52, true);
        assert_eq!(dead.clone().for_node(), None);
        let model = dead.for_here().unwrap();
        assert_eq!((model.keysym, model.key), (Some(0xfe52), None));
        assert_eq!(model.action.as_deref(), Some("press"));
        let model = key(0xff0d, false).for_here().unwrap();
        assert_eq!(model.key.as_deref(), Some("enter"));
        assert_eq!(model.action.as_deref(), Some("release"));
    }

    #[test]
    fn a_key_says_where_it_is_on_the_keyboard() {
        for (usage, place) in [
            (0x0007_0004, Some(0x1E)),
            (0x0007_0028, Some(0x1C)),
            (0x0007_0052, Some(0xE048)),
            (0x0007_0065, Some(0xE05D)),
            (0x0007_00e4, Some(0xE01D)),
            (0x0007_00e7, Some(0xE05C)),
            (0x0007_0000, None),
            (0x0007_0066, None),
            (0x000c_00e9, None),
            (0, None),
        ] {
            let model = with(usage, 0x61, true).for_here().unwrap();
            assert_eq!(model.scan_code, place, "{usage:#x}");
        }
    }

    #[test]
    fn moves_in_a_row_are_one_and_a_press_keeps_its_place() {
        let mut hands = Hands::default();
        let mut events = Vec::new();
        hands.pointer((1, 1), 0, &mut events);
        hands.pointer((2, 2), 0, &mut events);
        hands.pointer((3, 3), 0b001, &mut events);
        hands.pointer((4, 4), 0b001, &mut events);
        hands.pointer((5, 5), 0b100, &mut events);
        assert_eq!(
            events,
            [
                moved(3, 3),
                button(Button::Left, ButtonAction::Press),
                moved(5, 5),
                button(Button::Left, ButtonAction::Release),
                button(Button::Right, ButtonAction::Press),
            ]
        );
    }

    #[test]
    fn the_wheel_turns_once_for_each_notch() {
        let mut hands = Hands::default();
        let mut events = Vec::new();
        for bits in [1 << 4, 0, 1 << 4, 0, 1 << 3, 0, 1 << 6, 0] {
            hands.pointer((0, 0), bits, &mut events);
        }
        let turned = Act::Pointer(InputEvent::Scroll {
            display: None,
            x: None,
            y: None,
            dx: 1,
            dy: 1,
        });
        assert_eq!(events, [moved(0, 0), turned]);
    }

    #[test]
    fn nothing_stays_down() {
        let mut hands = Hands::default();
        let mut events = Vec::new();
        hands.key(0xffe3, 0, true, &mut events);
        hands.key(0x63, 0, true, &mut events);
        hands.pointer((9, 9), 0b1_0000_0001, &mut events);
        assert_eq!(
            hands.let_go(),
            [
                key(0x63, false),
                key(0xffe3, false),
                button(Button::Left, ButtonAction::Release),
                button(Button::Forward, ButtonAction::Release),
            ]
        );
        assert_eq!(hands.let_go(), []);
    }
}
