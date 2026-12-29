//! IPMI 2.0 over LAN (RMCP+) as a client: a session on a management controller, its chassis power commands and its
//! serial console. It knows nothing of Bohío.
//!
//! The packets are encoded and decoded by functions that do no input or output (`rmcp`, `packet`, `rakp`, `message`,
//! `sol`); `session` and `console` own the socket.

mod console;
mod crypto;
mod message;
mod packet;
mod rakp;
mod rmcp;
mod session;
mod sol;

use std::io;

pub(crate) use console::{BreakFailed, Console, Over, Read, Trouble};
pub(crate) use crypto::Suite;
pub(crate) use session::{Access, Account, Chassis, Level, Session, Timing};

/// The longest user name the protocol carries, in bytes.
pub(crate) const USER_BYTES: usize = 16;
/// The longest password the protocol carries, in bytes.
pub(crate) const PASSWORD_BYTES: usize = 20;

/// Why something asked of a management controller did not happen. No variant holds a name or a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub(crate) enum Error {
    #[error("nothing answers")]
    Silent,
    #[error("it answers a ping, but not IPMI over LAN")]
    NoLan,
    #[error("it does no IPMI 2.0")]
    NotIpmi2,
    #[error("it signs in with a BMC key, which is not supported")]
    KeyNeeded,
    #[error("it does not offer cipher suite {0}")]
    SuiteRefused(u16),
    #[error("it offers neither cipher suite 17 nor 3")]
    NoSuite,
    #[error("it proposes less than the cipher suite asked for")]
    Weakened,
    #[error("no session is free")]
    NoSlot,
    #[error("it has no account of that name")]
    NoSuchUser,
    #[error("it did not accept the password")]
    WrongPassword,
    #[error("it did not prove that it knows the password")]
    Unproven,
    #[error("the account may not do this at the privilege asked for")]
    Privilege,
    #[error("serial over LAN is switched off")]
    ConsoleOff,
    #[error("the console is in use")]
    ConsoleBusy,
    #[error("{step} was refused with status {status:#04x}")]
    Status { step: &'static str, status: u8 },
    #[error("{command} was refused with completion code {code:#04x}")]
    Completion { command: &'static str, code: u8 },
    #[error("an answer could not be read: {0}")]
    Malformed(&'static str),
    #[error("it stopped answering")]
    Lost,
    #[error("the network: {0}")]
    Network(io::ErrorKind),
}
