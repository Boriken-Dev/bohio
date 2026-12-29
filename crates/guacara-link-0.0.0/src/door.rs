//! A place on this computer that only this user can open, where one program of theirs listens for the others: a named pipe
//! on Windows, a socket elsewhere.

use batey::place::Place;

pub use batey::place::{
    Error as DoorError, Listener, PipeName, Stream, is_ours, knock, listen, named,
};

/// The variable that names where vaults are shared on this computer, for the programs that ask: the text [`named`] reads.
pub const VARIABLE: &str = "GUACARA_SOCK";

const PLACE: Place<'static> = Place::new("guacara").variable(VARIABLE);

/// This user's own door for `purpose`, a word such as `programs`: on Windows every user shares the names, so the name holds
/// the user's.
///
/// # Errors
///
/// When the system does not say who this user is, or has no folder for a socket.
pub fn name(purpose: &str) -> Result<PipeName, DoorError> {
    PLACE.usual(purpose)
}

/// Where a program asks for the vaults shared on this computer: the door `chosen` names, else the one [`VARIABLE`] names, else
/// this user's own for `programs`. An empty text names none.
///
/// # Errors
///
/// As [`named`] and [`name`]; a text that names no door is not passed over for the next one.
pub fn shared(chosen: Option<&str>) -> Result<PipeName, DoorError> {
    PLACE.find(chosen, "programs")
}
