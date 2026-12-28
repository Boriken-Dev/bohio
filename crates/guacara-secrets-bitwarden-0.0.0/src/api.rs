//! The Bitwarden server's API as its clients call it, through the host's `fetch`: prelogin, the token endpoint
//! (password, API key, refresh) and sync.
//!
//! Servers differ in the case of their JSON keys (`Key` or `key`, `Ciphers` or `ciphers`): every key is read with its
//! first letter lower-cased. Nothing a server sends is ever quoted: its words are read to tell answers apart and
//! dropped.

use alloc::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use guacara_api::error::{is_timed_out, is_too_large, is_unreachable, is_unsupported};
use guacara_api::guatiao::{Alloc, Buffer, FromValue, List, Map, Secret, ToValue, TryAsRef, Value};
use guacara_api::{Answer, Fetch, Fetched, Header, Host};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use zeroize::Zeroizing;

use crate::crypto::{CryptoError, Kdf};

/// The client name and version every request carries. Bitwarden's server reads them to decide what an answer holds.
const CLIENT_NAME: &str = "cli";
const CLIENT_VERSION: &str = "2025.1.0";
/// The OAuth client id of Bitwarden's command line, which the password and refresh grants name.
const OAUTH_CLIENT: &str = "cli";
/// What the device is called in the account's list of devices.
const DEVICE_NAME: &str = "guacara";
/// The most a token or prelogin answer may hold.
const SMALL_ANSWER: u64 = 1024 * 1024;
/// The most a sync answer may hold: a large vault, every item encrypted.
const SYNC_ANSWER: u64 = 64 * 1024 * 1024;

/// Bitwarden's device type for a command line on this system (`DeviceType` in Bitwarden's server).
pub(crate) const DEVICE_TYPE: u32 = if cfg!(windows) {
    23
} else if cfg!(target_os = "macos") {
    24
} else {
    25
};

/// Why a call to the server did not give what was asked. Holds nothing the server sent.
#[derive(Debug)]
pub(crate) enum Fail {
    /// The provider cannot reach a server from here: the host offers no network, or refuses the address.
    Unavailable(String),
    /// The server did not answer, or answered that it cannot now.
    Unreachable(String),
    /// The server answered in a way this provider does not read, or past the size limit.
    Garbled(&'static str),
}

/// Where the server's two halves are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoints {
    pub identity: String,
    pub api: String,
}

/// One instance's way to the server: where it is, how long a call may take, and the device it says it is.
pub(crate) struct Client<'a> {
    pub host: &'a dyn Host,
    pub endpoints: &'a Endpoints,
    pub allow_http: bool,
    pub timeout_ms: u64,
    pub device_id: &'a str,
}

/// The account's KDF as the server states it, before it is checked.
#[derive(FromValue, Debug, Default, Clone, Copy)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct KdfNumbers {
    pub kdf: Option<u32>,
    #[map(rename = "kdfIterations")]
    pub kdf_iterations: Option<u32>,
    #[map(rename = "kdfMemory")]
    pub kdf_memory: Option<u32>,
    #[map(rename = "kdfParallelism")]
    pub kdf_parallelism: Option<u32>,
}

impl KdfNumbers {
    /// The KDF these numbers describe, `None` when they do not name one.
    pub(crate) fn kdf(self) -> Option<Result<Kdf, CryptoError>> {
        let kind = self.kdf?;
        Some(Kdf::of(
            kind,
            self.kdf_iterations,
            self.kdf_memory,
            self.kdf_parallelism,
        ))
    }
}

#[derive(ToValue, Debug)]
#[map(crate = ::guacara_api::guatiao)]
struct PreloginRequest {
    email: String,
}

/// What the token endpoint says when it grants access.
#[derive(FromValue, Debug, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct TokenAnswer {
    #[map(rename = "access_token")]
    access_token: Option<Secret<String>>,
    #[map(rename = "expires_in")]
    expires_in: Option<u64>,
    #[map(rename = "refresh_token")]
    refresh_token: Option<Secret<String>>,
    key: Option<String>,
    #[map(rename = "privateKey")]
    private_key: Option<String>,
    kdf: Option<u32>,
    #[map(rename = "kdfIterations")]
    kdf_iterations: Option<u32>,
    #[map(rename = "kdfMemory")]
    kdf_memory: Option<u32>,
    #[map(rename = "kdfParallelism")]
    kdf_parallelism: Option<u32>,
}

#[derive(FromValue, Debug, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct ErrorModel {
    message: Option<String>,
}

/// What the token endpoint says when it does not.
#[derive(FromValue, Debug, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct TokenError {
    error: Option<String>,
    #[map(rename = "error_description")]
    error_description: Option<String>,
    #[map(rename = "errorModel")]
    error_model: Option<ErrorModel>,
    #[map(rename = "twoFactorProviders2")]
    two_factor_providers2: Option<Map>,
    #[map(rename = "twoFactorProviders")]
    two_factor_providers: Option<List>,
}

/// Access the server granted, and what it said of the account.
#[derive(Debug)]
pub(crate) struct Granted {
    pub access: Secret<String>,
    pub refresh: Option<Secret<String>>,
    pub expires_in: u64,
    pub key: Option<String>,
    pub private_key: Option<String>,
    pub kdf: KdfNumbers,
}

/// How the token endpoint answered.
#[derive(Debug)]
pub(crate) enum Token {
    Granted(Granted),
    /// The account has two-step login: the methods the server offers, by Bitwarden's numbers.
    TwoStep(BTreeSet<u32>),
    /// The server wants a code it sent to the account's e-mail address before it trusts this device.
    NewDevice,
    /// The credential was refused: a wrong password, code, API key or refresh token.
    Refused,
}

/// What is sent to the token endpoint.
pub(crate) enum Grant<'a> {
    Password {
        email: &'a str,
        hash: &'a str,
        two_step: Option<(u32, &'a str)>,
        new_device_code: Option<&'a str>,
    },
    ApiKey {
        id: &'a str,
        secret: &'a str,
    },
    Refresh {
        token: &'a str,
    },
}

/// A login's URI, of which only the address is read.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct LoginUri {
    pub uri: Option<String>,
}

/// The login of an item: each value an EncString.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Login {
    pub username: Option<String>,
    pub password: Option<String>,
    pub totp: Option<String>,
    pub uris: Option<Vec<LoginUri>>,
}

/// The key of an SSH key item, as OpenSSH writes each half: both EncStrings.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct SshKey {
    #[map(rename = "privateKey")]
    pub private_key: Option<String>,
    #[map(rename = "publicKey")]
    pub public_key: Option<String>,
}

/// A custom field of an item: name and value EncStrings; `type` 0 text, 1 hidden, 2 boolean, 3 linked.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct CustomField {
    pub name: Option<String>,
    pub value: Option<String>,
    #[map(rename = "type")]
    pub kind: Option<u32>,
}

/// An item of the vault as sync gives it: what is secret is an EncString under the account's key, its organisation's
/// key, or its own `key` when it has one.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Cipher {
    pub id: String,
    #[map(rename = "organizationId")]
    pub organization_id: Option<String>,
    #[map(rename = "type")]
    pub kind: Option<u32>,
    pub name: Option<String>,
    pub notes: Option<String>,
    pub login: Option<Login>,
    #[map(rename = "sshKey")]
    pub ssh_key: Option<SshKey>,
    pub fields: Option<Vec<CustomField>>,
    pub key: Option<String>,
    #[map(rename = "revisionDate")]
    pub revision_date: Option<String>,
    #[map(rename = "deletedDate")]
    pub deleted_date: Option<String>,
    /// The account's own folder the item is filed in.
    #[map(rename = "folderId")]
    pub folder_id: Option<String>,
    /// The collections of its organisation the item is in.
    #[map(rename = "collectionIds")]
    pub collection_ids: Option<Vec<String>>,
}

/// One of the account's own folders: its name an EncString under the account's key, `/` in it nesting it.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Folder {
    pub id: String,
    pub name: Option<String>,
}

/// A collection of an organisation the account can see: its name an EncString under the organisation's key, `/` in
/// it nesting it.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Collection {
    pub id: String,
    #[map(rename = "organizationId")]
    pub organization_id: Option<String>,
    pub name: Option<String>,
}

/// One organisation the account belongs to: its key, an EncString under the account's RSA key, and its name, which
/// is not encrypted.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Organization {
    pub id: String,
    pub key: Option<String>,
    pub name: Option<String>,
}

/// The account as sync gives it.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Profile {
    pub key: Option<String>,
    #[map(rename = "privateKey")]
    pub private_key: Option<String>,
    pub organizations: Option<Vec<Organization>>,
}

/// What sync answers, of which the profile, the items, the folders and the collections are read.
#[derive(FromValue, Debug, Default, Clone)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Vault {
    pub profile: Option<Profile>,
    pub ciphers: Option<Vec<Cipher>>,
    pub folders: Option<Vec<Folder>>,
    pub collections: Option<Vec<Collection>>,
}

/// What a sync call ended as.
pub(crate) enum Synced {
    Done(Vault),
    /// The access token was refused: renew it and ask again.
    Expired,
}

/// Every key of every map in `value` with its first letter lower-cased, so either casing a server uses reads the same.
fn camel(value: &Value, alloc: Alloc) -> Result<Value, Fail> {
    let garbled = |_| Fail::Garbled("the Bitwarden server's answer could not be read");
    if let Some(map) = TryAsRef::<Map>::try_as_ref(value) {
        let mut out = Map::new_in(alloc);
        for entry in map.iter() {
            let key = entry.key();
            let mut chars = key.chars();
            let renamed: String = match chars.next() {
                Some(first) => first.to_lowercase().chain(chars).collect(),
                None => String::new(),
            };
            out.set_in(&renamed, camel(entry.value(), alloc)?, alloc)
                .map_err(garbled)?;
        }
        return Ok(out.into());
    }
    if let Some(list) = TryAsRef::<List>::try_as_ref(value) {
        let mut out = List::new_in(alloc);
        for item in list {
            out.push_in(camel(item, alloc)?, alloc).map_err(garbled)?;
        }
        return Ok(out.into());
    }
    value.clone_in(alloc).map_err(garbled)
}

/// The JSON body of an answer as `T`, in wiped memory.
fn read<T: FromValue>(body: &Buffer) -> Result<T, Fail> {
    let garbled = Fail::Garbled("the Bitwarden server's answer is not what was expected");
    let text = core::str::from_utf8(body)
        .map_err(|_| Fail::Garbled("the Bitwarden server's answer is not text"))?;
    let value = json::from_str(text, Alloc::wiping(), Presentation::new().wiping())
        .map_err(|_| Fail::Garbled("the Bitwarden server's answer is not JSON"))?;
    let value = camel(&value, Alloc::wiping())?;
    T::from_value(&value).map_err(|_| garbled)
}

/// `application/x-www-form-urlencoded` leaves letters, digits and `-._~` alone.
const FORM: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn form(pairs: &[(&str, &str)]) -> Zeroizing<String> {
    let mut body = Zeroizing::new(String::new());
    for (name, value) in pairs {
        if !body.is_empty() {
            body.push('&');
        }
        body.extend(utf8_percent_encode(name, FORM));
        body.push('=');
        body.extend(utf8_percent_encode(value, FORM));
    }
    body
}

impl Client<'_> {
    fn headers(&self) -> Vec<Header> {
        vec![
            Header::new("Accept", "application/json"),
            Header::new("Device-Type", DEVICE_TYPE.to_string()),
            Header::new("Bitwarden-Client-Name", CLIENT_NAME),
            Header::new("Bitwarden-Client-Version", CLIENT_VERSION),
        ]
    }

    /// One exchange through the host, its faults read as what they mean for the vault.
    fn exchange(&self, mut fetch: Fetch, limit: u64) -> Result<Fetched, Fail> {
        fetch.timeout_ms = Some(self.timeout_ms);
        fetch.max_response_bytes = Some(limit);
        fetch.allow_http = self.allow_http;
        let answer = self.host.fetch(fetch).map_err(|error| {
            if is_unsupported(&error) {
                Fail::Unavailable(
                    "the host offers no network, so the Bitwarden server cannot be reached"
                        .to_owned(),
                )
            } else if is_timed_out(&error) {
                Fail::Unreachable("the Bitwarden server did not answer in time".to_owned())
            } else if is_unreachable(&error) {
                let why: &str = &error.message;
                Fail::Unreachable(if why.is_empty() {
                    "the Bitwarden server could not be reached".to_owned()
                } else {
                    format!("no connection to the Bitwarden server: {why}")
                })
            } else if is_too_large(&error) {
                Fail::Garbled("the Bitwarden server's answer passed the size limit")
            } else if error.is_bad_value() {
                Fail::Unavailable("the host refused the Bitwarden server's address".to_owned())
            } else {
                Fail::Unreachable("the exchange with the Bitwarden server failed".to_owned())
            }
        })?;
        Fetched::from_answer(&answer)
            .map_err(|_| Fail::Garbled("the host's answer is not an HTTP answer"))
    }

    /// The account's KDF, from its e-mail address.
    pub(crate) fn prelogin(&self, email: &str) -> Result<KdfNumbers, Fail> {
        let request = PreloginRequest {
            email: email.to_owned(),
        };
        let text = request
            .to_value()
            .ok()
            .and_then(|value| json::to_string(&value, Presentation::new()).ok())
            .ok_or(Fail::Garbled("the prelogin request could not be written"))?;
        let mut fetch = Fetch::new(
            "POST",
            format!("{}/accounts/prelogin", self.endpoints.identity),
        );
        fetch.headers = self.headers();
        fetch.headers.push(Header::new(
            "Content-Type",
            "application/json; charset=utf-8",
        ));
        fetch.body = Some(Secret::new(Buffer::new(text.as_bytes())));
        let fetched = self.exchange(fetch, SMALL_ANSWER)?;
        match fetched.status {
            200 => read(fetched.body.expose()),
            429 => Err(Fail::Unreachable(
                "the Bitwarden server asks to wait before trying again".to_owned(),
            )),
            500..=599 => Err(Fail::Unreachable(
                "the Bitwarden server could not answer just now".to_owned(),
            )),
            _ => Err(Fail::Garbled(
                "the Bitwarden server did not give the account's key derivation",
            )),
        }
    }

    /// Asks the token endpoint for access.
    pub(crate) fn token(&self, grant: &Grant<'_>) -> Result<Token, Fail> {
        let device_type = DEVICE_TYPE.to_string();
        let device = [
            ("deviceType", device_type.as_str()),
            ("deviceIdentifier", self.device_id),
            ("deviceName", DEVICE_NAME),
        ];
        let mut headers = self.headers();
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        let two_step_kind: String;
        match grant {
            Grant::Password {
                email,
                hash,
                two_step,
                new_device_code,
            } => {
                pairs.extend([
                    ("grant_type", "password"),
                    ("username", *email),
                    ("password", *hash),
                    ("scope", "api offline_access"),
                    ("client_id", OAUTH_CLIENT),
                ]);
                pairs.extend(device);
                if let Some((kind, code)) = two_step {
                    two_step_kind = kind.to_string();
                    pairs.extend([
                        ("twoFactorToken", *code),
                        ("twoFactorProvider", two_step_kind.as_str()),
                        ("twoFactorRemember", "0"),
                    ]);
                }
                if let Some(code) = new_device_code {
                    pairs.push(("newDeviceOtp", *code));
                }
                headers.push(Header::new(
                    "Auth-Email",
                    URL_SAFE_NO_PAD.encode(email.as_bytes()),
                ));
            }
            Grant::ApiKey { id, secret } => {
                pairs.extend([
                    ("grant_type", "client_credentials"),
                    ("client_id", *id),
                    ("client_secret", *secret),
                    ("scope", "api"),
                ]);
                pairs.extend(device);
            }
            Grant::Refresh { token } => {
                pairs.extend([
                    ("grant_type", "refresh_token"),
                    ("client_id", OAUTH_CLIENT),
                    ("refresh_token", *token),
                ]);
            }
        }
        let body = form(&pairs);
        headers.push(Header::new(
            "Content-Type",
            "application/x-www-form-urlencoded; charset=utf-8",
        ));
        let mut fetch = Fetch::new("POST", format!("{}/connect/token", self.endpoints.identity));
        fetch.headers = headers;
        fetch.body = Some(Secret::new(Buffer::new(body.as_bytes())));
        let fetched = self.exchange(fetch, SMALL_ANSWER)?;
        match fetched.status {
            200 => {
                let answer: TokenAnswer = read(fetched.body.expose())?;
                let access = answer
                    .access_token
                    .filter(|token| !token.expose().is_empty())
                    .ok_or(Fail::Garbled(
                        "the Bitwarden server granted no access token",
                    ))?;
                Ok(Token::Granted(Granted {
                    access,
                    refresh: answer.refresh_token,
                    expires_in: answer.expires_in.unwrap_or(0),
                    key: answer.key,
                    private_key: answer.private_key,
                    kdf: KdfNumbers {
                        kdf: answer.kdf,
                        kdf_iterations: answer.kdf_iterations,
                        kdf_memory: answer.kdf_memory,
                        kdf_parallelism: answer.kdf_parallelism,
                    },
                }))
            }
            400 | 401 => {
                let error: TokenError = read(fetched.body.expose())?;
                if let Some(kinds) = error.two_step() {
                    return Ok(Token::TwoStep(kinds));
                }
                if error.says("new device verification required") {
                    return Ok(Token::NewDevice);
                }
                Ok(Token::Refused)
            }
            429 => Err(Fail::Unreachable(
                "the Bitwarden server asks to wait before trying again".to_owned(),
            )),
            500..=599 => Err(Fail::Unreachable(
                "the Bitwarden server could not answer just now".to_owned(),
            )),
            _ => Err(Fail::Garbled(
                "the Bitwarden server answered the login with a status it does not use",
            )),
        }
    }

    /// The vault: the account's profile and every item, encrypted.
    pub(crate) fn sync(&self, access: &Secret<String>) -> Result<Synced, Fail> {
        let mut fetch = Fetch::new(
            "GET",
            format!("{}/sync?excludeDomains=true", self.endpoints.api),
        );
        fetch.headers = self.headers();
        let mut bearer = Zeroizing::new(String::from("Bearer "));
        bearer.push_str(access.expose());
        fetch
            .headers
            .push(Header::new("Authorization", bearer.as_str()));
        let fetched = self.exchange(fetch, SYNC_ANSWER)?;
        match fetched.status {
            200 => read(fetched.body.expose()).map(Synced::Done),
            401 => Ok(Synced::Expired),
            429 => Err(Fail::Unreachable(
                "the Bitwarden server asks to wait before trying again".to_owned(),
            )),
            500..=599 => Err(Fail::Unreachable(
                "the Bitwarden server could not answer just now".to_owned(),
            )),
            _ => Err(Fail::Garbled("the Bitwarden server did not give the vault")),
        }
    }
}

impl TokenError {
    /// The two-step methods the server offers, when it asks for one.
    fn two_step(&self) -> Option<BTreeSet<u32>> {
        let mut kinds = BTreeSet::new();
        if let Some(map) = &self.two_factor_providers2 {
            kinds.extend(map.keys().filter_map(|key| key.parse::<u32>().ok()));
        }
        if let Some(list) = &self.two_factor_providers {
            for item in list {
                if let Ok(kind) = u32::from_value(item) {
                    kinds.insert(kind);
                } else if let Some(text) = TryAsRef::<str>::try_as_ref(item)
                    && let Ok(kind) = text.parse::<u32>()
                {
                    kinds.insert(kind);
                }
            }
        }
        let asked = self.two_factor_providers2.is_some() || self.two_factor_providers.is_some();
        asked.then_some(kinds)
    }

    /// Whether the server's description of the error holds `needle`, in any case. The text is never kept or shown.
    fn says(&self, needle: &str) -> bool {
        [
            self.error_description.as_deref(),
            self.error_model
                .as_ref()
                .and_then(|model| model.message.as_deref()),
            self.error.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|text| text.to_lowercase().contains(needle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_encodes_everything_but_the_unreserved_characters() {
        let body = form(&[
            ("a b", "x+y&z=1"),
            ("scope", "api offline_access"),
            ("k", "-._~"),
        ]);
        assert_eq!(
            &*body,
            "a%20b=x%2By%26z%3D1&scope=api%20offline_access&k=-._~"
        );
    }

    #[test]
    fn either_casing_of_a_key_reads_the_same() {
        for text in [
            "{\"Kdf\":1,\"KdfIterations\":3,\"KdfMemory\":64,\"KdfParallelism\":4}",
            "{\"kdf\":1,\"kdfIterations\":3,\"kdfMemory\":64,\"kdfParallelism\":4}",
        ] {
            let numbers: KdfNumbers = read(&Buffer::new(text.as_bytes())).expect("read");
            assert_eq!(numbers.kdf, Some(1));
            assert_eq!(numbers.kdf_iterations, Some(3));
            assert_eq!(numbers.kdf_memory, Some(64));
            assert_eq!(numbers.kdf_parallelism, Some(4));
        }
    }

    #[test]
    fn two_step_methods_read_from_either_list() {
        let error: TokenError = read(&Buffer::new(
            b"{\"error\":\"invalid_grant\",\"TwoFactorProviders\":[\"0\",1],\"TwoFactorProviders2\":{\"3\":null}}",
        ))
        .expect("read");
        assert_eq!(error.two_step(), Some(BTreeSet::from([0, 1, 3])));
        let error: TokenError = read(&Buffer::new(b"{\"error\":\"invalid_grant\"}")).expect("read");
        assert_eq!(error.two_step(), None);
    }
}
