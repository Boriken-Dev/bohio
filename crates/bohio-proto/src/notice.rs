// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a source has to say to a person while a terminal or a desktop goes on.

use serde::{Deserialize, Serialize};

/// Something a person should be told. It is beside a terminal's output, never in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// `info`, `warning` or `error`; a word that is none of them reads as `info`.
    pub severity: String,
    /// What it is about, for a program: a word that stays the same.
    pub code: String,
    /// The sentence for the person.
    pub text: String,
}
