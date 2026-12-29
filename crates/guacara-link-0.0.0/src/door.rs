//! A place on this computer that only this user can open, where one program of theirs listens for the others: a named pipe
//! on Windows, a socket elsewhere.

use core::fmt;

use coqui_transport_pipe::{Error as PipeError, current_user};

pub use coqui_transport_pipe::{Listener, PipeName, Stream};

/// The variable that names where vaults are shared on this computer, for the programs that ask: the text [`named`] reads.
pub const VARIABLE: &str = "GUACARA_SOCK";

/// Why a door could not be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DoorError {
    /// Nothing listens there.
    NotRunning,
    /// Something listens that is not this user's.
    NotOurs,
    /// Another program of this user listens there already.
    Taken,
    /// The system refused, in its words.
    Failed(String),
}

impl fmt::Display for DoorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => f.write_str("Guácara is not running, or does not listen there"),
            Self::NotOurs => f.write_str("what listens there does not belong to this user"),
            Self::Taken => f.write_str("another Guácara of this user already listens there"),
            Self::Failed(why) => write!(f, "the link could not be opened: {why}"),
        }
    }
}

impl core::error::Error for DoorError {}

impl From<PipeError> for DoorError {
    fn from(error: PipeError) -> Self {
        match error {
            PipeError::NotListening => Self::NotRunning,
            PipeError::NameTaken => Self::Taken,
            PipeError::AccessDenied => Self::NotOurs,
            error => Self::Failed(error.to_string()),
        }
    }
}

/// This user's own door for `purpose`, a word such as `programs`: on Windows every user shares the names, so the name holds
/// the user's.
///
/// # Errors
///
/// When the system does not say who this user is, or has no folder for a socket.
pub fn name(purpose: &str) -> Result<PipeName, DoorError> {
    let user = current_user().map_err(|error| DoorError::Failed(error.to_string()))?;
    Ok(PipeName::named(&format!("guacara-{purpose}-{user}"))?)
}

/// The door a text names: `pipe://NAME`, or `pipe:///PATH` for a socket at a path of its own, where there are sockets. `pipe:NAME`,
/// `unix:PATH` and a whole path are read too.
///
/// # Errors
///
/// When the text names none.
pub fn named(text: &str) -> Result<PipeName, DoorError> {
    let read = match text.strip_prefix("pipe://") {
        Some(path) if path.starts_with('/') => format!("unix:{path}"),
        Some(name) => format!("pipe:{name}"),
        None => text.to_owned(),
    };
    Ok(read.parse::<PipeName>()?)
}

/// Where a program asks for the vaults shared on this computer: the door `chosen` names, else the one [`VARIABLE`] names, else
/// this user's own for `programs`. An empty text names none.
///
/// # Errors
///
/// As [`named`] and [`name`]; a text that names no door is not passed over for the next one.
pub fn shared(chosen: Option<&str>) -> Result<PipeName, DoorError> {
    shared_or(chosen, std::env::var(VARIABLE).ok().as_deref())
}

fn shared_or(chosen: Option<&str>, variable: Option<&str>) -> Result<PipeName, DoorError> {
    let given = |text: Option<&str>| {
        text.map(str::trim)
            .filter(|text| !text.is_empty())
            .map(named)
    };
    given(chosen)
        .or_else(|| given(variable))
        .unwrap_or_else(|| name("programs"))
}

/// Listens at a door. The system lets only this user in.
///
/// # Errors
///
/// [`DoorError::Taken`] when another program does already.
pub fn listen(name: &PipeName) -> Result<Listener, DoorError> {
    Ok(Listener::bind(name)?)
}

/// Knocks: a connection to whatever listens at `name`, when that is this user's. Nothing was sent, and it has proved
/// nothing else yet.
///
/// # Errors
///
/// [`DoorError::NotRunning`] when nothing listens, [`DoorError::NotOurs`] when the system does not say it is this user's.
pub fn knock(name: &PipeName) -> Result<Stream, DoorError> {
    let stream = Stream::connect(name)?;
    if is_ours(&stream) {
        Ok(stream)
    } else {
        Err(DoorError::NotOurs)
    }
}

/// Whether the system says that this user is at the other end. Not being told counts as no.
#[must_use]
pub fn is_ours(stream: &Stream) -> bool {
    let ours = stream.peer().and_then(|peer| peer.is_current_user());
    matches!(ours, Ok(Some(true)))
}

#[cfg(test)]
mod tests {
    use super::{DoorError, name, named, shared_or};

    #[test]
    fn a_door_chosen_goes_before_the_variable_and_that_before_the_usual_one() {
        let (one, other) = ("pipe:guacara-one", "pipe://guacara-other");
        assert_eq!(named(other), named("pipe:guacara-other"));
        assert_eq!(named("pipe:///run/g.sock"), named("unix:/run/g.sock"));
        assert_eq!(named("pipe:///run/g.sock").is_ok(), cfg!(unix));
        assert_eq!(shared_or(Some(one), Some(other)), named(one));
        assert_eq!(shared_or(None, Some(other)), named(other));
        assert_eq!(shared_or(Some(" "), Some(other)), named(other));
        assert_eq!(shared_or(None, Some("")), name("programs"));
        assert_eq!(shared_or(None, None), name("programs"));
        let refused = shared_or(None, Some("no door"));
        assert!(matches!(refused, Err(DoorError::Failed(_))), "{refused:?}");
    }
}
