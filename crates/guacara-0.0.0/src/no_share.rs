//! Without the feature `share` there is no desktop app to ask, and no value of this type.

use guacara_api::{Listed, Listing, Looked, Looking, Read, Reading};

pub(crate) enum Share {}

impl Share {
    pub(crate) fn read(&self, _: &str, _: &Reading) -> Option<Read> {
        match *self {}
    }

    pub(crate) fn look(&self, _: &str, _: &Looking) -> Option<Looked> {
        match *self {}
    }

    pub(crate) fn list(&self, _: &str, _: &Listing) -> Option<Listed> {
        match *self {}
    }
}
