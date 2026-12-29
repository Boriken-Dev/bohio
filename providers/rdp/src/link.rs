//! The links of Microsoft's own clients: `rdp://full%20address=s:HOST:PORT&username=s:NAME`, whose attributes are
//! `name=type:value` pairs and which has no host of its own.

use bohio_api::guatiao::library::ProviderError;

use crate::{RdpConfig, refuse};

/// The longest link that is read.
const LONGEST: usize = 8 * 1024;

fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digit = |byte: Option<u8>| char::from(byte?).to_digit(16);
        let (high, low) = (digit(rest.next())?, digit(rest.next())?);
        bytes.push(u8::try_from(high * 16 + low).ok()?);
    }
    String::from_utf8(bytes).ok()
}

/// `HOST`, `HOST:PORT` or `[IPV6]:PORT`. A bare IPv6 address has no port.
fn address(text: &str) -> (&str, Option<u16>) {
    if let Some((host, rest)) = text.strip_prefix('[').and_then(|text| text.split_once(']')) {
        return (
            host,
            rest.strip_prefix(':').and_then(|port| port.parse().ok()),
        );
    }
    match text.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => match port.parse() {
            Ok(port) => (host, Some(port)),
            Err(_) => (text, None),
        },
        _ => (text, None),
    }
}

impl RdpConfig {
    /// Reads a link of Microsoft's clients into the settings it names: the address, the account, the domain and the size
    /// of the desktop. Every other attribute is left aside, a saved password among them.
    ///
    /// Answers `None` for a link of another shape, such as `rdp://name@host`.
    ///
    /// # Errors
    ///
    /// `BAD_VALUE` for a link of this shape that names no machine or has a value that cannot be read.
    pub fn from_link(link: &str) -> Option<Result<Self, ProviderError>> {
        let (scheme, body) = link.trim().split_once("://")?;
        if !scheme.eq_ignore_ascii_case("rdp") {
            return None;
        }
        // An authority cannot hold a `=`, so one before any `/` or `?` is the first attribute.
        let end = body.find(['/', '?']).unwrap_or(body.len());
        if !body[..end].contains('=') {
            return None;
        }
        Some(read(body))
    }
}

fn read(body: &str) -> Result<RdpConfig, ProviderError> {
    if body.len() > LONGEST {
        return Err(refuse("the link is too long"));
    }
    let mut config = RdpConfig::at("");
    for pair in body.split('&') {
        let Some((name, typed)) = pair.split_once('=') else {
            continue;
        };
        let (Some(name), Some(typed)) = (percent_decoded(name), percent_decoded(typed)) else {
            return Err(refuse("the link has a percent sign that means nothing"));
        };
        // The type is the part before the first colon; a value keeps every colon of its own.
        let value = typed
            .split_once(':')
            .map_or(typed.as_str(), |(_, value)| value);
        if value.is_empty() {
            continue;
        }
        let size = || {
            value
                .parse::<u16>()
                .ok()
                .filter(|side| crate::SIDES.contains(side))
                .ok_or_else(|| refuse("the link asks for a desktop that no RDP server makes"))
        };
        match name.to_ascii_lowercase().as_str() {
            "full address" => {
                let (host, port) = address(value);
                host.clone_into(&mut config.host);
                config.port = port.unwrap_or(config.port);
            }
            "username" => config.user = Some(value.to_owned()),
            "domain" => config.domain = Some(value.to_owned()),
            "desktopwidth" => config.width = size()?,
            "desktopheight" => config.height = size()?,
            _ => {}
        }
    }
    if config.host.is_empty() {
        return Err(refuse("the link names no machine: it has no full address"));
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_link(link: &str) -> RdpConfig {
        RdpConfig::from_link(link).unwrap().unwrap()
    }

    #[test]
    fn a_link_names_the_machine_the_account_and_the_size() {
        let config = read_link(
            "rdp://full%20address=s:attic:3390&username=s:me&domain=s:LAN&desktopwidth=i:1280&desktopheight=i:720",
        );
        assert_eq!((config.host.as_str(), config.port), ("attic", 3390));
        assert_eq!(config.user.as_deref(), Some("me"));
        assert_eq!(config.domain.as_deref(), Some("LAN"));
        assert_eq!((config.width, config.height), (1280, 720));
    }

    #[test]
    fn values_keep_their_colons_and_addresses_their_shape() {
        let config = read_link("rdp://username=s:LAN%5Cme&full%20address=s:%5Bfe80::1%5D:4000");
        assert_eq!((config.host.as_str(), config.port), ("fe80::1", 4000));
        assert_eq!(config.user.as_deref(), Some(r"LAN\me"));
        let config = read_link("rdp://full%20address=s:fe80::1");
        assert_eq!((config.host.as_str(), config.port), ("fe80::1", 3389));
    }

    #[test]
    fn a_saved_password_is_left_aside() {
        let config = read_link("rdp://full%20address=s:attic&password%2051=b:0102AB");
        assert!(config.password.is_none());
    }

    #[test]
    fn an_ordinary_address_is_not_one_of_these() {
        for link in [
            "rdp://me@attic:3389",
            "rdp://attic/?width=1",
            "vnc://a=b",
            "attic",
        ] {
            assert!(RdpConfig::from_link(link).is_none(), "{link}");
        }
    }

    #[test]
    fn a_link_that_cannot_be_read_is_refused() {
        for link in [
            "rdp://username=s:me",
            "rdp://full%2address=s:a",
            "rdp://full%20address=s:a&desktopwidth=i:99999",
        ] {
            assert!(RdpConfig::from_link(link).unwrap().is_err(), "{link}");
        }
    }
}
