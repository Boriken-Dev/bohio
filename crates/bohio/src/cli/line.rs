//! A console's serial line on the command line: its settings, its Break and what came of either.

use std::time::Duration;

use bohio_proto::line::{Done, LineSettings};

use super::output;

/// How long the Break of Ctrl-] b is: what a boot loader or a Unix console wants to see.
pub(super) const BREAK: Duration = Duration::from_millis(250);

/// Reads `9600,8N1,hardware`: a speed, the characters and the flow control, each where it is named.
pub(super) fn parse(text: &str) -> Result<LineSettings, String> {
    let mut line = LineSettings::default();
    for word in text.split(',') {
        let word = word.trim().to_ascii_lowercase();
        if let Ok(rate) = word.parse::<u32>() {
            line.baud_rate = Some(rate);
        } else if ["none", "software", "hardware"].contains(&word.as_str()) {
            line.flow_control = Some(word);
        } else if let [bits @ b'5'..=b'8', parity, stop @ (b'1' | b'2')] = word.as_bytes()
            && let Some(parity) = match parity {
                b'n' => Some("none"),
                b'o' => Some("odd"),
                b'e' => Some("even"),
                _ => None,
            }
        {
            line.data_bits = Some(bits - b'0');
            line.parity = Some(parity.to_owned());
            line.stop_bits = Some(stop - b'0');
        } else {
            return Err(format!(
                "{word:?} is no speed (9600), no characters (8N1) and no flow control (none, software, hardware)"
            ));
        }
    }
    Ok(line)
}

/// `9600,8N1,none` and what else is known.
fn shown(line: &LineSettings) -> String {
    let mut words = Vec::new();
    words.extend(line.baud_rate.map(|rate| rate.to_string()));
    if let (Some(data), Some(parity), Some(stop)) = (line.data_bits, &line.parity, line.stop_bits) {
        let parity = parity.chars().next().unwrap_or('?').to_ascii_uppercase();
        words.push(format!("{data}{parity}{stop}"));
    }
    words.extend(line.flow_control.clone());
    output::shown(&words.join(",")).into_owned()
}

/// Says on standard error what the host answered, on a line of its own where the terminal is raw.
pub(super) fn report(done: &Done, raw: bool) {
    let said = match (&done.error, &done.line) {
        (Some(error), _) => format!("the line refused: {}", output::shown(&error.message)),
        (None, Some(line)) => format!("the line is {}", shown(line)),
        (None, None) => "a Break was sent".to_owned(),
    };
    if raw {
        eprint!("\r\n");
    }
    output::note(&said);
    if raw {
        eprint!("\r");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_read_as_people_write_it() {
        let whole = parse("9600,7E2,Hardware").unwrap();
        assert_eq!(shown(&whole), "9600,7E2,hardware");
        assert_eq!(whole.parity.as_deref(), Some("even"));
        let speed = parse("115200").unwrap();
        assert_eq!(speed.baud_rate, Some(115_200));
        assert_eq!(speed.data_bits, None);
        for wrong in ["", "fast", "8X1", "9N1", "-1", "9600,,8N1"] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }
}
