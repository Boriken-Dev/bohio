//! Changing the machines a gateway leads to (`bohio-machine-change/1`), one stream for each act.
//!
//! Values and what describes them are guatiao's, as [`Document`](bohio_proto::Document)s. Where a credential is kept a value holds
//! [`KEPT`]; sent back so, it stays.

use std::time::Duration;

use bohio_proto::gateway::change::{Act, Outcome, Which};
pub use bohio_proto::gateway::change::{
    Add, Again, Change, Done, Grant, Holder, Invalid, KEPT, Kept, Kind, Remove, Tried, Try,
};
use bohio_proto::protocol;

use crate::{Error, Open};

/// Why nothing was changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChangeError {
    /// These credentials have to be given again: what decides where they are sent changed, or none is kept there.
    #[error("credentials have to be given again")]
    Again(Vec<Again>),
    /// A value does not do.
    #[error("{}: {}", .0.at, .0.why)]
    Invalid(Invalid),
    /// The gateway refused, as [`Error::Remote`] with `denied` for a peer without the right, `changed` for a machine somebody else
    /// changed meanwhile or `unsupported` for an act it does not offer; or the link failed.
    #[error(transparent)]
    Failed(#[from] Error),
}

impl From<bohio_proto::Error> for ChangeError {
    fn from(error: bohio_proto::Error) -> Self {
        Self::Failed(error.into())
    }
}

fn act(link: &dyn Open, act: &Act, timeout: Option<Duration>) -> Result<Outcome, ChangeError> {
    let stream = link.open(protocol::MACHINE_CHANGE, &[])?;
    stream
        .send_timeout(&act.encode()?, timeout)
        .map_err(Error::from)?;
    let frame = stream
        .receive(timeout)
        .map_err(Error::from)?
        .ok_or(Error::Closed)?;
    match Outcome::decode(&frame)? {
        Outcome::Again(all) => Err(ChangeError::Again(all)),
        Outcome::Invalid(one) => Err(ChangeError::Invalid(one)),
        Outcome::Error(body) => Err(Error::Remote(body).into()),
        outcome => Ok(outcome),
    }
}

fn unexpected() -> ChangeError {
    bohio_proto::Error::Decode.into()
}

macro_rules! acts {
    ($($(#[$doc:meta])* $name:ident($($given:ident: $of:ty)?) = $act:expr => $outcome:ident -> $answer:ty;)*) => {$(
        $(#[$doc])*
        ///
        /// # Errors
        ///
        /// [`ChangeError`].
        pub fn $name(
            link: &dyn Open,
            $($given: $of,)?
            timeout: Option<Duration>,
        ) -> Result<$answer, ChangeError> {
            match act(link, &$act, timeout)? {
                Outcome::$outcome(answer) => Ok(answer),
                _ => Err(unexpected()),
            }
        }
    )*};
}

fn which(machine: &str) -> Which {
    Which {
        machine: machine.to_owned(),
    }
}

acts! {
    /// The kinds of machine the gateway can add.
    kinds() = Act::Kinds => Kinds -> Vec<Kind>;
    /// How `machine` is reached.
    read(machine: &str) = Act::Read(which(machine)) => Kept -> Box<Kept>;
    /// Changes a machine.
    change(change: Change) = Act::Change(change) => Done -> Done;
    /// Adds a machine.
    add(new: Add) = Act::Add(new) => Done -> Done;
    /// Removes a machine.
    remove(remove: Remove) = Act::Remove(remove) => Done -> Done;
    /// Tries values, which are not kept.
    attempt(values: Try) = Act::Try(values) => Tried -> Vec<Tried>;
    /// Who has which grant role on `machine`.
    access(machine: &str) = Act::Access(which(machine)) => Access -> Vec<Holder>;
    /// Gives somebody a grant role on a machine, or takes theirs away.
    grant(grant: Grant) = Act::Grant(grant) => Done -> Done;
}
