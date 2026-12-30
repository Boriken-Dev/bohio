// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The kind's names as paths within the share: `/`-separated, with no leading separator, empty for the share's top.
//!
//! `/` is the only separator: a `\` in a name is a character of it, which is written to the wire as the private-use
//! character that stands for it, so it never separates.

use bohio_api::files::{failure, word};
use bohio_api::guatiao::library::ProviderError;

/// `relative` below the directory `base`. A name that is absolute, holds `..` or a NUL leads outside.
pub(crate) fn below(base: &str, relative: &str) -> Result<String, ProviderError> {
    if relative.starts_with('/')
        || relative.contains('\0')
        || relative.split('/').any(|part| part == "..")
    {
        return Err(failure(
            word::OUTSIDE,
            "a name below a directory has no `..` and is not absolute",
        ));
    }
    let mut path = base.to_owned();
    for part in relative.split('/') {
        if !part.is_empty() && part != "." {
            path = child(&path, part);
        }
    }
    Ok(path)
}

/// `name`, one component, in the directory `base`.
pub(crate) fn child(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}/{name}")
    }
}

/// Whether a name a server listed can be used as one component. One that is not text (a surrogate with no pair, which
/// smb2 carries as a NUL escape) or that holds a separator cannot.
pub(crate) fn usable(name: &str) -> bool {
    !name.contains(['\0', '/'])
}

#[cfg(test)]
mod tests {
    use bohio_api::files::{failure_kind, word};

    use super::{below, usable};

    #[test]
    fn a_name_is_joined_below_its_directory() {
        assert_eq!(below("", ".").unwrap(), "");
        assert_eq!(below("", "a/b").unwrap(), "a/b");
        assert_eq!(below("r", ".").unwrap(), "r");
        assert_eq!(below("r/s", "./a//b/").unwrap(), "r/s/a/b");
        assert_eq!(below("r", "..a/b..").unwrap(), "r/..a/b..");
        assert_eq!(below("r", r"a\..\b").unwrap(), r"r/a\..\b");
    }

    #[test]
    fn nothing_leaves_the_directory() {
        for relative in ["..", "../a", "a/../..", "a/..", "/a", "/", "a\0b"] {
            let error = below("r", relative).unwrap_err();
            assert_eq!(failure_kind(&error), Some(word::OUTSIDE), "{relative:?}");
        }
    }

    #[test]
    fn a_backslash_is_never_a_separator_on_the_wire() {
        assert_eq!(smb2::encode_path(r"a\..\b/c"), "a\u{F026}..\u{F026}b\\c");
    }

    #[test]
    fn a_listed_name_with_a_separator_is_not_used() {
        assert!(usable("a b"));
        assert!(!usable("a/b"));
        assert!(!usable("a\0\u{10E800}"));
    }
}
