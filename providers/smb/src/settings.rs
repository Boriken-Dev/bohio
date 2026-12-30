// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `[source.<name>]` of an smb source, and what each setting means once read.

use std::time::Duration;

use bohio_api::Interval;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{FromValue, Schema, Secret, Status, ToValue};

/// `[source.<name>]` of an smb source: the share, the account, and the bounds of what is done to it. `host`, `share`,
/// `user` and `password` are needed; every other key has a default.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
#[non_exhaustive]
pub struct SmbSettings {
    /// The server's name or address.
    #[schema(title = "Address", destination)]
    pub host: String,
    /// Its port. 1 to 65535. Default `445`.
    #[map(default = 445)]
    #[schema(title = "Port", destination)]
    pub port: u64,
    /// The share's name (`media`, `C$`), without the server.
    #[schema(title = "Share")]
    pub share: String,
    /// The folder of the share that is the source's `/`. Default the share's top.
    #[schema(title = "Folder in the share")]
    pub root: Option<String>,
    /// The account: a name, `DOMAIN\name` or `name@domain`.
    #[schema(title = "User name")]
    pub user: String,
    /// The domain of the account, when `user` does not name it.
    #[schema(title = "Domain")]
    pub domain: Option<String>,
    /// Where the account's password is kept (`file:PATH` or `credential:NAME`), never the password.
    #[schema(title = "Password", sensitive)]
    pub password: Option<Secret<String>>,
    /// Refuse to work unless everything is encrypted, which needs SMB 3 on the server. A server or a share that asks
    /// for encryption gets it whatever this says. Default `false`.
    #[map(default = false)]
    #[schema(title = "Require encryption")]
    pub require_encryption: bool,
    /// How long connecting and each step of signing in may take (`15s`, `500ms`; a bare number is seconds). Not zero.
    /// Default `15s`.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
    /// How long the server may be silent on a request before it fails. Not zero. Default `30s`.
    #[map(default = Interval::from_secs(30))]
    #[schema(title = "Time for a request", advanced)]
    pub operation_timeout: Interval,
    /// How long after a failed connect the source is unavailable without trying again (`0s` tries at every use). It does
    /// not apply to a sign-in the server refused, which is never tried again. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    #[schema(title = "Wait after a failed connect", advanced)]
    pub reconnect_after: Interval,
    /// The most bytes one read, write or listing request carries; the server's own limits cap it. At least 65536.
    /// Default `1048576`.
    #[map(default = 1_048_576)]
    #[schema(title = "Bytes in a request", advanced)]
    pub request_bytes: u64,
    /// Threads of the runtime that drives the connection. At least 1. Default `2`.
    #[map(default = 2)]
    #[schema(title = "Threads", advanced)]
    pub worker_threads: u64,
}

/// The bytes one credit of the protocol pays for, and so the smallest `request_bytes` worth asking for.
pub(crate) const CREDIT_BYTES: u64 = 65_536;

/// The settings once read and checked.
#[derive(Clone)]
pub(crate) struct Settings {
    pub host: String,
    pub port: u16,
    pub share: String,
    /// Below the share's top, `/`-separated; empty for the top.
    pub root: String,
    pub user: String,
    pub domain: String,
    pub password: bohio_api::sign_in::SharedPassword,
    pub require_encryption: bool,
    pub connect_timeout: Duration,
    pub operation_timeout: Duration,
    pub reconnect_after: Duration,
    pub request_bytes: u32,
    pub worker_threads: usize,
}

impl Settings {
    /// `host:port`, as the connection takes it.
    pub(crate) fn address(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// The share, as a person writes it.
    pub(crate) fn target(&self) -> String {
        format!(r"\\{}\{}", self.host, self.share)
    }
}

fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

/// The name and the domain to sign in with. `DOMAIN\name` is split. `name@domain` is a user principal name, which the
/// server resolves whole, so it is sent as written.
fn account(user: &str, domain: Option<&str>) -> Result<(String, String), ProviderError> {
    let user = user.trim();
    let domain = domain.map(str::trim).filter(|domain| !domain.is_empty());
    let (named, name) = match user.split_once('\\') {
        Some((named, name)) => (Some(named), name),
        None => (None, user),
    };
    if name.is_empty() {
        return Err(refuse(
            "user names no account: a share is not opened as a guest or anonymously",
        ));
    }
    if name.contains('\\')
        || user
            .chars()
            .chain(domain.unwrap_or("").chars())
            .any(char::is_control)
    {
        return Err(refuse(
            "user or domain holds a control character or a second `\\`",
        ));
    }
    let named = named.filter(|named| !named.is_empty());
    match (named, domain) {
        (Some(named), Some(domain)) if !named.eq_ignore_ascii_case(domain) => {
            Err(refuse("user names a domain and `domain` names another one"))
        }
        (named, domain) => Ok((
            name.to_owned(),
            domain.or(named).unwrap_or_default().to_owned(),
        )),
    }
}

impl SmbSettings {
    /// The settings of `share` on `host` for `user`, everything else as it is when left out: for an embedder, which sets
    /// `password`, and a base for a test to change.
    #[must_use]
    pub fn new(host: &str, share: &str, user: &str) -> Self {
        Self {
            host: host.to_owned(),
            port: 445,
            share: share.to_owned(),
            root: None,
            user: user.to_owned(),
            domain: None,
            password: None,
            require_encryption: false,
            connect_timeout: Interval::from_secs(15),
            operation_timeout: Interval::from_secs(30),
            reconnect_after: Interval::from_secs(5),
            request_bytes: 1_048_576,
            worker_threads: 2,
        }
    }

    /// Checks every key and parses the values; nothing touches the network.
    pub(crate) fn read(
        &self,
        shared: Option<bohio_api::sign_in::SharedPassword>,
    ) -> Result<Settings, ProviderError> {
        let host = self.host.trim();
        if host.is_empty()
            || host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@'))
        {
            return Err(refuse(
                "host is not a server's name or address (give the share as `share`, the account as `user`)",
            ));
        }
        let port = u16::try_from(self.port)
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| refuse("port is not between 1 and 65535"))?;
        let share = self.share.as_str();
        if share.is_empty()
            || share
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
        {
            return Err(refuse(
                "share is not the name of a share (a folder inside it is `root`)",
            ));
        }
        // Either separator: neither can be part of a name a Windows user would write here.
        let mut root = Vec::new();
        for part in self.root.as_deref().unwrap_or("").split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => return Err(refuse("root holds `..`")),
                _ if part.contains('\0') => return Err(refuse("root holds a NUL")),
                _ => root.push(part),
            }
        }
        let (user, domain) = account(&self.user, self.domain.as_deref())?;
        let password = match shared {
            Some(password) => password,
            None => bohio_api::sign_in::SharedPassword::new(Some(
                self.password
                    .clone()
                    .ok_or_else(|| refuse("password is not set"))?,
            )),
        };
        let time = |key: &str, value: Interval| -> Result<Duration, ProviderError> {
            if value.get().is_zero() {
                return Err(Interval::zero_refused(key));
            }
            Ok(value.get())
        };
        if self.request_bytes < CREDIT_BYTES {
            return Err(refuse("request_bytes is below 65536"));
        }
        if self.worker_threads == 0 {
            return Err(refuse("worker_threads is 0 (at least 1)"));
        }
        Ok(Settings {
            host: host.to_owned(),
            port,
            share: share.to_owned(),
            root: root.join("/"),
            user,
            domain,
            password,
            require_encryption: self.require_encryption,
            connect_timeout: time("connect_timeout", self.connect_timeout)?,
            operation_timeout: time("operation_timeout", self.operation_timeout)?,
            reconnect_after: self.reconnect_after.get(),
            request_bytes: u32::try_from(self.request_bytes).unwrap_or(u32::MAX),
            worker_threads: usize::try_from(self.worker_threads).unwrap_or(usize::MAX),
        })
    }

    /// The choices a person should see, as the lines the node logs when it builds the source.
    pub(crate) fn non_default(&self) -> Vec<String> {
        let mut found = Vec::new();
        if self.share.ends_with('$') && self.share.len() == 2 {
            found.push(format!(
                "share = {}: an administrative share, so a peer of this source reaches the whole drive",
                self.share
            ));
        }
        let name = self.user.rsplit('\\').next().unwrap_or(&self.user);
        if name.eq_ignore_ascii_case("administrator") || name == "root" {
            found.push(format!(
                "user = {name}: every peer of this source acts as that account there"
            ));
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use bohio_api::guatiao::Secret;

    use super::{SmbSettings, account};

    fn settings() -> SmbSettings {
        let mut settings = SmbSettings::new("host.invalid", "media", "someone");
        settings.password = Some(Secret::new("p4ss-secret".to_owned()));
        settings
    }

    fn refused(edit: impl FnOnce(&mut SmbSettings)) -> String {
        let mut settings = settings();
        edit(&mut settings);
        match settings.read(None) {
            Ok(_) => panic!("accepted"),
            Err(error) => error.message().to_string(),
        }
    }

    #[test]
    fn the_defaults_read() {
        let read = settings().read(None).unwrap();
        assert_eq!(read.address(), "host.invalid:445");
        assert_eq!(read.target(), r"\\host.invalid\media");
        assert_eq!(read.root, "");
        assert!(!read.require_encryption);
        assert_eq!(read.request_bytes, 1_048_576);
        assert!(settings().non_default().is_empty());
    }

    #[test]
    fn an_ipv6_address_is_bracketed_once() {
        for host in ["fe80::1", "[fe80::1]"] {
            let mut settings = settings();
            settings.host = host.to_owned();
            assert_eq!(settings.read(None).unwrap().address(), "[fe80::1]:445");
        }
    }

    #[test]
    fn a_domain_is_taken_from_the_user_or_from_its_own_key() {
        let of = |user: &str, domain: Option<&str>| account(user, domain).unwrap();
        let pair = |name: &str, domain: &str| (name.to_owned(), domain.to_owned());
        assert_eq!(of("ada", None), pair("ada", ""));
        assert_eq!(of("ada", Some("LAB")), pair("ada", "LAB"));
        assert_eq!(of(r"LAB\ada", None), pair("ada", "LAB"));
        assert_eq!(of(r"lab\ada", Some("LAB")), pair("ada", "LAB"));
        assert_eq!(of(r"\ada", None), pair("ada", ""));
        assert_eq!(of("ada@lab.invalid", None), pair("ada@lab.invalid", ""));
        assert_eq!(of("ada", Some("  ")), pair("ada", ""));
        for (user, domain) in [
            ("", None),
            (r"LAB\", None),
            (r"a\b\c", None),
            (r"ONE\ada", Some("TWO")),
            ("a\nb", None),
        ] {
            assert!(account(user, domain).is_err(), "{user:?} {domain:?}");
        }
    }

    #[test]
    fn the_root_takes_either_separator_and_never_goes_up() {
        let mut settings = settings();
        settings.root = Some(r"/a\b/./c/".to_owned());
        assert_eq!(settings.read(None).unwrap().root, "a/b/c");
        for root in ["..", "a/../b", r"a\..", "a\0"] {
            assert!(
                refused(|settings| settings.root = Some(root.to_owned())).contains("root"),
                "{root:?}"
            );
        }
    }

    #[test]
    fn what_cannot_work_is_refused_by_its_key() {
        assert!(refused(|s| s.host = String::new()).contains("host"));
        assert!(refused(|s| s.host = r"\\server\share".to_owned()).contains("host"));
        assert!(refused(|s| s.host = "me@server".to_owned()).contains("host"));
        assert!(refused(|s| s.port = 0).contains("port"));
        assert!(refused(|s| s.port = 65_536).contains("port"));
        assert!(refused(|s| s.share = String::new()).contains("share"));
        assert!(refused(|s| s.share = "a/b".to_owned()).contains("share"));
        assert!(refused(|s| s.password = None).contains("password"));
        assert!(refused(|s| s.user = "  ".to_owned()).contains("guest"));
        assert!(refused(|s| s.request_bytes = 4096).contains("request_bytes"));
        assert!(refused(|s| s.worker_threads = 0).contains("worker_threads"));
        let zero = bohio_api::Interval::from_secs(0);
        assert!(refused(|s| s.connect_timeout = zero).contains("connect_timeout"));
        assert!(refused(|s| s.operation_timeout = zero).contains("operation_timeout"));
        let mut settings = settings();
        settings.reconnect_after = zero;
        assert!(settings.read(None).is_ok());
    }

    #[test]
    fn an_administrative_share_and_account_say_so() {
        let mut settings = settings();
        settings.share = "C$".to_owned();
        settings.user = r"LAB\Administrator".to_owned();
        let lines = settings.non_default();
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn debug_output_never_holds_the_password() {
        let shown = format!("{:?}", settings());
        assert!(!shown.contains("p4ss"), "{shown}");
        assert!(shown.contains("host.invalid"), "{shown}");
    }

    #[test]
    fn a_kept_password_does_not_follow_to_another_server() {
        use bohio_api::guatiao::schema::{SchemaRef, destinations_changed};
        use bohio_api::guatiao::{Schema, ToValue};

        type Edit = fn(&mut SmbSettings);
        let document = SmbSettings::schema().unwrap();
        let mut stored = settings();
        stored.password = Some(Secret::new("credential:share".to_owned()));
        let changed_by = |edit: Edit| -> Vec<Option<String>> {
            let mut submitted = stored.clone();
            submitted.password = Some(Secret::new("***".to_owned()));
            edit(&mut submitted);
            destinations_changed(
                SchemaRef::new(&document).unwrap(),
                &submitted.to_value().unwrap(),
                &stored.to_value().unwrap(),
                "***",
            )
            .unwrap()
            .into_iter()
            .map(|bound| bound.by)
            .collect()
        };
        let decides: [(&str, Edit); 2] = [
            ("host", |s| s.host = "other.invalid".to_owned()),
            ("port", |s| s.port = 1445),
        ];
        for (key, edit) in decides {
            assert_eq!(changed_by(edit), [Some(key.to_owned())], "{key}");
        }
        assert!(changed_by(|s| s.share = "other".to_owned()).is_empty());
    }
}
