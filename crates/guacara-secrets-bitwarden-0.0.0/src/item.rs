//! An item of the vault with the key that opens it, and what it says of itself to a listing and to a read.
//!
//! Only what a call needs is decrypted: a listing decrypts the title, the addresses and the names of custom fields; a
//! value is decrypted only when a read names it. A field is there when the vault holds a value for it, empty or not.

use guacara_api::model::{PRIVATE_KEY, PUBLIC_KEY, USERNAME};
use guacara_api::{Field, FieldInfo, ItemInfo};
use zeroize::Zeroizing;

use crate::api::Cipher;
use crate::crypto::{CryptoError, EncString, SymmetricKey};

/// What a reference may name in an item, in the order a listing shows it.
pub(crate) const PASSWORD: &str = "password";
pub(crate) const TOTP: &str = "totp";
pub(crate) const TOTP_SEED: &str = "totp_seed";
pub(crate) const URI: &str = "uri";
pub(crate) const NOTES: &str = "notes";

/// An item and the key its values are under.
pub(crate) struct Item<'a> {
    cipher: &'a Cipher,
    key: SymmetricKey,
}

fn open(text: &str, key: &SymmetricKey) -> Result<Zeroizing<String>, CryptoError> {
    EncString::parse(text)?.decrypt_text(key)
}

impl<'a> Item<'a> {
    pub(crate) fn new(cipher: &'a Cipher, key: SymmetricKey) -> Self {
        Self { cipher, key }
    }

    /// The item as sync gave it.
    pub(crate) fn cipher(&self) -> &'a Cipher {
        self.cipher
    }

    pub(crate) fn id(&self) -> &str {
        &self.cipher.id
    }

    pub(crate) fn revision(&self) -> Option<&str> {
        self.cipher.revision_date.as_deref()
    }

    fn login(&self) -> Option<&crate::api::Login> {
        self.cipher.login.as_ref()
    }

    fn private_key(&self) -> Option<&str> {
        self.cipher.ssh_key.as_ref()?.private_key.as_deref()
    }

    fn public_key(&self) -> Option<&str> {
        self.cipher.ssh_key.as_ref()?.public_key.as_deref()
    }

    /// The item's title.
    pub(crate) fn title(&self) -> Result<Option<String>, CryptoError> {
        self.cipher
            .name
            .as_deref()
            .map(|name| open(name, &self.key).map(|name| name.as_str().to_owned()))
            .transpose()
    }

    /// Its addresses, in order.
    fn uris(&self) -> Result<Vec<Zeroizing<String>>, CryptoError> {
        self.login()
            .and_then(|login| login.uris.as_ref())
            .into_iter()
            .flatten()
            .filter_map(|uri| uri.uri.as_deref())
            .map(|uri| open(uri, &self.key))
            .collect()
    }

    /// The host names its addresses name, each once.
    pub(crate) fn hosts(&self) -> Result<Vec<String>, CryptoError> {
        let mut hosts: Vec<String> = Vec::new();
        for uri in self.uris()? {
            if let Some(host) = host_of(&uri)
                && !hosts.contains(&host)
            {
                hosts.push(host);
            }
        }
        Ok(hosts)
    }

    /// The custom fields that hold a value: name, whether it is hidden, and its EncString.
    fn customs(&self) -> Result<Vec<(String, bool, &str)>, CryptoError> {
        let mut customs = Vec::new();
        for custom in self.cipher.fields.iter().flatten() {
            // A linked field (3) points at another field and holds no value of its own.
            let (Some(name), Some(value)) = (custom.name.as_deref(), custom.value.as_deref())
            else {
                continue;
            };
            if custom.kind == Some(3) {
                continue;
            }
            let name = open(name, &self.key)?;
            if !name.is_empty() {
                customs.push((name.as_str().to_owned(), custom.kind == Some(1), value));
            }
        }
        Ok(customs)
    }

    /// The word for what kind of item it is.
    fn kind(&self) -> &'static str {
        match self.cipher.kind {
            Some(1) => "login",
            Some(3) => "card",
            Some(4) => "identity",
            Some(5) => "key",
            _ => "note",
        }
    }

    /// The names and kinds of its fields, never a value.
    fn field_infos(&self) -> Result<Vec<FieldInfo>, CryptoError> {
        let mut infos = Vec::new();
        fn add(infos: &mut Vec<FieldInfo>, name: &str, kind: &str, public: bool, main: bool) {
            let mut info = FieldInfo::new(name, kind);
            info.public = public;
            info.main = main;
            infos.push(info);
        }
        let login = self.login();
        if login.and_then(|login| login.username.as_ref()).is_some() {
            add(&mut infos, USERNAME, "text", true, false);
        }
        let has_password = login.and_then(|login| login.password.as_ref()).is_some();
        if has_password {
            add(&mut infos, PASSWORD, "password", false, true);
        }
        if login.and_then(|login| login.totp.as_ref()).is_some() {
            add(&mut infos, TOTP, "totp", false, false);
            add(&mut infos, TOTP_SEED, "totp_seed", false, false);
        }
        if self
            .login()
            .and_then(|login| login.uris.as_ref())
            .is_some_and(|uris| uris.iter().any(|uri| uri.uri.is_some()))
        {
            add(&mut infos, URI, "url", true, false);
        }
        if self.private_key().is_some() {
            add(&mut infos, PRIVATE_KEY, "key", false, false);
        }
        if self.public_key().is_some() {
            add(&mut infos, PUBLIC_KEY, "text", true, false);
        }
        if self.cipher.notes.is_some() {
            add(&mut infos, NOTES, "text", false, !has_password);
        }
        for (name, hidden, _) in self.customs()? {
            if !infos.iter().any(|info| info.name == name) {
                add(
                    &mut infos,
                    &name,
                    if hidden { "password" } else { "text" },
                    false,
                    false,
                );
            }
        }
        Ok(infos)
    }

    /// The item as a listing shows it.
    pub(crate) fn info(&self) -> Result<ItemInfo, CryptoError> {
        let mut info = ItemInfo::new(self.id(), self.kind())
            .with_title(self.title()?)
            .with_username(
                self.field(USERNAME)?
                    .map(|field| field.value.expose().clone()),
            )
            .with_fields(self.field_infos()?, self.hosts()?);
        if let Some(revision) = self.revision() {
            info = info.with_revision(revision);
        }
        Ok(info)
    }

    /// The name of the field a read that names none reads.
    pub(crate) fn main(&self) -> Option<&'static str> {
        if self
            .login()
            .and_then(|login| login.password.as_ref())
            .is_some()
        {
            Some(PASSWORD)
        } else if self.cipher.notes.is_some() {
            Some(NOTES)
        } else {
            None
        }
    }

    /// The seed of its one-time code, decrypted.
    pub(crate) fn seed(&self) -> Result<Option<Zeroizing<String>>, CryptoError> {
        self.login()
            .and_then(|login| login.totp.as_deref())
            .map(|seed| open(seed, &self.key))
            .transpose()
    }

    /// The field `name` with its value, when the item has it. `totp` is not here: its code is made from the seed.
    pub(crate) fn field(&self, name: &str) -> Result<Option<Field>, CryptoError> {
        let login = self.login();
        let found: Option<(Zeroizing<String>, &str, bool)> = match name {
            USERNAME => login
                .and_then(|login| login.username.as_deref())
                .map(|text| open(text, &self.key).map(|value| (value, "text", true)))
                .transpose()?,
            PASSWORD => login
                .and_then(|login| login.password.as_deref())
                .map(|text| open(text, &self.key).map(|value| (value, "password", false)))
                .transpose()?,
            TOTP_SEED => self.seed()?.map(|value| (value, "totp_seed", false)),
            URI => self
                .uris()?
                .into_iter()
                .next()
                .map(|value| (value, "url", true)),
            PRIVATE_KEY => self
                .private_key()
                .map(|text| open(text, &self.key).map(|value| (value, "key", false)))
                .transpose()?,
            PUBLIC_KEY => self
                .public_key()
                .map(|text| open(text, &self.key).map(|value| (value, "text", true)))
                .transpose()?,
            NOTES => self
                .cipher
                .notes
                .as_deref()
                .map(|text| open(text, &self.key).map(|value| (value, "text", false)))
                .transpose()?,
            other => match self
                .customs()?
                .into_iter()
                .find(|(custom, _, _)| custom == other)
            {
                Some((_, hidden, text)) => Some((
                    open(text, &self.key)?,
                    if hidden { "password" } else { "text" },
                    false,
                )),
                None => None,
            },
        };
        Ok(found.map(|(value, kind, public)| {
            let mut field = Field::new(name, value.as_str());
            field.kind = Some(kind.to_owned());
            field.public = public;
            field
        }))
    }
}

/// The host name an address names, lower-cased: without a scheme, a user, a port, a path or a query.
pub(crate) fn host_of(uri: &str) -> Option<String> {
    let rest = uri.split_once("://").map_or(uri, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if let Some(inner) = host.strip_prefix('[') {
        inner.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// Whether `text` is shaped like the id Bitwarden gives an item: 8-4-4-4-12 hexadecimal digits.
pub(crate) fn is_item_id(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && parts.iter().zip([8, 4, 4, 4, 12]).all(|(part, len)| {
            part.len() == len && part.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}
