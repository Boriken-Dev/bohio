//! What other programs keep in the same store, for an instance whose setting `others` asks for it.
//!
//! An item of theirs is `other:<the store's own name for it>`: Credential Manager's target name, and `service/user` elsewhere. It
//! has one field, `password`, is read and removed, and is never changed from here.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use guacara_api::Field;
use guacara_api::kept::{KeptField, KeptItem};
use guacara_api::{ItemInfo, model::USERNAME};
use zeroize::{Zeroize as _, Zeroizing};

/// What the id of an item of another program begins with.
pub(crate) const PREFIX: &str = "other:";

/// Its one secret.
const PASSWORD: &str = "password";

/// An entry another program made, without its value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Other {
    /// The store's name for it.
    pub name: String,
    /// The user name the store tells beside it.
    pub user: Option<String>,
}

impl Other {
    fn item(&self, secret: Field) -> KeptItem {
        let mut item = KeptItem::new(0);
        item.title = Some(self.name.clone());
        // Nobody says whether it is a login or a session, so its kind is not said either.
        item.kind = String::new();
        item.fields.push(KeptField::from(&secret));
        if let Some(user) = &self.user {
            let mut name = Field::new(USERNAME, user.as_str());
            name.public = true;
            item.fields.push(KeptField::from(&name));
        }
        item
    }

    pub(crate) fn id(&self) -> String {
        format!("{PREFIX}{}", self.name)
    }

    /// What a listing says of it. There is no revision: the store counts none.
    pub(crate) fn info(&self) -> ItemInfo {
        let mut info = self.item(Field::new(PASSWORD, "")).info(&self.id());
        info.revision = None;
        info.foreign = true;
        info
    }

    /// It with its value.
    pub(crate) fn with_value(&self, bytes: &[u8]) -> KeptItem {
        self.item(value_of(bytes))
    }
}

/// The value as text, however its program wrote it: UTF-8, or the UTF-16 many programs of Windows write. Anything else is base64,
/// and the field says so.
fn value_of(bytes: &[u8]) -> Field {
    let plain = |text: &str| !text.chars().any(|c| c == '\0');
    if let Ok(text) = core::str::from_utf8(bytes)
        && plain(text)
    {
        return Field::new(PASSWORD, text);
    }
    let (pairs, rest) = bytes.as_chunks::<2>();
    if rest.is_empty() {
        let units = Zeroizing::new(
            pairs
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect::<Vec<_>>(),
        );
        if let Ok(mut text) = alloc::string::String::from_utf16(&units) {
            if plain(&text) {
                return Field::new(PASSWORD, text);
            }
            text.zeroize();
        }
    }
    let mut field = Field::new(PASSWORD, STANDARD.encode(bytes));
    field.encoding = Some("base64".to_owned());
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_text_where_it_is_text_and_base64_where_it_is_not() {
        let told = |bytes: &[u8]| {
            let field = value_of(bytes);
            (field.value.expose().clone(), field.encoding)
        };
        let wide: Vec<u8> = "gho_ñ".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(told("gho_ñ".as_bytes()), ("gho_ñ".to_owned(), None));
        assert_eq!(told(&wide), ("gho_ñ".to_owned(), None));
        let base64 = Some("base64".to_owned());
        assert_eq!(told(&[0xff, 0, 0]), ("/wAA".to_owned(), base64.clone()));
        assert_eq!(told(&[0, 0xd8, 0, 0]), ("ANgAAA==".to_owned(), base64));
    }
}
