//! Signing with a key an item holds: by the provider when it signs itself, else here, with the key's field read for
//! one signature and wiped after it.

use guacara_api::{Outcome, Signed, Signing};

use crate::error::Error;
use crate::guacara::Guacara;

/// The signature algorithms that hash with SHA-1: signed with only where the instance's settings say so, whoever holds the key.
const SHA1: [&str; 4] = [
    "ssh-rsa",
    "ssh-dss",
    "ssh-rsa-cert-v01@openssh.com",
    "ssh-dss-cert-v01@openssh.com",
];

impl Guacara {
    /// Signs data with the private key an item holds. A provider that signs itself (`can_sign`) does; for any other
    /// the item is one of kind `key` whose private key field is an OpenSSH private key (Ed25519, ECDSA over P-256,
    /// P-384 or P-521, RSA): it is read past the cache, used once and wiped, and never leaves this process.
    ///
    /// An algorithm the key does not have, one that hashes with SHA-1 where the instance's `signs_sha1` is off, a key under a passphrase and an item that is
    /// no key are answered `Refused`.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`]; `unsupported` when the provider does not sign and the library is built without the
    /// feature `sign`.
    pub fn sign(&self, instance: &str, signing: Signing) -> Result<Signed, Error> {
        if signing
            .algorithm
            .as_deref()
            .is_some_and(|name| SHA1.contains(&name))
            && !self.signs_sha1(instance)
        {
            return Ok(Signed::not(
                Outcome::Refused,
                "signatures that hash with SHA-1 are made only where the vault's setting signs_sha1 allows them",
            ));
        }
        let caller = signing.caller.clone();
        if self.describe(instance, &caller)?.can_sign {
            return self.guarded(instance, &caller, &mut Vec::new(), |provider, host| {
                provider.sign(signing.clone(), host)
            });
        }
        self.sign_here(instance, &signing)
    }

    #[cfg(not(feature = "sign"))]
    fn sign_here(&self, instance: &str, _signing: &Signing) -> Result<Signed, Error> {
        Err(Error::Fault {
            instance: instance.to_owned(),
            unsupported: true,
            message: "this build does not sign for a provider that does not".to_owned(),
        })
    }
}

#[cfg(feature = "sign")]
pub use here::KeyInfo;
#[cfg(feature = "sign")]
pub(crate) use here::Known;

#[cfg(feature = "sign")]
mod here {
    use alloc::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};

    use guacara_api::model::{PRIVATE_KEY, PUBLIC_KEY};
    use guacara_api::{Caller, FieldInfo, ItemInfo, Outcome, Place, Reading, Signed, Signing};
    use signature::Signer;
    use ssh_key::private::KeypairData;
    use ssh_key::{HashAlg, PrivateKey, PublicKey};

    use crate::error::Error;
    use crate::guacara::Guacara;

    /// The public halves worked out from private keys: by instance and item, each at the revision it was read at.
    #[derive(Default)]
    pub(crate) struct Known(Mutex<BTreeMap<(String, String), AtRevision>>);

    type AtRevision = (Option<String>, PublicKey);

    impl Known {
        fn get(&self, instance: &str, item: &ItemInfo) -> Option<PublicKey> {
            let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            known
                .get(&(instance.to_owned(), item.id.clone()))
                .filter(|(revision, _)| *revision == item.revision)
                .map(|(_, public)| public.clone())
        }

        fn keep(&self, instance: &str, item: &ItemInfo, public: PublicKey) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    (instance.to_owned(), item.id.clone()),
                    (item.revision.clone(), public),
                );
        }

        fn forget(&self, instance: &str, item: &str) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(instance.to_owned(), item.to_owned()));
        }

        pub(crate) fn forget_instance(&self, instance: &str) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|(held, _), _| held != instance);
        }
    }

    /// A key an item holds, without its private half.
    #[derive(Debug, Clone)]
    #[non_exhaustive]
    pub struct KeyInfo {
        /// The instance that holds it.
        pub instance: String,
        /// The item, by its id.
        pub item: String,
        /// The item's name for people.
        pub title: Option<String>,
        /// The public key as OpenSSH writes one on a line.
        pub public_key: String,
        /// Where the item sits.
        pub places: Vec<Place>,
    }

    /// The field that holds the private key: the one of kind `key`, the one called `private_key` when several are.
    fn private_field(fields: &[FieldInfo]) -> Option<&str> {
        let mut keys = fields.iter().filter(|field| field.kind == "key");
        let first = keys.next()?;
        Some(
            fields
                .iter()
                .find(|field| field.name == PRIVATE_KEY && field.kind == "key")
                .unwrap_or(first)
                .name
                .as_str(),
        )
    }

    /// The private key a text holds, or why it cannot be used.
    fn parse(text: &str) -> Result<PrivateKey, &'static str> {
        let key = PrivateKey::from_openssh(text)
            .map_err(|_| "the item's private key is not an OpenSSH private key")?;
        if key.is_encrypted() {
            return Err(
                "the item's private key is under a passphrase of its own: keep it without one",
            );
        }
        Ok(key)
    }

    /// The signature of `data` in `algorithm` (the key's own when absent), with the algorithm's name.
    fn signature(
        key: &PrivateKey,
        algorithm: Option<&str>,
        data: &[u8],
    ) -> Result<(String, Vec<u8>), &'static str> {
        const OTHER: &str = "the key does not sign with that algorithm";
        const FAILED: &str = "the key could not sign";
        let made = match key.key_data() {
            KeypairData::Rsa(pair) => {
                let hash = match algorithm {
                    None | Some("rsa-sha2-512") => HashAlg::Sha512,
                    Some("rsa-sha2-256") => HashAlg::Sha256,
                    Some("ssh-rsa") => return sha1(pair, data).ok_or(FAILED),
                    Some(_) => return Err(OTHER),
                };
                (pair, Some(hash)).try_sign(data).map_err(|_| FAILED)?
            }
            pair @ (KeypairData::Ed25519(_) | KeypairData::Ecdsa(_)) => {
                if algorithm.is_some_and(|name| name != key.algorithm().as_str()) {
                    return Err(OTHER);
                }
                pair.try_sign(data).map_err(|_| FAILED)?
            }
            _ => return Err("keys of this type do not sign here"),
        };
        Ok((
            made.algorithm().as_str().to_owned(),
            made.as_bytes().to_vec(),
        ))
    }

    /// An RSA signature with SHA-1, which the settings asked for.
    fn sha1(pair: &ssh_key::private::RsaKeypair, data: &[u8]) -> Option<(String, Vec<u8>)> {
        let made = (pair, None).try_sign(data).ok()?;
        Some((
            made.algorithm().as_str().to_owned(),
            made.as_bytes().to_vec(),
        ))
    }

    impl Guacara {
        pub(super) fn sign_here(&self, instance: &str, signing: &Signing) -> Result<Signed, Error> {
            // No private key is taken from the desktop app for a signature: the SSH agent signs without giving it away.
            let alone = self.clone();
            #[cfg(feature = "share")]
            let alone = alone.without_sharing();
            alone.sign_alone(instance, signing)
        }

        fn sign_alone(&self, instance: &str, signing: &Signing) -> Result<Signed, Error> {
            let looked = match self.find(instance, &signing.item, &signing.caller) {
                Ok(looked) => looked,
                // A provider that says nothing of its items is read by the fields' own names.
                Err(Error::Fault {
                    unsupported: true, ..
                }) => {
                    let mut item = ItemInfo::new(&signing.item, "key");
                    item.fields.push(FieldInfo::new(PRIVATE_KEY, "key"));
                    guacara_api::Looked::of(item)
                }
                Err(error) => return Err(error),
            };
            let Some(item) = looked.item.filter(|_| looked.outcome.is_done()) else {
                let mut signed = Signed::not(looked.outcome, looked.why.unwrap_or_default());
                signed.needs_person = looked.needs_person;
                return Ok(signed);
            };
            let key = match self.private_key(instance, &item, signing)? {
                Ok(key) => key,
                Err(signed) => return Ok(*signed),
            };
            // An item without a revision may have been given another key since its public half was worked out.
            if self
                .known_keys
                .get(instance, &item)
                .is_some_and(|public| public.key_data() != key.public_key().key_data())
            {
                self.known_keys.forget(instance, &item.id);
                return Ok(Signed::not(
                    Outcome::Refused,
                    "the item holds another key than the one last listed: list the keys again",
                ));
            }
            Ok(
                match signature(&key, signing.algorithm.as_deref(), &signing.data) {
                    Ok((algorithm, bytes)) => Signed::of(algorithm, &bytes),
                    Err(why) => Signed::not(Outcome::Refused, why),
                },
            )
        }

        /// The private key of `item`, read past the cache; the inner error is what a signing answers instead.
        fn private_key(
            &self,
            instance: &str,
            item: &ItemInfo,
            signing: &Signing,
        ) -> Result<Result<PrivateKey, Box<Signed>>, Error> {
            let refused = |why: &str| Ok(Err(Box::new(Signed::not(Outcome::Refused, why))));
            if item.kind != "key" {
                return refused("the item is not a key (its kind is not `key`)");
            }
            let Some(field) = private_field(&item.fields) else {
                return refused("the item has no private key field");
            };
            let mut reading = Reading::default();
            reading.item.clone_from(&item.id);
            reading.fields = vec![field.to_owned()];
            reading.lease = signing.lease.clone();
            reading.caller = signing.caller.clone();
            let read = self.read_in(instance, reading, &mut Vec::new(), false)?;
            if !read.outcome.is_done() {
                let mut signed = Signed::not(read.outcome.clone(), read.why.unwrap_or_default());
                signed.needs_person = read.needs_person;
                return Ok(Err(Box::new(signed)));
            }
            let Some(value) = read.fields.iter().find(|held| held.name == field) else {
                return refused("the item has no private key field");
            };
            match parse(value.value.expose()) {
                Ok(key) => Ok(Ok(key)),
                Err(why) => refused(why),
            }
        }

        /// The public key of a `key` item: its public field when it has one, else worked out from the private key
        /// once for each revision of the item. `None` when it has neither or the instance did not answer.
        fn public_key(
            &self,
            instance: &str,
            item: &ItemInfo,
            caller: &Caller,
        ) -> Option<PublicKey> {
            if item.kind != "key" {
                return None;
            }
            let said = item
                .fields
                .iter()
                .any(|field| field.name == PUBLIC_KEY && field.public);
            // Without a revision nothing says a public field changed, and reading it is cheap.
            if !(said && item.revision.is_none())
                && let Some(public) = self.known_keys.get(instance, item)
            {
                return Some(public);
            }
            let public = if said {
                let mut reading = Reading::default();
                reading.item.clone_from(&item.id);
                reading.fields = vec![PUBLIC_KEY.to_owned()];
                reading.caller = caller.clone();
                let read = self
                    .read_in(instance, reading, &mut Vec::new(), false)
                    .ok()
                    .filter(|read| read.outcome.is_done())?;
                let field = read.fields.iter().find(|field| field.name == PUBLIC_KEY)?;
                PublicKey::from_openssh(field.value.expose().trim()).ok()?
            } else {
                let signing = Signing::new(&item.id, &[], caller.clone());
                let key = self.private_key(instance, item, &signing).ok()?.ok()?;
                key.public_key().clone()
            };
            self.known_keys.keep(instance, item, public.clone());
            self.drop_if_gone(instance);
            Some(public)
        }

        /// The keys an instance holds, or the one its item `item` is: the items of kind `key`, each with its public
        /// key, from the item's public field `public_key` when it has one. Without one the private key is read once
        /// for each revision of the item and its public half is remembered. `item` is an id exactly as it is stored
        /// ([`Guacara::find`]). An instance that does not answer (locked, not there, a fault) and an item that is no
        /// key give none, and the log says why.
        #[must_use]
        pub fn public_keys(
            &self,
            instance: &str,
            item: Option<&str>,
            caller: &Caller,
        ) -> Vec<KeyInfo> {
            let items = match self.key_items(instance, item, caller) {
                Ok(items) => items,
                Err(why) => {
                    tracing::warn!(instance, item, "its keys are not offered: {why}");
                    return Vec::new();
                }
            };
            items
                .into_iter()
                .filter_map(|item| {
                    let public = self.public_key(instance, &item, caller);
                    if public.is_none() {
                        tracing::warn!(
                            instance,
                            item = item.id,
                            "not offered: it says no public key and its private key gives none"
                        );
                    }
                    let public = public?;
                    Some(KeyInfo {
                        instance: instance.to_owned(),
                        public_key: public.to_openssh().ok()?,
                        title: item.title,
                        item: item.id,
                        places: item.places,
                    })
                })
                .collect()
        }

        fn key_items(
            &self,
            instance: &str,
            item: Option<&str>,
            caller: &Caller,
        ) -> Result<Vec<ItemInfo>, String> {
            /// The most items looked through for keys.
            const MOST: usize = 10_000;
            if let Some(item) = item {
                let looked = self
                    .find(instance, item, caller)
                    .map_err(|error| error.to_string())?;
                return match looked.item.filter(|_| looked.outcome.is_done()) {
                    Some(found) if found.kind == "key" => Ok(vec![found]),
                    Some(_) => Err("the item is not of kind `key`".to_owned()),
                    None => Err(format!("{:?}", looked.outcome)),
                };
            }
            let mut found = Vec::new();
            let mut listing = guacara_api::Listing::default();
            listing.caller = caller.clone();
            let mut seen = 0;
            loop {
                let listed = self
                    .list(instance, listing.clone())
                    .map_err(|error| error.to_string())?;
                if !listed.outcome.is_done() {
                    return Err(format!("{:?}", listed.outcome));
                }
                seen += listed.items.len();
                found.extend(listed.items.into_iter().filter(|held| held.kind == "key"));
                if listed.next.is_none() || seen > MOST {
                    return Ok(found);
                }
                listing.after = listed.next;
            }
        }
    }
}
