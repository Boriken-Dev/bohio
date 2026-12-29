//! The controller's web session: logging in, tokens for a console or for virtual media, and logging out.
//!
//! The controller refuses with 404 when it gets several requests at once, so each one here waits for the one before.

use std::time::Duration;

use coqui_syshttp::stream::Dialer;
use reqwest::header::{COOKIE, HeaderMap, HeaderValue, SET_COOKIE};
use reqwest::{Response, StatusCode, redirect};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::tls::{self, Trust};

const SESSION: &str = "/sysmgmt/2015/bmc/session";
const CONSOLE: &str = "/sysmgmt/2015/server/vconsole";
// The year differs from the others'; with theirs it is not found.
const MEDIA: &str = "/sysmgmt/2018/server/vmedia";
const SESSIONS: &str = "/redfish/v1/SessionService/Sessions";

const XSRF_HEADER: &str = "XSRF-TOKEN";
const COOKIE_NAME: &str = "-http-session-";

/// How long the controller may take for an answer.
const LIMIT: Duration = Duration::from_secs(30);

/// What [`Session::reclaim_oem_sessions`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReclaimReport {
    /// The sessions of every kind that were looked at.
    pub inspected: usize,
    /// Those among them that hold a console or virtual media.
    pub oem_found: usize,
    /// Those that were ended.
    pub deleted: usize,
    /// Those the controller would not end, usually for want of a privilege.
    pub refused: usize,
}

impl ReclaimReport {
    /// Whether anything was ended.
    #[must_use]
    pub fn freed_anything(&self) -> bool {
        self.deleted > 0
    }
}

/// The two tokens that open one console or virtual media, once.
///
/// Each is 24 digits, three for each of its eight bytes. The digits are what is sent.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenPair {
    /// The first, which goes into the address of the WebSocket.
    pub vcsid: String,
    /// The second, which the controller asks for once it is open.
    pub vcsid2: String,
    /// The port of the WebSocket.
    pub kvmport: u16,
}

impl std::fmt::Debug for TokenPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenPair")
            .field("vcsid", &format_args!("<{} bytes>", self.vcsid.len()))
            .field("vcsid2", &format_args!("<{} bytes>", self.vcsid2.len()))
            .field("kvmport", &self.kvmport)
            .finish()
    }
}

/// The bytes a token stands for.
///
/// # Errors
///
/// [`Error::Parse`] where the digits are not in threes, each from 000 to 255.
pub fn decode_token(token: &str) -> Result<Vec<u8>> {
    let wrong = || Error::Parse("a token is not made of numbers from 000 to 255".into());
    if token.is_empty()
        || !token.len().is_multiple_of(3)
        || !token.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(wrong());
    }
    token
        .as_bytes()
        .chunks(3)
        .map(|digits| {
            let value = digits
                .iter()
                .fold(0, |value, digit| value * 10 + u16::from(digit - b'0'));
            u8::try_from(value).map_err(|_| wrong())
        })
        .collect()
}

/// The tokens in the address of the page the controller would open, where they have these names.
fn tokens_from_location(location: &str, first: &str, second: &str) -> Result<TokenPair> {
    let (_, query) = location
        .split_once('?')
        .ok_or_else(|| Error::Parse("the page's address has no tokens".into()))?;
    let value = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(each, _)| *each == name)
            .map(|(_, value)| value)
    };
    let token = |name: &str| {
        let token =
            value(name).ok_or_else(|| Error::Parse(format!("the page's address has no {name}")))?;
        decode_token(token)?;
        Ok::<_, Error>(token.to_owned())
    };
    Ok(TokenPair {
        vcsid: token(first)?,
        vcsid2: token(second)?,
        kvmport: value("kvmport")
            .and_then(|port| port.parse().ok())
            .unwrap_or(443),
    })
}

/// For the web pages of `host`, by the same way as `dialer`.
fn client(host: &str, dialer: &Dialer, trust: &Trust) -> Result<reqwest::Client> {
    let config = tls::config(trust)?;
    let config = config
        .client_config(host)
        .map_err(coqui_syshttp::Error::from)?;
    let client = coqui_syshttp::reqwest::builder()
        .resolver(dialer.resolver().clone())
        .connector(dialer.connector().clone())
        .tls_config(config)
        .configure(|client| {
            client
                .pool_max_idle_per_host(1)
                .timeout(LIMIT)
                .https_only(true)
                // The name and the password are in headers of their own, which would go along to anywhere.
                .redirect(redirect::Policy::none())
        })
        .build()?;
    Ok(client)
}

/// A session with the controller's web pages, which consoles and virtual media are opened from.
///
/// The controller has room for a few. [`Session::logout`] ends one; otherwise it ends itself after some minutes.
pub struct Session {
    client: reqwest::Client,
    host: String,
    port: u16,
    dialer: Dialer,
    trust: Trust,
    cookie: String,
    xsrf: String,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("host", &format_args!("<{} bytes>", self.host.len()))
            .field("port", &self.port)
            .field("cookie", &format_args!("<{} bytes>", self.cookie.len()))
            .field("xsrf", &format_args!("<{} bytes>", self.xsrf.len()))
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Logs in at `host`, usually on port 443.
    ///
    /// # Errors
    ///
    /// [`Error::Auth`] for a wrong name or password, [`Error::SessionsExhausted`] where there is no room, and otherwise why
    /// the controller could not be asked, a certificate that is not trusted among it.
    pub async fn login(
        host: &str,
        port: u16,
        user: &str,
        password: &str,
        trust: &Trust,
    ) -> Result<Self> {
        let dialer = tls::dialer();
        let client = client(host, &dialer, trust)?;
        // It wants them in quotation marks.
        let header = |what: &str, value: &str| {
            let mut header = HeaderValue::from_str(&format!("\"{value}\"")).map_err(|_| {
                Error::Auth(format!("the {what} has characters that cannot be sent"))
            })?;
            header.set_sensitive(true);
            Ok::<_, Error>(header)
        };
        let answer = client
            .post(address(host, port, SESSION))
            .header("user", header("name", user)?)
            .header("password", header("password", password)?)
            .send()
            .await?;
        match answer.status() {
            StatusCode::CREATED => {}
            status @ (StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS) => {
                return Err(Error::SessionsExhausted(format!("it answered {status}")));
            }
            // What else it says may repeat what was sent.
            status => return Err(Error::Auth(format!("it answered {status}"))),
        }
        let headers = answer.headers().clone();
        let result = json(answer).await?["authResult"].as_i64();
        if result != Some(0) {
            let result = result.map_or_else(|| "none".to_owned(), |result| result.to_string());
            return Err(Error::Auth(format!("the result was {result}")));
        }
        let xsrf = headers
            .get(XSRF_HEADER)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| Error::Parse("the login gave no XSRF token".into()))?;
        let cookie = session_cookie(&headers)
            .ok_or_else(|| Error::Parse("the login gave no cookie".into()))?;
        Ok(Self {
            client,
            host: host.to_owned(),
            port,
            dialer,
            trust: trust.clone(),
            cookie,
            xsrf: xsrf.to_owned(),
        })
    }

    /// The controller's name.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The port of its web pages.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// What the controller is trusted for.
    #[must_use]
    pub fn trust(&self) -> &Trust {
        &self.trust
    }

    /// The way to the controller.
    pub(crate) fn dialer(&self) -> &Dialer {
        &self.dialer
    }

    /// The session's cookie, as it is sent. It is as good as the password while the session lasts.
    #[must_use]
    pub fn cookie(&self) -> &str {
        &self.cookie
    }

    /// Asks for the tokens of one console.
    ///
    /// # Errors
    ///
    /// Why there are none, [`Error::Http`] where the account may not have one.
    pub async fn mint_console_tokens(&self) -> Result<TokenPair> {
        self.mint(CONSOLE, "VCSID", "VCSID2").await
    }

    /// Asks for the tokens of virtual media. They do not open a console, nor a console's virtual media.
    ///
    /// # Errors
    ///
    /// As [`Session::mint_console_tokens`].
    pub async fn mint_vmedia_tokens(&self) -> Result<TokenPair> {
        self.mint(MEDIA, "VMSID", "VMSID2").await
    }

    async fn mint(&self, path: &str, first: &str, second: &str) -> Result<TokenPair> {
        let answer = self
            .client
            .get(address(&self.host, self.port, path))
            .header(COOKIE, &self.cookie)
            .header(XSRF_HEADER, &self.xsrf)
            .send()
            .await?;
        if answer.status() != StatusCode::OK {
            return Err(Error::Http(format!(
                "it answered {} at {path}",
                answer.status()
            )));
        }
        let page = json(answer).await?;
        let location = page["Location"]
            .as_str()
            .ok_or_else(|| Error::Parse("no page was named for the tokens".into()))?;
        tokens_from_location(location, first, second)
    }

    /// Ends every console and all virtual media of the controller, **also those that somebody is using**.
    ///
    /// One whose client vanished without a goodbye stays taken for good, unless the controller is set up otherwise, and
    /// cannot be told from one in use. The web session does not count for this, so the name and the password are asked for
    /// again. Sessions with the web pages go on.
    ///
    /// # Errors
    ///
    /// Why the sessions could not be listed. One that cannot be ended is counted in the report.
    pub async fn reclaim_oem_sessions(&self, user: &str, password: &str) -> Result<ReclaimReport> {
        let ask = |method, path: &str| {
            self.client
                .request(method, address(&self.host, self.port, path))
                .basic_auth(user, Some(password))
                .send()
        };
        let answer = ask(reqwest::Method::GET, SESSIONS).await?;
        if answer.status() != StatusCode::OK {
            return Err(Error::Http(format!(
                "it answered {} when asked for its sessions",
                answer.status()
            )));
        }
        let list = json(answer).await?;
        let paths = list["Members"].as_array().into_iter().flatten();
        let mut report = ReclaimReport::default();
        for path in paths.filter_map(|member| member["@odata.id"].as_str()) {
            // Anything else could name another host, which would then get the password.
            if !path.starts_with(SESSIONS) {
                continue;
            }
            report.inspected += 1;
            let answer = ask(reqwest::Method::GET, path).await?;
            if answer.status() != StatusCode::OK {
                continue;
            }
            if json(answer)
                .await
                .is_ok_and(|session| session["SessionType"] == "OEM")
            {
                report.oem_found += 1;
                if ask(reqwest::Method::DELETE, path)
                    .await?
                    .status()
                    .is_success()
                {
                    report.deleted += 1;
                } else {
                    report.refused += 1;
                }
            }
        }
        Ok(report)
    }

    /// Ends the session. Consoles opened from it end too.
    ///
    /// # Errors
    ///
    /// Why the controller could not be told.
    pub async fn logout(self) -> Result<()> {
        let answer = self
            .client
            .delete(address(&self.host, self.port, SESSION))
            .header(COOKIE, &self.cookie)
            .header(XSRF_HEADER, &self.xsrf)
            .send()
            .await?;
        if !answer.status().is_success() {
            return Err(Error::Http(format!(
                "it answered {} to the logout",
                answer.status()
            )));
        }
        Ok(())
    }
}

fn address(host: &str, port: u16, path: &str) -> String {
    if host.contains(':') {
        format!("https://[{host}]:{port}{path}")
    } else {
        format!("https://{host}:{port}{path}")
    }
}

async fn json(answer: Response) -> Result<Value> {
    let body = answer.bytes().await?;
    serde_json::from_slice(&body).map_err(|why| Error::Parse(format!("it is not JSON: {why}")))
}

/// The session's cookie, without what is said about it.
fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        // It writes several cookies into one line.
        .flat_map(|line| line.split(','))
        .find(|cookie| cookie.contains(COOKIE_NAME))
        .and_then(|cookie| cookie.split(';').next())
        .map(|cookie| cookie.trim().to_owned())
        .filter(|cookie| !cookie.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSOLE_PAGE: &str = "https://idrac.example/restgui/vconsole/index.html?ip=idrac.example&kvmport=5443&title=idrac&VCSID=141100108170087134083000&VCSID2=186185067163102139123171";

    #[test]
    fn the_tokens_are_read_from_the_address_of_the_page() {
        let pair = tokens_from_location(CONSOLE_PAGE, "VCSID", "VCSID2").unwrap();
        assert_eq!(pair.vcsid, "141100108170087134083000");
        assert_eq!(pair.vcsid2, "186185067163102139123171");
        assert_eq!(pair.kvmport, 5443);
        assert_eq!(
            decode_token(&pair.vcsid).unwrap(),
            [0x8d, 0x64, 0x6c, 0xaa, 0x57, 0x86, 0x53, 0x00]
        );
        let shown = format!("{pair:?}");
        assert!(
            !shown.contains(&pair.vcsid) && !shown.contains(&pair.vcsid2),
            "{shown}"
        );

        let media = "https://idrac.example/restgui/vmedia/index.html?VMSID=248245111085027161249077&VMSID2=167195054186094045087181";
        let pair = tokens_from_location(media, "VMSID", "VMSID2").unwrap();
        assert_eq!(pair.vcsid2, "167195054186094045087181");
        assert_eq!(pair.kvmport, 443);
    }

    #[test]
    fn what_is_no_token_is_refused_and_not_repeated() {
        for wrong in [
            "",
            "12",
            "256100108170087134083000",
            "abc100108170087134083000",
        ] {
            let why = decode_token(wrong).unwrap_err().to_string();
            assert!(wrong.is_empty() || !why.contains(wrong), "{why}");
        }
        for page in [
            "https://idrac.example/restgui/",
            "https://idrac.example/?VCSID=141100108170087134083000",
            "https://idrac.example/?VCSID=141100108170087134083000&VCSID2=1",
        ] {
            let read = tokens_from_location(page, "VCSID", "VCSID2");
            assert!(matches!(read, Err(Error::Parse(_))), "{page}");
        }
    }

    #[test]
    fn the_cookie_is_taken_from_a_line_with_several() {
        let mut headers = HeaderMap::new();
        assert_eq!(session_cookie(&headers), None);
        let line = "other=1; path=/,-http-session-=9bdfc836; path=/; SameSite=Strict; secure";
        headers.append(SET_COOKIE, HeaderValue::from_static(line));
        assert_eq!(session_cookie(&headers).unwrap(), "-http-session-=9bdfc836");
    }

    #[tokio::test]
    async fn a_session_shows_neither_its_secrets_nor_where_it_is() {
        let dialer = tls::dialer();
        let session = Session {
            client: client("idrac.internal.example", &dialer, &Trust::System).unwrap(),
            dialer,
            host: "idrac.internal.example".to_owned(),
            port: 443,
            trust: Trust::System,
            cookie: "-http-session-=9bdfc836deadbeef".to_owned(),
            xsrf: "0ce29abe2f6688acf1c2dd000df12d9f".to_owned(),
        };
        let shown = format!("{session:?}");
        for secret in ["9bdfc836", "0ce29abe", "internal"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn authorities_that_are_none_are_refused() {
        let trust = Trust::Roots(vec![b"not a certificate".to_vec().into()]);
        assert!(matches!(tls::config(&trust), Err(Error::Tls(_))));
    }

    #[test]
    fn an_address_with_colons_is_put_in_brackets() {
        assert_eq!(
            address("2001:db8::1", 443, "/a"),
            "https://[2001:db8::1]:443/a"
        );
    }
}
