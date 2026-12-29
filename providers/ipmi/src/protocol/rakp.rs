//! Signing in: Open Session and the four RAKP messages (IPMI 2.0, sections 13.17 to 13.31).
//!
//! An answer with a status other than 0 may stop behind the first fields, so it is read before the rest is asked for.

use super::crypto::Suite;

/// The role byte asks for the account by its name alone, not by name and privilege.
const BY_NAME: u8 = 0x10;

fn u32_at(payload: &[u8], at: usize) -> Option<u32> {
    let bytes = payload.get(at..at + 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The status of an answer to the message with `tag` that was sent for the console id `console`. `None` when it is the
/// answer to something else.
fn status(payload: &[u8], tag: u8, console_at: usize, console: u32) -> Option<u8> {
    if payload.first() != Some(&tag) {
        return None;
    }
    let status = *payload.get(1)?;
    (status != 0 || u32_at(payload, console_at) == Some(console)).then_some(status)
}

/// The Open Session request: a suite is proposed, and the privilege is left to the account.
pub(super) fn open_request(tag: u8, console: u32, suite: Suite) -> Vec<u8> {
    let mut payload = vec![tag, 0, 0, 0];
    payload.extend(console.to_le_bytes());
    for (which, algorithm) in (0..).zip(suite.algorithms()) {
        payload.extend([which, 0, 0, 8, algorithm, 0, 0, 0]);
    }
    payload
}

/// What the controller agreed to.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Accepted {
    pub(super) controller: u32,
    /// The authentication, integrity and confidentiality algorithms it names.
    pub(super) algorithms: [u8; 3],
}

/// The answer to [`open_request`]: what was agreed to, or the status it was refused with.
pub(super) fn open_response(payload: &[u8], tag: u8, console: u32) -> Option<Result<Accepted, u8>> {
    let status = status(payload, tag, 4, console)?;
    if status != 0 {
        return Some(Err(status));
    }
    let algorithm = |at: usize| Some(payload.get(at)? & 0x3F);
    Some(Ok(Accepted {
        controller: u32_at(payload, 8)?,
        algorithms: [algorithm(16)?, algorithm(24)?, algorithm(32)?],
    }))
}

/// What both sides of one sign-in know, and what each proves with it.
pub(super) struct Handshake<'a> {
    pub(super) suite: Suite,
    pub(super) console: u32,
    pub(super) controller: u32,
    pub(super) ours: [u8; 16],
    pub(super) theirs: [u8; 16],
    pub(super) guid: [u8; 16],
    /// The privilege asked for, without [`BY_NAME`].
    pub(super) privilege: u8,
    /// At most 16 bytes.
    pub(super) user: &'a [u8],
}

/// The second message: what the controller sends to be believed.
#[derive(Debug)]
pub(super) struct Second {
    theirs: [u8; 16],
    guid: [u8; 16],
    code: Vec<u8>,
}

impl Handshake<'_> {
    fn role(&self) -> [u8; 2] {
        let length = u8::try_from(self.user.len()).expect("a user name is at most 16 bytes");
        [self.privilege | BY_NAME, length]
    }

    /// The first message: who signs in, and a number of our own.
    pub(super) fn first(&self, tag: u8) -> Vec<u8> {
        let [role, length] = self.role();
        let mut payload = vec![tag, 0, 0, 0];
        payload.extend(self.controller.to_le_bytes());
        payload.extend(self.ours);
        payload.extend([role, 0, 0, length]);
        payload.extend_from_slice(self.user);
        payload
    }

    /// The answer to [`Handshake::first`], or the status it was refused with.
    pub(super) fn second(&self, payload: &[u8], tag: u8) -> Option<Result<Second, u8>> {
        let status = status(payload, tag, 4, self.console)?;
        if status != 0 {
            return Some(Err(status));
        }
        Some(Ok(Second {
            theirs: payload.get(8..24)?.try_into().ok()?,
            guid: payload.get(24..40)?.try_into().ok()?,
            code: payload.get(40..40 + self.suite.digest_len())?.to_vec(),
        }))
    }

    /// Takes in the second message. Whether it proves that the controller knows the password, or, which cannot be told
    /// apart, that the password is the one the account has.
    pub(super) fn take(&mut self, second: &Second, password: &[u8]) -> bool {
        self.theirs = second.theirs;
        self.guid = second.guid;
        let parts: [&[u8]; 7] = [
            &self.console.to_le_bytes(),
            &self.controller.to_le_bytes(),
            &self.ours,
            &self.theirs,
            &self.guid,
            &self.role(),
            self.user,
        ];
        let length = self.suite.digest_len();
        self.suite.proves(password, &parts, &second.code, length)
    }

    /// The session integrity key.
    pub(super) fn key(&self, password: &[u8]) -> Vec<u8> {
        let parts: [&[u8]; 4] = [&self.ours, &self.theirs, &self.role(), self.user];
        self.suite.mac(password, &parts)
    }

    /// The third message: our proof that we know the password. A `status` other than 0 gives the sign-in up.
    pub(super) fn third(&self, tag: u8, status: u8, password: &[u8]) -> Vec<u8> {
        let mut payload = vec![tag, status, 0, 0];
        payload.extend(self.controller.to_le_bytes());
        if status == 0 {
            let parts: [&[u8]; 4] = [
                &self.theirs,
                &self.console.to_le_bytes(),
                &self.role(),
                self.user,
            ];
            payload.extend(self.suite.mac(password, &parts));
        }
        payload
    }

    /// The answer to [`Handshake::third`]: the controller's check of the key, or the status it refused with.
    pub(super) fn fourth(&self, payload: &[u8], tag: u8) -> Option<Result<Vec<u8>, u8>> {
        let status = status(payload, tag, 4, self.console)?;
        if status != 0 {
            return Some(Err(status));
        }
        Some(Ok(payload.get(8..8 + self.suite.code_len())?.to_vec()))
    }

    /// Whether `check` shows that the controller has the session integrity key `key`.
    pub(super) fn confirmed(&self, key: &[u8], check: &[u8]) -> bool {
        let parts: [&[u8]; 3] = [&self.ours, &self.controller.to_le_bytes(), &self.guid];
        let length = self.suite.code_len();
        self.suite.proves(key, &parts, check, length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handshake() -> Handshake<'static> {
        Handshake {
            suite: Suite::Sha1,
            console: 0x0403_0201,
            controller: 0x0807_0605,
            ours: [0xAA; 16],
            theirs: [0; 16],
            guid: [0; 16],
            privilege: 3,
            user: b"root",
        }
    }

    #[test]
    fn the_open_request_proposes_one_algorithm_of_each_kind() {
        assert_eq!(
            open_request(7, 0x0403_0201, Suite::Sha256),
            [
                7, 0, 0, 0, 1, 2, 3, 4, 0, 0, 0, 8, 3, 0, 0, 0, 1, 0, 0, 8, 4, 0, 0, 0, 2, 0, 0, 8,
                1, 0, 0, 0
            ]
        );
    }

    #[test]
    fn a_refusal_that_stops_early_is_still_a_refusal() {
        let refused = [7, 0x11, 0, 0, 1, 2, 3, 4];
        assert_eq!(open_response(&refused, 7, 0x0403_0201), Some(Err(0x11)));
        assert_eq!(
            open_response(&refused[..2], 7, 0x0403_0201),
            Some(Err(0x11))
        );
        assert_eq!(open_response(&refused, 8, 0x0403_0201), None);
        let mut other = [0; 36];
        other[0] = 7;
        assert_eq!(open_response(&other, 7, 0x0403_0201), None, "not for us");
    }

    #[test]
    fn the_first_message_names_the_account_and_the_privilege() {
        let first = handshake().first(9);
        assert_eq!(first[..8], [9, 0, 0, 0, 5, 6, 7, 8]);
        assert_eq!(first[8..24], [0xAA; 16]);
        assert_eq!(first[24..28], [0x13, 0, 0, 4]);
        assert_eq!(&first[28..], b"root");
    }

    #[test]
    fn any_bytes_are_refused_without_a_panic() {
        let handshake = handshake();
        for round in 0..2000 {
            let mut bytes: Vec<u8> = (0..round % 80).map(|_| rand::random()).collect();
            if round % 2 == 0 && bytes.len() >= 8 {
                bytes[..2].copy_from_slice(&[1, 0]);
                bytes[4..8].copy_from_slice(&handshake.console.to_le_bytes());
            }
            let _ = open_response(&bytes, 1, handshake.console);
            let _ = handshake.second(&bytes, 1);
            let _ = handshake.fourth(&bytes, 1);
        }
    }
}
