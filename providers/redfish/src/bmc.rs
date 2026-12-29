//! Requests to a controller, one at a time: a Dell's answers 404 to several at once. Each has a time and a size it may not
//! pass, carries the account by itself, and stays on the controller's host.

use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::value::Alloc;
use bohio_api::guatiao::{FromValue, Status, ToValue};
use bohio_api::unavailable;
use coqui_syshttp::tls::Trust;
use guatiao_serde::Presentation;
use guatiao_serde::text::json;
use reqwest::header::{ACCEPT, CONTENT_TYPE, LOCATION};
use reqwest::{Method, Response, StatusCode, Url, redirect};

use crate::Settings;
use crate::model::{Collection, Refusal, clean};
use crate::trust::tls;

/// The longest answer that is read, in bytes.
pub(crate) const MOST_BYTES: usize = 4 * 1024 * 1024;
/// The most requests of one connection, which bounds how many links are followed.
const MOST_LINKS: usize = 512;
/// The most redirects that one request follows.
const MOST_REDIRECTS: usize = 3;
/// The most characters kept of what a controller says of a refusal.
const MOST_SAID: usize = 300;

/// Why something could not be read or done. No variant holds a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// No connection, or it broke.
    Unreachable(String),
    Late,
    /// The certificate is not one that is trusted, in words.
    Untrusted(String),
    NotRedfish(String),
    /// There is no account to sign with, in words that say what is missing.
    NoAccount(String),
    /// HTTP 401.
    Account,
    /// HTTP 403.
    Role,
    /// Another refusal, and what the controller says of it.
    Status(u16, Option<String>),
    /// A link or a redirect to another host.
    Elsewhere,
    TooBig,
    TooMany,
    Unreadable(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(why) => write!(f, "nothing answers there: {why}"),
            Self::Late => f.write_str("it did not answer in time"),
            Self::Untrusted(words) | Self::NoAccount(words) => f.write_str(words),
            Self::NotRedfish(why) => write!(f, "it is not a Redfish service: {why}"),
            Self::Account => f.write_str(
                "wrong account: the controller refused the user name or the password (HTTP 401). Some lock an account after \
                 repeated failures",
            ),
            Self::Role => f.write_str(
                "the account is accepted but may not do this (HTTP 403): its role is too narrow",
            ),
            Self::Status(404, _) => f.write_str(
                "the resource is not there (HTTP 404); an iDRAC also answers so when several requests come at once",
            ),
            Self::Status(code, said) => {
                write!(f, "it answered HTTP {code}")?;
                said.iter().try_for_each(|said| write!(f, ": {said}"))
            }
            Self::Elsewhere => f.write_str("it points to another host, which is not followed"),
            Self::TooBig => write!(f, "its answer is longer than {MOST_BYTES} bytes"),
            Self::TooMany => f.write_str("it has more links than are followed"),
            Self::Unreadable(why) => write!(f, "its answer cannot be read: {why}"),
        }
    }
}

impl Failure {
    /// Whether it is about who asks, which asking again the same way only makes worse.
    pub(crate) fn is_refusal(&self) -> bool {
        matches!(
            self,
            Self::Untrusted(_) | Self::NoAccount(_) | Self::Account | Self::Role
        )
    }

    /// As what a source answers, about `machine`.
    pub(crate) fn error(&self, machine: &str) -> ProviderError {
        let words = format!("{machine}: {self}");
        match self {
            _ if self.is_refusal() => ProviderError::refused(&words),
            Self::Unreachable(_) | Self::Late | Self::NotRedfish(_) => unavailable(&words),
            Self::Status(409 | 503, _) => ProviderError::new(Status::GUATIAO_ERR_BUSY, &words),
            _ => ProviderError::new(Status::GUATIAO_ERR_INTERNAL, &words),
        }
    }
}

/// What a request failed by, without the address it was made to.
fn failed(why: reqwest::Error) -> Failure {
    if why.is_timeout() {
        return Failure::Late;
    }
    let why = why.without_url();
    let mut reason: &dyn std::error::Error = &why;
    while let Some(inner) = reason.source() {
        reason = inner;
    }
    Failure::Unreachable(reason.to_string())
}

fn client(settings: &Settings, trust: Trust) -> Result<reqwest::Client, Failure> {
    let config = tls(trust)?
        .client_config(&settings.host)
        .map_err(|why| Failure::Unreachable(why.to_string()))?;
    let limit = settings.limit;
    coqui_syshttp::reqwest::builder()
        .resolver(settings.dialer.resolver().clone())
        .connector(settings.dialer.connector().clone())
        .tls_config(config)
        .configure(move |client| {
            client
                .https_only(true)
                .redirect(redirect::Policy::none())
                .timeout(limit)
        })
        .build()
        .map_err(|why| Failure::Unreachable(why.to_string()))
}

/// The account that signs a request. It has no `Debug`.
#[derive(Clone)]
pub(crate) struct Login {
    pub(crate) user: String,
    pub(crate) password: String,
}

/// One controller whose certificate is settled.
pub(crate) struct Bmc {
    base: Url,
    client: reqwest::Client,
    login: Option<Login>,
    links: usize,
}

/// The answer's body, as far as it may be long.
async fn body(mut response: Response) -> Result<String, Failure> {
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.map_err(failed)? {
        if body.len() + part.len() > MOST_BYTES {
            return Err(Failure::TooBig);
        }
        body.extend_from_slice(&part);
    }
    String::from_utf8(body).map_err(|_| Failure::Unreadable("it is not text".to_owned()))
}

/// Reads JSON into `T`, which takes what it does not know.
fn decode<T: FromValue>(text: &str) -> Result<T, Failure> {
    // The parser's words give a place, never an excerpt.
    let value = json::from_str(text, Alloc::rust(), Presentation::new())
        .map_err(|why| Failure::Unreadable(why.to_string()))?;
    T::from_value(&value).map_err(|_| Failure::Unreadable("it is not an object".to_owned()))
}

impl Bmc {
    pub(crate) fn new(settings: &Settings, trust: Trust) -> Result<Self, Failure> {
        let base = Url::parse(&format!("https://{}/", settings.machine()))
            .map_err(|_| Failure::Unreachable("the host's name is not one".to_owned()))?;
        Ok(Self {
            base,
            client: client(settings, trust)?,
            login: None,
            links: MOST_LINKS,
        })
    }

    /// Signs every request from here on. Before it, requests carry no account.
    pub(crate) fn sign(&mut self, login: Login) {
        self.login = Some(login);
    }

    /// `link` as an address on this controller, and nowhere else.
    fn here(&self, from: &Url, link: &str) -> Result<Url, Failure> {
        let url = from.join(link).map_err(|_| Failure::Elsewhere)?;
        let same = url.scheme() == "https"
            && url.host_str() == self.base.host_str()
            && url.port_or_known_default() == self.base.port_or_known_default()
            && url.username().is_empty()
            && url.password().is_none();
        same.then_some(url).ok_or(Failure::Elsewhere)
    }

    fn spend(&mut self) -> Result<(), Failure> {
        self.links = self.links.checked_sub(1).ok_or(Failure::TooMany)?;
        Ok(())
    }

    /// Makes a request. A `GET` follows redirects that stay on the host; an action follows none.
    async fn request(
        &mut self,
        method: Method,
        link: &str,
        json: Option<String>,
    ) -> Result<Response, Failure> {
        let mut url = self.here(&self.base, link)?;
        for _ in 0..=MOST_REDIRECTS {
            self.spend()?;
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .header(ACCEPT, "application/json");
            if let Some(login) = &self.login {
                request = request.basic_auth(&login.user, Some(&login.password));
            }
            if let Some(json) = &json {
                request = request
                    .header(CONTENT_TYPE, "application/json")
                    .body(json.clone());
            }
            let response = request.send().await.map_err(failed)?;
            let status = response.status();
            if status.is_redirection() {
                let to = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|to| to.to_str().ok());
                let next = self.here(&url, to.ok_or(Failure::Elsewhere)?)?;
                if method == Method::GET {
                    url = next;
                    continue;
                }
            }
            return match status {
                status if status.is_success() => Ok(response),
                StatusCode::UNAUTHORIZED => Err(Failure::Account),
                StatusCode::FORBIDDEN => Err(Failure::Role),
                status => {
                    let said = body(response).await.ok().and_then(|text| said(&text));
                    Err(Failure::Status(status.as_u16(), said))
                }
            };
        }
        Err(Failure::TooMany)
    }

    pub(crate) async fn get<T: FromValue>(&mut self, link: &str) -> Result<T, Failure> {
        let response = self.request(Method::GET, link, None).await?;
        decode(&body(response).await?)
    }

    /// Takes an action; `what` is its body. Answers whether the controller only took it up, to do later.
    pub(crate) async fn post(&mut self, link: &str, what: &impl ToValue) -> Result<bool, Failure> {
        let json = what
            .to_value()
            .ok()
            .and_then(|value| json::to_string(&value, Presentation::new()).ok())
            .ok_or_else(|| Failure::Unreadable("the request cannot be written".to_owned()))?;
        let response = self.request(Method::POST, link, Some(json)).await?;
        Ok(response.status() == StatusCode::ACCEPTED)
    }

    /// The links of a collection, over all its pages, each once; no more than `most`, and whether there were more.
    pub(crate) async fn members(
        &mut self,
        link: &str,
        most: usize,
    ) -> Result<(Vec<String>, bool), Failure> {
        let mut members: Vec<String> = Vec::new();
        let mut page = Some(link.to_owned());
        while let Some(link) = page {
            let collection: Collection = self.get(&link).await?;
            for member in collection
                .members
                .items()
                .filter_map(|member| member.id.link())
            {
                if members.iter().any(|known| known == member) {
                    continue;
                }
                if members.len() == most {
                    return Ok((members, true));
                }
                members.push(member.to_owned());
            }
            page = collection.next.link().map(str::to_owned);
        }
        Ok((members, false))
    }
}

/// What a controller says of its refusal, for a person.
fn said(text: &str) -> Option<String> {
    let error = decode::<Refusal>(text).ok()?.error.0?;
    let words = error
        .extended
        .items()
        .find_map(|each| each.message.words())
        .or_else(|| error.message.words())?;
    clean(&words, MOST_SAID)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmc() -> Bmc {
        let settings = Settings::try_from(crate::tests::config("bmc.example", 443)).unwrap();
        Bmc::new(&settings, Trust::System).unwrap()
    }

    #[tokio::test]
    async fn a_link_stays_on_the_controller() {
        let bmc = bmc();
        let here = |link: &str| bmc.here(&bmc.base, link).map(String::from);
        for link in [
            "/redfish/v1/Systems",
            "https://bmc.example:443/redfish/v1/Systems",
        ] {
            assert_eq!(
                here(link).unwrap(),
                "https://bmc.example/redfish/v1/Systems"
            );
        }
        for link in [
            "https://other.example/redfish/v1",
            "//other.example/redfish/v1",
            "https://bmc.example:8443/redfish/v1",
            "http://bmc.example/redfish/v1",
            "https://root@bmc.example/redfish/v1",
        ] {
            assert_eq!(here(link), Err(Failure::Elsewhere), "{link}");
        }
    }

    #[test]
    fn each_refusal_says_what_it_is() {
        assert!(Failure::Account.to_string().contains("wrong account"));
        assert!(Failure::Role.to_string().contains("role"));
        // An iDRAC answers 404 to several requests at once, so this can mean busy.
        assert!(
            Failure::Status(404, None)
                .to_string()
                .contains("several requests")
        );
        let said =
            said(r#"{"error":{"message":"a","@Message.ExtendedInfo":[{"Message":"No image."}]}}"#);
        assert_eq!(
            Failure::Status(400, said).to_string(),
            "it answered HTTP 400: No image."
        );
    }
}
