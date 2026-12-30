// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What several clients that sign in to one account know of its password, so that one a server turned down is not sent
//! again by the next: accounts lock.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use guatiao::Secret;
use guatiao::library::ProviderError;
use tokio::sync::{Mutex, MutexGuard};

#[derive(Default)]
struct Account {
    password: OnceLock<Secret<String>>,
    refused: OnceLock<String>,
    accepted: AtomicBool,
    /// A server refused a sign-in without saying why.
    doubted: AtomicBool,
    /// Held by the one sign-in in flight.
    gate: Mutex<()>,
}

/// One account's password, perhaps not known yet. Clones are the same one.
#[derive(Clone, Default)]
pub struct SharedPassword(Arc<Account>);

impl SharedPassword {
    /// The account whose password is `password`; `None` while nobody has given one.
    #[must_use]
    pub fn new(password: Option<Secret<String>>) -> Self {
        let account = Self::default();
        if let Some(password) = password {
            account.set(password);
        }
        account
    }

    /// Gives the password of an account that has none. The first one given stays.
    pub fn set(&self, password: Secret<String>) {
        let _ = self.0.password.set(password);
    }

    /// The password, once one was given.
    #[must_use]
    pub fn get(&self) -> Option<&Secret<String>> {
        self.0.password.get()
    }

    /// Why no sign-in is made with it any more, once one was turned down.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        self.0.refused.get().map(String::as_str)
    }

    /// The same account without keeping it alive.
    #[must_use]
    pub fn downgrade(&self) -> WeakPassword {
        WeakPassword(Arc::downgrade(&self.0))
    }

    /// Waits for the sign-in in flight, if there is one, and takes its place until the [`Attempt`] is let go.
    ///
    /// # Errors
    ///
    /// `REFUSED` when the password was turned down, or none was given.
    pub async fn attempt(&self) -> Result<Attempt<'_>, ProviderError> {
        let held = self.0.gate.lock().await;
        if let Some(why) = self.refusal() {
            return Err(ProviderError::refused(why));
        }
        let password = self
            .get()
            .ok_or_else(|| ProviderError::refused("no password was given"))?;
        Ok(Attempt {
            account: &self.0,
            password,
            _held: held,
        })
    }
}

/// A [`SharedPassword`] that lasts only while somebody else holds it.
#[derive(Clone, Default)]
pub struct WeakPassword(Weak<Account>);

impl WeakPassword {
    /// The account, while it is held.
    #[must_use]
    pub fn upgrade(&self) -> Option<SharedPassword> {
        self.0.upgrade().map(SharedPassword)
    }
}

/// One sign-in in flight. Letting it go says nothing of the password: the server was not reached, or what it refused
/// was not the password.
pub struct Attempt<'a> {
    account: &'a Account,
    password: &'a Secret<String>,
    _held: MutexGuard<'a, ()>,
}

impl Attempt<'_> {
    /// The password to sign in with.
    #[must_use]
    pub fn password(&self) -> &Secret<String> {
        self.password
    }

    /// The server took the password.
    pub fn accept(self) {
        self.account.accepted.store(true, Ordering::Release);
    }

    /// The server turned the password or the account down, and said so: no client sends it again.
    pub fn refuse(self, why: &str) {
        let _ = self.account.refused.set(format!(
            "{why}; the password is not sent again until the source is made again"
        ));
    }

    /// The server refused the sign-in without saying why: a wrong password, or an account that may not use this service.
    /// The next client may still try, and a second refusal of this kind is taken for the password's. One that was accepted
    /// before is right.
    pub fn doubt(self, why: &str) {
        if !self.account.accepted.load(Ordering::Acquire)
            && self.account.doubted.swap(true, Ordering::AcqRel)
        {
            self.refuse(why);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::SharedPassword;

    /// No other attempt is held, so the first poll answers.
    fn now<T>(future: impl Future<Output = T>) -> T {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("another attempt is held"),
        }
    }

    #[test]
    fn a_refusal_with_no_reason_counts_only_against_a_password_never_taken() {
        let unknown = SharedPassword::new(Some("p".to_owned().into()));
        now(unknown.attempt()).unwrap().doubt("no reason");
        assert!(unknown.refusal().is_none(), "another client may try once");
        now(unknown.attempt()).unwrap().doubt("no reason");
        assert!(now(unknown.attempt()).is_err());

        // An account without the right to the first service has the others.
        let other = SharedPassword::new(Some("p".to_owned().into()));
        now(other.attempt()).unwrap().doubt("no reason");
        now(other.attempt()).unwrap().accept();
        now(other.attempt()).unwrap().doubt("no reason");
        assert!(other.refusal().is_none());

        let known = SharedPassword::new(Some("p".to_owned().into()));
        now(known.attempt()).unwrap().accept();
        now(known.attempt()).unwrap().doubt("no right");
        assert!(known.refusal().is_none());
        now(known.attempt()).unwrap().refuse("locked");
        assert!(known.clone().refusal().unwrap().starts_with("locked"));
        assert!(now(known.attempt()).is_err());
    }

    #[test]
    fn the_first_password_given_stays_and_an_unused_account_goes() {
        let account = SharedPassword::default();
        assert!(now(account.attempt()).is_err());
        account.set("first".to_owned().into());
        account.set("second".to_owned().into());
        assert_eq!(now(account.attempt()).unwrap().password().expose(), "first");
        let weak = account.downgrade();
        assert!(weak.upgrade().is_some());
        drop(account);
        assert!(weak.upgrade().is_none());
    }
}
