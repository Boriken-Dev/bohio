//! What a clipboard holds, on its way between this machine's and another's.

use bohio_api::vocab::clipboard::{HTML, PNG, TEXT};

use crate::model::Clip;

/// The formats asked for, the richest first.
pub(crate) const FORMATS: [&str; 3] = [HTML, PNG, TEXT];

/// The most bytes of a clipboard read from a machine.
pub(crate) const LIMIT: u64 = 32 * 1024 * 1024;

impl Clip {
    /// Only this text.
    #[must_use]
    pub fn of_text(text: &str) -> Self {
        Self {
            text: Some(text.to_owned()),
            ..Self::default()
        }
    }

    /// What it holds beside its text.
    pub(crate) fn is_rich(&self) -> bool {
        self.html.is_some() || self.picture.is_some()
    }

    pub(crate) fn items(&self) -> Vec<(&'static str, &[u8])> {
        let html = self.html.as_ref().map(|html| (HTML, html.as_bytes()));
        let picture = self.picture.as_ref().map(|png| (PNG, png.0.as_slice()));
        let text = self.text.as_ref().map(|text| (TEXT, text.as_bytes()));
        [html, picture, text].into_iter().flatten().collect()
    }

    /// The clip these `items` make; what is in no format known here is left out.
    pub(crate) fn from_items(
        items: impl IntoIterator<Item = (String, Vec<u8>)>,
        private: bool,
    ) -> Self {
        let mut clip = Self {
            private,
            ..Self::default()
        };
        let words = |data: Vec<u8>| Some(String::from_utf8_lossy(&data).into_owned());
        for (format, data) in items {
            match format.as_str() {
                TEXT => clip.text = words(data),
                HTML => clip.html = words(data),
                PNG => clip.picture = Some(data.into()),
                _ => {}
            }
        }
        clip
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_its_items() {
        let clip = Clip {
            text: Some("hi".to_owned()),
            html: Some("<b>hi</b>".to_owned()),
            picture: Some(vec![1, 2, 3].into()),
            private: true,
        };
        let owned = |(format, data): (&str, &[u8])| (format.to_owned(), data.to_vec());
        let mut items: Vec<_> = clip.items().into_iter().map(owned).collect();
        assert_eq!(items.len(), 3);
        items.push(("application/x-secret".to_owned(), vec![4]));
        assert_eq!(Clip::from_items(items, true), clip);
        assert!(clip.is_rich() && !Clip::of_text("hi").is_rich());
        assert_eq!(Clip::from_items([], false), Clip::default());
    }
}
