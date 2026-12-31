// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a `known_hosts` file says of one host, read as OpenSSH reads it (sshd(8), SSH_KNOWN_HOSTS FILE FORMAT).

use std::path::Path;

use hmac::{Hmac, KeyInit as _, Mac as _};
use russh::keys::ssh_key::known_hosts::HostPatterns;
use russh::keys::{Algorithm, PublicKey};
use sha1::Sha1;

/// One line of the file that is about the host.
struct Listed {
    line: usize,
    revoked: bool,
    /// None for one that cannot be read.
    key: Option<PublicKey>,
}

/// What the file says of a key the host presented.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Says {
    /// It is the host's.
    Known,
    /// The line that says it is not to be trusted any more.
    Revoked(usize),
    /// The line that holds another key of its kind.
    Changed(usize),
    /// The lines that hold keys of other kinds, or what cannot be read: none for a host the file does not know.
    Unlisted(Vec<usize>),
}

/// The lines about one host.
#[derive(Default)]
pub(crate) struct Known(Vec<Listed>);

impl Known {
    /// Reads `path`. One that is not there knows no host.
    pub(crate) fn read(path: &Path, host: &str, port: u16) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Self::of(&String::from_utf8_lossy(&bytes), host, port)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn of(text: &str, host: &str, port: u16) -> Self {
        let name = name_of(host, port);
        let lines = text.lines().enumerate().filter_map(|(at, line)| {
            let mut words = line.split_whitespace().peekable();
            let marker = words.next_if(|word| word.starts_with('@'));
            let hosts = words.next().filter(|word| !word.starts_with('#'))?;
            // An authority signs hosts' certificates, which are not asked for; its key is no host's.
            if marker.is_some_and(|marker| marker != "@revoked") || !is_for(hosts, &name) {
                return None;
            }
            let key = words.next().zip(words.next());
            Some(Listed {
                line: at + 1,
                revoked: marker.is_some(),
                key: key.and_then(|(kind, key)| format!("{kind} {key}").parse().ok()),
            })
        });
        Self(lines.collect())
    }

    pub(crate) fn says(&self, key: &PublicKey) -> Says {
        let same = |listed: &&Listed| {
            let known = listed.key.as_ref();
            known.is_some_and(|known| known.key_data() == key.key_data())
        };
        if let Some(listed) = self.0.iter().filter(|each| each.revoked).find(same) {
            return Says::Revoked(listed.line);
        }
        let held = || self.0.iter().filter(|each| !each.revoked);
        if held().any(|listed| same(&listed)) {
            return Says::Known;
        }
        let kind = |listed: &&Listed| {
            let known = listed.key.as_ref();
            known.is_some_and(|known| known.algorithm() == key.algorithm())
        };
        held().find(kind).map_or_else(
            || Says::Unlisted(held().map(|listed| listed.line).collect()),
            |listed| Says::Changed(listed.line),
        )
    }

    /// `kinds` with those of the keys the file holds first: a host that has several shows one that is known.
    pub(crate) fn first(&self, kinds: &[Algorithm]) -> Vec<Algorithm> {
        let known = |kind: &Algorithm| {
            let mut keys = self.0.iter().filter(|each| !each.revoked);
            keys.any(|listed| {
                let key = listed.key.as_ref().map(PublicKey::algorithm);
                key.is_some_and(|key| {
                    key == *kind
                        || matches!((&key, kind), (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }))
                })
            })
        };
        let mut kinds = kinds.to_vec();
        kinds.sort_by_key(|kind| !known(kind));
        kinds
    }
}

/// What a host is called in the file.
pub(crate) fn name_of(host: &str, port: u16) -> String {
    let host = host.to_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

/// Whether a line for `hosts` is for `name`, which is in lower case.
fn is_for(hosts: &str, name: &str) -> bool {
    match hosts.parse() {
        Ok(HostPatterns::Patterns(patterns)) => {
            let has = |pattern: &str| matches(pattern.to_lowercase().as_bytes(), name.as_bytes());
            let mut some = false;
            for pattern in &patterns {
                match pattern.strip_prefix('!') {
                    Some(not) if has(not) => return false,
                    Some(_) => {}
                    None => some |= has(pattern),
                }
            }
            some
        }
        Ok(HostPatterns::HashedName { salt, hash }) => Hmac::<Sha1>::new_from_slice(&salt)
            .is_ok_and(|hmac| hmac.chain_update(name).verify_slice(&hash).is_ok()),
        Err(_) => false,
    }
}

/// Whether `text` is as `pattern` has it: `*` is any run of characters, `?` any one.
fn matches(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    // The last `*`, and how much of the text it has taken.
    let mut star = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(&each) if each == b'?' || each == text[t] => (p, t) = (p + 1, t + 1),
            _ => {
                let Some((at, taken)) = star else {
                    return false;
                };
                star = Some((at, taken + 1));
                (p, t) = (at + 1, taken + 1);
            }
        }
    }
    pattern[p..].iter().all(|each| *each == b'*')
}

#[cfg(test)]
mod tests {
    use russh::keys::EcdsaCurve;

    use super::*;

    const ONE: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const OTHER: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF";

    fn says(file: &str, host: &str, port: u16) -> Says {
        Known::of(file, host, port).says(&ONE.parse().unwrap())
    }

    #[test]
    fn a_line_names_its_hosts_by_patterns() {
        let known = |hosts: &str, host: &str, port: u16| {
            says(&format!("{hosts} {ONE} a comment\n"), host, port) == Says::Known
        };
        assert!(known("attic,10.0.0.7", "10.0.0.7", 22));
        assert!(known("*.lan", "Attic.LAN", 22));
        assert!(known("10.0.0.?", "10.0.0.7", 22));
        assert!(known("[attic]:2222", "attic", 2222));
        assert!(known("[*.lan]:2222", "attic.lan", 2222));
        assert!(!known("attic", "attic", 2222));
        assert!(!known("*.lan,!attic.lan", "attic.lan", 22));
        assert!(!known("*.lan", "lan", 22));
        assert!(!known("# attic", "attic", 22));
    }

    #[test]
    fn a_hashed_name_is_that_of_one_host() {
        let file = format!("|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak= {ONE}");
        assert_eq!(says(&file, "example.com", 22), Says::Known);
        assert_eq!(says(&file, "example.org", 22), Says::Unlisted(vec![]));
    }

    #[test]
    fn a_key_is_known_changed_or_revoked() {
        assert_eq!(says(&format!("\nh {OTHER}"), "h", 22), Says::Changed(2));
        assert_eq!(says(&format!("h {OTHER}\nh {ONE}"), "h", 22), Says::Known);
        let revoked = format!("h {ONE}\n@revoked * {ONE}");
        assert_eq!(says(&revoked, "h", 22), Says::Revoked(2));
        // Another key that is revoked says nothing about this one.
        let another = format!("@revoked * {OTHER}");
        assert_eq!(says(&another, "h", 22), Says::Unlisted(vec![]));
        let authority = format!("@cert-authority * {ONE}");
        assert_eq!(says(&authority, "h", 22), Says::Unlisted(vec![]));
        assert_eq!(says("h ssh-ed25519 !!", "h", 22), Says::Unlisted(vec![1]));
    }

    #[test]
    fn the_kinds_that_are_known_are_asked_for_first() {
        let curve = Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        };
        let kinds = [curve.clone(), Algorithm::Ed25519];
        let known = Known::of(&format!("h {ONE}"), "h", 22);
        assert_eq!(known.first(&kinds), [Algorithm::Ed25519, curve]);
        assert_eq!(Known::default().first(&kinds), kinds);
    }
}
