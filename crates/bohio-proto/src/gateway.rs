//! `bohio-machines/1` and `bohio-machine/1`: the machines a node leads to, and a link to one of them.
//!
//! `bohio-machines/1` answers a [`ListRequest`] with [`News`]: rows, a [`News::Complete`] once every machine was told, and,
//! while the request watches, each change after it. A row told again replaces the one with its id.
//!
//! `bohio-machine/1` answers an [`OpenRequest`] with one [`Opened`]. After [`Opened::Ready`] each message of the stream, in
//! both directions, is one message of a link of its own to the machine's node: its proof first, then what it seals. The
//! peer proves its own key to that node, and the node named in [`Ready::node`] proves itself to the peer.

pub mod change;

use serde::{Deserialize, Serialize};

use crate::codec::{decode, encode};
use crate::error::{Error, ErrorBody};

/// The longest id of a machine, in bytes. A longer one is not a machine's id.
pub const MAX_ID: usize = 256;

/// The longest text of a row besides its id, in bytes; a sender cuts what is longer.
pub const MAX_TEXT: usize = 512;

/// The most entries of a row's lists (`group`, `acts`, `through`); a sender cuts what is past it.
pub const MAX_ENTRIES: usize = 64;

/// The most rows of one message.
pub const MAX_ROWS: usize = 64;

/// The most machines a gateway tells before its first [`News::Complete`].
pub const MAX_MACHINES: usize = 65_536;

/// The most bytes the messages of that first list have together.
pub const MAX_LIST_BYTES: usize = 16 * 1024 * 1024;

/// The open's metadata of `bohio-machines/1`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRequest {
    /// Whether to go on after the first [`News::Complete`] and tell each change.
    #[serde(default)]
    pub watch: bool,
}

/// Whether a machine answers, as the gateway last knew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Reach {
    /// It answered.
    Up,
    /// It did not answer; it may come back.
    Away,
    /// The gateway has not asked, or uses a word this version does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// One machine behind a gateway.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Machine {
    /// What names it: the same after a restart of the gateway, and along a way through several gateways.
    pub id: String,
    /// What a person calls it.
    pub name: String,
    /// Where it belongs, outermost first.
    #[serde(deserialize_with = "entries", skip_serializing_if = "Vec::is_empty")]
    pub group: Vec<String>,
    /// Whether it answers.
    pub reach: Reach,
    /// Why it is away, for a person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When what the row says was last true, in seconds since 1970.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<u64>,
    /// How it is reached, as `ssh`, `vnc` or `bohio`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Its operating system, as `std::env::consts::OS` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Its processor architecture, as `std::env::consts::ARCH` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// The permissions this peer holds on it, as `bohio.cfg` names them.
    #[serde(deserialize_with = "entries", skip_serializing_if = "Vec::is_empty")]
    pub acts: Vec<String>,
    /// The id of the node that proves itself behind it, when the gateway knows it before a link is made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Whether that node is one the gateway made for a machine without Bohío: the gateway then sees what is done, and
    /// vouches for the machine.
    #[serde(skip_serializing_if = "core::ops::Not::not")]
    pub made: bool,
    /// The ids of the nodes that lead to it before this gateway, the nearest first.
    #[serde(deserialize_with = "entries", skip_serializing_if = "Vec::is_empty")]
    pub through: Vec<String>,
}

impl Machine {
    /// A machine named by `id` that a person calls `name`.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            ..Self::default()
        }
    }

    /// The row the node `own` tells of a machine it has from the gateway `from`: with `from` on the way to it. `None` when
    /// `own` is on that way already, or is the machine's node, or the way would be longer than `most`: two gateways that
    /// lead to each other then tell each machine once.
    #[must_use]
    pub fn passed_on(mut self, own: &str, from: &str, most: usize) -> Option<Self> {
        let is_circle = own == from
            || self.node.as_deref() == Some(own)
            || self.through.iter().any(|step| step == own || step == from);
        if is_circle || self.through.len() >= most {
            return None;
        }
        self.through.insert(0, from.to_owned());
        Some(self)
    }

    /// Whether the row can be told: an id of 1 to [`MAX_ID`] bytes without control characters.
    pub fn is_named(&self) -> bool {
        is_id(&self.id)
    }

    /// The row with each text and list cut to its bound.
    #[must_use]
    pub fn bounded(mut self) -> Self {
        cut(&mut self.name);
        for text in [
            &mut self.reason,
            &mut self.kind,
            &mut self.os,
            &mut self.arch,
        ]
        .into_iter()
        .flatten()
        {
            cut(text);
        }
        for list in [&mut self.group, &mut self.acts, &mut self.through] {
            list.truncate(MAX_ENTRIES);
            list.shrink_to_fit();
            list.iter_mut().for_each(cut);
        }
        // Not cut: a part of an id is another id.
        self.node = self.node.filter(|node| is_id(node));
        self
    }

    /// At least as many bytes as the row takes in a message, alone in it too: what counts towards [`MAX_LIST_BYTES`].
    pub fn size(&self) -> usize {
        // The names of the fields, the numbers and what a message begins with.
        const REST: usize = 256;
        let texts = [&self.reason, &self.kind, &self.os, &self.arch, &self.node];
        let lists = [&self.group, &self.acts, &self.through];
        [&self.id, &self.name]
            .into_iter()
            .chain(texts.into_iter().flatten())
            .chain(lists.into_iter().flatten())
            .fold(REST, |size, text| size + text.len() + 9)
    }
}

/// Whether `text` can be a machine's id.
pub fn is_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_ID && !text.chars().any(char::is_control)
}

fn cut(text: &mut String) {
    if text.len() > MAX_TEXT {
        let end = (0..=MAX_TEXT)
            .rev()
            .find(|at| text.is_char_boundary(*at))
            .unwrap_or(0);
        text.truncate(end);
        text.shrink_to_fit();
    }
}

/// The entries of a row's list, read no further than [`MAX_ENTRIES`] and each cut: what a sender puts past that is dropped.
fn entries<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    struct Read;

    impl<'de> serde::de::Visitor<'de> for Read {
        type Value = Vec<String>;

        fn expecting(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            out.write_str("a list of texts")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut list = Vec::new();
            while list.len() < MAX_ENTRIES {
                let Some(mut text) = seq.next_element::<String>()? else {
                    return Ok(list);
                };
                cut(&mut text);
                list.push(text);
            }
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(list)
        }
    }

    deserializer.deserialize_seq(Read)
}

/// Why a machine that was told is told no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Why {
    /// It is there no more.
    Gone,
    /// It is not offered to this peer any more, or for a reason this version does not know.
    #[serde(other)]
    Withdrawn,
}

/// One machine that left the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    /// Which.
    pub id: String,
    /// Why.
    pub why: Why,
}

/// The first list is told whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Complete {
    /// How many machines past the gateway's bound were not told.
    pub untold: u64,
}

/// One message of the gateway on `bohio-machines/1`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum News {
    /// Machines, new or changed; at most [`MAX_ROWS`].
    Machines(Vec<Machine>),
    /// Machines that left; at most [`MAX_ROWS`].
    Left(Vec<Left>),
    /// Every machine was told once; it ends a list that does not watch. A watch hears it again when `untold` changes.
    Complete(Complete),
    /// The request was refused or failed; the last message.
    Error(ErrorBody),
}

/// The open's metadata of `bohio-machine/1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRequest {
    /// Which machine.
    pub machine: String,
}

/// The way to a machine is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    /// The id of the node that proves itself on the stream.
    pub node: String,
    /// As [`Machine::made`].
    #[serde(default)]
    pub made: bool,
}

/// The gateway's first message on `bohio-machine/1`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Opened {
    /// What follows is the link.
    Ready(Ready),
    /// The machine cannot be opened; the last message. `not_found` for one that is not there or was never offered to this
    /// peer, `denied` for one that was withdrawn from it, `unreachable` for one that is away.
    Error(ErrorBody),
}

const MACHINES: u8 = 0x01;
const LEFT: u8 = 0x02;
const COMPLETE: u8 = 0x03;
const READY: u8 = 0x01;
const ERROR: u8 = 0x05;

fn framed(tag: u8, body: &impl Serialize) -> Result<Vec<u8>, Error> {
    let body = encode(body)?;
    let mut frame = Vec::with_capacity(body.len() + 1);
    frame.push(tag);
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// The rows of one message, read no further than [`MAX_ROWS`].
struct Rows<T>(Vec<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Rows<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read<T>(core::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Read<T> {
            type Value = Rows<T>;

            fn expecting(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                write!(out, "at most {MAX_ROWS} rows")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut rows = Vec::new();
                while let Some(row) = seq.next_element()? {
                    if rows.len() == MAX_ROWS {
                        return Err(serde::de::Error::invalid_length(MAX_ROWS + 1, &self));
                    }
                    rows.push(row);
                }
                Ok(Rows(rows))
            }
        }

        deserializer.deserialize_seq(Read(core::marker::PhantomData))
    }
}

impl News {
    /// The message as sent.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when a body cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        match self {
            Self::Machines(rows) => framed(MACHINES, rows),
            Self::Left(rows) => framed(LEFT, rows),
            Self::Complete(body) => framed(COMPLETE, body),
            Self::Error(body) => framed(ERROR, body),
        }
    }

    /// Reads a message.
    ///
    /// # Errors
    ///
    /// [`Error::Short`] for an empty message, [`Error::Tag`] for a tag this version does not know, [`Error::Decode`] for a
    /// body that is not what its tag says or holds more than [`MAX_ROWS`].
    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        let (tag, body) = frame.split_first().ok_or(Error::Short)?;
        match *tag {
            MACHINES => decode(body).map(|Rows(rows)| Self::Machines(rows)),
            LEFT => decode(body).map(|Rows(rows)| Self::Left(rows)),
            COMPLETE => decode(body).map(Self::Complete),
            ERROR => decode(body).map(Self::Error),
            other => Err(Error::Tag(other)),
        }
    }
}

impl Opened {
    /// The message as sent.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when a body cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        match self {
            Self::Ready(body) => framed(READY, body),
            Self::Error(body) => framed(ERROR, body),
        }
    }

    /// Reads the message.
    ///
    /// # Errors
    ///
    /// As [`News::decode`].
    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        let (tag, body) = frame.split_first().ok_or(Error::Short)?;
        match *tag {
            READY => decode(body).map(Self::Ready),
            ERROR => decode(body).map(Self::Error),
            other => Err(Error::Tag(other)),
        }
    }
}

impl ListRequest {
    /// The open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when the request cannot be written.
    pub fn to_metadata(&self) -> Result<Vec<u8>, Error> {
        encode(self)
    }

    /// Reads a request from an open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when the bytes are not a request.
    pub fn from_metadata(metadata: &[u8]) -> Result<Self, Error> {
        decode(metadata)
    }
}

impl OpenRequest {
    /// The open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when the request cannot be written.
    pub fn to_metadata(&self) -> Result<Vec<u8>, Error> {
        encode(self)
    }

    /// Reads a request from an open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when the bytes are not a request.
    pub fn from_metadata(metadata: &[u8]) -> Result<Self, Error> {
        decode(metadata)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_reads_back() {
        let mut row = Machine::new("m1", "Büro");
        row.reach = Reach::Away;
        row.reason = Some("no answer".into());
        row.acts = vec!["shell".into()];
        for news in [
            News::Machines(vec![row]),
            News::Left(vec![Left {
                id: "m1".into(),
                why: Why::Gone,
            }]),
            News::Complete(Complete { untold: 2 }),
            News::Error(ErrorBody::new(crate::ErrorCode::Denied, "no")),
        ] {
            assert_eq!(News::decode(&news.encode().expect("written")), Ok(news));
        }
        for opened in [
            Opened::Ready(Ready {
                node: "abc".into(),
                made: true,
            }),
            Opened::Error(ErrorBody::new(crate::ErrorCode::NotFound, "none")),
        ] {
            assert_eq!(
                Opened::decode(&opened.encode().expect("written")),
                Ok(opened)
            );
        }
        assert_eq!(News::decode(&[]), Err(Error::Short));
        assert_eq!(Opened::decode(&[0x09]), Err(Error::Tag(0x09)));
    }

    #[test]
    fn a_word_of_a_later_version_is_read_as_the_careful_one() {
        #[derive(Serialize)]
        struct Row<'a> {
            id: &'a str,
            reach: &'a str,
            later: u8,
        }
        let row: Machine = decode(
            &encode(&Row {
                id: "m1",
                reach: "asleep",
                later: 1,
            })
            .expect("written"),
        )
        .expect("read");
        assert_eq!((row.id.as_str(), row.reach), ("m1", Reach::Unknown));
        let why: Why = decode(&encode(&"moved").expect("written")).expect("read");
        assert_eq!(why, Why::Withdrawn);
    }

    #[test]
    fn a_row_is_cut_to_its_bounds_between_characters() {
        let mut row = Machine::new("m1", "é".repeat(MAX_TEXT));
        row.acts = vec!["x".repeat(2 * MAX_TEXT); 2 * MAX_ENTRIES];
        let row = row.bounded();
        assert_eq!(row.name.len(), MAX_TEXT);
        assert_eq!(row.acts.len(), MAX_ENTRIES);
        assert!(row.acts.iter().all(|act| act.len() == MAX_TEXT));
        assert!(!Machine::new("", "x").is_named());
        assert!(!Machine::new("a\nb", "x").is_named());
        assert!(!Machine::new("x".repeat(MAX_ID + 1), "x").is_named());
    }

    #[test]
    fn what_is_cut_from_a_row_holds_no_memory() {
        let mut row = Machine::new("m1", "n".repeat(100_000));
        row.group = vec![String::new(); 100_000];
        row.acts = vec!["x".repeat(2 * MAX_TEXT); MAX_ENTRIES + 1];
        let News::Machines(rows) =
            News::decode(&News::Machines(vec![row.clone()]).encode().expect("written"))
                .expect("read")
        else {
            panic!("not rows");
        };
        for row in [rows[0].clone(), row].map(Machine::bounded) {
            assert_eq!(
                (row.group.len(), row.acts.len()),
                (MAX_ENTRIES, MAX_ENTRIES)
            );
            assert!(row.group.capacity() <= 2 * MAX_ENTRIES);
            assert!(row.name.capacity() <= 2 * MAX_TEXT);
            assert!(row.acts.iter().all(|act| act.capacity() <= 2 * MAX_TEXT));
        }
    }

    #[test]
    fn a_row_takes_no_more_than_its_size() {
        let long = || "x".repeat(MAX_TEXT);
        let mut full = Machine::new("i".repeat(MAX_ID), long());
        for list in [&mut full.group, &mut full.acts, &mut full.through] {
            *list = vec![long(); MAX_ENTRIES];
        }
        for text in [
            &mut full.reason,
            &mut full.kind,
            &mut full.os,
            &mut full.arch,
        ] {
            *text = Some(long());
        }
        full.node = Some("n".repeat(MAX_ID));
        (full.seen, full.made, full.reach) = (Some(u64::MAX), true, Reach::Unknown);
        for row in [Machine::new("a", ""), full] {
            let size = row.size();
            let sent = News::Machines(vec![row]).encode().expect("written");
            assert!(sent.len() <= size, "{} > {size}", sent.len());
        }
    }

    #[test]
    fn a_machine_is_not_passed_on_in_a_circle() {
        let row = Machine::new("m1", "box");
        let once = row.clone().passed_on("b", "a", 4).expect("a tells b");
        assert_eq!(once.through, ["a"]);
        let twice = once.clone().passed_on("c", "b", 4).expect("b tells c");
        assert_eq!(twice.through, ["b", "a"]);
        assert_eq!(twice.clone().passed_on("a", "c", 4), None, "back to a");
        assert_eq!(twice.passed_on("d", "c", 2), None, "too far");
        let mut own = row;
        own.node = Some("b".into());
        assert_eq!(own.passed_on("b", "a", 4), None, "b is the machine");
    }

    #[test]
    fn rows_past_the_bound_are_not_read_and_a_node_that_is_no_id_is_dropped() {
        let rows = |count| News::Machines(vec![Machine::new("a", "a"); count]).encode();
        assert!(News::decode(&rows(MAX_ROWS).expect("written")).is_ok());
        assert_eq!(
            News::decode(&rows(MAX_ROWS + 1).expect("written")),
            Err(Error::Decode)
        );
        let mut row = Machine::new("a", "a");
        row.node = Some("n".repeat(MAX_ID + 1));
        assert_eq!(row.bounded().node, None);
    }
}
