#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::BTreeMap;
use core::fmt;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use guacara_api::error::{bad_value, internal};
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{FromValue, Provider, Schema, Secret, Value};
use guacara_api::{
    Answer, Field, Host, Listed, Listing, Lock, Locking, Looked, Looking, Outcome, Place, Placed,
    Placing, ProviderInfo, Read, Reading, SecretProvider, Stating, Unlocked, Unlocking, VaultInfo,
    Vaulted, Vaulting,
};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

mod api;
mod crypto;
mod item;
mod places;
mod settings;
mod totp;

pub use settings::BitwardenSettings;

use api::{Cipher, Client, Endpoints, Grant, Granted, Synced, Token, Vault};
use crypto::{CryptoError, EncString, Kdf, MasterKey, SymmetricKey};
use item::{Item, TOTP, host_of, is_item_id};
use places::Directory;
use totp::Totp;

/// The server when the settings name none.
const DEFAULT_SERVER: &str = "https://vault.bitwarden.com";
/// A second step not finished within this is forgotten.
const PENDING_FOR: Duration = Duration::from_secs(600);
/// An access token is renewed this long before the server says it ends.
const EARLY: Duration = Duration::from_secs(30);
/// Bitwarden's numbers for the two-step methods a code answers, in the order one is chosen: an authenticator app,
/// a YubiKey's one-time password, a code sent by e-mail.
const CODE_METHODS: [u32; 3] = [0, 3, 1];

/// What a second step of a login is given: the code.
#[derive(FromValue, Schema, Debug, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct SecondStep {
    /// The code: from the authenticator app, the YubiKey, or the e-mail the server sent.
    #[schema(title = "Code", sensitive)]
    code: Option<Secret<String>>,
}

/// How the instance logs in, besides being given the master password.
struct Account {
    email: Option<String>,
    password: Option<Secret<String>>,
    api_key: Option<(String, Secret<String>)>,
}

/// Access the server granted, and what it said of the account.
struct Login {
    access: Secret<String>,
    refresh: Option<Secret<String>>,
    ends: Instant,
    /// The account's key, an EncString under the stretched master key.
    key: Option<String>,
    /// The account's RSA key, an EncString under the account's key.
    private_key: Option<String>,
    kdf: Option<Kdf>,
}

/// The keys an unlock opened, in memory only.
struct Keys {
    user: SymmetricKey,
    /// Opened when an organisation's item is first read.
    private: Option<rsa::PrivateKey>,
    organizations: BTreeMap<String, SymmetricKey>,
}

/// The encrypted vault, as the server last gave it.
struct Kept {
    at: Instant,
    vault: Vault,
}

/// What a second step answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    TwoStep(u32),
    NewDevice,
}

/// A password login waiting for its second step.
struct Pending {
    token: Secret<String>,
    since: Instant,
    step: Step,
    email: String,
    master: MasterKey,
    hash: Zeroizing<String>,
    kdf: Kdf,
}

/// What changes while the instance runs, in memory only.
#[derive(Default)]
struct State {
    login: Option<Login>,
    keys: Option<Keys>,
    kept: Option<Kept>,
    pending: Option<Pending>,
    /// Set by `lock`: the configured password opens the vault again only once a caller unlocks it.
    locked_by_caller: bool,
    /// What the configured password or API key led to when the login did not go through: neither is sent again until a caller
    /// unlocks, since a server counts refused logins and mails a code for each.
    stopped: Option<Stopped>,
}

/// Why the configured login is not tried again.
#[derive(Clone)]
enum Stopped {
    /// A caller can still unlock the vault.
    Locked(&'static str),
    /// No caller can: the login needs what this provider cannot give.
    NoWay(String),
}

impl From<Stopped> for Fail {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::Locked(why) => Self::Locked(why.to_owned()),
            Stopped::NoWay(why) => Self::NoWay(why),
        }
    }
}

/// Why a call did not give what was asked. Holds nothing the server sent and no secret.
enum Fail {
    Locked(String),
    Refused(String),
    Missing,
    Unavailable(String),
    Unreachable(String),
    NeedsInput {
        why: String,
        token: Secret<String>,
    },
    /// The account's login needs a method this provider cannot answer.
    NoWay(String),
    KeyRefused,
    Fault(ProviderError),
}

impl From<api::Fail> for Fail {
    fn from(fail: api::Fail) -> Self {
        match fail {
            api::Fail::Unavailable(why) => Self::Unavailable(why),
            api::Fail::Unreachable(why) => Self::Unreachable(why),
            api::Fail::Garbled(why) => Self::Fault(internal(why)),
        }
    }
}

/// A fault of an item's data: one that does not verify was changed, or is under a key the account does not hold.
fn item_fault(error: CryptoError) -> Fail {
    Fail::Fault(internal(match error {
        CryptoError::Mac => {
            "an item of the vault does not verify: it was changed, or its key is not the account's"
        }
        _ => "an item of the vault is in a form this provider does not read",
    }))
}

fn kdf_fail(_: CryptoError) -> Fail {
    Fail::Unavailable(
        "the server asks for a key derivation this provider does not use, or one weaker than Bitwarden's clients accept"
            .to_owned(),
    )
}

/// A provider over a Bitwarden or Vaultwarden vault: it speaks the server's API through the host and decrypts on this
/// host.
///
/// Built from [`BitwardenSettings`]. It offers no write.
#[derive(Provider)]
#[provider(
    SecretProvider,
    config = BitwardenSettings,
    id = "bitwarden",
    name = "Bitwarden",
    crate = ::guacara_api::guatiao
)]
pub struct Bitwarden {
    server: String,
    endpoints: Endpoints,
    allow_http: bool,
    account: Account,
    device_id: String,
    timeout_ms: u64,
    ttl: Option<u64>,
    state: Mutex<State>,
}

impl fmt::Debug for Bitwarden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bitwarden")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

/// `address` without a trailing `/`, when it is `https` (or `http` with `allow_http`) and names a host.
fn address(address: &str, allow_http: bool, setting: &str) -> Result<String, ProviderError> {
    let address = address.trim().trim_end_matches('/');
    let secure = address.starts_with("https://");
    let plain = address.starts_with("http://");
    if !(secure || plain && allow_http) {
        return Err(bad_value(format!(
            "{setting} must be an https address (allow_http accepts http)"
        )));
    }
    if host_of(address).is_none() {
        return Err(bad_value(format!("{setting} must name a host")));
    }
    Ok(address.to_owned())
}

/// Where the identity service and the API are, for `server`. Bitwarden's own clouds keep them on hosts of their own.
fn endpoints_of(server: &str) -> Endpoints {
    match host_of(server).as_deref() {
        Some("vault.bitwarden.com" | "bitwarden.com") => Endpoints {
            identity: "https://identity.bitwarden.com".to_owned(),
            api: "https://api.bitwarden.com".to_owned(),
        },
        Some("vault.bitwarden.eu" | "bitwarden.eu") => Endpoints {
            identity: "https://identity.bitwarden.eu".to_owned(),
            api: "https://api.bitwarden.eu".to_owned(),
        },
        _ => Endpoints {
            identity: format!("{server}/identity"),
            api: format!("{server}/api"),
        },
    }
}

/// Sixteen bytes of the system's randomness.
fn random() -> Result<[u8; 16], ProviderError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| internal("the system gave no randomness"))?;
    Ok(bytes)
}

/// A random (version 4) UUID, as Bitwarden's clients name a device.
fn new_device_id() -> Result<String, ProviderError> {
    let mut bytes = random()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = data_encoding::HEXLOWER.encode(&bytes);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

impl TryFrom<BitwardenSettings> for Bitwarden {
    type Error = ProviderError;

    fn try_from(settings: BitwardenSettings) -> Result<Self, ProviderError> {
        if settings.timeout_secs == 0 {
            return Err(bad_value("timeout_secs must be at least 1"));
        }
        if settings.ttl_secs == Some(0) {
            return Err(bad_value("ttl_secs must be at least 1"));
        }
        let allow_http = settings.allow_http;
        let server = address(
            settings.server.as_deref().unwrap_or(DEFAULT_SERVER),
            allow_http,
            "server",
        )?;
        let mut endpoints = endpoints_of(&server);
        if let Some(identity) = settings.identity_url.as_deref() {
            endpoints.identity = address(identity, allow_http, "identity_url")?;
        }
        if let Some(api) = settings.api_url.as_deref() {
            endpoints.api = address(api, allow_http, "api_url")?;
        }
        let email = match settings.email.as_deref().map(str::trim) {
            None => None,
            Some(email) if email.contains('@') && !email.starts_with('@') => Some(email.to_owned()),
            Some(_) => return Err(bad_value("email must be an e-mail address")),
        };
        let api_key = match (settings.client_id, settings.client_secret) {
            (None, None) => None,
            (Some(id), Some(secret))
                if !id.trim().is_empty() && !secret.expose().trim().is_empty() =>
            {
                Some((id.trim().to_owned(), secret))
            }
            _ => return Err(bad_value("client_id and client_secret are set together")),
        };
        let device_id = match settings.device_id {
            Some(id) if is_item_id(id.trim()) => id.trim().to_lowercase(),
            Some(_) => return Err(bad_value("device_id must be a UUID")),
            None => new_device_id()?,
        };
        Ok(Self {
            server,
            endpoints,
            allow_http,
            account: Account {
                email,
                password: settings.password,
                api_key,
            },
            device_id,
            timeout_ms: settings.timeout_secs.saturating_mul(1000),
            ttl: settings.ttl_secs,
            state: Mutex::new(State::default()),
        })
    }
}

/// How a failure reads as an answer: its outcome and what is said. A fault stays a fault.
fn outcome_of(fail: Fail) -> Result<(Outcome, String), ProviderError> {
    Ok(match fail {
        Fail::Locked(why) => (Outcome::Locked, why),
        Fail::Refused(why) => (Outcome::Refused, why),
        Fail::Missing => (Outcome::Missing, "no such item".to_owned()),
        Fail::Unavailable(why) | Fail::NoWay(why) => (Outcome::Unavailable, why),
        Fail::KeyRefused => (
            Outcome::Unavailable,
            "the Bitwarden server refused the API key (client_id, client_secret)".to_owned(),
        ),
        Fail::Unreachable(why) => (Outcome::Unreachable, why),
        Fail::NeedsInput { why, .. } => (Outcome::Locked, why),
        Fail::Fault(error) => return Err(error),
    })
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What a second step asks for, in words.
fn step_why(step: Step) -> &'static str {
    match step {
        Step::TwoStep(0) => "two-step login: give the code from the authenticator app",
        Step::TwoStep(3) => "two-step login: give a one-time password from the YubiKey",
        Step::TwoStep(_) => {
            "two-step login: give the code the server sent to the account's e-mail address"
        }
        Step::NewDevice => {
            "the server sent a code to the account's e-mail address to confirm this device: give it"
        }
    }
}

impl Login {
    fn of(granted: Granted, kdf: Option<Kdf>) -> Result<Self, Fail> {
        let stated = granted.kdf.kdf().transpose().map_err(kdf_fail)?;
        Ok(Self {
            access: granted.access,
            refresh: granted.refresh,
            ends: Instant::now() + Duration::from_secs(granted.expires_in).saturating_sub(EARLY),
            key: granted.key,
            private_key: granted.private_key,
            kdf: stated.or(kdf),
        })
    }
}

impl Keys {
    /// The key an item's values are under: its own `key` when it has one, else its organisation's or the account's.
    /// `None` for an organisation's item whose organisation the account does not hold a key for.
    fn of_item(
        &mut self,
        vault: &Vault,
        login: Option<&Login>,
        cipher: &Cipher,
    ) -> Result<Option<SymmetricKey>, Fail> {
        let base = match cipher.organization_id.as_deref() {
            None => self.user.clone(),
            Some(id) => match self.organization(vault, login, id)? {
                Some(key) => key,
                None => return Ok(None),
            },
        };
        match cipher.key.as_deref() {
            None => Ok(Some(base)),
            Some(text) => EncString::parse(text)
                .and_then(|key| key.decrypt_key(&base))
                .map(Some)
                .map_err(item_fault),
        }
    }

    /// An organisation's key, opened with the account's RSA key the first time it is needed.
    fn organization(
        &mut self,
        vault: &Vault,
        login: Option<&Login>,
        id: &str,
    ) -> Result<Option<SymmetricKey>, Fail> {
        if let Some(key) = self.organizations.get(id) {
            return Ok(Some(key.clone()));
        }
        let profile = vault.profile.as_ref();
        let Some(sealed) = profile
            .and_then(|profile| profile.organizations.as_ref())
            .into_iter()
            .flatten()
            .find(|organization| organization.id.eq_ignore_ascii_case(id))
            .and_then(|organization| organization.key.as_deref())
        else {
            return Ok(None);
        };
        if self.private.is_none() {
            let text = login
                .and_then(|login| login.private_key.as_deref())
                .or_else(|| profile.and_then(|profile| profile.private_key.as_deref()))
                .ok_or_else(|| {
                    Fail::Fault(internal("the server gave no RSA key for the account"))
                })?;
            let der = EncString::parse(text)
                .and_then(|key| key.decrypt(&self.user))
                .map_err(|_| {
                    Fail::Fault(internal(
                        "the account's RSA key does not verify under the account's key",
                    ))
                })?;
            self.private =
                Some(crypto::private_key(&der).map_err(|_| {
                    Fail::Fault(internal("the account's RSA key is not a PKCS#8 key"))
                })?);
        }
        let Some(private) = self.private.as_ref() else {
            return Ok(None);
        };
        let key = EncString::parse(sealed)
            .and_then(|sealed| sealed.decrypt_rsa(private))
            .map_err(|_| {
                Fail::Fault(internal(
                    "an organisation's key could not be opened with the account's RSA key",
                ))
            })?;
        self.organizations.insert(id.to_owned(), key.clone());
        Ok(Some(key))
    }
}

impl Bitwarden {
    fn held(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn client<'a>(&'a self, host: &'a dyn Host) -> Client<'a> {
        Client {
            host,
            endpoints: &self.endpoints,
            allow_http: self.allow_http,
            timeout_ms: self.timeout_ms,
            device_id: &self.device_id,
        }
    }

    fn email(&self) -> Result<&str, Fail> {
        self.account.email.as_deref().ok_or_else(|| {
            Fail::Unavailable(
                "email must be set: the master key is salted with the account's e-mail address"
                    .to_owned(),
            )
        })
    }

    /// The account's KDF: as the login stated it, else as prelogin says.
    fn kdf(&self, client: &Client<'_>, state: &State, email: &str) -> Result<Kdf, Fail> {
        if let Some(kdf) = state.login.as_ref().and_then(|login| login.kdf) {
            return Ok(kdf);
        }
        let numbers = client.prelogin(email)?;
        numbers
            .kdf()
            .ok_or_else(|| {
                Fail::Fault(internal(
                    "the Bitwarden server did not give the account's key derivation",
                ))
            })?
            .map_err(kdf_fail)
    }

    /// Logs in with the personal API key.
    fn login_api_key(&self, client: &Client<'_>, state: &mut State) -> Result<(), Fail> {
        let Some((id, secret)) = &self.account.api_key else {
            return Err(Fail::Locked("the vault is locked".to_owned()));
        };
        match client.token(&Grant::ApiKey {
            id,
            secret: secret.expose(),
        })? {
            Token::Granted(granted) => {
                state.login = Some(Login::of(granted, None)?);
                Ok(())
            }
            _ => Err(Fail::KeyRefused),
        }
    }

    /// What a password login's answer leads to: access, a second step, or a refusal.
    fn after_password_login(
        &self,
        state: &mut State,
        token: Token,
        pending: Pending,
    ) -> Result<MasterKey, Fail> {
        let step = match token {
            Token::Granted(granted) => {
                state.login = Some(Login::of(granted, Some(pending.kdf))?);
                return Ok(pending.master);
            }
            Token::Refused => {
                return Err(Fail::Refused(
                    "the Bitwarden server refused the e-mail address, the master password or the code".to_owned(),
                ));
            }
            Token::NewDevice => Step::NewDevice,
            Token::TwoStep(kinds) => {
                match CODE_METHODS.into_iter().find(|kind| kinds.contains(kind)) {
                    Some(kind) => Step::TwoStep(kind),
                    None => {
                        return Err(Fail::NoWay(
                        "the account's two-step login needs a method this provider cannot answer (Duo, WebAuthn): log in with an API key (client_id, client_secret)"
                            .to_owned(),
                    ));
                    }
                }
            }
        };
        let token = Secret::new(data_encoding::HEXLOWER.encode(&random().map_err(Fail::Fault)?));
        state.pending = Some(Pending {
            token: token.clone(),
            since: Instant::now(),
            step,
            ..pending
        });
        Err(Fail::NeedsInput {
            why: step_why(step).to_owned(),
            token,
        })
    }

    /// Logs in with the e-mail address and the master password; the master key it derived comes back.
    fn login_password(
        &self,
        client: &Client<'_>,
        state: &mut State,
        email: &str,
        password: &Secret<String>,
    ) -> Result<MasterKey, Fail> {
        let kdf = self.kdf(client, state, email)?;
        let master = MasterKey::derive(password.expose(), email, kdf).map_err(kdf_fail)?;
        let hash = master.password_hash(password.expose());
        let token = client.token(&Grant::Password {
            email,
            hash: &hash,
            two_step: None,
            new_device_code: None,
        })?;
        let pending = Pending {
            token: Secret::default(),
            since: Instant::now(),
            step: Step::NewDevice,
            email: email.to_owned(),
            master,
            hash,
            kdf,
        };
        self.after_password_login(state, token, pending)
    }

    /// Opens the account's key with the master key. A key that does not verify is a wrong password.
    fn finish(
        &self,
        client: &Client<'_>,
        state: &mut State,
        master: &MasterKey,
    ) -> Result<(), Fail> {
        let stretched = master.stretch();
        let sealed = match state.login.as_ref().and_then(|login| login.key.clone()) {
            Some(key) => key,
            None => {
                self.fetch_vault(client, state)?;
                state
                    .kept
                    .as_ref()
                    .and_then(|kept| kept.vault.profile.as_ref())
                    .and_then(|profile| profile.key.clone())
                    .ok_or_else(|| {
                        Fail::Fault(internal("the Bitwarden server gave no key for the account"))
                    })?
            }
        };
        let sealed = EncString::parse(&sealed).map_err(|_| {
            Fail::Fault(internal(
                "the account's key is in a form this provider does not read (an old account: open it in a Bitwarden client once)",
            ))
        })?;
        match sealed.decrypt_key(&stretched) {
            Ok(user) => {
                state.keys = Some(Keys {
                    user,
                    private: None,
                    organizations: BTreeMap::new(),
                });
                state.locked_by_caller = false;
                state.stopped = None;
                Ok(())
            }
            Err(CryptoError::Mac) => {
                state.keys = None;
                Err(Fail::Refused(
                    "the master password does not open the vault".to_owned(),
                ))
            }
            Err(_) => Err(Fail::Fault(internal(
                "the account's key could not be read after it verified",
            ))),
        }
    }

    /// Unlocks with the master password: logs in when there is no login, then opens the account's key.
    fn open(
        &self,
        client: &Client<'_>,
        state: &mut State,
        password: &Secret<String>,
    ) -> Result<(), Fail> {
        let email = self.email()?.to_owned();
        state.pending = None;
        if state.login.is_none() {
            if self.account.api_key.is_some() {
                self.login_api_key(client, state)?;
            } else {
                let master = self.login_password(client, state, &email, password)?;
                return self.finish(client, state, &master);
            }
        }
        let kdf = self.kdf(client, state, &email)?;
        let master = MasterKey::derive(password.expose(), &email, kdf).map_err(kdf_fail)?;
        self.finish(client, state, &master)
    }

    /// The second step of a password login, with the code it asked for.
    fn second_step(
        &self,
        client: &Client<'_>,
        state: &mut State,
        token: &Secret<String>,
        code: &Secret<String>,
    ) -> Result<(), Fail> {
        let Some(pending) = state.pending.take() else {
            return Err(Fail::Refused(
                "there is no second step waiting: unlock with the master password again".to_owned(),
            ));
        };
        let same = pending.token.expose().len() == token.expose().len()
            && bool::from(
                pending
                    .token
                    .expose()
                    .as_bytes()
                    .ct_eq(token.expose().as_bytes()),
            );
        if !same || pending.since.elapsed() > PENDING_FOR {
            return Err(Fail::Refused(
                "the second step's token is not the one this instance gave, or it ended: unlock with the master password again"
                    .to_owned(),
            ));
        }
        let code = code.expose().trim();
        let answer = client.token(&Grant::Password {
            email: &pending.email,
            hash: &pending.hash,
            two_step: match pending.step {
                Step::TwoStep(kind) => Some((kind, code)),
                Step::NewDevice => None,
            },
            new_device_code: (pending.step == Step::NewDevice).then_some(code),
        })?;
        let answer = match answer {
            Token::TwoStep(_) => Token::Refused,
            other => other,
        };
        let master = self.after_password_login(state, answer, pending)?;
        self.finish(client, state, &master)
    }

    /// A login whose access token still holds, renewing it when it ended: by the refresh token, the API key or the
    /// configured password.
    fn access(&self, client: &Client<'_>, state: &mut State) -> Result<Secret<String>, Fail> {
        if let Some(login) = &state.login
            && Instant::now() < login.ends
        {
            return Ok(login.access.clone());
        }
        if let Some(refresh) = state.login.as_ref().and_then(|login| login.refresh.clone())
            && let Token::Granted(granted) = client.token(&Grant::Refresh {
                token: refresh.expose(),
            })?
        {
            let old = state.login.take();
            let mut fresh = Login::of(granted, old.as_ref().and_then(|login| login.kdf))?;
            if let Some(old) = old {
                fresh.key = fresh.key.or(old.key);
                fresh.private_key = fresh.private_key.or(old.private_key);
                fresh.refresh = fresh.refresh.or(old.refresh);
            }
            let access = fresh.access.clone();
            state.login = Some(fresh);
            return Ok(access);
        }
        state.login = None;
        if self.account.api_key.is_some() {
            if let Err(fail) = self.login_api_key(client, state) {
                return Err(Self::stop(state, fail));
            }
        } else if let (Some(password), false) = (&self.account.password, state.locked_by_caller) {
            let email = self.email()?.to_owned();
            if let Err(fail) = self.login_password(client, state, &email, password) {
                return Err(Self::stop(state, fail));
            }
        } else {
            state.keys = None;
            return Err(Fail::Locked(
                "the login ended: unlock with the master password".to_owned(),
            ));
        }
        state
            .login
            .as_ref()
            .map(|login| login.access.clone())
            .ok_or_else(|| Fail::Locked("the vault is locked".to_owned()))
    }

    /// What a login with the configured password or API key failed with, for a caller. One the server answered, and will answer the
    /// same again, is remembered and locks the vault; one that never reached it is tried again.
    fn stop(state: &mut State, fail: Fail) -> Fail {
        state.pending = None;
        let stopped = match fail {
            Fail::NeedsInput { .. } => Stopped::Locked(
                "the login needs a second step, which only an unlock with the master password can answer: with an API key (client_id, client_secret) it needs none",
            ),
            Fail::Refused(_) => Stopped::Locked(
                "the configured master password does not open the vault: unlock it with the right one, or correct the settings",
            ),
            Fail::KeyRefused => Stopped::Locked(
                "the server refused the API key (client_id, client_secret): correct it in the settings, or unlock with the master password to try it again",
            ),
            Fail::NoWay(why) => Stopped::NoWay(why),
            other => return other,
        };
        state.keys = None;
        state.stopped = Some(stopped.clone());
        stopped.into()
    }

    /// Fetches the vault and keeps it.
    fn fetch_vault(&self, client: &Client<'_>, state: &mut State) -> Result<(), Fail> {
        for _ in 0..2 {
            let access = self.access(client, state)?;
            match client.sync(&access)? {
                Synced::Done(vault) => {
                    state.kept = Some(Kept {
                        at: Instant::now(),
                        vault,
                    });
                    return Ok(());
                }
                Synced::Expired => {
                    if let Some(login) = &mut state.login {
                        login.ends = Instant::now();
                    }
                }
            }
        }
        Err(Fail::Unreachable(
            "the Bitwarden server refused a fresh access token".to_owned(),
        ))
    }

    /// The keys, opening the vault with the configured password when it is locked and a caller did not lock it.
    fn ensure_open(&self, client: &Client<'_>, state: &mut State) -> Result<(), Fail> {
        if state.locked_by_caller {
            return Err(Fail::Locked("the vault was locked by a caller".to_owned()));
        }
        if state.keys.is_some() {
            return Ok(());
        }
        if let Some(stopped) = &state.stopped {
            return Err(stopped.clone().into());
        }
        match &self.account.password {
            Some(password) => self
                .open(client, state, password)
                .map_err(|fail| Self::stop(state, fail)),
            None => Err(Fail::Locked("the vault is locked".to_owned())),
        }
    }

    /// Runs `call` over the vault and the keys, fetching the vault when none is kept or it is older than `ttl_secs`.
    fn with_vault<T>(
        &self,
        host: &dyn Host,
        call: impl FnOnce(&Vault, &mut Keys, Option<&Login>) -> Result<T, Fail>,
    ) -> Result<T, Fail> {
        let client = self.client(host);
        let mut state = self.held();
        self.ensure_open(&client, &mut state)?;
        let fresh = state.kept.as_ref().is_some_and(|kept| {
            self.ttl
                .is_some_and(|ttl| kept.at.elapsed() < Duration::from_secs(ttl))
        });
        if !fresh {
            self.fetch_vault(&client, &mut state)?;
        }
        let State {
            login, keys, kept, ..
        } = &mut *state;
        let (Some(keys), Some(kept)) = (keys.as_mut(), kept.as_ref()) else {
            return Err(Fail::Locked("the vault is locked".to_owned()));
        };
        let result = call(&kept.vault, keys, login.as_ref());
        if self.ttl.is_none() {
            state.kept = None;
        }
        result
    }

    /// The item `id` and the key that opens it, when the vault holds it and it is not in the trash.
    fn find<'v>(
        vault: &'v Vault,
        keys: &mut Keys,
        login: Option<&Login>,
        id: &str,
    ) -> Result<Item<'v>, Fail> {
        let cipher = vault
            .ciphers
            .iter()
            .flatten()
            .find(|cipher| cipher.id.eq_ignore_ascii_case(id) && cipher.deleted_date.is_none())
            .ok_or(Fail::Missing)?;
        let key = keys.of_item(vault, login, cipher)?.ok_or(Fail::Missing)?;
        Ok(Item::new(cipher, key))
    }

    fn read_item(&self, host: &dyn Host, request: &Reading) -> Result<Read, Fail> {
        {
            let client = self.client(host);
            let mut state = self.held();
            self.ensure_open(&client, &mut state)?;
        }
        if !is_item_id(&request.item) {
            return Err(Fail::Missing);
        }
        let ttl = self.ttl;
        self.with_vault(host, |vault, keys, login| {
            let item = Self::find(vault, keys, login, &request.item)?;
            let revision = item.revision().unwrap_or_default().to_owned();
            if !revision.is_empty() && request.unless_revision.as_deref() == Some(revision.as_str())
            {
                let mut read =
                    Read::unchanged(revision.as_str()).with_revision(revision, None, None);
                read.ask_again_in = ttl;
                return Ok(read);
            }
            let names: Vec<String> = if request.fields.is_empty() {
                item.main().map(str::to_owned).into_iter().collect()
            } else {
                request.fields.clone()
            };
            let mut fields = Vec::new();
            let mut ends_in: Option<u64> = None;
            for name in &names {
                if name == TOTP {
                    let seed = item.seed().map_err(item_fault)?;
                    if let Some(totp) = seed.as_deref().and_then(|seed| Totp::parse(seed)) {
                        let now = now_unix();
                        let left = totp.left_at(now);
                        let mut field = Field::new(TOTP, totp.code_at(now).as_str());
                        field.kind = Some("totp".to_owned());
                        field.expires_in = Some(left);
                        ends_in = Some(ends_in.map_or(left, |sooner| sooner.min(left)));
                        fields.push(field);
                    }
                } else if let Some(field) = item.field(name).map_err(item_fault)? {
                    fields.push(field);
                }
            }
            let mut read = Read::of(fields).with_revision(revision, None, ends_in);
            read.ask_again_in = match (ttl, ends_in) {
                (Some(ttl), Some(left)) => Some(ttl.min(left)),
                (ttl, left) => ttl.or(left),
            };
            Ok(read)
        })
    }

    fn list_items(&self, host: &dyn Host, request: &Listing) -> Result<Listed, Fail> {
        self.with_vault(host, |vault, keys, login| {
            let directory = Directory::of(vault, keys, login)?;
            let mut ciphers: Vec<&Cipher> = vault
                .ciphers
                .iter()
                .flatten()
                .filter(|cipher| cipher.deleted_date.is_none())
                .filter(|cipher| {
                    request
                        .after
                        .as_deref()
                        .is_none_or(|after| cipher.id.as_str() > after)
                })
                .collect();
            ciphers.sort_by(|a, b| a.id.cmp(&b.id));
            let infos = ciphers.into_iter().filter_map(|cipher| {
                let info = |key| {
                    let info = Item::new(cipher, key).info().map_err(item_fault)?;
                    Ok(info.with_places(directory.places_of(cipher)))
                };
                keys.of_item(vault, login, cipher)
                    .and_then(|key| key.map(info).transpose())
                    .transpose()
            });
            Listed::page(request, infos)
        })
    }
}

impl Bitwarden {
    /// The folders, organisations and collections `request` asks for, each with the count of items directly in it.
    fn places_of(&self, host: &dyn Host, request: &Placing) -> Result<Placed, Fail> {
        self.with_vault(host, |vault, keys, login| {
            let directory = Directory::of(vault, keys, login)?;
            let mut counts: BTreeMap<Place, u64> = BTreeMap::new();
            for cipher in vault
                .ciphers
                .iter()
                .flatten()
                .filter(|cipher| cipher.deleted_date.is_none())
            {
                if keys.of_item(vault, login, cipher)?.is_none() {
                    continue;
                }
                for place in directory.places_of(cipher) {
                    *counts.entry(place).or_insert(0) += 1;
                }
            }
            Ok(directory.placed(request, &counts))
        })
    }
}

impl SecretProvider for Bitwarden {
    fn describe(&self) -> Result<ProviderInfo, ProviderError> {
        let mut info = ProviderInfo::new("Bitwarden");
        info.description = Some(
            "Items of a Bitwarden or Vaultwarden vault, read from the server's API and decrypted on this host"
                .to_owned(),
        );
        info.can_list = true;
        info.can_look = true;
        info.can_lock = true;
        info.can_place = true;
        info.can_tell_vaults = true;
        Ok(info)
    }

    fn read(&self, request: Reading, host: &dyn Host) -> Result<Value, ProviderError> {
        match self.read_item(host, &request) {
            Ok(read) => read.to_answer(),
            Err(fail) => {
                let (outcome, why) = outcome_of(fail)?;
                Read::not(outcome, why).to_answer()
            }
        }
    }

    fn state(&self, _request: Stating, host: &dyn Host) -> Result<Lock, ProviderError> {
        let client = self.client(host);
        let mut state = self.held();
        if state.locked_by_caller {
            return Ok(Lock::locked("the vault was locked by a caller", true));
        }
        if state.keys.is_some() {
            return Ok(Lock::unlocked());
        }
        match self.ensure_open(&client, &mut state) {
            Ok(()) => Ok(Lock::unlocked()),
            Err(Fail::Locked(why)) => Ok(Lock::locked(why, true)),
            Err(Fail::Fault(error)) => Err(error),
            Err(fail) => {
                let (_, why) = outcome_of(fail)?;
                Ok(Lock::unavailable(why))
            }
        }
    }

    fn unlock(&self, request: Unlocking, host: &dyn Host) -> Result<Value, ProviderError> {
        let client = self.client(host);
        let mut state = self.held();
        let done = if let Some(token) = request.token.as_ref() {
            let given = request
                .input
                .as_ref()
                .and_then(|input| SecondStep::from_value(input).ok())
                .and_then(|step| step.code)
                .or_else(|| request.secret.clone())
                .filter(|code| !code.expose().trim().is_empty());
            match given {
                Some(code) => self.second_step(&client, &mut state, token, &code),
                None => Err(Fail::Locked("the second step needs its code".to_owned())),
            }
        } else {
            match request.secret.filter(|secret| !secret.expose().is_empty()) {
                Some(password) => self.open(&client, &mut state, &password),
                None => Err(Fail::Locked("the master password is needed".to_owned())),
            }
        };
        match done {
            Ok(()) => Unlocked::done(Lock::unlocked()).to_answer(),
            Err(Fail::NeedsInput { why, token }) => {
                let mut unlocked = Unlocked::not(Outcome::NeedsInput, why);
                unlocked.form = Some(
                    SecondStep::schema()
                        .map_err(|_| internal("the second step's form could not be written"))?,
                );
                unlocked.token = Some(token);
                unlocked.to_answer()
            }
            Err(fail) => {
                let (outcome, why) = outcome_of(fail)?;
                Unlocked::not(outcome, why).to_answer()
            }
        }
    }

    fn lock(&self, _request: Locking, _host: &dyn Host) -> Result<Lock, ProviderError> {
        let mut state = self.held();
        state.keys = None;
        state.kept = None;
        state.pending = None;
        state.locked_by_caller = true;
        Ok(Lock::locked("locked by the caller", true))
    }

    fn list(&self, request: Listing, host: &dyn Host) -> Result<Listed, ProviderError> {
        match self.list_items(host, &request) {
            Ok(listed) => Ok(listed),
            Err(fail) => {
                let (outcome, why) = outcome_of(fail)?;
                Ok(Listed::not(outcome, why))
            }
        }
    }

    /// One vault, which can be read. Once it is open it says which one it is: the account at its server, as a digest. Every way
    /// to it reads the server's own content, so its revision is one fixed word.
    fn vaults(&self, request: Vaulting, host: &dyn Host) -> Result<Vaulted, ProviderError> {
        let lock = self.state(Stating::new(request.caller), host)?;
        let open = lock.state.is_unlocked();
        let mut vault = VaultInfo::new("", lock.state).allowing([VaultInfo::READ, VaultInfo::USE]);
        if let Some(email) = self.account.email.as_deref().filter(|_| open) {
            let account = format!("{}\n{}", self.endpoints.api, email.to_lowercase());
            vault.id = Some(URL_SAFE_NO_PAD.encode(Sha256::digest(account)));
            vault.revision = Some("live".to_owned());
        }
        Ok(Vaulted::of(vec![vault]))
    }

    fn places(&self, request: Placing, host: &dyn Host) -> Result<Placed, ProviderError> {
        match self.places_of(host, &request) {
            Ok(placed) => Ok(placed),
            Err(fail) => {
                let (outcome, why) = outcome_of(fail)?;
                Ok(Placed::not(outcome, why))
            }
        }
    }

    fn look(&self, request: Looking, host: &dyn Host) -> Result<Looked, ProviderError> {
        let found = (|| {
            {
                let client = self.client(host);
                let mut state = self.held();
                self.ensure_open(&client, &mut state)?;
            }
            if !is_item_id(&request.item) {
                return Err(Fail::Missing);
            }
            self.with_vault(host, |vault, keys, login| {
                let directory = Directory::of(vault, keys, login)?;
                let item = Self::find(vault, keys, login, &request.item)?;
                let places = directory.places_of(item.cipher());
                Ok(item.info().map_err(item_fault)?.with_places(places))
            })
        })();
        match found {
            Ok(info) => Ok(Looked::of(info)),
            Err(fail) => {
                let (outcome, why) = outcome_of(fail)?;
                Ok(Looked::not(outcome, why))
            }
        }
    }
}
