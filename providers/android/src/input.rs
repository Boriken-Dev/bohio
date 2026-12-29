//! What is typed and pointed, as the messages scrcpy's server takes. None says its own length and none is answered, so a wrong
//! width would spoil every message after it.

use bohio_api::guatiao::library::ProviderError;

use crate::refuse;

const KEY: u8 = 0;
const TEXT: u8 = 1;
const TOUCH: u8 = 2;
const SCROLL: u8 = 3;
const BACK: u8 = 4;
const CLIPBOARD: u8 = 9;
/// Starts the picture anew, with a key.
pub(crate) const RESET_VIDEO: [u8; 1] = [17];

/// The most bytes of text in one message (`INJECT_TEXT_MAX_LENGTH`).
const TYPED: usize = 300;
/// The most bytes of a clipboard (`CLIPBOARD_TEXT_MAX_LENGTH`).
pub(crate) const COPIED: usize = (1 << 18) - 14;

/// What a finger or a mouse does (`MotionEvent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Motion {
    Down = 0,
    Up = 1,
    Move = 2,
    /// It moves with no button down.
    Hover = 7,
}

/// Android's number for the left button.
pub(crate) const PRIMARY: u32 = 1;

/// A place on the picture, and the picture's size it was meant for. The server ignores one meant for another size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u16,
    pub(crate) height: u16,
}

impl Place {
    fn write(self, message: &mut Vec<u8>) {
        message.extend(self.x.to_be_bytes());
        message.extend(self.y.to_be_bytes());
        message.extend(self.width.to_be_bytes());
        message.extend(self.height.to_be_bytes());
    }
}

/// The mouse. With its left button alone the phone takes it for a finger.
pub(crate) fn touch(motion: Motion, place: Place, button: u32, held: u32) -> Vec<u8> {
    let mut message = vec![TOUCH, motion as u8];
    message.extend((-1_i64).to_be_bytes());
    place.write(&mut message);
    let pressure: u16 = if motion == Motion::Up { 0 } else { 0xffff };
    message.extend(pressure.to_be_bytes());
    message.extend(button.to_be_bytes());
    message.extend(held.to_be_bytes());
    message
}

/// Turns a wheel by notches: to the right, and down.
pub(crate) fn scroll(place: Place, right: i64, down: i64) -> Vec<u8> {
    // Sixteen notches are the most one message has, and a number of 16 bits stands for them.
    let turn = |notches: i64| (notches.clamp(-16, 16) * 2048).clamp(-32768, 32767) as i16;
    let mut message = vec![SCROLL];
    place.write(&mut message);
    message.extend(turn(right).to_be_bytes());
    message.extend(turn(-down).to_be_bytes());
    message.extend(0_u32.to_be_bytes());
    message
}

/// Presses or lets go of a key (`KeyEvent`).
pub(crate) fn key(down: bool, code: u32, held: Modifiers) -> Vec<u8> {
    let mut message = vec![KEY, u8::from(!down)];
    message.extend(code.to_be_bytes());
    message.extend(0_u32.to_be_bytes());
    message.extend(held.meta().to_be_bytes());
    message
}

/// Goes back, or turns the screen on when it is off.
pub(crate) fn back(down: bool) -> [u8; 2] {
    [BACK, u8::from(!down)]
}

/// Puts `text` on the phone's clipboard, and pastes it there when `paste`. The phone answers with `sequence` unless it is 0.
pub(crate) fn clipboard(sequence: u64, text: &str, paste: bool) -> Result<Vec<u8>, ProviderError> {
    if text.len() > COPIED {
        return Err(refuse("the text is longer than the phone takes"));
    }
    let mut message = vec![CLIPBOARD];
    message.extend(sequence.to_be_bytes());
    message.push(u8::from(paste));
    message.extend((text.len() as u32).to_be_bytes());
    message.extend(text.as_bytes());
    Ok(message)
}

/// Whether the phone's keyboard has every character of `text`: it makes up the letters with accents and has nothing beyond.
pub(crate) fn is_typed(text: &str) -> bool {
    text.chars().all(|letter| letter < '\u{250}')
}

/// Types `text`, which has no line ends or tabs in it.
pub(crate) fn typed(text: &str) -> Vec<u8> {
    let mut messages = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len().min(TYPED);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (now, later) = rest.split_at(end);
        messages.push(TEXT);
        messages.extend((now.len() as u32).to_be_bytes());
        messages.extend(now.as_bytes());
        rest = later;
    }
    messages
}

/// The keys that change what others mean, as they are held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Modifiers {
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
}

impl Modifiers {
    pub(crate) fn hold(&mut self, name: &str, down: bool) {
        match name {
            "shift" => self.shift = down,
            "control" => self.control = down,
            "alt" => self.alt = down,
            "meta" => self.meta = down,
            _ => {}
        }
    }

    /// Whether a character typed now is a command and not text. Control and Alt together are how some keyboards write `@`.
    pub(crate) fn command(self, letter: char) -> bool {
        match (self.control, self.alt) {
            (true, true) => letter.is_ascii_alphanumeric(),
            (control, alt) => control || alt || self.meta,
        }
    }

    /// Android's bits for them, each with the one for its left key.
    fn meta(self) -> u32 {
        [
            (self.shift, 0x41),
            (self.alt, 0x12),
            (self.control, 0x3000),
            (self.meta, 0x3_0000),
        ]
        .into_iter()
        .filter(|(held, _)| *held)
        .fold(0, |all, (_, bits)| all | bits)
    }
}

/// Android's number for the key `name`.
pub(crate) fn code(name: &str) -> Option<u32> {
    let named = match name {
        "enter" => 66,
        "tab" => 61,
        "escape" => 111,
        "backspace" => 67,
        "delete" => 112,
        "insert" => 124,
        "home" => 122,
        "end" => 123,
        "page_up" => 92,
        "page_down" => 93,
        "up" => 19,
        "down" => 20,
        "left" => 21,
        "right" => 22,
        "space" => 62,
        "shift" => 59,
        "control" => 113,
        "alt" => 57,
        "meta" => 117,
        "caps_lock" => 115,
        "print_screen" => 120,
        "menu" => 82,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    if let Some(number) = name
        .strip_prefix('f')
        .and_then(|rest| rest.parse::<u32>().ok())
    {
        return (1..=12).contains(&number).then(|| 130 + number);
    }
    let mut letters = name.chars();
    let (Some(letter), None) = (letters.next(), letters.next()) else {
        return None;
    };
    let code = match letter.to_ascii_lowercase() {
        letter @ 'a'..='z' => 29 + u32::from(letter) - u32::from('a'),
        digit @ '0'..='9' => 7 + u32::from(digit) - u32::from('0'),
        ' ' => 62,
        ',' => 55,
        '.' => 56,
        '`' => 68,
        '-' => 69,
        '=' => 70,
        '[' => 71,
        ']' => 72,
        '\\' => 73,
        ';' => 74,
        '\'' => 75,
        '/' => 76,
        '@' => 77,
        '+' => 81,
        _ => return None,
    };
    Some(code)
}

/// Android's number for the button that goes home, and for the one that shows what runs.
pub(crate) const HOME: u32 = 3;
pub(crate) const RECENT: u32 = 187;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_has_the_bytes_the_server_reads() {
        let place = Place {
            x: 100,
            y: 200,
            width: 368,
            height: 800,
        };
        let at = [0, 0, 0, 100, 0, 0, 0, 200, 0x01, 0x70, 0x03, 0x20];
        let mut down = vec![2, 0, 255, 255, 255, 255, 255, 255, 255, 255];
        down.extend(at);
        down.extend([0xff, 0xff, 0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(touch(Motion::Down, place, PRIMARY, PRIMARY), down);
        let up = touch(Motion::Up, place, PRIMARY, 0);
        assert_eq!((up[1], &up[22..]), (1, &[0, 0, 0, 0, 0, 1, 0, 0, 0, 0][..]));
        let mut wheel = vec![3];
        wheel.extend(at);
        // One notch down is a sixteenth, the other way round.
        wheel.extend([0, 0, 0xf8, 0, 0, 0, 0, 0]);
        assert_eq!(scroll(place, 0, 1), wheel);
        assert_eq!(scroll(place, 99, 0)[13..15], [0x7f, 0xff]);
        assert_eq!(back(true), [4, 0]);
        assert_eq!(
            clipboard(7, "ñ", true).unwrap(),
            [9, 0, 0, 0, 0, 0, 0, 0, 7, 1, 0, 0, 0, 2, 0xc3, 0xb1]
        );
    }

    #[test]
    fn a_key_is_sent_by_its_name_and_never_by_its_place() {
        let mut held = Modifiers::default();
        held.hold("control", true);
        // Control with C: Android's 31.
        assert_eq!(
            key(true, code("c").unwrap(), held),
            [0, 0, 0, 0, 0, 31, 0, 0, 0, 0, 0, 0, 0x30, 0]
        );
        assert_eq!(
            (code("A"), code("9"), code("f12")),
            (Some(29), Some(16), Some(142))
        );
        assert_eq!((code("f13"), code("ñ"), code("no_key")), (None, None, None));
    }

    #[test]
    fn letters_typed_with_two_modifiers_are_text() {
        let mut held = Modifiers::default();
        assert!(!held.command('a'));
        held.hold("alt", true);
        assert!(held.command('a'));
        held.hold("control", true);
        assert!(!held.command('@') && held.command('q'));
    }

    #[test]
    fn a_long_text_goes_in_pieces_between_characters() {
        let text = "ñ".repeat(200);
        let sent = typed(&text);
        assert_eq!(sent[..5], [1, 0, 0, 1, 44]);
        assert_eq!(sent[305..310], [1, 0, 0, 0, 100]);
        assert_eq!(sent.len(), 410);
        assert!(is_typed(&text) && !is_typed("日本"));
    }
}
