//! What whoever opens is asked: whether the node is the one that is meant, and the API token.

use std::fmt::Write as _;

use bohio_api::ask::{Identity, text};
use bohio_api::guatiao::library::Object;
use bohio_api::guatiao::{Map, Secret};
use bohio_api::vocab::ask as word;
use bohio_api::{Asker, Question};
use coqui_syshttp::tls::{Shown, Trust};
use sha2::{Digest, Sha256};

use crate::api::Failure;
use crate::{Reach, is_token_name, is_token_value};

/// How long one look at a standing question waits.
const SLICE_MS: u64 = 250;

/// A token as it was settled on: its name, which is no secret, and its value.
#[derive(Clone)]
pub(crate) struct Token {
    pub(crate) user: String,
    pub(crate) secret: Secret<String>,
}

/// Whoever opens. A question holds up the thread it is put on.
pub(crate) struct Asking {
    asker: Object<dyn Asker>,
    machine: String,
}

/// The SHA-256 of `bytes`, as `sha256:HEX`.
pub(crate) fn fingerprint(bytes: &[u8]) -> String {
    let mut words = String::from("sha256:");
    for byte in Sha256::digest(bytes) {
        let _ = write!(words, "{byte:02x}");
    }
    words
}

impl Asking {
    pub(crate) fn new(asker: Object<dyn Asker>, reach: &Reach) -> Self {
        Self {
            asker,
            machine: reach.machine(),
        }
    }

    fn put(&self, question: Question) -> Option<Map> {
        let asked = self.asker.ask(question).ok()?;
        loop {
            match asked.outcome(SLICE_MS).ok()?.as_deref() {
                None => {}
                Some(word::ANSWERED) => return asked.values().ok(),
                Some(_) => return None,
            }
        }
    }

    /// What the connections that follow are held against, when `shown` is the certificate of the node that is meant.
    pub(crate) fn trusts(&self, reach: &Reach, shown: Shown) -> Result<Trust, Failure> {
        let presented = fingerprint(&shown.certificate);
        let exact = || Trust::Certificate(shown.certificate.clone());
        if let Some(known) = &reach.fingerprint {
            if *known == presented {
                return Ok(exact());
            }
            return Err(Failure::Refused(format!(
                "{} is not the machine it is known as: it has {presented}",
                self.machine
            )));
        }
        if matches!(reach.trust, Trust::Disabled) {
            return Ok(exact());
        }
        let Some(problem) = &shown.problem else {
            return Ok(reach.trust.clone());
        };
        let identity = Identity::new(&self.machine, "x509", &presented);
        let question = Question::identity("Is this the machine you mean?", identity)
            .detail(&sentence(&problem.to_string()));
        if self
            .put(question.clone())
            .is_some_and(|values| question.trusts(&values))
        {
            return Ok(exact());
        }
        Err(Failure::Refused(format!(
            "{} is not known yet, and nobody trusted it: it has {presented}",
            self.machine
        )))
    }

    /// The token, asking for what the settings lack. `again` after a node turned the last answer down.
    pub(crate) fn token(&self, reach: &Reach, again: bool) -> Result<Token, Failure> {
        let mut fields = Vec::new();
        if reach.user.is_none() {
            fields.push(("username", "Token name (USER@REALM!NAME)", false));
        }
        if reach.secret.is_none() {
            fields.push(("password", "Token secret", true));
        }
        if let (Some(user), Some(secret), true) = (&reach.user, &reach.secret, fields.is_empty()) {
            return Ok(Token {
                user: user.clone(),
                secret: secret.clone(),
            });
        }
        let detail = if again {
            format!("{}. The node refused the last answer", self.machine)
        } else {
            self.machine.clone()
        };
        let none = || {
            Failure::Refused(format!(
                "{} wants an API token, and none was given",
                self.machine
            ))
        };
        let question = Question::new(word::PASSWORD, "The API token")
            .at(&self.machine, reach.user.as_deref().unwrap_or_default())
            .again(again)
            .detail(&detail)
            .filling(&fields)
            .map_err(|_| none())?;
        let values = self.put(question).ok_or_else(none)?;
        let user = reach
            .user
            .clone()
            .or_else(|| text(&values, "username").map(|name| name.trim().to_owned()))
            .ok_or_else(none)?;
        let secret = reach
            .secret
            .clone()
            .or_else(|| text(&values, "password").map(|value| Secret::new(value.trim().to_owned())))
            .ok_or_else(none)?;
        if !is_token_name(&user) || !is_token_value(secret.expose()) || secret.expose().is_empty() {
            return Err(Failure::Token(format!(
                "{}: that is no API token: a name is USER@REALM!NAME",
                self.machine
            )));
        }
        Ok(Token { user, secret })
    }
}

/// `words` with a capital in front.
fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}
