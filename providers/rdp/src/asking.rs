//! What whoever opens is asked: whether the server is the one that is meant, and an account with its password.

use std::fmt::Write as _;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::ask::{Identity, text};
use bohio_api::guatiao::library::Object;
use bohio_api::guatiao::{Map, Secret};
use bohio_api::vocab::ask as word;
use bohio_api::{Asker, Question};
use sha2::{Digest, Sha256};

/// How long one look at a standing question waits.
const SLICE_MS: u64 = 250;

#[derive(Default)]
struct Kept {
    /// The fingerprint that was accepted: the next connection of the same opening is not asked about again.
    trusted: Option<String>,
    /// How long questions have stood.
    stood: Duration,
    /// A question was put since the last connection began.
    asked: bool,
    /// Why it cannot go on: a question had no answer, or the server is another one.
    refused: Option<String>,
}

/// Whoever opens, over the connections that one opening takes. A question holds up the thread it is put on, which is the
/// session's own.
pub(crate) struct Asking {
    asker: Object<dyn Asker>,
    machine: String,
    known: Option<String>,
    kept: Mutex<Kept>,
}

/// The SHA-256 of `bytes`, as `sha256:HEX`.
pub(crate) fn fingerprint(bytes: &[u8]) -> String {
    let mut words = String::from("sha256:");
    for byte in Sha256::digest(bytes) {
        let _ = write!(words, "{byte:02x}");
    }
    words
}

/// `words` with a capital in front.
fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

impl Asking {
    pub(crate) fn new(asker: Object<dyn Asker>, machine: &str, known: Option<&str>) -> Self {
        Self {
            asker,
            machine: machine.to_owned(),
            known: known.map(str::to_ascii_lowercase),
            kept: Mutex::default(),
        }
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Another connection begins.
    pub(crate) fn begin(&self) {
        self.kept().asked = false;
    }

    /// Whether a question stood during this connection: the server may have given up on it meanwhile.
    pub(crate) fn asked(&self) -> bool {
        self.kept().asked
    }

    /// How long questions have stood so far.
    pub(crate) fn stood(&self) -> Duration {
        self.kept().stood
    }

    /// Why the opening failed, when it was for want of an answer or of the right server.
    pub(crate) fn refused(&self) -> Option<String> {
        self.kept().refused.clone()
    }

    fn put(&self, question: Question) -> Option<Map> {
        let since = Instant::now();
        let answer = self.wait(question);
        let mut kept = self.kept();
        kept.stood += since.elapsed();
        kept.asked = true;
        answer
    }

    fn wait(&self, question: Question) -> Option<Map> {
        let asked = self.asker.ask(question).ok()?;
        loop {
            match asked.outcome(SLICE_MS).ok()?.as_deref() {
                None => {}
                Some(word::ANSWERED) => return asked.values().ok(),
                Some(_) => return None,
            }
        }
    }

    /// Whether the server with this certificate, in DER, is the one that is meant. `problem` is what is wrong with it,
    /// absent when the authorities vouch for it.
    pub(crate) fn trusts_certificate(&self, certificate: &[u8], problem: Option<&str>) -> bool {
        let presented = fingerprint(certificate);
        if let Some(known) = &self.known {
            if *known == presented {
                return true;
            }
            self.kept().refused = Some(format!(
                "{} is not the machine it is known as: it has {presented}",
                self.machine
            ));
            return false;
        }
        let Some(problem) = problem else {
            return true;
        };
        if self.kept().trusted.as_ref() == Some(&presented) {
            return true;
        }
        let question = Question::identity(
            "Is this the machine you mean?",
            Identity::new(&self.machine, "x509", &presented),
        )
        .detail(&sentence(problem));
        let accepted = self
            .put(question.clone())
            .is_some_and(|values| question.trusts(&values));
        let mut kept = self.kept();
        if accepted {
            kept.trusted = Some(presented);
        } else {
            kept.refused = Some(format!(
                "{} is not known yet, and nobody trusted it: it has {presented}",
                self.machine
            ));
        }
        accepted
    }

    /// Asks who signs in: the password, and the account where `user` does not say. `again` is why the last answer was
    /// turned down, where one was. `None` when there is no answer.
    pub(crate) fn account(
        &self,
        user: Option<&str>,
        again: Option<&str>,
    ) -> Option<(String, Secret<String>)> {
        // An account that was turned down may be the wrong one, so it is asked for again.
        let ask_user = user.is_none() || again.is_some();
        let mut fields = Vec::new();
        if ask_user {
            fields.push(("username", "User name", false));
        }
        fields.push(("password", "Password", true));
        let title = match user {
            Some(user) => format!("The password of {user}"),
            None => "The account and its password".to_owned(),
        };
        let detail = match again {
            Some(why) => format!("{}. {}", self.machine, sentence(why)),
            None => self.machine.clone(),
        };
        let question = Question::new(word::PASSWORD, &title)
            .at(&self.machine, user.unwrap_or_default())
            .again(again.is_some())
            .detail(&detail)
            .filling(&fields)
            .ok()?;
        let values = self.put(question);
        let answered = values.as_ref().and_then(|values| {
            let user = if ask_user {
                text(values, "username").or(user)
            } else {
                user
            };
            let password = text(values, "password").filter(|password| !password.is_empty())?;
            Some((
                user.filter(|user| !user.is_empty())?.to_owned(),
                Secret::new(password.to_owned()),
            ))
        });
        if answered.is_none() {
            self.kept().refused = Some(match again {
                Some(why) => format!("{}: {why}", self.machine),
                None => format!("{} wants a password, and none was given", self.machine),
            });
        }
        answered
    }
}
