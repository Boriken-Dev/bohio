//! The messages of `guacara-secrets/1`, in Guatiao's wire format.

use guacara_api::guatiao::value::wire;
use guacara_api::guatiao::{Alloc, FromValue, Schema, ToValue, Value};
use guacara_api::{Holding, Listing, Looking, Reading, Removing, Vaulting, Watching, Writing};
use zeroize::Zeroizing;

use crate::{Error, MAX_ANSWER, PeerId};

/// One question about secrets: exactly one of its parts. A question of a kind this build does not know has none, and is
/// answered refused. An item is named `<instance>/<item>`, as the peer that holds it names both.
///
/// The `caller` of a part is left empty: who asks is the key the link was proven with.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
#[non_exhaustive]
pub struct Asking {
    /// The items this machine may see, a page at a time.
    pub list: Option<Listing>,
    /// One item as it stands, without a value.
    pub look: Option<Looking>,
    /// Fields of one item.
    pub read: Option<Reading>,
    /// An item to add or to change.
    pub write: Option<Writing>,
    /// An item to remove.
    pub remove: Option<Removing>,
    /// The vaults this machine may know of.
    pub vaults: Option<Vaulting>,
    /// What to do with the holds on an item.
    pub hold: Option<Holding>,
    /// Items to be told of a change of.
    pub watch: Option<Watching>,
    /// Of a request that is passed on: the ids it came through, who asked first at the front
    /// ([`Caller::through`](guacara_api::Caller::through)). It does not name this machine, which the link proves.
    pub through: Vec<String>,
}

impl Asking {
    /// Asks for a page of items.
    #[must_use]
    pub fn list(mut listing: Listing) -> Self {
        let through = core::mem::take(&mut listing.caller).through;
        Self {
            list: Some(listing),
            through,
            ..Self::default()
        }
    }

    /// Asks for one item without its values.
    #[must_use]
    pub fn look(mut looking: Looking) -> Self {
        let through = core::mem::take(&mut looking.caller).through;
        Self {
            look: Some(looking),
            through,
            ..Self::default()
        }
    }

    /// Asks for fields of one item.
    #[must_use]
    pub fn read(mut reading: Reading) -> Self {
        let through = core::mem::take(&mut reading.caller).through;
        Self {
            read: Some(reading),
            through,
            ..Self::default()
        }
    }

    /// Asks to add or change an item.
    #[must_use]
    pub fn write(mut writing: Writing) -> Self {
        let through = core::mem::take(&mut writing.caller).through;
        Self {
            write: Some(writing),
            through,
            ..Self::default()
        }
    }

    /// Asks which vaults this machine may know of.
    #[must_use]
    pub fn vaults(mut vaulting: Vaulting) -> Self {
        let through = core::mem::take(&mut vaulting.caller).through;
        Self {
            vaults: Some(vaulting),
            through,
            ..Self::default()
        }
    }

    /// Asks to remove an item.
    #[must_use]
    pub fn remove(mut removing: Removing) -> Self {
        let through = core::mem::take(&mut removing.caller).through;
        Self {
            remove: Some(removing),
            through,
            ..Self::default()
        }
    }

    /// Asks for something with the holds on an item.
    #[must_use]
    pub fn hold(mut holding: Holding) -> Self {
        let through = core::mem::take(&mut holding.caller).through;
        Self {
            hold: Some(holding),
            through,
            ..Self::default()
        }
    }

    /// Asks to be told when an item changed.
    #[must_use]
    pub fn watch(mut watching: Watching) -> Self {
        let through = core::mem::take(&mut watching.caller).through;
        Self {
            watch: Some(watching),
            through,
            ..Self::default()
        }
    }

    /// Whether it asks exactly one thing.
    #[must_use]
    pub fn is_one(&self) -> bool {
        let parts = [
            self.list.is_some(),
            self.look.is_some(),
            self.read.is_some(),
            self.write.is_some(),
            self.remove.is_some(),
            self.vaults.is_some(),
            self.hold.is_some(),
            self.watch.is_some(),
        ];
        parts.into_iter().filter(|part| *part).count() == 1
    }

    /// Who the request came through before the peer that sends it, who asked first at the front.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] for what is no id.
    pub fn came_through(&self) -> Result<Vec<PeerId>, Error> {
        let refused = |why: &str| Error::Refused {
            why: why.to_owned(),
        };
        let ids = self.through.iter().map(|id| id.parse());
        ids.collect::<Result<_, _>>()
            .map_err(|_| refused("the request came through something that is no id"))
    }
}

fn wrong(why: &str) -> Error {
    Error::Message {
        why: why.to_owned(),
    }
}

/// `value` as a message, in one allocation that is wiped.
pub(crate) fn encoded(value: &Value) -> Result<Zeroizing<Vec<u8>>, Error> {
    // Room for the longest message at once: a vector that grew would leave a copy behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_ANSWER));
    wire::encode(value, &mut bytes).map_err(|_| wrong("it cannot be written"))?;
    if bytes.len() > MAX_ANSWER {
        return Err(wrong("it is too long"));
    }
    Ok(bytes)
}

pub(crate) fn written<T: ToValue>(model: &T) -> Result<Zeroizing<Vec<u8>>, Error> {
    let value = model
        .to_value_in(Alloc::wiping())
        .map_err(|_| wrong("it cannot be written"))?;
    encoded(&value)
}

/// The model a message holds, built in memory that is wiped.
pub(crate) fn read<T: FromValue>(bytes: &[u8]) -> Result<T, Error> {
    let value = wire::decode_in(Alloc::wiping(), bytes).map_err(|_| wrong("it is not a value"))?;
    T::from_value(&value).map_err(|_| wrong("it is not what was asked for"))
}
