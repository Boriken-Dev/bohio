//! What is settled before a password is sent: which controller it goes to, and which account it is.

use std::fmt::Write as _;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use bohio_api::ask::{Identity, text};
use bohio_api::guatiao::Map;
use bohio_api::guatiao::library::Object;
use bohio_api::vocab::ask as word;
use bohio_api::{Asker, Question};
use coqui_syshttp::stream::Dialer;
use coqui_syshttp::tls::{ClientCertificates, Tls, Trust};
use coqui_syshttp::{Error, ProxyConnector, proxy};
use sha2::{Digest, Sha256};

use crate::Settings;
use crate::bmc::{Failure, Login};

/// How long one look at a standing question waits.
const SLICE_MS: u64 = 250;
/// The most accounts that are tried.
const LOGINS: usize = 3;

/// The SHA-256 of `bytes`, as `sha256:HEX`.
fn fingerprint(bytes: &[u8]) -> String {
    let mut words = String::from("sha256:");
    for byte in Sha256::digest(bytes) {
        let _ = write!(words, "{byte:02x}");
    }
    words
}

/// The way to a controller: the one the system says, through its proxy where it has one.
pub(crate) fn dialer(limit: Duration) -> Dialer {
    Dialer::new()
        .with_connector(ProxyConnector::builder().timeout(limit).build())
        .with_handshake_timeout(limit)
}

/// Connections to a controller that `trust` vouches for.
pub(crate) fn tls(trust: Trust) -> Result<Tls, Failure> {
    Tls::builder()
        .trust(trust)
        .client_certificates(ClientCertificates::None)
        .build()
        .map_err(|why| Failure::Unreachable(why.to_string()))
}

fn failed(why: Error) -> Failure {
    match why {
        Error::Proxy(proxy::Error::Io(why)) => match why.kind() {
            ErrorKind::TimedOut => Failure::Late,
            // What the handshake itself failed by.
            ErrorKind::InvalidData => {
                Failure::NotRedfish(format!("no encrypted connection: {why}"))
            }
            _ => Failure::Unreachable(why.to_string()),
        },
        other => Failure::Unreachable(other.to_string()),
    }
}

/// `words` with a capital in front.
fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Whoever is asked, over the looks that one search takes at its controller.
pub(crate) struct Gate {
    settings: Arc<Settings>,
    asker: Object<dyn Asker>,
    /// The certificate that was accepted here: it is not asked about again, and no other one that needs asking takes its
    /// place.
    trusted: Option<String>,
    user: Option<String>,
    /// The account in use.
    login: Option<Login>,
    /// The password of `login` was given here, so another one may help.
    asked: bool,
    logins: usize,
}

impl Gate {
    pub(crate) fn new(settings: Arc<Settings>, asker: Object<dyn Asker>) -> Self {
        let user = settings.user.clone();
        Self {
            settings,
            asker,
            trusted: None,
            user,
            login: None,
            asked: false,
            logins: 0,
        }
    }

    /// The account's name, once there is one.
    pub(crate) fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    /// Puts `question` and waits for its answer, as long as `wanted` says anybody still wants it.
    fn put(&self, question: Question, wanted: &dyn Fn() -> bool) -> Option<Map> {
        let asked = self.asker.ask(question).ok()?;
        while wanted() {
            match asked.outcome(SLICE_MS).ok()?.as_deref() {
                None => {}
                Some(word::ANSWERED) => return asked.values().ok(),
                Some(_) => break,
            }
        }
        None
    }

    /// Looks at the controller's certificate, on a connection that carries nothing, and answers it when it is one to
    /// trust.
    pub(crate) async fn certificate(
        &mut self,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Trust, Failure> {
        let tls = tls(self.settings.trust.clone())?;
        let settings = &self.settings;
        let look = settings.dialer.look(&settings.host, settings.port, &tls);
        let shown = tokio::time::timeout(self.settings.limit, look)
            .await
            .map_err(|_| Failure::Late)?
            .map_err(failed)?;
        let presented = fingerprint(&shown.certificate);
        // Whoever vouches for it, what follows is to this very machine.
        let accepted = Trust::Certificate(shown.certificate);
        if let Some(known) = &self.settings.fingerprint {
            if *known != presented {
                return Err(Failure::Untrusted(format!(
                    "it is not the machine it is known as: its certificate is {presented}"
                )));
            }
            return Ok(accepted);
        }
        let Some(problem) = shown.problem else {
            return Ok(accepted);
        };
        if self.trusted.as_ref() == Some(&presented) {
            return Ok(accepted);
        }
        if self.trusted.is_some() {
            return Err(Failure::Untrusted(format!(
                "it showed another certificate than the one that was trusted: {presented}"
            )));
        }
        let identity = Identity::new(&self.settings.machine(), "x509", &presented);
        let question = Question::identity("Is this the machine you mean?", identity)
            .detail(&sentence(&problem.to_string()));
        let agreed = self
            .put(question.clone(), wanted)
            .is_some_and(|values| question.trusts(&values));
        if !agreed {
            return Err(Failure::Untrusted(format!(
                "its certificate is not trusted ({problem}), and nobody said it is the machine that is meant. Set \
                 `fingerprint` to {presented} if it is"
            )));
        }
        self.trusted = Some(presented);
        Ok(accepted)
    }

    /// The account to sign with: the one of the settings, or the one that is asked for. Asking goes to the same answer
    /// until [`Gate::turned_down`].
    pub(crate) fn login(&mut self, wanted: &dyn Fn() -> bool) -> Result<Login, Failure> {
        if let Some(login) = &self.login {
            return Ok(login.clone());
        }
        let again = self.logins > 0;
        if let (Some(user), Some(password), false) = (&self.user, &self.settings.password, again) {
            let login = Login {
                user: user.clone(),
                password: password.clone(),
            };
            self.login = Some(login.clone());
            return Ok(login);
        }
        // An account that was turned down may be the wrong one, so it is asked for again.
        let ask_user = self.user.is_none() || again;
        let mut fields = Vec::new();
        if ask_user {
            fields.push(("username", "User name", false));
        }
        fields.push(("password", "Password", true));
        let machine = self.settings.machine();
        let title = match &self.user {
            Some(user) => format!("The password of {user}"),
            None => "The user name and password".to_owned(),
        };
        let detail = if again {
            format!("{machine}. The server refused the last answer")
        } else {
            machine.clone()
        };
        let missing = || {
            let what = match &self.user {
                Some(user) => format!("the password of {user}: set `password`"),
                None if self.settings.password.is_some() => "a user name: set `user`".to_owned(),
                None => "a user name and a password: set `user` and `password`".to_owned(),
            };
            Failure::NoAccount(format!("it wants {what}. None was given"))
        };
        let known = self.user.as_deref().unwrap_or_default();
        let question = Question::new(word::PASSWORD, &title)
            .at(&machine, known)
            .again(again)
            .detail(&detail)
            .filling(&fields)
            .map_err(|_| missing())?;
        let values = self.put(question, wanted).ok_or_else(missing)?;
        let user = if ask_user {
            text(&values, "username").map(str::to_owned)
        } else {
            self.user.clone()
        };
        let user = user
            .filter(|user| !user.is_empty() && !user.contains(':'))
            .ok_or_else(missing)?;
        let password = text(&values, "password").ok_or_else(missing)?.to_owned();
        self.user = Some(user.clone());
        self.asked = true;
        let login = Login { user, password };
        self.login = Some(login.clone());
        Ok(login)
    }

    /// The controller refused the account. Whether another one is worth asking for: a password from the settings is tried
    /// once, as an account locks after a few wrong ones.
    pub(crate) fn turned_down(&mut self) -> bool {
        self.login = None;
        self.logins += 1;
        std::mem::take(&mut self.asked) && self.logins < LOGINS
    }
}
