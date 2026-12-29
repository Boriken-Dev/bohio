//! Where one program of a user shares with the others on the same computer: a named pipe on Windows, a socket elsewhere, that only
//! this user can open.
//!
//! The system says whose program is at the other end, so nothing has to be typed or paired here. Which program it is it does not
//! say: that is for a key proven over the link, or for a person who is asked.

use std::fmt;

use coqui_transport_pipe::{Error as PipeError, current_user};

pub use coqui_transport_pipe::{Listener, PipeName, Stream};

/// Why a place cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Nothing listens there.
    NotRunning,
    /// Something listens that is not this user's.
    NotOurs,
    /// Another program of this user listens there already.
    Taken,
    /// A text names no place.
    NoPlace {
        /// The environment variable that holds the text, where it came from one.
        variable: Option<String>,
        /// What is wrong with it.
        why: String,
    },
    /// The system refused, in its words.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => f.write_str("the program is not running, or does not listen there"),
            Self::NotOurs => f.write_str("what listens there does not belong to this user"),
            Self::Taken => f.write_str("another program of this user already listens there"),
            Self::NoPlace {
                variable: Some(name),
                why,
            } => write!(f, "the environment variable {name} names no place: {why}"),
            Self::NoPlace {
                variable: None,
                why,
            } => write!(f, "the address names no place: {why}"),
            Self::Failed(why) => write!(f, "the link could not be opened: {why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<PipeError> for Error {
    fn from(error: PipeError) -> Self {
        match error {
            PipeError::NotListening => Self::NotRunning,
            PipeError::NameTaken => Self::Taken,
            PipeError::AccessDenied => Self::NotOurs,
            error => Self::Failed(error.to_string()),
        }
    }
}

/// Where an application shares, by the name of the application and the variable a user can name another place with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place<'a> {
    app: &'a str,
    variable: Option<&'a str>,
}

impl<'a> Place<'a> {
    /// The places of `app`, a word of letters, digits, `-` and `_` such as `books`. No variable names another.
    #[must_use]
    pub const fn new(app: &'a str) -> Self {
        Self {
            app,
            variable: None,
        }
    }

    /// Has the environment variable `name`, such as `BOOKS_SOCK`, name another place than the usual one, as `SSH_AUTH_SOCK` does
    /// for an SSH agent.
    #[must_use]
    pub const fn variable(mut self, name: &'a str) -> Self {
        self.variable = Some(name);
        self
    }

    /// This user's usual place for `purpose`, a word as the application's name is. On Windows every user shares the names, so the
    /// name holds the user's.
    ///
    /// # Errors
    ///
    /// When the system does not say who this user is, or has no folder for a socket.
    pub fn usual(&self, purpose: &str) -> Result<PipeName, Error> {
        let user = current_user().map_err(|error| Error::Failed(error.to_string()))?;
        Ok(PipeName::named(&format!("{}-{purpose}-{user}", self.app))?)
    }

    /// Where to ask: the place `chosen` names, else the one the variable names, else the usual one for `purpose`. An empty text
    /// names none.
    ///
    /// # Errors
    ///
    /// As [`named`] and [`usual`](Self::usual). A text that names no place is not passed over for the next one: somebody chose it, and
    /// the error says whether it is the variable's.
    pub fn find(&self, chosen: Option<&str>, purpose: &str) -> Result<PipeName, Error> {
        let variable = self.variable.and_then(|name| std::env::var(name).ok());
        self.find_in(chosen, variable.as_deref(), purpose)
    }

    fn find_in(
        &self,
        chosen: Option<&str>,
        variable: Option<&str>,
        purpose: &str,
    ) -> Result<PipeName, Error> {
        let given = |text: Option<&str>| {
            let text = text.map(str::trim).filter(|text| !text.is_empty());
            text.map(named)
        };
        let by_variable = || {
            let named = given(variable)?;
            Some(named.map_err(|error| match error {
                Error::NoPlace { why, .. } => Error::NoPlace {
                    variable: self.variable.map(str::to_owned),
                    why,
                },
                error => error,
            }))
        };
        given(chosen)
            .or_else(by_variable)
            .unwrap_or_else(|| self.usual(purpose))
    }
}

/// The place a text names: `pipe://NAME`, or `pipe:///PATH` for a socket at a path of its own, where there are sockets. `pipe:NAME`,
/// `unix:PATH` and a whole path are read too. None names another computer.
///
/// # Errors
///
/// [`Error::NoPlace`] when the text names none.
pub fn named(text: &str) -> Result<PipeName, Error> {
    let read = match text.strip_prefix("pipe://") {
        Some(path) if path.starts_with('/') => format!("unix:{path}"),
        Some(name) => format!("pipe:{name}"),
        None => text.to_owned(),
    };
    read.parse::<PipeName>().map_err(|error| Error::NoPlace {
        variable: None,
        why: error.to_string(),
    })
}

/// Listens at a place. The system lets only this user in.
///
/// # Errors
///
/// [`Error::Taken`] when another program does already.
pub fn listen(name: &PipeName) -> Result<Listener, Error> {
    Ok(Listener::bind(name)?)
}

/// Knocks: a connection to whatever listens at `name`, when that is this user's. Nothing was sent, and it has proved nothing else
/// yet.
///
/// # Errors
///
/// [`Error::NotRunning`] when nothing listens, [`Error::NotOurs`] when the system does not say it is this user's.
pub fn knock(name: &PipeName) -> Result<Stream, Error> {
    let stream = Stream::connect(name)?;
    if is_ours(&stream) {
        Ok(stream)
    } else {
        Err(Error::NotOurs)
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
    use super::*;

    #[test]
    fn a_place_chosen_goes_before_the_variable_and_that_before_the_usual_one() {
        let books = Place::new("books").variable("BOOKS_SOCK");
        let find = |chosen, variable| books.find_in(chosen, variable, "shelf");
        let (one, other) = ("pipe:books-one", "pipe://books-other");
        assert_eq!(find(Some(one), Some(other)), named(one));
        assert_eq!(find(None, Some(other)), named(other));
        assert_eq!(find(Some(" "), Some(other)), named(other));
        assert_eq!(find(None, Some("")), books.usual("shelf"));
        assert_eq!(find(None, None), books.usual("shelf"));
        let refused = |found: Result<PipeName, Error>| found.unwrap_err().to_string();
        assert!(refused(find(None, Some("no place"))).contains("BOOKS_SOCK"));
        let chosen = refused(find(Some("no place"), Some(other)));
        assert!(!chosen.contains("BOOKS_SOCK"), "{chosen}");
    }

    #[test]
    fn a_text_is_read_in_each_of_its_forms() {
        assert_eq!(named("pipe://books-one"), named("pipe:books-one"));
        assert_eq!(named("pipe:///run/b.sock"), named("unix:/run/b.sock"));
        assert_eq!(named("pipe:///run/b.sock").is_ok(), cfg!(unix));
        assert!(named("tcp://localhost:1").is_err());
    }

    #[test]
    fn a_place_is_listened_at_once_and_told_from_one_where_nobody_is() {
        // A socket's path is short, so the folder is not the build's own.
        let name = PipeName::named(&format!("books-test-{}", std::process::id())).expect("a name");
        assert_eq!(knock(&name).unwrap_err(), Error::NotRunning);
        let listener = listen(&name).expect("it listens");
        assert_eq!(listen(&name).unwrap_err(), Error::Taken);
        let here = std::thread::scope(|scope| {
            let theirs = scope.spawn(|| listener.accept().expect("somebody"));
            let ours = knock(&name).expect("it is this user's");
            is_ours(&ours) && is_ours(&theirs.join().expect("a stream"))
        });
        assert!(here);
        drop(listener);
        assert_eq!(knock(&name).unwrap_err(), Error::NotRunning);
    }
}
