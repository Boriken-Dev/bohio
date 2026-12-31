//! The default host's HTTP exchange: the system's proxy and certificate verifier, through coqui-syshttp's blocking
//! `ureq` agent. No async runtime is started.

use core::time::Duration;
use std::time::Instant;

use coqui_syshttp::tls::Problem;
use guacara_api::error::{bad_value, internal, timed_out, too_large, unreachable};
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{Value, Wipe};
use guacara_api::{Answer, Fetch, Fetched, Header};
use ureq::http::{self, HeaderMap, Method, Uri};
use ureq::{Agent, AsSendBody};

/// The longest an exchange takes when the request names no limit.
const TIMEOUT: Duration = Duration::from_secs(60);
/// The most bytes an answer's body holds when the request names no limit.
const MAX_RESPONSE: u64 = 64 * 1024 * 1024;
/// The most redirects within one origin that are followed.
const REDIRECTS: usize = 5;

/// [`fetch_through`] the system's proxy and certificate verifier.
pub(crate) fn fetch(fetch: Fetch) -> Result<Value, ProviderError> {
    let agent = coqui_syshttp::ureq::AgentBuilder::new()
        .build()
        .map_err(|_| unreachable("the system's proxy or certificate settings could not be read"))?;
    fetch_through(&agent, fetch)
}

/// Makes the exchange `fetch` describes through `agent`, for a [`Host`](guacara_api::Host) whose program has its own proxy,
/// certificates or resolver: the agent's are used, its limits of time and redirects are not. An `http` address is sent only when
/// the request allows it; a redirect is followed only within the origin it came from, and any other comes back as the answer.
///
/// # Errors
///
/// The fault the kind has for it, in words that quote nothing the server sent.
pub fn fetch_through(agent: &Agent, fetch: Fetch) -> Result<Value, ProviderError> {
    let timeout = fetch.timeout_ms.map_or(TIMEOUT, Duration::from_millis);
    let limit = fetch.max_response_bytes.unwrap_or(MAX_RESPONSE);
    let mut method = Method::from_bytes(fetch.method.as_bytes())
        .map_err(|_| bad_value("the method is not an HTTP method"))?;
    let mut url: Uri = fetch
        .url
        .parse()
        .map_err(|_| bad_value("the url is not an address"))?;
    allowed(&url, fetch.allow_http)?;
    let mut body = fetch.body.as_ref().map(|body| body.expose().as_ref());
    let started = Instant::now();
    for _ in 0..=REDIRECTS {
        let left = timeout
            .checked_sub(started.elapsed())
            .ok_or_else(|| timed_out("the server did not answer in time"))?;
        let mut response = match body {
            Some(bytes) => exchange(agent, &method, &url, &fetch.headers, bytes, left)?,
            None => exchange(agent, &method, &url, &fetch.headers, (), left)?,
        };
        let status = response.status().as_u16();
        if let Some(next) = redirect(status, &url, response.headers()) {
            // 303, and 301 or 302 after anything but GET or HEAD, go on as a GET without the body, as browsers do.
            if status == 303 || (matches!(status, 301 | 302) && method != Method::HEAD) {
                method = Method::GET;
                body = None;
            }
            url = next;
            continue;
        }
        let mut bytes = response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(fault)?;
        let mut fetched = Fetched::new(status, &bytes);
        bytes.wipe();
        fetched.headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                Header::new(name.as_str(), String::from_utf8_lossy(value.as_bytes()))
            })
            .collect();
        return fetched.to_answer();
    }
    Err(internal(
        "the server redirected more times than are followed",
    ))
}

/// One request, without following any redirect.
fn exchange<B: AsSendBody>(
    agent: &Agent,
    method: &Method,
    url: &Uri,
    headers: &[Header],
    body: B,
    left: Duration,
) -> Result<http::Response<ureq::Body>, ProviderError> {
    let mut builder = http::Request::builder()
        .method(method.clone())
        .uri(url.clone());
    for header in headers {
        builder = builder.header(header.name.as_str(), header.value.expose().as_str());
    }
    let request = builder
        .body(body)
        .map_err(|_| bad_value("a header's name or value is not one HTTP allows"))?;
    let request = agent
        .configure_request(request)
        .timeout_global(Some(left))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    agent.run(request).map_err(fault)
}

/// `https`, or `http` when the request allows it; this host agrees whenever the provider's settings do.
fn allowed(url: &Uri, allow_http: bool) -> Result<(), ProviderError> {
    match url.scheme_str() {
        Some("https") => Ok(()),
        Some("http") if allow_http => Ok(()),
        Some("http") => Err(bad_value(
            "the url is http and the provider's settings do not allow it",
        )),
        _ => Err(bad_value("the url is neither https nor http")),
    }
    .and_then(|()| {
        url.host()
            .map(|_| ())
            .ok_or_else(|| bad_value("the url names no host"))
    })
}

/// Where a redirect within the same origin leads, or `None` for an answer that is no such redirect.
fn redirect(status: u16, from: &Uri, headers: &HeaderMap) -> Option<Uri> {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = headers.get(http::header::LOCATION)?.to_str().ok()?;
    let next: Uri = if location.starts_with('/') && !location.starts_with("//") {
        let mut parts = from.clone().into_parts();
        parts.path_and_query = Some(location.parse().ok()?);
        Uri::from_parts(parts).ok()?
    } else {
        location.parse().ok()?
    };
    let origin = |uri: &Uri| {
        (
            uri.scheme_str().map(str::to_ascii_lowercase),
            uri.host().map(str::to_ascii_lowercase),
            uri.port_u16(),
        )
    };
    (origin(&next) == origin(from)).then_some(next)
}

/// A failed exchange as one of the faults the kind tells apart; nothing the server sent is quoted.
fn fault(error: ureq::Error) -> ProviderError {
    match error {
        ureq::Error::Timeout(_) => timed_out("the server did not answer in time"),
        ureq::Error::BodyExceedsLimit(_) => too_large("the server's answer passed the size limit"),
        ureq::Error::HostNotFound => unreachable("the server's name was not found"),
        ureq::Error::Io(ref io) if refused_certificate(io).is_some() => {
            unreachable(refused_certificate(io).unwrap_or_default())
        }
        ureq::Error::ConnectProxyFailed(_) | ureq::Error::InvalidProxyUrl => {
            unreachable("the proxy refused, or could not be reached")
        }
        ureq::Error::ConnectionFailed | ureq::Error::Io(_) => {
            unreachable("the server could not be reached")
        }
        ureq::Error::Tls(_) | ureq::Error::TlsRequired => {
            unreachable("a secure connection to the server could not be made")
        }
        _ => internal("the exchange with the server failed"),
    }
}

/// What this computer has against the server's certificate, when that is why there is no connection.
fn refused_certificate(error: &std::io::Error) -> Option<&'static str> {
    let error = error.get_ref()?.downcast_ref::<rustls::Error>()?;
    if !matches!(error, rustls::Error::InvalidCertificate(_)) {
        return None;
    }
    Some(match Problem::from(error) {
        Problem::UnknownIssuer => {
            "no authority this computer trusts vouches for the server's certificate"
        }
        Problem::Expired => "the server's certificate has expired",
        Problem::NotValidYet => "the server's certificate is not valid yet",
        Problem::WrongName => "the server's certificate was issued to another name",
        Problem::Revoked => "the server's certificate was revoked",
        // The verifier's own words are not repeated: they may quote the certificate.
        _ => "the server's certificate is not trusted by this computer",
    })
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;

    use super::*;

    #[test]
    fn a_refused_certificate_is_not_told_as_a_server_that_is_not_there() {
        let made = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).expect("made");
        let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der())
            .expect("a key");
        // Deprecated for want of post-quantum algorithms, which a handshake that is to fail does not need.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(vec![made.cert.der().clone()], key)
            .expect("a server's side");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("a caller");
            let mut session = rustls::ServerConnection::new(Arc::new(tls)).expect("a session");
            // The caller ends it at the certificate.
            while session.is_handshaking() && session.complete_io(&mut socket).is_ok() {}
        });
        let asked = Fetch::new("GET", format!("https://127.0.0.1:{port}/"));
        let error = fetch(asked).expect_err("refused");
        server.join().expect("the server ends");
        assert!(guacara_api::error::is_unreachable(&error), "{error}");
        assert!(error.to_string().contains("certificate"), "{error}");

        let nobody = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = nobody.local_addr().expect("an address").port();
        drop(nobody);
        let asked = Fetch::new("GET", format!("https://127.0.0.1:{port}/"));
        let error = fetch(asked).expect_err("nobody there");
        assert!(guacara_api::error::is_unreachable(&error), "{error}");
        assert!(!error.to_string().contains("certificate"), "{error}");
    }

    /// The agent has a proxy of its own, follows redirects and takes a status for a fault; the exchange goes through that proxy and
    /// answers what came.
    #[test]
    fn a_programs_own_agent_carries_the_exchange_and_the_rules_stay() {
        use std::io::{Read, Write};

        let proxy = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = proxy.local_addr().expect("an address");
        let server = std::thread::spawn(move || {
            let (mut socket, _) = proxy.accept().expect("a caller");
            let mut asked = Vec::new();
            let mut byte = [0];
            while !asked.ends_with(b"\r\n\r\n") && socket.read(&mut byte).is_ok_and(|n| n > 0) {
                asked.push(byte[0]);
            }
            // A tunnel is agreed to first, where the agent asks its proxy for one.
            if asked.starts_with(b"CONNECT ") {
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
                    .expect("agreed");
                let mut within = Vec::new();
                while !within.ends_with(b"\r\n\r\n") && socket.read(&mut byte).is_ok_and(|n| n > 0)
                {
                    within.push(byte[0]);
                }
            }
            socket
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: http://elsewhere.example/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .expect("answered");
            String::from_utf8_lossy(&asked).into_owned()
        });
        let config = Agent::config_builder()
            .proxy(Some(
                ureq::Proxy::new(&format!("http://{at}")).expect("a proxy"),
            ))
            .build();
        let mut asked = Fetch::new("GET", "http://vault.example/x");
        asked.allow_http = true;
        let answer = fetch_through(&Agent::new_with_config(config), asked).expect("an answer");
        let answer = Fetched::from_answer(&answer).expect("a Fetched");
        assert_eq!(answer.status, 302);
        let seen = server.join().expect("the proxy ends");
        assert!(seen.contains("vault.example"), "{seen}");
    }

    fn uri(text: &str) -> Uri {
        text.parse().expect("an address")
    }

    #[test]
    fn https_passes_and_http_only_when_allowed() {
        assert!(allowed(&uri("https://vault.example/x"), false).is_ok());
        assert!(allowed(&uri("http://vault.example/x"), false).is_err());
        assert!(allowed(&uri("http://vault.example/x"), true).is_ok());
        assert!(allowed(&uri("ftp://vault.example/x"), true).is_err());
    }

    #[test]
    fn a_redirect_is_followed_only_within_its_origin() {
        let from = uri("https://vault.example/identity/connect/token");
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::LOCATION,
            "/identity/x".parse().expect("value"),
        );
        assert_eq!(
            redirect(307, &from, &headers),
            Some(uri("https://vault.example/identity/x"))
        );
        assert_eq!(redirect(200, &from, &headers), None);
        for elsewhere in [
            "https://evil.example/identity/x",
            "http://vault.example/identity/x",
            "https://vault.example:8443/identity/x",
            "//evil.example/x",
        ] {
            headers.insert(http::header::LOCATION, elsewhere.parse().expect("value"));
            assert_eq!(redirect(302, &from, &headers), None, "{elsewhere}");
        }
    }

    #[test]
    fn http_is_refused_before_anything_is_sent() {
        let error = fetch(Fetch::new("GET", "http://vault.example/api/sync")).expect_err("refused");
        assert!(error.is_bad_value());
    }
}
