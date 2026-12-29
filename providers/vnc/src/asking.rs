//! What whoever opens is asked: whether the server is the one that is meant, an account, a password.

use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::ask::{Identity, text};
use bohio_api::guatiao::{Map, Secret};
use bohio_api::guatiao::library::Object;
use bohio_api::vocab::ask as word;
use bohio_api::{Asker, Question};
use coqui_vnc::Credentials;
use sha2::{Digest, Sha256};

/// How long one look at a standing question waits.
const SLICE_MS: u64 = 250;

/// How much longer a server may take that has let an account in: macOS starts a session for one that has none.
const SESSION: Duration = Duration::from_secs(90);

#[derive(Default)]
struct Kept {
    /// The fingerprint that was accepted: the next connection of the same opening is not asked about again.
    trusted: Option<String>,
    user: Option<String>,
    /// The password of the settings, until a login takes it: one that was turned down is not tried again.
    password: Option<Secret<String>>,
    /// How long questions have stood.
    stood: Duration,
    /// Why it cannot go on: a question had no answer, or the server is another one.
    refused: Option<String>,
    /// A password was given, so another one may help.
    answered: bool,
    /// The last login was turned down.
    again: bool,
    /// The server of this connection showed the key or certificate it is to have.
    proved: bool,
    /// The server showed one before, so it has one.
    has_key: bool,
    /// The login of this connection names an account.
    account: bool,
    /// More time, where the server may have a session to start for the account first.
    patience: Duration,
}

/// Whoever opens, over the connections that one opening takes. A question holds up the thread it is put on, which is the
/// session's own.
pub(crate) struct Asking {
    asker: Object<dyn Asker>,
    machine: String,
    known: Option<String>,
    kept: Mutex<Kept>,
}

/// Names no answer.
impl std::fmt::Debug for Asking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Asking").finish_non_exhaustive()
    }
}

/// The SHA-256 of `bytes`, as `sha256:HEX`.
fn fingerprint(bytes: &[u8]) -> String {
    let mut words = String::from("sha256:");
    for byte in Sha256::digest(bytes) {
        let _ = write!(words, "{byte:02x}");
    }
    words
}

impl Asking {
    pub(crate) fn new(
        asker: Object<dyn Asker>,
        machine: &str,
        known: Option<&str>,
        user: Option<&str>,
        password: Option<&Secret<String>>,
    ) -> Self {
        Self {
            asker,
            machine: machine.to_owned(),
            known: known.map(str::to_ascii_lowercase),
            kept: Mutex::new(Kept {
                user: user.filter(|user| !user.is_empty()).map(str::to_owned),
                password: password.cloned(),
                has_key: known.is_some(),
                ..Kept::default()
            }),
        }
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Another connection begins.
    pub(crate) fn begin(&self) {
        let mut kept = self.kept();
        kept.has_key |= std::mem::take(&mut kept.proved);
        kept.account = false;
    }

    /// Whether the server of this connection showed its key or certificate.
    pub(crate) fn proved(&self) -> bool {
        self.kept().proved
    }

    /// Whether the server is one that has a key and did not show it, which is noted as why it cannot go on: somebody may be
    /// in its place.
    pub(crate) fn keyless(&self) -> bool {
        let mut kept = self.kept();
        let keyless = kept.has_key && !kept.proved;
        if keyless {
            kept.refused = Some(format!(
                "{} is known by a key and showed none now. Somebody may be in its place",
                self.machine
            ));
        }
        keyless
    }

    /// How long questions have stood so far.
    pub(crate) fn stood(&self) -> Duration {
        self.kept().stood
    }

    /// The server has let the account in.
    pub(crate) fn accepted(&self) {
        let mut kept = self.kept();
        if kept.account {
            kept.patience = SESSION;
        }
    }

    /// How much longer than usual it may take.
    pub(crate) fn patience(&self) -> Duration {
        self.kept().patience
    }

    /// Why the opening failed, when it was for want of an answer.
    pub(crate) fn refused(&self) -> Option<String> {
        self.kept().refused.clone()
    }

    /// The server turned the login down. Whether somebody may give another answer.
    pub(crate) fn turned_down(&self) -> bool {
        let mut kept = self.kept();
        kept.again = true;
        std::mem::take(&mut kept.answered)
    }

    fn put(&self, question: Question) -> Option<Map> {
        let since = Instant::now();
        let answer = self.wait(question);
        self.kept().stood += since.elapsed();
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

    /// Whether the server with the key or certificate `bytes` is the one that is meant.
    fn trusts(&self, bytes: &[u8], algorithm: &str, shown: Option<&str>, detail: &str) -> bool {
        let trusts = self.knows(bytes, algorithm, shown, detail);
        self.kept().proved = trusts;
        trusts
    }

    fn knows(&self, bytes: &[u8], algorithm: &str, shown: Option<&str>, detail: &str) -> bool {
        let presented = fingerprint(bytes);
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
        if self.kept().trusted.as_ref() == Some(&presented) {
            return true;
        }
        let mut identity = Identity::new(&self.machine, algorithm, &presented);
        identity.shown = shown.map(str::to_owned);
        let mut question = Question::identity("Is this the machine you mean?", identity);
        if !detail.is_empty() {
            question = question.detail(detail);
        }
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

    /// Whether the server with the RSA key `blob` is the one that is meant; `shown` is how its own tools print it.
    pub(crate) fn trusts_key(&self, blob: &[u8], shown: &str) -> bool {
        self.trusts(blob, "rsa", Some(shown), "")
    }

    /// Who logs in: with an account, where there are some. `None` when there is no answer, or none is to be had.
    pub(crate) fn credentials(&self, account: bool) -> Option<Credentials> {
        if self.keyless() {
            return None;
        }
        let (user, again) = {
            let mut kept = self.kept();
            if (kept.user.is_some() || !account)
                && let Some(password) = kept.password.take()
            {
                kept.answered = true;
                kept.account = account;
                let user = kept.user.clone().unwrap_or_default();
                return Some(Credentials::new(user, password.expose().as_str()));
            }
            (kept.user.clone(), kept.again)
        };
        // An account that was turned down may be the wrong one, so it is asked for again.
        let ask_user = account && (user.is_none() || again);
        let mut fields = Vec::new();
        if ask_user {
            fields.push(("username", "User name", false));
        }
        fields.push(("password", "Password", true));
        let title = match &user {
            Some(user) if account => format!("The password of {user}"),
            _ => "The password".to_owned(),
        };
        let detail = if again {
            format!("{}. The server refused the last answer", self.machine)
        } else {
            self.machine.clone()
        };
        let known = user.as_deref().unwrap_or_default();
        let question = Question::new(word::PASSWORD, &title)
            .at(&self.machine, known)
            .again(again)
            .detail(&detail)
            .filling(&fields)
            .ok()?;
        let Some(values) = self.put(question) else {
            self.kept().refused = Some(if again {
                format!(
                    "{} refused the login, and no other password was given",
                    self.machine
                )
            } else {
                format!("{} wants a password, and none was given", self.machine)
            });
            return None;
        };
        let user = if ask_user {
            text(&values, "username").map(str::to_owned)
        } else {
            user
        };
        let mut kept = self.kept();
        kept.answered = true;
        kept.account = account;
        kept.user.clone_from(&user);
        // It belongs to the account of the settings, and somebody has answered with another one.
        kept.password = None;
        let password = text(&values, "password").unwrap_or_default();
        Some(Credentials::new(user.unwrap_or_default(), password))
    }

    /// Whether the server with this certificate, in DER, is the one that is meant. `problem` is what is wrong with it.
    pub(crate) fn trusts_certificate(&self, certificate: &[u8], problem: Option<&str>) -> bool {
        match problem {
            Some(problem) => self.trusts(certificate, "x509", None, &sentence(problem)),
            // The authorities vouch for it, so nobody is asked; one that is known is that one or none.
            None if self.known.is_some() => self.trusts(certificate, "x509", None, ""),
            None => {
                self.kept().proved = true;
                true
            }
        }
    }
}

/// `words` with a capital in front.
fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}
