// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A local path is not a URI: it becomes a `file:` address at the door, by one function, and
//! back by one other. The rules of each system are functions of text, so both run anywhere.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use super::Uri;
use crate::error::{Error, LocalError};
use crate::percent;

impl Uri {
    /// The `file:` address of the absolute Unix path `path`, whose names are bytes: a name that
    /// is not UTF-8 is percent-coded and comes back whole from
    /// [`to_unix_path`](Self::to_unix_path). `#`, `?` and `%` in a name are coded too.
    ///
    /// # Errors
    ///
    /// [`LocalError::NotAbsolute`] for a path not starting with `/`, [`LocalError::Nul`] for a
    /// NUL.
    pub fn from_unix_path(path: &[u8]) -> Result<Self, Error> {
        if !path.starts_with(b"/") {
            return Err(LocalError::NotAbsolute.into());
        }
        if path.contains(&0) {
            return Err(LocalError::Nul.into());
        }
        let mut text = String::from("file://");
        for (index, name) in path.split(|&byte| byte == b'/').enumerate() {
            if index > 0 {
                text.push('/');
            }
            percent::encode_segment(&mut text, name);
        }
        Uri::parse(&text)
    }

    /// The Unix path this `file:` address names, as bytes. `localhost` is this computer; the
    /// query and the fragment are not part of the path.
    ///
    /// A permission check uses this very function and checks the path it returns, which is the
    /// path then opened: a second reader of `file:` that decodes otherwise is how a check passes
    /// on one path and another is opened.
    ///
    /// # Errors
    ///
    /// [`LocalError::NotFile`] for another scheme, [`LocalError::OtherHost`] for any other host
    /// (Unix has no UNC path), a user or a port, [`LocalError::NotAbsolute`] for a path with no
    /// root, [`LocalError::EncodedSeparator`] for a component that decodes to `/`, and
    /// [`LocalError::Nul`].
    pub fn to_unix_path(&self) -> Result<Vec<u8>, Error> {
        self.check_file()?;
        if !self.is_this_computer() {
            return Err(LocalError::OtherHost.into());
        }
        let path = self.path();
        if !path.starts_with('/') {
            return Err(LocalError::NotAbsolute.into());
        }
        let mut out = Vec::with_capacity(path.len());
        for component in self.components() {
            let name = component.decode();
            if name.contains(&b'/') {
                return Err(LocalError::EncodedSeparator.into());
            }
            if name.contains(&0) {
                return Err(LocalError::Nul.into());
            }
            out.push(b'/');
            out.extend_from_slice(&name);
        }
        if out.is_empty() || path.ends_with('/') {
            out.push(b'/');
        }
        Ok(out)
    }

    /// The `file:` address of the absolute Windows path `path`: `C:\data\a b.db` is
    /// `file:///C:/data/a%20b.db`, `\\server\share\x` is `file://server/share/x`, and a `\\?\`
    /// prefix is read through. `/` and `\` both separate; `#`, `?` and `%` in a name are coded, so
    /// `D:/x/a?/../../y` keeps its `..` as components.
    ///
    /// # Errors
    ///
    /// [`LocalError::NotAbsolute`] for a path with neither a drive and a root nor a UNC host
    /// (`x\y`, `\x`, `C:x`, `C:`) or of a device (`\\.\…`), [`LocalError::Nul`] for a NUL.
    pub fn from_windows_path(path: &str) -> Result<Self, Error> {
        if path.contains('\0') {
            return Err(LocalError::Nul.into());
        }
        let path = if let Some(unc) = strip_prefix_ignore_case(path, r"\\?\UNC\") {
            Cow::Owned(alloc::format!(r"\\{unc}"))
        } else {
            Cow::Borrowed(path.strip_prefix(r"\\?\").unwrap_or(path))
        };
        let slashed = path.replace('\\', "/");
        let mut text = String::from("file:");
        let names: &str = if let Some(unc) = slashed.strip_prefix("//") {
            let host_end = unc.find('/').unwrap_or(unc.len());
            if host_end == 0 || is_device(&unc.as_bytes()[..host_end]) {
                return Err(LocalError::NotAbsolute.into());
            }
            text.push_str("//");
            percent::encode_segment(&mut text, &unc.as_bytes()[..host_end]);
            &unc[host_end..]
        } else if is_drive(slashed.as_bytes()) && slashed.as_bytes().get(2) == Some(&b'/') {
            text.push_str("///");
            text.push_str(&slashed[..2]);
            &slashed[2..]
        } else {
            return Err(LocalError::NotAbsolute.into());
        };
        let names = if names.is_empty() { "/" } else { names };
        for (index, name) in names.split('/').enumerate() {
            if index > 0 {
                text.push('/');
            }
            percent::encode_segment(&mut text, name.as_bytes());
        }
        Uri::parse(&text)
    }

    /// The Windows path this `file:` address names: `C:\…` for a drive, `\\host\share\…` for
    /// another host. `localhost` is this computer; the query and the fragment are not part of
    /// the path.
    ///
    /// A permission check uses this very function and checks the path it returns, which is the
    /// path then opened.
    ///
    /// # Errors
    ///
    /// [`LocalError::NotFile`] for another scheme, [`LocalError::OtherHost`] for a user, a port or
    /// a host `.` or `?`, which Windows reads as a device, [`LocalError::NoDrive`] for a path on this computer with no drive,
    /// [`LocalError::EncodedSeparator`] for a component that decodes to `/` or `\`,
    /// [`LocalError::Nul`], and [`LocalError::NotUnicode`] for a name that is not UTF-8.
    pub fn to_windows_path(&self) -> Result<String, Error> {
        self.check_file()?;
        let authority = self.authority().unwrap_or_default();
        if authority.contains(['@', ':']) && !authority.starts_with('[') {
            return Err(LocalError::OtherHost.into());
        }
        let mut names = Vec::new();
        for component in self.components() {
            let name = component.decode();
            if name.contains(&b'/') || name.contains(&b'\\') {
                return Err(LocalError::EncodedSeparator.into());
            }
            if name.contains(&0) {
                return Err(LocalError::Nul.into());
            }
            let name = String::from_utf8(name.into_owned()).map_err(|_| LocalError::NotUnicode)?;
            names.push(name);
        }
        let trailing = self.path().ends_with('/') && !names.is_empty();
        let mut out = String::new();
        if self.is_this_computer() {
            let drive = names
                .first()
                .filter(|name| is_drive(name.as_bytes()) && name.len() == 2);
            if drive.is_none() {
                return Err(LocalError::NoDrive.into());
            }
            out.push_str(&names.join("\\"));
            // `C:` alone is the current folder of drive C; its root is `C:\`.
            if names.len() == 1 || trailing {
                out.push('\\');
            }
        } else {
            let host = percent::decode(self.host().unwrap_or_default(), false);
            if host.contains(&b'/') || host.contains(&b'\\') {
                return Err(LocalError::EncodedSeparator.into());
            }
            if host.contains(&0) {
                return Err(LocalError::Nul.into());
            }
            if is_device(&host) {
                return Err(LocalError::OtherHost.into());
            }
            let host = core::str::from_utf8(&host).map_err(|_| LocalError::NotUnicode)?;
            out.push_str(r"\\");
            out.push_str(host);
            out.push('\\');
            out.push_str(&names.join("\\"));
            if trailing {
                out.push('\\');
            }
        }
        Ok(out)
    }

    /// The `file:` address of the absolute local `path`, by this system's rules.
    ///
    /// # Errors
    ///
    /// What [`from_windows_path`](Self::from_windows_path) refuses on Windows, with
    /// [`LocalError::NotUnicode`] for a path that is not; what
    /// [`from_unix_path`](Self::from_unix_path) refuses elsewhere.
    #[cfg(feature = "std")]
    pub fn from_path(path: &std::path::Path) -> Result<Self, Error> {
        #[cfg(windows)]
        {
            Self::from_windows_path(path.to_str().ok_or(LocalError::NotUnicode)?)
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            Self::from_unix_path(path.as_os_str().as_bytes())
        }
        #[cfg(not(any(windows, unix)))]
        {
            Self::from_unix_path(path.to_str().ok_or(LocalError::NotUnicode)?.as_bytes())
        }
    }

    /// The local path this `file:` address names, by this system's rules.
    ///
    /// A permission check uses this very function and checks the path it returns, which is the
    /// path then opened.
    ///
    /// # Errors
    ///
    /// What [`to_windows_path`](Self::to_windows_path) refuses on Windows, what
    /// [`to_unix_path`](Self::to_unix_path) refuses elsewhere.
    #[cfg(feature = "std")]
    pub fn to_path(&self) -> Result<std::path::PathBuf, Error> {
        #[cfg(windows)]
        {
            self.to_windows_path().map(std::path::PathBuf::from)
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bytes = self.to_unix_path()?;
            Ok(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(
                &bytes,
            )))
        }
        #[cfg(not(any(windows, unix)))]
        {
            let bytes = self.to_unix_path()?;
            String::from_utf8(bytes)
                .map(std::path::PathBuf::from)
                .map_err(|_| LocalError::NotUnicode.into())
        }
    }

    fn check_file(&self) -> Result<(), Error> {
        if self.scheme().eq_ignore_ascii_case("file") {
            Ok(())
        } else {
            Err(LocalError::NotFile.into())
        }
    }

    /// Whether the address names this computer: no host, an empty one or `localhost`, and no
    /// user or port.
    fn is_this_computer(&self) -> bool {
        match self.authority() {
            None | Some("") => true,
            Some(authority) => authority.eq_ignore_ascii_case("localhost"),
        }
    }
}

/// Whether a UNC host is no host: `\\.\` and `\\?\` name devices, past every check of a path.
fn is_device(host: &[u8]) -> bool {
    matches!(host, b"." | b"?")
}

fn is_drive(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}
