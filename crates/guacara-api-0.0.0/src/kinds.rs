//! The kinds: a provider of secrets, and what its host lends it.
//!
//! The kinds' names are here and nowhere else. Slot order is the interface, and a slot not every provider has gets a
//! default body. Every call blocks; a host calls from a thread of its own, never from an async worker.

use guatiao::Value;
use guatiao::library::ProviderError;

use crate::error::unsupported;
use crate::hold::{Holding, Watched, Watching};
use crate::model::{
    Acting, Carry, Fetch, Filing, Listed, Listing, Lock, Locking, Looked, Looking, Placed, Placing,
    ProviderInfo, Reading, Removing, Run, Signed, Signing, Stating, Unlocking, Vaulted, Vaulting,
    Writing, Written,
};

/// What a host lends a provider for the length of one call.
///
/// A provider that needs a program (a password manager's command) starts it here and nowhere else, so the program
/// runs where the host chooses, with no console window of its own. A provider that talks to a server does so here
/// too, through the host's proxy and the certificates it trusts.
#[guatiao::kind(object, name = "guacara_host")]
pub trait Host: Send + Sync {
    /// Runs a program to its end and answers a [`Ran`](crate::Ran) as a value: what it wrote, in memory that is
    /// wiped. The program's environment, its time limit and its output limit are as [`Run`] says. Unsupported from
    /// a host that runs none.
    #[sensitive]
    fn run(&self, run: Run) -> Result<Value, ProviderError>;

    /// Makes one HTTP exchange and answers a [`Fetched`](crate::Fetched) as a value, in memory that is wiped. What is
    /// sent and allowed is as [`Fetch`] says; a server that cannot be reached, the time limit and the size limit are
    /// faults told apart by [`error`](crate::error). The default: unsupported, from a host that offers no network.
    #[sensitive]
    fn fetch(&self, fetch: Fetch) -> Result<Value, ProviderError> {
        let _ = fetch;
        Err(unsupported("this host offers no network"))
    }

    /// Takes one message to another machine and answers a [`Carried`](crate::Carried) as a value, in memory that is wiped,
    /// as [`Carry`] says. A machine that is not there and one that does not answer in time are the faults of
    /// [`Host::fetch`]. For a provider that cannot connect by itself, as in a browser. The default: unsupported.
    #[sensitive]
    fn carry(&self, carry: Carry) -> Result<Value, ProviderError> {
        let _ = carry;
        Err(unsupported("this host reaches no other machine"))
    }

    /// Reads or replaces a file the host keeps, and answers a [`Filed`](crate::Filed) as a value, in memory that is wiped, as
    /// [`Filing`] says. For a provider that has no files where it runs, as in a browser. The default: unsupported.
    #[sensitive]
    fn file(&self, filing: Filing) -> Result<Value, ProviderError> {
        let _ = filing;
        Err(unsupported("this host keeps no files"))
    }
}

/// A provider of secrets. One instance is one configuration of one provider: one vault, one store.
///
/// Its settings are a schema the provider declares; a setting that is itself a secret is marked sensitive, and a
/// host fills it from another instance. Every setting has a default, so a host can build an instance to describe
/// the provider before anyone has set it up.
///
/// An item is a record of named fields. No slot answers a whole store's values: a listing holds names, kinds and
/// states, and a read names one item.
///
/// What is not a fault is an [`Outcome`](crate::Outcome) in the answer. A provider never opens a prompt of its
/// own and never waits for a person: it says locked, waiting or refused, and the host decides who to ask.
#[guatiao::kind(name = "guacara_secrets")]
pub trait SecretProvider: Send + Sync {
    /// What it is and can do. Cheap, and the same on every call.
    fn describe(&self) -> Result<ProviderInfo, ProviderError>;

    /// Reads fields of one item and answers a [`Read`](crate::Read) as a value, in memory that is wiped.
    #[sensitive]
    fn read(&self, request: Reading, host: &dyn Host) -> Result<Value, ProviderError>;

    /// Whether it can be read now, asked without changing anything. The default: unlocked.
    fn state(&self, request: Stating, host: &dyn Host) -> Result<Lock, ProviderError> {
        let _ = (request, host);
        Ok(Lock::unlocked())
    }

    /// Unlocks it and answers an [`Unlocked`](crate::Unlocked) as a value: how it stands after, or a form and a
    /// token for a second step. A secret that does not unlock it is answered `refused`, not a fault, and leaves it
    /// locked. The default: unsupported, for a provider that is never locked.
    ///
    /// A provider never waits for a person inside a call. With `caller.attended`, an `unlock` with no secret on a
    /// provider whose `Lock::takes_secret` is false asks the system to show its own window and answers `waiting`
    /// at once; the host watches `state`. Unattended, it answers `locked` with `needs_person` and shows nothing.
    #[sensitive]
    fn unlock(&self, request: Unlocking, host: &dyn Host) -> Result<Value, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider cannot be locked"))
    }

    /// Locks it, forgetting what unlocked it, and answers its state after. The default: unsupported.
    fn lock(&self, request: Locking, host: &dyn Host) -> Result<Lock, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider cannot be locked"))
    }

    /// The items it holds, a page at a time: what each is, never a value. The default: unsupported, for a provider
    /// that cannot say what it holds.
    fn list(&self, request: Listing, host: &dyn Host) -> Result<Listed, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider does not list its items"))
    }

    /// One item as it stands, by its id, without any value: its fields' names and kinds, its status and what can
    /// be done to it. The default: unsupported.
    fn look(&self, request: Looking, host: &dyn Host) -> Result<Looked, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider does not look at single items"))
    }

    /// Keeps fields of one item, making it when it is not there (or when the request names none), and answers a
    /// [`Written`] as a value. The check of `expect` and the write are one step. The default: unsupported, for a
    /// provider that keeps nothing it is given.
    #[sensitive]
    fn write(&self, request: Writing, host: &dyn Host) -> Result<Value, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider does not keep what it is given"))
    }

    /// Removes one item; one that is not there is answered as missing, not as a fault. The default: unsupported.
    fn remove(&self, request: Removing, host: &dyn Host) -> Result<Written, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider does not remove items"))
    }

    /// Does one of the actions an item's listing names (check out, check in, request), or with no item one the
    /// provider's state names, and answers an [`Acted`](crate::Acted) as a value: the item as it is after. An
    /// action somebody else must approve answers waiting at once; one that needs more from the caller (a reason, a
    /// second factor) answers needs input with a form and a token to go on with. Checking in a lease that is
    /// already gone is done. The default: unsupported.
    #[sensitive]
    fn act(&self, request: Acting, host: &dyn Host) -> Result<Value, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider offers no actions"))
    }

    /// The places its items sit in (folders, organisations, collections), beneath the one asked, each with what
    /// it is and, when cheap, how many items sit directly in it: so an empty folder shows and a tree is drawn
    /// without listing every item. The default: unsupported, for a provider whose items sit nowhere.
    fn places(&self, request: Placing, host: &dyn Host) -> Result<Placed, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider keeps no places"))
    }

    /// Signs data with the private key of one item, which stays where the provider keeps it: for a provider whose
    /// keys cannot be read out (a token, a remote signer). An algorithm the key does not have, and one whose hash
    /// is SHA-1, is answered `refused`. The default: unsupported, for a provider whose keys are read; its host
    /// signs with the key's field instead.
    fn sign(&self, request: Signing, host: &dyn Host) -> Result<Signed, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider does not sign"))
    }

    /// The vaults it reaches: what each is called, whether it can be read, what the caller may do there and, where the
    /// provider can be sure, which vault it is wherever it is kept. Asked without opening anything and without a person. The
    /// default: unsupported, for a provider that is one vault and knows no more of it than `state` says.
    fn vaults(&self, request: Vaulting, host: &dyn Host) -> Result<Vaulted, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider does not tell its vaults"))
    }

    /// Takes, extends, gives back or tells the holds on one item, and answers a [`Held`](crate::Held) as a value: so that one
    /// program at a time renews a login and no more use it than may. It answers at once; a host that is to wait asks again.
    /// While somebody holds an item to renew it, [`write`](Self::write) and [`remove`](Self::remove) are done for that hold
    /// alone, and one that names a hold that ended is a conflict whatever the revision. The default: unsupported.
    #[sensitive]
    fn hold(&self, request: Holding, host: &dyn Host) -> Result<Value, ProviderError> {
        let _ = (request, host);
        Err(unsupported("the items of this provider cannot be held"))
    }

    /// Waits until one of the items named is at another revision than the caller knows, or the time is up, and tells which: for
    /// a provider that hears of a change. The default: unsupported, for one whose host looks at the revisions now and then.
    fn watch(&self, request: Watching, host: &dyn Host) -> Result<Watched, ProviderError> {
        let _ = (request, host);
        Err(unsupported("this provider does not tell of changes"))
    }
}
