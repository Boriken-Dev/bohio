// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A connection string from its parts: written as text, then read by the same dialect, so a
//! string and its parts follow one rule.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::ConnectionString;
use crate::dialect::Dialect;
use crate::error::Error;
use crate::percent;

/// A builder of a [`ConnectionString`] from decoded parts.
///
/// [`build`](Self::build) writes the text, encoding each part, and parses it with the dialect
/// given: what a dialect refuses as text it refuses as parts, and the result reads back the
/// parts given.
#[derive(Clone, Default)]
#[must_use]
pub struct Builder {
    scheme: String,
    user: Option<String>,
    password: Option<String>,
    hosts: Vec<(String, Option<u16>)>,
    authority: bool,
    path: String,
    options: Vec<(String, Option<String>)>,
    fragment: Option<String>,
    rest: Option<String>,
}

impl Builder {
    /// A builder of a connection string of `scheme`, with no other part.
    pub fn new(scheme: &str) -> Self {
        Self {
            scheme: scheme.into(),
            ..Self::default()
        }
    }

    /// The user name.
    pub fn user(mut self, user: &str) -> Self {
        self.user = Some(user.into());
        self
    }

    /// The password.
    pub fn password(mut self, password: &str) -> Self {
        self.password = Some(password.into());
        self
    }

    /// One more host, with its port. A name with a `:` is an IP literal, written in brackets.
    pub fn host(mut self, name: &str, port: Option<u16>) -> Self {
        self.hosts.push((name.into(), port));
        self
    }

    /// An authority even with no user and no host: `scheme://` and `scheme:///path`.
    pub fn empty_authority(mut self) -> Self {
        self.authority = true;
        self
    }

    /// The path, `/` separating its segments. With an authority, a path not starting with `/`
    /// gets one.
    pub fn path(mut self, path: &str) -> Self {
        self.path = path.into();
        self
    }

    /// One more option, `key=value`.
    pub fn option(mut self, key: &str, value: &str) -> Self {
        self.options.push((key.into(), Some(value.into())));
        self
    }

    /// One more option with no value: `key` alone.
    pub fn flag(mut self, key: &str) -> Self {
        self.options.push((key.into(), None));
        self
    }

    /// The fragment.
    pub fn fragment(mut self, fragment: &str) -> Self {
        self.fragment = Some(fragment.into());
        self
    }

    /// Everything after `scheme:`, written as it is, for a dialect that owns the rest. Every
    /// other part is then left out.
    pub fn rest(mut self, rest: &str) -> Self {
        self.rest = Some(rest.into());
        self
    }

    /// The connection string, read by `dialect`.
    ///
    /// # Errors
    ///
    /// What [`ConnectionString::parse`] refuses of the text the parts make.
    pub fn build(&self, dialect: &dyn Dialect) -> Result<ConnectionString, Error> {
        ConnectionString::parse(&self.text(), dialect)
    }

    fn text(&self) -> String {
        let mut text = self.scheme.clone();
        text.push(':');
        if let Some(rest) = &self.rest {
            text.push_str(rest);
            return text;
        }
        let authority = self.authority
            || self.user.is_some()
            || self.password.is_some()
            || !self.hosts.is_empty()
            || self.path.starts_with("//");
        if authority {
            text.push_str("//");
            if self.user.is_some() || self.password.is_some() {
                percent::encode_userinfo(&mut text, self.user.as_deref().unwrap_or_default());
                if let Some(password) = &self.password {
                    text.push(':');
                    percent::encode_userinfo(&mut text, password);
                }
                text.push('@');
            }
            for (index, (name, port)) in self.hosts.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                if name.contains(':') {
                    text.push('[');
                    percent::encode_into(&mut text, name.as_bytes(), |byte| {
                        byte != b'%' && byte != b']' && byte > b' ' && byte != 0x7F
                    });
                    text.push(']');
                } else {
                    percent::encode_into(&mut text, name.as_bytes(), |byte| {
                        percent::unreserved(byte)
                            || matches!(
                                byte,
                                b'!' | b'$'
                                    | b'&'
                                    | b'\''
                                    | b'('
                                    | b')'
                                    | b'*'
                                    | b'+'
                                    | b';'
                                    | b'='
                            )
                    });
                }
                if let Some(port) = port {
                    text.push(':');
                    text.push_str(&alloc::format!("{port}"));
                }
            }
            if !self.path.is_empty() && !self.path.starts_with('/') {
                text.push('/');
            }
        }
        percent::encode_into(&mut text, self.path.as_bytes(), |byte| {
            percent::unreserved(byte)
                || matches!(
                    byte,
                    b'/' | b'!'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'('
                        | b')'
                        | b'*'
                        | b'+'
                        | b','
                        | b';'
                        | b'='
                        | b':'
                        | b'@'
                )
        });
        for (index, (key, value)) in self.options.iter().enumerate() {
            text.push(if index == 0 { '?' } else { '&' });
            percent::encode_query(&mut text, key);
            if let Some(value) = value {
                text.push('=');
                percent::encode_query(&mut text, value);
            }
        }
        if let Some(fragment) = &self.fragment {
            text.push('#');
            percent::encode_into(&mut text, fragment.as_bytes(), |byte| {
                percent::unreserved(byte)
                    || matches!(
                        byte,
                        b'/' | b'?'
                            | b'!'
                            | b'$'
                            | b'&'
                            | b'\''
                            | b'('
                            | b')'
                            | b'*'
                            | b'+'
                            | b','
                            | b';'
                            | b'='
                            | b':'
                            | b'@'
                    )
            });
        }
        text
    }
}

/// Shows the parts; never the password nor an option's value.
impl fmt::Debug for Builder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.options.iter().map(|(key, _)| key.as_str()).collect();
        formatter
            .debug_struct("Builder")
            .field("scheme", &self.scheme)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| super::HIDDEN))
            .field("hosts", &self.hosts)
            .field("path", &self.path)
            .field("option_keys", &keys)
            .field("fragment", &self.fragment)
            .field("rest", &self.rest.as_ref().map(|_| super::HIDDEN))
            .finish()
    }
}
