//! `bohio-machine-change/1`: how a gateway's machines are reached, changed by who has the right to.
//!
//! One stream does one act: the peer sends one [`Act`], the gateway answers with one [`Outcome`]. What a machine is reached with is
//! a value its kind describes, both guatiao's, which the protocol carries as [`Document`]s.
//!
//! No answer holds a credential. Where one is kept the value has [`KEPT`], and a value sent back with [`KEPT`] leaves it as it
//! is, unless what decides where it is sent changed: then it has to be given again ([`Outcome::Again`]).

use serde::{Deserialize, Serialize};

use super::{ERROR, framed};
use crate::Document;
use crate::codec::decode;
use crate::error::{Error, ErrorBody};

/// What stands in a value for a credential the gateway keeps.
pub const KEPT: &str = "\u{1}bohio-kept\u{1}";

/// One kind of machine a gateway can add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kind {
    /// What names it, as [`Machine::kind`](super::Machine::kind).
    pub name: String,
    /// What describes the values of such a machine, with no reference (`$ref`) left in it.
    pub schema: Document,
}

/// A machine that is meant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Which {
    /// Its id.
    pub machine: String,
}

/// How a machine is reached, as the gateway keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// Its id.
    pub machine: String,
    /// What a person calls it.
    pub name: String,
    /// Where it belongs, outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group: Vec<String>,
    /// Its kind and what describes `values`.
    pub kind: Kind,
    /// The values, with [`KEPT`] for each credential.
    pub values: Document,
    /// Which state this is, when the gateway counts them: a change that carries it is made to this state only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// A change of one machine. What is left out stays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    /// Its id.
    pub machine: String,
    /// The state it is made to, as [`Kept::revision`] said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Another name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Another group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<Vec<String>>,
    /// The values, whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Document>,
}

/// A machine to add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Add {
    /// The id it shall have; the gateway makes one without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// What a person calls it.
    pub name: String,
    /// Where it belongs, outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group: Vec<String>,
    /// The name of its [`Kind`].
    pub kind: String,
    /// Its values.
    pub values: Document,
}

/// A machine to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remove {
    /// Its id.
    pub machine: String,
    /// The state that is removed, as [`Kept::revision`] said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// Values to try, which the gateway does not keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Try {
    /// The machine whose kept credentials [`KEPT`] stands for; none for a machine that is not added yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// The name of the [`Kind`], for a machine that is not added yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The values.
    pub values: Document,
}

/// Who shall have which role on a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The machine's id.
    pub machine: String,
    /// Who, as [`Holder::who`].
    pub who: String,
    /// The grant role; none takes it away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// What a peer asks for: the one message it sends.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Act {
    /// Which kinds of machine can be added.
    Kinds,
    /// How a machine is reached.
    Read(Which),
    /// Another way to reach it, another name or place.
    Change(Change),
    /// One more machine.
    Add(Add),
    /// One machine less.
    Remove(Remove),
    /// Whether values would do.
    Try(Try),
    /// Who has which role on a machine.
    Access(Which),
    /// Another role for somebody.
    Grant(Grant),
}

/// The machine an act was done to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Done {
    /// Its id.
    pub machine: String,
    /// The state it is in now, when the gateway counts them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// How one part of the values did in a trial.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tried {
    /// Which part, as a person knows it: a source of the machine, or its address.
    pub what: String,
    /// Why it did not work; none when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// Somebody who has a role on a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// What names them at this gateway: a peer id, or a person or group it knows.
    pub who: String,
    /// What a person calls them, when that is something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The grant role.
    pub role: String,
}

/// A credential that has to be given again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Again {
    /// Where it is in the values, as `sources[db].password`.
    pub at: String,
    /// What changed and decides where it is sent; none when nothing is kept there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// A value the gateway does not take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invalid {
    /// Where it is in the values.
    pub at: String,
    /// What would do, for a person. It does not hold the value.
    pub why: String,
}

/// The gateway's one answer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// To [`Act::Kinds`].
    Kinds(Vec<Kind>),
    /// To [`Act::Read`].
    Kept(Box<Kept>),
    /// [`Act::Change`], [`Act::Add`], [`Act::Remove`] or [`Act::Grant`] is done.
    Done(Done),
    /// To [`Act::Try`].
    Tried(Vec<Tried>),
    /// To [`Act::Access`].
    Access(Vec<Holder>),
    /// Nothing was done: these credentials have to be given again.
    Again(Vec<Again>),
    /// Nothing was done: a value does not do.
    Invalid(Invalid),
    /// Nothing was done. `denied` for a peer without the right, `not_found` as for `bohio-machine/1`, `changed` when the machine
    /// is not in the state the act was meant for any more, `unsupported` for an act this gateway does not offer.
    Error(ErrorBody),
}

const KINDS: u8 = 0x01;
const READ: u8 = 0x02;
const CHANGE: u8 = 0x03;
const ADD: u8 = 0x04;
const REMOVE: u8 = 0x06;
const TRY: u8 = 0x07;
const ACCESS: u8 = 0x08;
const GRANT: u8 = 0x09;

const KEPT_AS: u8 = 0x02;
const DONE: u8 = 0x03;
const TRIED: u8 = 0x04;
const HOLDERS: u8 = 0x06;
const AGAIN: u8 = 0x07;
const INVALID: u8 = 0x08;

/// The body of an act that says nothing more.
#[derive(Serialize, Deserialize)]
struct Nothing {}

impl Act {
    /// The message as sent.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when a body cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        match self {
            Self::Kinds => framed(KINDS, &Nothing {}),
            Self::Read(body) => framed(READ, body),
            Self::Change(body) => framed(CHANGE, body),
            Self::Add(body) => framed(ADD, body),
            Self::Remove(body) => framed(REMOVE, body),
            Self::Try(body) => framed(TRY, body),
            Self::Access(body) => framed(ACCESS, body),
            Self::Grant(body) => framed(GRANT, body),
        }
    }

    /// Reads the message.
    ///
    /// # Errors
    ///
    /// [`Error::Short`] for an empty message, [`Error::Tag`] for a tag this version does not know, [`Error::Decode`] for a body
    /// that is not what its tag says.
    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        let (tag, body) = frame.split_first().ok_or(Error::Short)?;
        match *tag {
            KINDS => decode(body).map(|Nothing {}| Self::Kinds),
            READ => decode(body).map(Self::Read),
            CHANGE => decode(body).map(Self::Change),
            ADD => decode(body).map(Self::Add),
            REMOVE => decode(body).map(Self::Remove),
            TRY => decode(body).map(Self::Try),
            ACCESS => decode(body).map(Self::Access),
            GRANT => decode(body).map(Self::Grant),
            other => Err(Error::Tag(other)),
        }
    }
}

impl Outcome {
    /// The message as sent.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when a body cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        match self {
            Self::Kinds(body) => framed(KINDS, body),
            Self::Kept(body) => framed(KEPT_AS, body),
            Self::Done(body) => framed(DONE, body),
            Self::Tried(body) => framed(TRIED, body),
            Self::Access(body) => framed(HOLDERS, body),
            Self::Again(body) => framed(AGAIN, body),
            Self::Invalid(body) => framed(INVALID, body),
            Self::Error(body) => framed(ERROR, body),
        }
    }

    /// Reads the message.
    ///
    /// # Errors
    ///
    /// As [`Act::decode`].
    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        let (tag, body) = frame.split_first().ok_or(Error::Short)?;
        match *tag {
            KINDS => decode(body).map(Self::Kinds),
            KEPT_AS => decode(body).map(Self::Kept),
            DONE => decode(body).map(Self::Done),
            TRIED => decode(body).map(Self::Tried),
            HOLDERS => decode(body).map(Self::Access),
            AGAIN => decode(body).map(Self::Again),
            INVALID => decode(body).map(Self::Invalid),
            ERROR => decode(body).map(Self::Error),
            other => Err(Error::Tag(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_reads_back() {
        let values = Document::of(&"values").expect("a document");
        let which = Which {
            machine: "m1".into(),
        };
        for act in [
            Act::Kinds,
            Act::Read(which.clone()),
            Act::Change(Change {
                machine: "m1".into(),
                revision: Some("7".into()),
                values: Some(values.clone()),
                ..Change::default()
            }),
            Act::Add(Add {
                machine: None,
                name: "Büro".into(),
                group: vec!["home".into()],
                kind: "ssh".into(),
                values: values.clone(),
            }),
            Act::Remove(Remove {
                machine: "m1".into(),
                revision: None,
            }),
            Act::Try(Try {
                machine: None,
                kind: Some("ssh".into()),
                values: values.clone(),
            }),
            Act::Access(which),
            Act::Grant(Grant {
                machine: "m1".into(),
                who: "sha256:aa".into(),
                role: None,
            }),
        ] {
            assert_eq!(Act::decode(&act.encode().expect("written")), Ok(act));
        }
        let kind = Kind {
            name: "ssh".into(),
            schema: values.clone(),
        };
        for outcome in [
            Outcome::Kinds(vec![kind.clone()]),
            Outcome::Kept(Box::new(Kept {
                machine: "m1".into(),
                name: "Büro".into(),
                group: Vec::new(),
                kind,
                values,
                revision: None,
            })),
            Outcome::Done(Done::default()),
            Outcome::Tried(vec![Tried {
                what: "ssh".into(),
                why: Some("no answer".into()),
            }]),
            Outcome::Access(vec![Holder {
                who: "sha256:aa".into(),
                name: None,
                role: "viewer".into(),
            }]),
            Outcome::Again(vec![Again {
                at: "password".into(),
                by: Some("host".into()),
            }]),
            Outcome::Invalid(Invalid {
                at: "port".into(),
                why: "a number".into(),
            }),
            Outcome::Error(ErrorBody::new(crate::ErrorCode::Changed, "it changed")),
        ] {
            assert_eq!(
                Outcome::decode(&outcome.encode().expect("written")),
                Ok(outcome)
            );
        }
        assert_eq!(Act::decode(&[0x05]), Err(Error::Tag(0x05)));
        assert_eq!(Outcome::decode(&[]), Err(Error::Short));
    }
}
