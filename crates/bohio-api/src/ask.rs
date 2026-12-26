// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Asking whoever opened a session: a password, a passphrase, whether to trust a machine.
//!
//! A provider that needs an answer to open something takes an [`Asker`], which the host gives it. The host decides who
//! is behind it (a person, a program, nobody) and says so; a provider never does. A question is put with
//! [`Asker::ask`], which answers at once with an [`Asked`]; the provider waits on that for as long as it wants the
//! answer and lets go of it to withdraw the question.
//!
//! What a question says is kept apart by whose words they are: `title` and `detail` are the provider's, `said` is the far
//! machine's, which a host shows as such and never as its own. A host cleans every question with [`Question::plain`] before
//! anybody sees it: what a stranger wrote can hold control characters and be of any length.
//!
//! Two rules bind every provider. A machine whose key is not the one it is known by is refused, never asked about: only an
//! unknown machine is a question. And no secret is asked for before it is settled which machine gets it.

use guatiao::library::{Object, ProviderError};
use guatiao::schema::{FieldBuilder, KindBuilder, SchemaBuilder};
use guatiao::{FromValue, List, Map, Schema, Text, ToValue, TryAsMut, TryAsRef, Value};

use crate::model::{Ending, Notice};
use crate::vocab::ask as word;

/// Whoever opened a session, as a provider sees them.
#[guatiao::kind(object, name = "bohio_asker")]
pub trait Asker: Send + Sync {
    /// Whose answers these are, in the host's own naming: the person or the task, not the machine or the link that carries
    /// them. A host that cannot tell those apart gives each opening a name of its own. A provider keeps what it got with
    /// one's answers (a connection, a key it was told to trust) from every other name; an empty name is nobody's, and
    /// equal to no other, not even to an empty one.
    ///
    /// # Errors
    ///
    /// Never, by contract.
    fn who(&self) -> Result<String, ProviderError>;

    /// Who would answer: `person`, `program` or `nobody` ([`crate::vocab::ask`]).
    ///
    /// # Errors
    ///
    /// Never, by contract.
    fn answered_by(&self) -> Result<String, ProviderError>;

    /// Puts a question and answers at once, before anybody has. The question stands until its [`Asked`] is let go.
    ///
    /// # Errors
    ///
    /// `BAD_VALUE` for a question the host cannot put. That nobody is there is an outcome, not an error.
    fn ask(&self, question: Question) -> Result<Object<dyn Asked>, ProviderError>;
}

/// One question that was put. Letting go of it withdraws the question.
#[guatiao::kind(object, name = "bohio_asked")]
pub trait Asked: Send + Sync {
    /// How it ended, waiting up to `wait_ms` for that; `None` while it stands. An outcome is one of
    /// [`crate::vocab::ask`]: `answered`, `declined`, `cancelled`, `timed_out`, `nobody`. It stays the same once given. A
    /// provider takes a word it does not know as `declined`. A question whose time is over has `timed_out`, whether or not
    /// anybody saw it.
    ///
    /// # Errors
    ///
    /// Anything that keeps the host from telling.
    fn outcome(&self, wait_ms: u64) -> Result<Option<String>, ProviderError>;

    /// What was filled in, by the names the question's schema gives its fields; empty unless the outcome is `answered`.
    /// A provider takes it once: a host may forget the answer then.
    ///
    /// # Errors
    ///
    /// Anything that keeps the host from telling.
    #[sensitive]
    fn values(&self) -> Result<Map, ProviderError>;
}

/// What a provider asks.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct Question {
    /// What kind of question it is: `identity`, `password`, `passphrase` or `prompts` ([`crate::vocab::ask`]).
    pub kind: String,
    /// The question in one line, in the provider's words.
    pub title: String,
    /// What else there is to know, in the provider's words.
    pub detail: Option<String>,
    /// What the far machine said (a banner, the reason it gives). A host shows it as that machine's words.
    pub said: Option<String>,
    /// What is to be filled in: the schema of an object, a secret field marked `x-sensitive`. In a `prompts` question the
    /// titles of the fields are the far machine's words too.
    pub schema: Option<Value>,
    /// Who the far machine says it is, in an `identity` question. The provider keeps to an accepted identity for as long as
    /// what it opened with it lasts; remembering it for longer is the host's.
    pub identity: Option<Identity>,
    /// The machine the answer is for, as [`Identity::machine`] names it. What answers from a store goes by this and
    /// `account`, never by the title.
    pub machine: Option<String>,
    /// The account on that machine.
    pub account: Option<String>,
    /// The key a passphrase opens: the path of its file, on the machine the provider runs on.
    pub key: Option<String>,
    /// The last answer to this question was wrong. What answers from a store does not give the same entry again: an account
    /// locks after a few.
    #[map(default)]
    pub again: bool,
    /// How long an answer is of use, in milliseconds. A host may give up sooner.
    pub time_ms: Option<u64>,
}

/// Who a far machine says it is.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct Identity {
    /// The machine, as `HOST:PORT` or what else its provider reaches it by.
    pub machine: String,
    /// What the key is (`ssh-ed25519`, `x509`).
    pub algorithm: String,
    /// The key's fingerprint, `sha256:HEX`.
    pub fingerprint: String,
    /// The same as the machine's own tools print it (`SHA256:BASE64` by OpenSSH), for a person who compares.
    pub shown: Option<String>,
}

impl Identity {
    /// The `algorithm` key with `fingerprint` that `machine` presented.
    #[must_use]
    pub fn new(machine: &str, algorithm: &str, fingerprint: &str) -> Self {
        Self {
            machine: machine.to_owned(),
            algorithm: algorithm.to_owned(),
            fingerprint: fingerprint.to_owned(),
            shown: None,
        }
    }
}

impl Question {
    /// The name of the field that carries the fingerprint accepted, in the answer to an `identity` question.
    pub const TRUSTED: &'static str = "fingerprint";

    /// A question of `kind` with nothing to fill in.
    #[must_use]
    pub fn new(kind: &str, title: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            title: title.to_owned(),
            detail: None,
            said: None,
            schema: None,
            identity: None,
            machine: None,
            account: None,
            key: None,
            again: false,
            time_ms: None,
        }
    }

    /// Asks whether `identity` is to be trusted. Accepting it is answering with its own fingerprint, so that an answer
    /// given without looking at the question trusts nobody; see [`Question::trusts`].
    #[must_use]
    pub fn identity(title: &str, identity: Identity) -> Self {
        Self {
            machine: Some(identity.machine.clone()),
            identity: Some(identity),
            ..Self::new(word::IDENTITY, title)
        }
    }

    /// The same question, for `account` on `machine`.
    #[must_use]
    pub fn at(mut self, machine: &str, account: &str) -> Self {
        self.machine = Some(machine.to_owned());
        self.account = Some(account.to_owned());
        self
    }

    /// The same question, for the key in the file `path`.
    #[must_use]
    pub fn key(mut self, path: &str) -> Self {
        self.key = Some(path.to_owned());
        self
    }

    /// The same question, saying whether the last answer to it was wrong.
    #[must_use]
    pub fn again(mut self, again: bool) -> Self {
        self.again = again;
        self
    }

    /// Whether `values`, the answer to this question, accept the identity it asks about.
    #[must_use]
    pub fn trusts(&self, values: &Map) -> bool {
        self.identity.as_ref().is_some_and(|identity| {
            text(values, Self::TRUSTED) == Some(identity.fingerprint.as_str())
        })
    }

    /// Asks for the texts of `fields`, each a name, a title and whether it is a secret.
    ///
    /// # Errors
    ///
    /// `INTERNAL` when the schema cannot be built.
    pub fn filling(mut self, fields: &[(&str, &str, bool)]) -> Result<Self, ProviderError> {
        let built = fields
            .iter()
            .fold(SchemaBuilder::new(), |schema, (name, title, secret)| {
                let field = FieldBuilder::new(name, KindBuilder::string()).title(title);
                schema.field(if *secret { field.sensitive() } else { field }.required())
            });
        self.schema = Some(built.finish().map_err(|_| {
            ProviderError::new(
                guatiao::Status::GUATIAO_ERR_INTERNAL,
                "the question's schema could not be built",
            )
        })?);
        Ok(self)
    }

    /// The same question with `detail` beside it.
    #[must_use]
    pub fn detail(mut self, detail: &str) -> Self {
        self.detail = Some(detail.to_owned());
        self
    }

    /// The same question with what the far machine said, when it said anything.
    #[must_use]
    pub fn said(mut self, said: Option<String>) -> Self {
        self.said = said.filter(|said| !said.trim().is_empty());
        self
    }
}

/// The most characters of what a far machine said that a person is shown.
const MAX_SAID: usize = 4096;
/// The most characters of any other text of a question.
const MAX_LINE: usize = 512;

/// `text` with nothing in it that moves a terminal or turns the reading direction, at most `most` characters. Only with
/// `lines` does it keep its line breaks.
fn shown(text: &str, most: usize, lines: bool) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' if lines => Some(c),
            '\n' | '\t' => Some(' '),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .take(most)
        .collect()
}

/// Cleans the titles and descriptions of a schema.
fn plain_schema(value: &mut Value) {
    if let Some(map) = TryAsMut::<Map>::try_as_mut(value) {
        for (key, value) in map.iter_mut() {
            let words = matches!(&**key, "title" | "description")
                .then(|| {
                    TryAsRef::<Text>::try_as_ref(&*value).map(|text| shown(text, MAX_LINE, false))
                })
                .flatten();
            match words {
                Some(words) => *value = Value::from(words.as_str()),
                None => plain_schema(value),
            }
        }
    } else if let Some(list) = TryAsMut::<List>::try_as_mut(value) {
        for value in list.iter_mut() {
            plain_schema(value);
        }
    }
}

impl Question {
    /// The same question as a person may be shown it: every text bounded in length and without control characters or marks
    /// that turn the reading direction. Only `detail` and `said` keep their line breaks.
    #[must_use]
    pub fn plain(mut self) -> Self {
        let line = |text: &mut String| *text = shown(text, MAX_LINE, false);
        line(&mut self.kind);
        line(&mut self.title);
        for text in [&mut self.machine, &mut self.account, &mut self.key]
            .into_iter()
            .flatten()
        {
            line(text);
        }
        for text in [&mut self.detail, &mut self.said].into_iter().flatten() {
            *text = shown(text, MAX_SAID, true);
        }
        if let Some(identity) = &mut self.identity {
            line(&mut identity.machine);
            line(&mut identity.algorithm);
            line(&mut identity.fingerprint);
            identity.shown.iter_mut().for_each(line);
        }
        if let Some(schema) = &mut self.schema {
            plain_schema(schema);
        }
        self
    }
}

impl Notice {
    /// The same notice as a person may be shown it: its texts as [`Question::plain`] cleans a title.
    #[must_use]
    pub fn plain(mut self) -> Self {
        for text in [&mut self.severity, &mut self.code, &mut self.text] {
            *text = shown(text, MAX_LINE, false);
        }
        self
    }
}

impl Ending {
    /// The same with its words as they may be shown to a person: see [`Question::plain`].
    #[must_use]
    pub fn plain(mut self) -> Self {
        self.why = shown(&self.why, MAX_LINE, false);
        self.text = self.text.map(|text| shown(&text, MAX_LINE, false));
        self
    }
}

/// The text `values`, an answer, holds under `name`.
#[must_use]
pub fn text<'a>(values: &'a Map, name: &str) -> Option<&'a str> {
    TryAsRef::<Text>::try_as_ref(values.get(name)?).map(|text| &**text)
}

/// The asker of a host that has nobody to ask: every question ends at once with `nobody`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Nobody;

impl Asker for Nobody {
    fn who(&self) -> Result<String, ProviderError> {
        Ok(String::new())
    }

    fn answered_by(&self) -> Result<String, ProviderError> {
        Ok(word::NOBODY.to_owned())
    }

    fn ask(&self, _question: Question) -> Result<Object<dyn Asked>, ProviderError> {
        Ok(Asked::into_object(Self))
    }
}

impl Asked for Nobody {
    fn outcome(&self, _wait_ms: u64) -> Result<Option<String>, ProviderError> {
        Ok(Some(word::NOBODY.to_owned()))
    }

    fn values(&self) -> Result<Map, ProviderError> {
        Ok(Map::new())
    }
}
