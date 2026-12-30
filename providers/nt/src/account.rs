// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one account every part signs in with: what is known of its password, who is asked for it, and whether the machine
//! takes a connection at all.

use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bohio_api::ask::text;
use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::sign_in::{SharedPassword, WeakPassword};
use bohio_api::vocab::ask as word;
use bohio_api::{Asked, Asker, Question};

/// How long one wait for an answer lasts before the next, in milliseconds.
const WAIT_MS: u64 = 250;

/// Where a part is reached, and how long reaching it may take.
#[derive(Clone, Copy)]
pub(crate) struct At {
    pub port: u16,
    pub limit: Duration,
}

pub(crate) struct Account {
    pub host: String,
    pub user: String,
    /// The source's own: the configured password, or the one its owner gave.
    pub password: SharedPassword,
    /// Whoever the source was made for, when it was made for somebody.
    pub owner: Option<Arc<Object<dyn Asker>>>,
    /// Held while the owner is asked, so one question stands.
    asking: Mutex<()>,
    /// How many questions to the owner got no password: what waited on one does not ask again.
    unanswered: AtomicU64,
    /// The password each opener was asked for, while something of theirs holds it.
    asked: Mutex<HashMap<String, WeakPassword>>,
}

fn refused(why: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_REFUSED, why)
}

/// Whether there is somebody behind `asker` to answer.
pub(crate) fn answers(asker: &Object<dyn Asker>) -> bool {
    asker.answered_by().is_ok_and(|by| by != word::NOBODY)
}

impl Account {
    pub(crate) fn new(
        host: String,
        user: String,
        password: SharedPassword,
        owner: Option<Arc<Object<dyn Asker>>>,
    ) -> Self {
        Self {
            host,
            user,
            password,
            owner,
            asking: Mutex::default(),
            unanswered: AtomicU64::new(0),
            asked: Mutex::default(),
        }
    }

    /// The refusal of a use that has no password and nobody to ask.
    pub(crate) fn nobody(&self) -> ProviderError {
        refused(&format!(
            "no password is set for {} on {}, and there is nobody to ask",
            self.user, self.host
        ))
    }

    /// Asks `asker` for the password and puts it in `into`.
    pub(crate) fn ask(
        &self,
        asker: &Object<dyn Asker>,
        into: &SharedPassword,
    ) -> Result<(), ProviderError> {
        if !answers(asker) {
            return Err(self.nobody());
        }
        let question = Question::new(word::PASSWORD, &format!("The password of {}", self.user))
            .at(&self.host, &self.user)
            .detail(&self.host)
            .filling(&[("password", "Password", true)])?;
        let asked = asker.ask(question)?;
        let outcome = loop {
            if let Some(outcome) = asked.outcome(WAIT_MS)? {
                break outcome;
            }
        };
        if outcome == word::ANSWERED {
            let values = asked.values()?;
            if let Some(given) = text(&values, "password").filter(|given| !given.is_empty()) {
                into.set(given.to_owned().into());
                return Ok(());
            }
        }
        Err(refused(&format!(
            "the password of {} on {} was not given ({outcome})",
            self.user, self.host
        )))
    }

    /// The source's password, for a use that brings nobody to ask: the configured one, else its owner's answer.
    pub(crate) fn ready(&self) -> Result<(), ProviderError> {
        if self.password.get().is_some() {
            return Ok(());
        }
        let owner = self.owner.as_ref().ok_or_else(|| self.nobody())?;
        let before = self.unanswered.load(Ordering::SeqCst);
        let _one = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        if self.password.get().is_some() {
            return Ok(());
        }
        if self.unanswered.load(Ordering::SeqCst) != before {
            return Err(refused("the question for the password was not answered"));
        }
        self.ask(owner, &self.password).inspect_err(|_| {
            self.unanswered.fetch_add(1, Ordering::SeqCst);
        })
    }

    /// The password of whoever `asker` answers for, which may not have been given yet. An empty name is nobody's: what it
    /// gives is shared with nothing.
    pub(crate) fn of(&self, asker: &Object<dyn Asker>) -> Result<SharedPassword, ProviderError> {
        let who = asker.who()?;
        if who.is_empty() {
            return Ok(SharedPassword::default());
        }
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.retain(|_, password| password.upgrade().is_some());
        if let Some(password) = asked.get(&who).and_then(WeakPassword::upgrade) {
            return Ok(password);
        }
        let password = SharedPassword::default();
        asked.insert(who, password.downgrade());
        Ok(password)
    }

    /// Whether the machine takes a connection at `at`, which sends nothing.
    pub(crate) fn reach(&self, at: At) -> Result<(), String> {
        let host = self.host.trim_matches(['[', ']']);
        let failed = |why: String| format!("{}, port {}: {why}", self.host, at.port);
        let mut last = "no address has this name".to_owned();
        for address in (host, at.port)
            .to_socket_addrs()
            .map_err(|error| failed(error.to_string()))?
        {
            match TcpStream::connect_timeout(&address, at.limit) {
                Ok(_) => return Ok(()),
                Err(error) => last = error.to_string(),
            }
        }
        Err(failed(last))
    }
}

/// The source's owner as the asker of one opening.
pub(crate) struct Owner(pub Arc<Object<dyn Asker>>);

impl Asker for Owner {
    fn who(&self) -> Result<String, ProviderError> {
        self.0.who()
    }

    fn answered_by(&self) -> Result<String, ProviderError> {
        self.0.answered_by()
    }

    fn ask(&self, question: Question) -> Result<Object<dyn Asked>, ProviderError> {
        self.0.ask(question)
    }
}
