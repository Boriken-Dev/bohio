//! What the provider needs of a store: named entries of bytes, and a way to list them where the system can.

use core::fmt;

use zeroize::Zeroizing;

use crate::others::Other;

/// Why a store call did not give what was asked. Never holds a value or the system's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The store is locked or refuses this process; a person has to open it in the system.
    Locked,
    /// There is no store here, or it was not opened; says why.
    Unavailable(String),
    /// The system asked the person, who closed its window or gave another password.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Dismissed,
    /// The store did not answer just now.
    Unreachable,
    /// The store refused an entry (too long, not allowed).
    Refused,
    /// What the store holds is not what this provider wrote.
    Damaged(&'static str),
}

/// A store of named entries of bytes, all under one service.
pub(crate) trait Vault: Send + Sync + fmt::Debug {
    /// The entry `user`, or none when there is none.
    fn get(&self, user: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Fault>;
    /// Keeps `bytes` as the entry `user`, replacing one that is there.
    fn set(&self, user: &str, bytes: &[u8]) -> Result<(), Fault>;
    /// Takes the entry `user` away; one that is not there is no fault.
    fn delete(&self, user: &str) -> Result<(), Fault>;
    /// Whether this store can name its entries.
    fn can_list(&self) -> bool;
    /// The names of every entry under the service. Only a store that [`can_list`](Vault::can_list) answers.
    fn users(&self) -> Result<Vec<String>, Fault>;
    /// What other programs keep in the store. Only a store that [`can_list`](Vault::can_list) answers.
    fn others(&self) -> Result<Vec<Other>, Fault>;
    /// The value of the entry of another program that is called `name`, or none when there is none.
    fn other(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Fault>;
    /// Takes the entry of another program that is called `name` away, and whether there was one.
    fn forget_other(&self, name: &str) -> Result<bool, Fault>;
    /// Whether the store is locked, asked without a call that could prompt or wait for a person.
    fn is_locked(&self) -> Result<Standing, Fault>;
    /// Asks the system to show its window that opens the store, and returns once the system has the request, without
    /// waiting for the person.
    /// A window already up is not made again.
    fn request_unlock(&self) -> Result<Requested, Fault>;
    /// Whether [`open_with`](Self::open_with) can hand this store a password.
    fn takes_password(&self) -> bool;
    /// Hands the store `password`, which opens it or makes one that is not there yet. Whether it opened is asked after.
    fn open_with(&self, password: &str) -> Result<(), Fault>;
    /// Looks at the store itself the next time it is asked how it stands: somebody may have opened it just now.
    fn look_again(&self);
}

/// What a store can say of its lock without a call that could ask a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "Locked and NoKeyring are read only where the store can be asked"
)]
pub(crate) enum Standing {
    /// It is open: a call is answered.
    Open,
    /// It is locked: a call would ask the person to open it.
    Locked,
    /// There is no keyring yet: the first password a person gives makes one.
    NoKeyring,
    /// The store has no way to say without a call that may prompt.
    Unknown,
}

/// What asking the system to open its store came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "Asked and Dismissed come only from a store with a window to ask for"
)]
pub(crate) enum Requested {
    /// It is open already, or is never locked.
    Open,
    /// The system's window is up (this call or an earlier one made it); a person answers it there.
    Asked,
    /// The person closed the window without opening the store.
    Dismissed,
    /// The store cannot be asked: its own prompt appears when it is next used.
    ByUse,
}
