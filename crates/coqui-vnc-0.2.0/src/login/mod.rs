//! From the first byte to the desktop: the version, the security, and who is asking.

mod channel;
mod password;
mod rsa_aes;
#[cfg(test)]
mod tests;
mod trust;

use core::time::Duration;

use rsa::BigUint;

pub(crate) use channel::Channel;
pub use coqui_sslcontext::Trust;

use crate::Error;
use crate::session::Desktop;
use crate::wire::{Reader, Stop};
use channel::Tls as TlsChannel;
use password::Group;
use rsa_aes::{Exchange, Offer, Variant};

/// The longest reason of a refusal that is taken.
const LONGEST_REASON: u32 = 64 * 1024;

/// The numbers of the kinds of security that are known here.
mod security {
    pub(super) const NONE: u32 = 1;
    pub(super) const VNC: u32 = 2;
    pub(super) const RSA_AES: u32 = 5;
    pub(super) const RSA_AES_LOGIN_ONLY: u32 = 6;
    pub(super) const VENCRYPT: u32 = 19;
    pub(super) const DIFFIE_HELLMAN: u32 = 30;
    pub(super) const MS_LOGON_2: u32 = 113;
    pub(super) const RSA_AES_256: u32 = 129;
    pub(super) const RSA_AES_256_LOGIN_ONLY: u32 = 130;

    /// The one of VeNCrypt that sends a user name and a password as they are.
    pub(super) const PLAIN: u32 = 256;
    /// Those of VeNCrypt that begin TLS without a certificate, which protects from nobody who can stand in between.
    pub(super) const ANONYMOUS: [u32; 5] = [257, 258, 259, 264, 266];
    pub(super) const X509_NONE: u32 = 260;
    pub(super) const X509_VNC: u32 = 261;
    pub(super) const X509_PLAIN: u32 = 262;
}

/// Whether to use TLS where a server has it.
#[derive(Debug, Clone)]
pub enum Tls {
    /// Never.
    Never,
    /// Where the server has a certificate to show.
    Preferred(Trust),
    /// Always. A server without a certificate is not logged into.
    Required(Trust),
}

impl Default for Tls {
    fn default() -> Self {
        Self::Preferred(Trust::System)
    }
}

/// What a person logs in with, where a server takes several.
///
/// macOS shows the desktop at its screen to who knows its VNC password, and a user's own to who names an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SignIn {
    /// Whatever is best protected.
    #[default]
    Any,
    /// The password of the server, with no user name.
    Password,
    /// A user name and a password.
    Account,
}

impl SignIn {
    /// Whether this kind of security asks for that. What RSA-AES asks for is only known later, and no login asks for nothing.
    fn takes(self, kind: u32) -> bool {
        match self {
            Self::Any => true,
            Self::Password => !matches!(
                kind,
                security::DIFFIE_HELLMAN
                    | security::X509_PLAIN
                    | security::PLAIN
                    | security::MS_LOGON_2
            ),
            Self::Account => !matches!(kind, security::VNC | security::X509_VNC),
        }
    }
}

/// How to log in.
#[derive(Debug, Clone)]
pub struct LoginOptions {
    server_name: String,
    tls: Tls,
    shared: bool,
    exposed: bool,
    sign_in: SignIn,
    limit: Duration,
}

impl LoginOptions {
    /// The defaults, for a server whose certificate is to be issued to `server_name`: a DNS name or an address.
    #[must_use]
    pub fn new(server_name: impl Into<String>) -> Self {
        Self {
            server_name: server_name.into(),
            tls: Tls::default(),
            shared: true,
            exposed: false,
            sign_in: SignIn::Any,
            limit: Duration::from_secs(30),
        }
    }

    /// Whether to use TLS.
    #[must_use]
    pub fn tls(mut self, tls: Tls) -> Self {
        self.tls = tls;
        self
    }

    /// Whether others may stay connected. By default they may.
    #[must_use]
    pub fn shared(mut self, shared: bool) -> Self {
        self.shared = shared;
        self
    }

    /// What the person logs in with. A server that takes only something else is not logged into.
    #[must_use]
    pub fn sign_in(mut self, sign_in: SignIn) -> Self {
        self.sign_in = sign_in;
        self
    }

    /// Whether to use MS-Logon II, or VeNCrypt's login without encryption, where the server has nothing better. Whoever
    /// records either can read the user name and the password from it. By default neither is used.
    #[must_use]
    pub fn exposed_password(mut self, exposed: bool) -> Self {
        self.exposed = exposed;
        self
    }

    /// How long a [`crate::Client`] waits for each answer of the server, 30 seconds by default. What the program takes to
    /// answer a question does not count. Once the login is accepted, the desktop may take a minute and a half.
    #[must_use]
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    #[cfg(feature = "tokio")]
    pub(crate) fn limit(&self) -> Duration {
        self.limit
    }

    /// The best of what a server has to offer, or why there is none.
    fn choose(&self, offered: &[u32]) -> Result<u32, Error> {
        let has = |kind: &u32| offered.contains(kind);
        let mut order = Vec::new();
        if !matches!(self.tls, Tls::Never) {
            order.extend([
                security::VENCRYPT,
                security::X509_VNC,
                security::X509_PLAIN,
                security::X509_NONE,
            ]);
        }
        if !matches!(self.tls, Tls::Required(_)) {
            order.extend([
                security::RSA_AES_256,
                security::RSA_AES,
                security::RSA_AES_256_LOGIN_ONLY,
                security::RSA_AES_LOGIN_ONLY,
                security::DIFFIE_HELLMAN,
                security::VNC,
                security::NONE,
            ]);
            if self.exposed {
                // Within VeNCrypt, which without TLS is of use for nothing else.
                order.extend([security::MS_LOGON_2, security::PLAIN, security::VENCRYPT]);
            }
        }
        order
            .into_iter()
            .filter(|kind| self.sign_in.takes(*kind))
            .find(has)
            .ok_or_else(|| Error::NoCommonSecurity {
                offered: offered.to_vec(),
                anonymous_tls: security::ANONYMOUS.iter().any(has),
            })
    }
}

/// Who logs in.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Credentials {
    /// The user name. Not used by servers that know only a password.
    pub username: String,
    /// The password.
    pub password: String,
}

impl Credentials {
    /// A user name and a password.
    #[must_use]
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
        }
    }
}

impl core::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Credentials").finish_non_exhaustive()
    }
}

/// Something only the program, or the person at it, can answer. Nothing is sent until it does.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Question {
    /// Whether the server's certificate is trusted. To be answered with [`Login::trust`].
    Certificate {
        /// The certificates in DER, the server's own first.
        certificates: Vec<Vec<u8>>,
        /// What is wrong with them. `None` where an authority vouches for them.
        problem: Option<String>,
    },
    /// Whether this RSA key is the server's. No authority can vouch for it, so it is to be compared with what is known.
    /// To be answered with [`Login::trust`].
    ServerKey {
        /// The key as it was sent. Worth keeping, to recognise the server by.
        key: Vec<u8>,
        /// The short form that other clients show.
        fingerprint: String,
    },
    /// Who logs in. To be answered with [`Login::log_in`].
    Credentials {
        /// Whether a user name is wanted beside the password.
        username: bool,
        /// Whether they will travel encrypted, to a server that has proved who it is.
        protected: bool,
    },
}

/// The version of the protocol that is spoken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Version {
    #[default]
    V3_3,
    V3_7,
    V3_8,
}

impl Version {
    /// The version to answer with. A higher one than 3.8 is answered with that, an unknown lower one with 3.3.
    fn read(input: &mut Reader<'_>) -> Result<Self, Stop> {
        let line = input.array::<12>()?;
        let number = |digits: &[u8]| core::str::from_utf8(digits).ok()?.parse::<u16>().ok();
        let known = line.starts_with(b"RFB ") && line[7] == b'.' && line[11] == b'\n';
        let (Some(major), Some(minor), true) = (number(&line[4..7]), number(&line[8..11]), known)
        else {
            return Err(Error::Malformed("this is not a VNC server").into());
        };
        Ok(match (major, minor) {
            (4.., _) | (3, 8..) => Self::V3_8,
            (3, 7) => Self::V3_7,
            _ => Self::V3_3,
        })
    }

    fn line(self) -> &'static [u8; 12] {
        match self {
            Self::V3_3 => b"RFB 003.003\n",
            Self::V3_7 => b"RFB 003.007\n",
            Self::V3_8 => b"RFB 003.008\n",
        }
    }
}

/// What the next bytes are, or what is waited for.
#[derive(Debug, Default)]
enum Stage {
    #[default]
    Version,
    /// The kinds of security, of which the client chooses.
    Kinds,
    /// The kind that a server of version 3.3 has chosen.
    OnlyKind,
    /// Why the server wants nothing to do with this client.
    Refusal,

    VencryptVersion,
    VencryptAccepted,
    VencryptKinds,
    /// Whether TLS may begin, and the login inside it.
    TlsAccepted(u32),
    /// The TLS handshake.
    TlsHandshake(u32),
    /// The program looks at the certificate.
    TlsTrusted(u32),

    RsaKey(Variant),
    /// The program looks at the key.
    RsaTrusted(Offer),
    RsaRandom(Box<Exchange>),
    RsaHash(Variant, Vec<u8>),
    RsaWanted(Variant),
    /// The login, with a user name or without.
    RsaLogin(Variant, bool),

    Challenge,
    ChallengeLogin([u8; 16]),
    Group,
    GroupLogin(Group),
    ShortGroup,
    ShortGroupLogin(Group),
    PlainLogin,

    /// Whether the login succeeded.
    Result,
    /// Why it did not.
    Failure,
    Desktop,
    Done(Desktop),
    Failed,
}

/// The client's side of the login.
///
/// As [`crate::Session`], it does no input or output of its own: bytes go into [`Login::receive`] and come out of
/// [`Login::take_output`]. When [`Login::question`] has something, the program answers it; when [`Login::is_done`],
/// [`crate::Connection::new`] goes on from there.
#[derive(Debug)]
pub struct Login {
    options: LoginOptions,
    version: Version,
    stage: Stage,
    question: Option<Question>,
    channel: Channel,
    /// What has arrived and is not read, out of the channel.
    arrived: Vec<u8>,
    /// What is to be sent, already in the channel.
    output: Vec<u8>,
}

impl Login {
    /// The beginning of a connection.
    #[must_use]
    pub fn new(options: LoginOptions) -> Self {
        Self {
            options,
            version: Version::default(),
            stage: Stage::default(),
            question: None,
            channel: Channel::default(),
            arrived: Vec::new(),
            output: Vec::new(),
        }
    }

    /// Takes in bytes from the server, however they are cut.
    ///
    /// # Errors
    ///
    /// Why the login failed. It cannot go on after that.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.channel
            .open(bytes, &mut self.arrived, &mut self.output)?;
        self.advance()
    }

    /// What is to be sent to the server, which is then forgotten here.
    #[must_use = "the server waits for it"]
    pub fn take_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.output)
    }

    /// What the program has to answer before the login goes on.
    #[must_use]
    pub fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }

    /// Whether the server has accepted the login. What is missing then is the desktop.
    #[must_use]
    pub fn is_accepted(&self) -> bool {
        matches!(self.stage, Stage::Desktop | Stage::Done(_))
    }

    /// Whether the login is complete.
    #[must_use]
    pub fn is_done(&self) -> bool {
        matches!(self.stage, Stage::Done(_))
    }

    /// Whether everything is encrypted from here on.
    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        self.channel.is_encrypted()
    }

    /// Answers that the certificate or the key is the server's. Where it is not, there is nothing to answer: the
    /// connection is to be closed.
    ///
    /// # Errors
    ///
    /// Why the login failed.
    pub fn trust(&mut self) -> Result<(), Error> {
        self.stage = match core::mem::take(&mut self.stage) {
            Stage::TlsTrusted(kind) => self.begin(kind)?,
            Stage::RsaTrusted(offer) => {
                let exchange = offer.accept(&mut self.output)?;
                Stage::RsaRandom(Box::new(exchange))
            }
            other => other,
        };
        self.advance()
    }

    /// Answers who logs in.
    ///
    /// # Errors
    ///
    /// Why the login failed.
    pub fn log_in(&mut self, who: &Credentials) -> Result<(), Error> {
        let mut plain = Vec::new();
        match core::mem::take(&mut self.stage) {
            Stage::ChallengeLogin(challenge) => {
                plain.extend(password::answer(challenge, &who.password));
            }
            Stage::GroupLogin(group) => group.login(who, &mut plain)?,
            Stage::ShortGroupLogin(group) => group.short_login(who, &mut plain)?,
            Stage::PlainLogin => {
                for value in [&who.username, &who.password] {
                    plain.extend((value.len() as u32).to_be_bytes());
                }
                plain.extend(who.username.bytes().chain(who.password.bytes()));
            }
            Stage::RsaLogin(variant, username) => {
                let username = if username { who.username.as_str() } else { "" };
                for value in [username, &who.password] {
                    let size = u8::try_from(value.len()).map_err(|_| Error::TooLarge {
                        what: "the user name or the password",
                        size: value.len() as u64,
                    })?;
                    plain.push(size);
                    plain.extend(value.bytes());
                }
                self.channel.seal(&plain, &mut self.output)?;
                plain.clear();
                if !variant.whole {
                    self.channel = Channel::Plain;
                }
            }
            other => {
                self.stage = other;
                return Ok(());
            }
        }
        self.channel.seal(&plain, &mut self.output)?;
        self.stage = Stage::Result;
        self.advance()
    }

    /// Why the login failed, when the server has closed the connection.
    #[must_use]
    pub fn closed(&self) -> Error {
        match self.stage {
            // A server need not say more than that.
            Stage::Failure => Error::LoginFailed(None),
            Stage::Refusal => Error::Refused(None),
            _ => Error::Closed,
        }
    }

    /// What there is after the login: the desktop, the channel, and bytes that arrived too early.
    pub(crate) fn finish(self) -> Option<(Desktop, Channel, Vec<u8>, Vec<u8>)> {
        let Stage::Done(desktop) = self.stage else {
            return None;
        };
        Some((desktop, self.channel, self.arrived, self.output))
    }

    fn advance(&mut self) -> Result<(), Error> {
        loop {
            self.question = self.ask();
            if self.question.is_some() || self.is_done() {
                return Ok(());
            }
            let arrived = core::mem::take(&mut self.arrived);
            let mut input = Reader::new(&arrived);
            let next = self.step(&mut input);
            let read = input.taken();
            match next {
                Ok(stage) => {
                    self.arrived.extend_from_slice(&arrived[read..]);
                    self.stage = stage;
                }
                Err(Stop::Short(_)) => {
                    self.arrived = arrived;
                    return Ok(());
                }
                Err(Stop::Failed(error)) => {
                    self.stage = Stage::Failed;
                    return Err(error);
                }
            }
        }
    }

    fn ask(&self) -> Option<Question> {
        let credentials = |username| Question::Credentials {
            username,
            protected: self.channel.is_encrypted(),
        };
        Some(match &self.stage {
            Stage::TlsTrusted(_) => {
                let Channel::Tls(tls) = &self.channel else {
                    return None;
                };
                let (certificates, problem) = tls.certificates();
                Question::Certificate {
                    certificates: certificates.iter().map(|one| one.to_vec()).collect(),
                    problem,
                }
            }
            Stage::RsaTrusted(offer) => Question::ServerKey {
                key: offer.key().to_vec(),
                fingerprint: rsa_aes::fingerprint(offer.key()),
            },
            Stage::RsaLogin(_, username) => credentials(*username),
            Stage::ChallengeLogin(_) => credentials(false),
            Stage::GroupLogin(_) | Stage::ShortGroupLogin(_) | Stage::PlainLogin => {
                credentials(true)
            }
            _ => return None,
        })
    }

    /// Sends the byte that chooses a kind of security, and says what follows.
    fn begin(&mut self, kind: u32) -> Result<Stage, Error> {
        let variant = |long, whole| Stage::RsaKey(Variant { long, whole });
        Ok(match kind {
            security::NONE if self.version < Version::V3_8 => self.enter()?,
            security::NONE | security::X509_NONE => Stage::Result,
            security::VNC | security::X509_VNC => Stage::Challenge,
            security::X509_PLAIN | security::PLAIN => Stage::PlainLogin,
            security::RSA_AES => variant(false, true),
            security::RSA_AES_LOGIN_ONLY => variant(false, false),
            security::RSA_AES_256 => variant(true, true),
            security::RSA_AES_256_LOGIN_ONLY => variant(true, false),
            security::DIFFIE_HELLMAN => Stage::Group,
            security::MS_LOGON_2 => Stage::ShortGroup,
            security::VENCRYPT => Stage::VencryptVersion,
            _ => return Err(Error::Malformed("a kind of security that was not offered")),
        })
    }

    /// Asks for the desktop.
    fn enter(&mut self) -> Result<Stage, Error> {
        let shared = [u8::from(self.options.shared)];
        self.channel.seal(&shared, &mut self.output)?;
        Ok(Stage::Desktop)
    }

    /// Changes the channel. What has arrived beyond this point came through the new one.
    fn enter_channel(&mut self, channel: Channel, input: &mut Reader<'_>) -> Result<(), Stop> {
        self.channel = channel;
        let rest = input.bytes(input.rest())?;
        self.channel
            .open(rest, &mut self.arrived, &mut self.output)?;
        Ok(())
    }

    /// Reads what the stage waits for. Nothing changes where it has not all arrived.
    fn step(&mut self, input: &mut Reader<'_>) -> Result<Stage, Stop> {
        Ok(match &self.stage {
            Stage::Version => {
                self.version = Version::read(input)?;
                self.output.extend(self.version.line());
                if self.version == Version::V3_3 {
                    Stage::OnlyKind
                } else {
                    Stage::Kinds
                }
            }
            Stage::Kinds => {
                let count = input.u8()?;
                if count == 0 {
                    return Ok(Stage::Refusal);
                }
                let offered = input.bytes(count.into())?;
                let offered: Vec<u32> = offered.iter().copied().map(u32::from).collect();
                let kind = self.options.choose(&offered)?;
                self.output.push(kind as u8);
                self.begin(kind)?
            }
            Stage::OnlyKind => match input.u32()? {
                0 => Stage::Refusal,
                kind => {
                    let kind = self.options.choose(&[kind])?;
                    self.begin(kind)?
                }
            },
            Stage::Refusal => return Err(Error::Refused(reason(input)?).into()),

            Stage::VencryptVersion => {
                let version: [u8; 2] = input.array()?;
                if version < [0, 2] {
                    return Err(Error::Malformed("a version of VeNCrypt before 0.2").into());
                }
                self.output.extend([0, 2]);
                Stage::VencryptAccepted
            }
            Stage::VencryptAccepted => match input.u8()? {
                0 => Stage::VencryptKinds,
                _ => return Err(Error::Malformed("a refused version of VeNCrypt").into()),
            },
            Stage::VencryptKinds => {
                let count = input.u8()?;
                let mut offered = Vec::with_capacity(count.into());
                for _ in 0..count {
                    offered.push(input.u32()?);
                }
                offered.retain(|kind| *kind != security::VENCRYPT);
                let kind = self.options.choose(&offered)?;
                self.output.extend(kind.to_be_bytes());
                if kind > security::PLAIN {
                    Stage::TlsAccepted(kind)
                } else {
                    self.begin(kind)?
                }
            }
            &Stage::TlsAccepted(kind) => {
                if input.u8()? != 1 {
                    return Err(Error::Refused(None).into());
                }
                let (Tls::Preferred(trust) | Tls::Required(trust)) = &self.options.tls else {
                    return Err(Error::Ended.into());
                };
                let tls = TlsChannel::new(&self.options.server_name, trust, &mut self.output)?;
                self.enter_channel(Channel::Tls(Box::new(tls)), input)?;
                Stage::TlsHandshake(kind)
            }
            &Stage::TlsHandshake(kind) => match &self.channel {
                Channel::Tls(tls) if tls.is_ready() => Stage::TlsTrusted(kind),
                _ => return Err(Stop::Short(1)),
            },

            &Stage::RsaKey(variant) => Stage::RsaTrusted(Offer::read(variant, input)?),
            Stage::RsaRandom(exchange) => {
                let agreed = exchange.read(input)?;
                self.enter_channel(Channel::Aes(Box::new(agreed.channel)), input)?;
                self.channel.seal(&agreed.ours, &mut self.output)?;
                Stage::RsaHash(agreed.variant, agreed.theirs)
            }
            Stage::RsaHash(variant, expected) => {
                if input.bytes(variant.hash_size())? != expected {
                    return Err(Error::Malformed("a login that somebody else relays").into());
                }
                Stage::RsaWanted(*variant)
            }
            &Stage::RsaWanted(variant) => match input.u8()? {
                1 => Stage::RsaLogin(variant, true),
                2 => Stage::RsaLogin(variant, false),
                _ => return Err(Error::Malformed("an unknown RSA-AES login").into()),
            },

            Stage::Challenge => Stage::ChallengeLogin(input.array()?),
            Stage::Group => Stage::GroupLogin(Group::read(input)?),
            Stage::ShortGroup => Stage::ShortGroupLogin(Group::read_short(input)?),

            Stage::Result => match input.u32()? {
                0 => self.enter()?,
                _ if self.version < Version::V3_8 => return Err(Error::LoginFailed(None).into()),
                _ => Stage::Failure,
            },
            Stage::Failure => return Err(Error::LoginFailed(reason(input)?).into()),
            Stage::Desktop => Stage::Done(Desktop::read(input)?),
            Stage::Failed => return Err(Error::Ended.into()),
            // These wait for the program, or for nothing.
            Stage::TlsTrusted(_)
            | Stage::RsaTrusted(_)
            | Stage::RsaLogin(..)
            | Stage::ChallengeLogin(_)
            | Stage::GroupLogin(_)
            | Stage::ShortGroupLogin(_)
            | Stage::PlainLogin
            | Stage::Done(_) => return Err(Stop::Short(1)),
        })
    }
}

/// What a server says about a refusal. `None` where it says nothing.
fn reason(input: &mut Reader<'_>) -> Result<Option<String>, Stop> {
    let size = input.u32()?;
    if size > LONGEST_REASON {
        return Ok(None);
    }
    let reason = String::from_utf8_lossy(input.bytes(size as usize)?);
    let reason = reason.trim_matches(|letter: char| letter.is_whitespace() || letter == '\0');
    Ok((!reason.is_empty()).then(|| reason.to_owned()))
}

/// A number in exactly `size` bytes, the highest first.
fn fixed(number: &BigUint, size: usize) -> Vec<u8> {
    let bytes = number.to_bytes_be();
    let mut fixed = vec![0; size.saturating_sub(bytes.len())];
    fixed.extend(bytes);
    fixed
}
