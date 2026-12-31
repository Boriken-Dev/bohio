//! A store in memory with the limits of Credential Manager, and a lock a test can close.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use core::time::Duration;
use std::sync::Mutex;

use zeroize::Zeroizing;

use crate::others::Other;
use crate::vault::{Fault, Requested, Standing, Vault};
use crate::window::{Asking, Window};

/// The most bytes Credential Manager keeps in one entry.
pub(super) const ENTRY_LIMIT: usize = 2560;

/// What the person at the system does with its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Person {
    /// The window stays up: nobody has answered it yet.
    Waits,
    /// The store is open at once.
    Opens,
    /// The window is closed and the store stays locked.
    Closes,
}

/// The system behind the store: its lock, and the person who answers its window.
#[derive(Debug)]
struct Desktop {
    locked: AtomicBool,
    /// What the person does with the window the system shows: opens the store, or closes it.
    person: Mutex<Person>,
    /// How many windows the store was asked to show.
    windows: AtomicUsize,
    /// How long a request takes to reach the system, or none when it never does.
    reached_after: Mutex<Option<Duration>>,
}

impl Desktop {
    /// What the thread that asks for the window runs: whether the store was opened.
    fn ask(self: &Arc<Self>, asking: &Asking) -> bool {
        let Some(slow) = *self.reached_after.lock().unwrap() else {
            return false;
        };
        std::thread::sleep(slow);
        self.windows.fetch_add(1, Ordering::SeqCst);
        asking.made();
        // The test ending takes the store away, and this with it.
        while Arc::strong_count(self) > 1 {
            let person = *self.person.lock().unwrap();
            match person {
                Person::Opens => self.locked.store(false, Ordering::SeqCst),
                Person::Closes => return false,
                Person::Waits => {}
            }
            if !self.locked.load(Ordering::SeqCst) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }
}

/// What another program keeps: who for, and the value.
type Kept = (Option<String>, Vec<u8>);

/// Entries in memory, under one service.
#[derive(Debug)]
pub(crate) struct Double {
    entries: Mutex<BTreeMap<String, Vec<u8>>>,
    /// What other programs keep there, by name.
    others: Mutex<BTreeMap<String, Kept>>,
    desktop: Arc<Desktop>,
    window: Arc<Window>,
    listable: bool,
    /// Whether the store can say it is locked without a call that prompts (a Secret Service can, a Keychain cannot).
    probing: AtomicBool,
    /// The password that opens it, where it takes one.
    password: Mutex<Option<&'static str>>,
    /// How many entries a call may still write before the store fails it, to stop a write half way.
    writes_left: Mutex<Option<usize>>,
}

impl Double {
    pub(super) fn new(listable: bool) -> Self {
        Self {
            entries: Mutex::new(BTreeMap::new()),
            others: Mutex::new(BTreeMap::new()),
            desktop: Arc::new(Desktop {
                locked: AtomicBool::new(false),
                person: Mutex::new(Person::Waits),
                windows: AtomicUsize::new(0),
                reached_after: Mutex::new(Some(Duration::ZERO)),
            }),
            window: Arc::default(),
            listable,
            probing: AtomicBool::new(true),
            password: Mutex::new(None),
            writes_left: Mutex::new(None),
        }
    }

    /// Closes the store as a locked keychain is: every call is refused until it opens.
    pub(super) fn lock(&self, locked: bool) {
        self.desktop.locked.store(locked, Ordering::SeqCst);
    }

    /// Makes the store unable to say whether it is locked, as a Keychain is.
    pub(super) fn stop_probing(&self) {
        self.probing.store(false, Ordering::SeqCst);
    }

    /// Has another program keep `value` there.
    pub(super) fn another_keeps(&self, name: &str, user: Option<&str>, value: &[u8]) {
        let kept = (user.map(str::to_owned), value.to_vec());
        self.others.lock().unwrap().insert(name.to_owned(), kept);
    }

    /// Has the store take a password, which this one is.
    pub(super) fn opened_by(&self, password: &'static str) {
        *self.password.lock().unwrap() = Some(password);
    }

    /// What the person does with the next window.
    pub(super) fn person_will(&self, person: Person) {
        *self.desktop.person.lock().unwrap() = person;
    }

    /// How long the next request takes to reach the system; none when it never does.
    pub(super) fn reached_after(&self, slow: Option<Duration>) {
        *self.desktop.reached_after.lock().unwrap() = slow;
    }

    /// How many windows the store was asked to show.
    pub(super) fn windows(&self) -> usize {
        self.desktop.windows.load(Ordering::SeqCst)
    }

    /// Lets this many more entries be written, then fails every write.
    pub(super) fn fail_writes_after(&self, writes: usize) {
        *self.writes_left.lock().unwrap() = Some(writes);
    }

    /// The names of the entries held.
    pub(super) fn names(&self) -> Vec<String> {
        self.entries.lock().unwrap().keys().cloned().collect()
    }

    fn check(&self) -> Result<(), Fault> {
        if self.desktop.locked.load(Ordering::SeqCst) {
            Err(Fault::Locked)
        } else {
            Ok(())
        }
    }
}

impl Vault for Double {
    fn get(&self, user: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Fault> {
        self.check()?;
        Ok(self
            .entries
            .lock()
            .unwrap()
            .get(user)
            .map(|bytes| Zeroizing::new(bytes.clone())))
    }

    fn set(&self, user: &str, bytes: &[u8]) -> Result<(), Fault> {
        self.check()?;
        if bytes.len() > ENTRY_LIMIT {
            return Err(Fault::Refused);
        }
        if let Some(left) = self.writes_left.lock().unwrap().as_mut() {
            if *left == 0 {
                return Err(Fault::Unreachable);
            }
            *left -= 1;
        }
        self.entries
            .lock()
            .unwrap()
            .insert(user.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, user: &str) -> Result<(), Fault> {
        self.check()?;
        self.entries.lock().unwrap().remove(user);
        Ok(())
    }

    fn can_list(&self) -> bool {
        self.listable
    }

    fn users(&self) -> Result<Vec<String>, Fault> {
        self.check()?;
        Ok(self.entries.lock().unwrap().keys().cloned().collect())
    }

    fn is_locked(&self) -> Result<Standing, Fault> {
        Ok(if !self.probing.load(Ordering::SeqCst) {
            Standing::Unknown
        } else if self.desktop.locked.load(Ordering::SeqCst) {
            Standing::Locked
        } else {
            Standing::Open
        })
    }

    fn others(&self) -> Result<Vec<Other>, Fault> {
        self.check()?;
        let others = self.others.lock().unwrap();
        Ok(others
            .iter()
            .map(|(name, (user, _))| Other {
                name: name.clone(),
                user: user.clone(),
            })
            .collect())
    }

    fn other(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Fault> {
        self.check()?;
        let others = self.others.lock().unwrap();
        Ok(others
            .get(name)
            .map(|(_, value)| Zeroizing::new(value.clone())))
    }

    fn forget_other(&self, name: &str) -> Result<bool, Fault> {
        self.check()?;
        Ok(self.others.lock().unwrap().remove(name).is_some())
    }

    fn takes_password(&self) -> bool {
        self.password.lock().unwrap().is_some()
    }

    fn open_with(&self, password: &str) -> Result<(), Fault> {
        if *self.password.lock().unwrap() == Some(password) {
            self.lock(false);
        }
        Ok(())
    }

    fn look_again(&self) {}

    fn request_unlock(&self) -> Result<Requested, Fault> {
        if !self.probing.load(Ordering::SeqCst) {
            return Ok(Requested::ByUse);
        }
        if !self.desktop.locked.load(Ordering::SeqCst) {
            return Ok(Requested::Open);
        }
        let desktop = Arc::downgrade(&self.desktop);
        self.window
            .request(move |asking| desktop.upgrade().is_some_and(|desktop| desktop.ask(asking)))
    }
}
