//! Which phones there are, as adb's server on this machine knows them: on a cable, or paired without one.

use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::net::TcpStream;
use std::time::Duration;

use bohio_api::discovery::{Finder, Found};
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::Ending;
use bohio_api::vocab;

use crate::adb::Phone;

/// The longest list that is read.
const LIST: usize = 64 * 1024;

/// How often one who waits for a change looks whether anybody still wants to know.
const LOOK: Duration = Duration::from_millis(250);

/// Asks adb's server for its phones. The connection then says them, again whenever they change when `watch`.
pub(crate) fn ask(adb: &Phone, watch: bool) -> Result<TcpStream, ProviderError> {
    adb.host(if watch {
        "host:track-devices-l"
    } else {
        "host:devices-l"
    })
}

/// Tells `finder` the phones until there is no more to tell or nobody wants to know.
pub(crate) fn tell(finder: &Finder, mut stream: TcpStream, watch: bool) {
    let mut known: HashMap<String, Found> = HashMap::new();
    loop {
        let text = match list(finder, &mut stream) {
            Ok(Some(text)) => text,
            Ok(None) => return,
            Err(why) => {
                finder.end(Ending {
                    why: vocab::ending::LOST.to_owned(),
                    text: Some(format!("adb's server: {why}")),
                });
                return;
            }
        };
        let now: HashMap<_, _> = text
            .lines()
            .filter_map(phone)
            .map(|found| (found.id.clone(), found))
            .collect();
        for (id, found) in &now {
            if known.get(id) != Some(found) {
                finder.found(found.clone());
            }
        }
        for id in known.keys().filter(|id| !now.contains_key(*id)) {
            finder.gone(id);
        }
        known = now;
        if !watch {
            finder.finish();
            return;
        }
        finder.complete();
    }
}

/// The next list; `None` when nobody wants to know any more.
fn list(finder: &Finder, stream: &mut TcpStream) -> std::io::Result<Option<String>> {
    stream.set_read_timeout(Some(LOOK))?;
    let mut digits = [0; 4];
    if !fill(finder, stream, &mut digits)? {
        return Ok(None);
    }
    let length = std::str::from_utf8(&digits)
        .ok()
        .and_then(|digits| usize::from_str_radix(digits, 16).ok())
        .filter(|length| *length <= LIST)
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidData, "it sent no list"))?;
    let mut text = vec![0; length];
    if !fill(finder, stream, &mut text)? {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&text).into_owned()))
}

fn fill(finder: &Finder, stream: &mut TcpStream, room: &mut [u8]) -> std::io::Result<bool> {
    let mut at = 0;
    while at < room.len() {
        match stream.read(&mut room[at..]) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(count) => at += count,
            Err(why) => match why.kind() {
                ErrorKind::TimedOut | ErrorKind::WouldBlock => {
                    if !finder.wanted_after(Duration::ZERO) {
                        return Ok(false);
                    }
                }
                ErrorKind::Interrupted => {}
                _ => return Err(why),
            },
        }
    }
    Ok(true)
}

/// A line of the list: `R5CX   device usb:1-1 product:e3q model:SM_S928U device:e3q transport_id:1`.
fn phone(line: &str) -> Option<Found> {
    let (serial, rest) = line.trim().split_once([' ', '\t'])?;
    let rest = rest.trim();
    let words = || rest.split_whitespace();
    let named = |name: &str| words().find_map(|word| word.strip_prefix(name)?.strip_prefix(':'));
    let state = if rest.starts_with("no permissions") {
        "no permissions"
    } else {
        words().next()?
    };
    let model = named("model").map(|model| model.replace('_', " "));
    let wireless = serial.contains(':') || serial.contains("._adb");
    let emulated = serial.starts_with("emulator-");
    let mut found = Found::new(serial, model.as_deref().unwrap_or(serial));
    found.detail = Some(serial.to_owned()).filter(|serial| *serial != found.name);
    found.state = Some(state.to_owned());
    found.tags = [
        ("model", &model),
        ("product", &named("product").map(str::to_owned)),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some(format!("{name}:{}", value.as_ref()?)))
    .collect();
    found.tags.push(
        if emulated {
            "emulator"
        } else if wireless {
            "wireless"
        } else {
            "usb"
        }
        .to_owned(),
    );
    found.advice = match state {
        "device" => None,
        "unauthorized" => Some("Unlock it and allow USB debugging when it asks."),
        "authorizing" | "connecting" => Some("It is being connected. Wait a moment."),
        "offline" => Some(
            "It does not answer. Unplug it and plug it in, or turn wireless debugging off and on.",
        ),
        "no permissions" => {
            Some("This account may not use the USB device: install Android's udev rules.")
        }
        _ => Some("It is started for repair. Restart it to use it."),
    }
    .map(str::to_owned);
    if state == "device" {
        found = found
            .way(&format!("adb://{serial}"), vocab::discovery::DESKTOP)
            .way(&format!("adb+shell://{serial}"), vocab::discovery::TERMINAL);
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ready_phone_has_two_ways_and_another_one_an_advice() {
        let ready =
            phone("R5CX   device usb:1-1 product:e3q model:SM_S928U device:e3q transport_id:1");
        let ready = ready.unwrap();
        assert_eq!(
            (ready.id.as_str(), ready.name.as_str()),
            ("R5CX", "SM S928U")
        );
        assert_eq!(ready.tags, ["model:SM S928U", "product:e3q", "usb"]);
        let ways: Vec<_> = ready.ways.iter().map(|way| way.address.as_str()).collect();
        assert_eq!(ways, ["adb://R5CX", "adb+shell://R5CX"]);
        assert_eq!(ready.advice, None);

        let asks = phone("adb-R5CX-x._adb-tls-connect._tcp unauthorized transport_id:4").unwrap();
        assert!(asks.ways.is_empty() && asks.advice.unwrap().contains("allow USB debugging"));
        assert_eq!(asks.tags, ["wireless"]);
        let barred =
            phone("R5CX\tno permissions (missing udev rules? user is in the plugdev group)");
        assert_eq!(barred.unwrap().state.as_deref(), Some("no permissions"));
        assert!(phone("").is_none());
    }
}
