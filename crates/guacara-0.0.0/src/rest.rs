//! The vaults over HTTP, for a program that has neither this library nor the link: a script, or `curl`.
//!
//! Every request carries a key ([`new_key`]) in `Authorization: Bearer`, and what that key may do is what the settings give the
//! program with its id ([`ProgramSettings::by_key`](crate::ProgramSettings::by_key)): the same grants, rules and questions as
//! over the link, decided by the same code. HTTP is not encrypted: on an address other machines reach, whoever is on the way
//! reads the keys and the values, unless something in front of it encrypts. Which names it answers to and which web pages may
//! ask is [`Reach`].
//!
//! | Request | Answer |
//! | --- | --- |
//! | `GET /v1/vaults` | [`Vaulted`](guacara_api::Vaulted) |
//! | `GET /v1/items?query=&host=&under=&deep=&after=&limit=` | [`Listed`](guacara_api::Listed) |
//! | `POST /v1/items`, a [`Writing`] | [`Written`](guacara_api::Written) |
//! | `GET /v1/items/ID` | [`Looked`](guacara_api::Looked), without a value |
//! | `PATCH /v1/items/ID`, a [`Writing`] | [`Written`](guacara_api::Written) |
//! | `DELETE /v1/items/ID?expect=` | [`Written`](guacara_api::Written) |
//! | `GET /v1/items/ID/fields?name=&unless_revision=` | [`Read`](guacara_api::Read), with the values |
//!
//! | `POST /mcp` | the Model Context Protocol, for an agent: a message, and its answer |
//!
//! `ID` is the whole id a listing gives, with its `/` written `%2F`. Bodies are JSON, and every one has an `outcome`; the
//! status says the same more coarsely.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io;
use std::net::TcpListener;

use axum::body::Bytes;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use coqui_access_kit::secret;
use guacara_api::guatiao::{Alloc, FromValue, Map, Secret, ToValue, TryAsRef, Value};
use guacara_api::{Caller, Listing, Looking, Outcome, Place, Reading, Removing, Vaulting, Writing};
use guacara_link::{Asking, PeerId, Protocol, Serving};
use guatiao_serde::Presentation;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::mcp::granted::Granted;
use crate::mcp::{self, Session};
use crate::{AgentSettings, Error, ProgramSettings, ServeSettings, Settings};

/// What every key begins with, so that a scanner of files and logs knows one.
pub const KEY_PREFIX: &str = "guacara_";

/// Part of what an id is made from: the id of a program on the link is the digest of its public key, which anybody may know,
/// and so must never be the digest of a key presented here.
const DOMAIN: &str = "guacara-rest-key/1";

/// The most requests answered at once; each may wait for a person.
const AT_ONCE: usize = 32;

/// The most one client may have waiting.
const OF_ONE: usize = 4;

/// Makes a key, and the id to keep for it in [`ProgramSettings::id`](crate::ProgramSettings::id). The key is kept nowhere: whoever is to use it has to
/// be given it now.
///
/// # Errors
///
/// [`Error::Serve`] when the system gives no random bytes.
pub fn new_key() -> Result<(Secret<String>, PeerId), Error> {
    let failed = |why: String| Error::Serve { why };
    let key = Zeroizing::new(secret::generate(KEY_PREFIX).map_err(failed)?);
    let id = id_of(&key).ok_or_else(|| failed("the key made is not one".to_owned()))?;
    Ok((Secret::new(key.as_str().to_owned()), id))
}

/// The id of a key, if it has the form of one.
fn id_of(key: &str) -> Option<PeerId> {
    let random = key.strip_prefix(KEY_PREFIX)?;
    (random.len() == secret::SECRET_CHARS).then_some(())?;
    format!("sha256:{}", secret::hash(key, Some(DOMAIN)))
        .parse()
        .ok()
}

struct Door {
    reach: Reach,
    serving: Arc<dyn Serving>,
    runs: Runs,
    stop: Arc<AtomicBool>,
    all: Arc<Semaphore>,
    busy: std::sync::Mutex<alloc::collections::BTreeMap<PeerId, Arc<Semaphore>>>,
}

/// What is answered besides a program that names this computer or an address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Reach {
    /// The names it is asked by, without a port: those of this machine, or of what forwards to it. `*` for any. `localhost`
    /// and an address always are: a page that has its own name point here cannot name those.
    pub hosts: Vec<String>,
    /// The web pages that may ask, as the browser names where they are from, such as `https://tools.example.org`. `*` for any.
    pub origins: Vec<String>,
}

impl Reach {
    /// What the settings say.
    #[must_use]
    pub fn of(settings: &ServeSettings) -> Self {
        Self {
            hosts: settings.http_hosts.clone(),
            origins: settings.http_origins.clone(),
        }
    }

    /// Whether `host`, as a request names it, is a name this is asked by.
    fn is_ours(&self, host: &str) -> bool {
        let name = match host.strip_prefix('[') {
            Some(rest) => rest.split(']').next().unwrap_or_default(),
            None => host.split(':').next().unwrap_or_default(),
        };
        name.eq_ignore_ascii_case("localhost")
            || name.parse::<core::net::IpAddr>().is_ok()
            || is_listed(&self.hosts, name)
    }

    /// Why a request is not answered, if it is not.
    fn refuses(&self, request: &Request) -> Option<&'static str> {
        let headers = request.headers();
        let mut hosts = headers.get_all(header::HOST).iter();
        let named = hosts.next().and_then(|host| host.to_str().ok());
        let target = request.uri().authority().map(|target| target.as_str());
        if !named.is_some_and(|host| self.is_ours(host))
            || hosts.next().is_some()
            || !target.is_none_or(|host| self.is_ours(host))
        {
            return Some("the request names a host that serve.http_hosts does not");
        }
        let allowed = match headers.get(header::ORIGIN) {
            Some(origin) => origin
                .to_str()
                .is_ok_and(|origin| is_listed(&self.origins, origin)),
            None => !headers.contains_key("sec-fetch-site") || !self.origins.is_empty(),
        };
        (!allowed).then_some("the request is from a web page that serve.http_origins does not name")
    }
}

fn is_listed(list: &[String], name: &str) -> bool {
    list.iter()
        .any(|held| held == "*" || held.eq_ignore_ascii_case(name))
}

/// What a client may run with the values it may read, if it may run anything; asked at each request.
pub type Runs = Box<dyn Fn(&PeerId) -> Option<AgentSettings> + Send + Sync>;

/// What `settings` let the client `id` run: nothing without [`ProgramSettings::runs_programs`].
#[must_use]
pub fn may_run(settings: &Settings, id: &PeerId) -> Option<AgentSettings> {
    let is_it = |held: &ProgramSettings| held.id.parse::<PeerId>().is_ok_and(|held| held == *id);
    settings
        .programs
        .values()
        .any(|held| held.by_key && held.runs_programs && is_it(held))
        .then(|| settings.agents.clone())
}

/// Answers the clients that [`Serving::admits`] on `listener`, at whatever address it is, until `stop` is raised. Blocks. `runs` says what each
/// may run, as [`may_run`] does.
///
/// # Errors
///
/// [`Error::Serve`] when serving cannot begin or go on.
pub fn serve(
    listener: TcpListener,
    serving: Arc<dyn Serving>,
    reach: Reach,
    runs: Runs,
    stop: &Arc<AtomicBool>,
) -> Result<(), Error> {
    let failed = |error: io::Error| Error::Serve {
        why: format!("HTTP cannot be served: {}", error.kind()),
    };
    listener.set_nonblocking(true).map_err(failed)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(AT_ONCE)
        .thread_name("guacara-rest")
        .enable_all()
        .build()
        .map_err(failed)?;
    let door = Arc::new(Door {
        reach,
        serving,
        runs,
        stop: Arc::clone(stop),
        all: Arc::new(Semaphore::new(AT_ONCE)),
        busy: std::sync::Mutex::default(),
    });
    let app = routes(door);
    let raised = Arc::clone(stop);
    let served = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let ends = async move {
            while !raised.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        // Not a graceful end: a connection left open would hold it up.
        tokio::select! {
            served = async { axum::serve(listener, app).await } => served,
            () = ends => Ok(()),
        }
    });
    runtime.shutdown_timeout(Duration::from_secs(1));
    served.map_err(failed)
}

fn routes(door: Arc<Door>) -> Router {
    Router::new()
        .route("/mcp", post(agent))
        .route("/v1/vaults", get(vaults))
        .route("/v1/items", get(list).post(add))
        .route("/v1/items/{item}", get(look).patch(change).delete(remove))
        .route("/v1/items/{item}/fields", get(read))
        .fallback(async || {
            refusal(
                StatusCode::NOT_FOUND,
                &Outcome::Missing,
                "there is no such address",
            )
        })
        .method_not_allowed_fallback(async || {
            let why = "that address does not take this method";
            refusal(StatusCode::METHOD_NOT_ALLOWED, &Outcome::Refused, why)
        })
        .layer(middleware::from_fn_with_state(Arc::clone(&door), enter))
        .with_state(door)
}

/// The client whose key `headers` hold.
fn client(headers: &HeaderMap) -> Option<PeerId> {
    let mut given = headers.get_all(header::AUTHORIZATION).iter();
    let (one, None) = (given.next()?, given.next()) else {
        return None;
    };
    let (scheme, key) = one.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(())?;
    id_of(key.trim())
}

/// Lets a request in: from where [`Reach`] says, with the key of a client that is known.
async fn enter(State(door): State<Arc<Door>>, mut request: Request, next: Next) -> Response {
    let refused = door.reach.refuses(&request);
    let origin = request.headers().get(header::ORIGIN).cloned();
    let asks_first = request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut response = match refused {
        Some(why) => refusal(StatusCode::FORBIDDEN, &Outcome::Refused, why),
        // A browser asks this before it sends the key; nothing is told but that the page may go on.
        None if asks_first && origin.is_some() => StatusCode::NO_CONTENT.into_response(),
        None => match client(request.headers()).filter(|id| door.serving.admits(id)) {
            Some(id) => {
                request.headers_mut().remove(header::AUTHORIZATION);
                request.extensions_mut().insert(id);
                next.run(request).await
            }
            None => {
                let why = "the request has no key that is known here";
                let mut response = refusal(StatusCode::UNAUTHORIZED, &Outcome::Refused, why);
                let bearer = HeaderValue::from_static("Bearer");
                response
                    .headers_mut()
                    .insert(header::WWW_AUTHENTICATE, bearer);
                response
            }
        },
    };
    let mut says = |name, value| response.headers_mut().insert(name, value);
    says(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    says(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Some(origin) = origin.filter(|_| refused.is_none()) {
        says(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        says(header::VARY, HeaderValue::from_static("Origin"));
        says(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PATCH, DELETE"),
        );
        says(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("authorization, content-type, mcp-protocol-version"),
        );
    }
    response
}

/// What is answered when nothing was asked of a vault.
#[derive(ToValue)]
#[map(crate = ::guacara_api::guatiao)]
struct Refusal {
    outcome: Outcome,
    why: String,
}

fn refusal(status: StatusCode, outcome: &Outcome, why: &str) -> Response {
    let refusal = Refusal {
        outcome: outcome.clone(),
        why: why.to_owned(),
    };
    match refusal.to_value() {
        Ok(value) => json(status, &value),
        Err(_) => status.into_response(),
    }
}

fn wrong(why: &str) -> Response {
    refusal(StatusCode::BAD_REQUEST, &Outcome::Refused, why)
}

fn json(status: StatusCode, value: &Value) -> Response {
    let Ok(text) = guatiao_serde::text::json::to_text(value, Presentation::new(), Alloc::wiping())
    else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let body = Bytes::from_owner(Zeroizing::new(text.as_bytes().to_vec()));
    let kind = HeaderValue::from_static("application/json");
    (status, [(header::CONTENT_TYPE, kind)], body).into_response()
}

fn status_of(answer: &Value) -> StatusCode {
    let outcome = TryAsRef::<Map>::try_as_ref(answer).and_then(|answer| answer.get("outcome"));
    match outcome.map(Outcome::from_value) {
        Some(Ok(Outcome::Done)) => StatusCode::OK,
        Some(Ok(Outcome::Missing)) => StatusCode::NOT_FOUND,
        Some(Ok(Outcome::Refused | Outcome::Sealed)) => StatusCode::FORBIDDEN,
        Some(Ok(Outcome::Locked)) => StatusCode::LOCKED,
        Some(Ok(Outcome::Conflict | Outcome::Ambiguous)) => StatusCode::CONFLICT,
        Some(Ok(Outcome::NeedsInput)) => StatusCode::UNPROCESSABLE_ENTITY,
        Some(Ok(Outcome::Waiting)) => StatusCode::ACCEPTED,
        Some(Ok(Outcome::Unsupported)) => StatusCode::NOT_IMPLEMENTED,
        Some(Ok(Outcome::Unreachable)) => StatusCode::BAD_GATEWAY,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// Asks the vaults for `asking`.
async fn ask(door: Arc<Door>, id: PeerId, asking: Asking) -> Response {
    let answered = held(door, id, move |ask| ask(asking));
    match answered.await {
        Ok(Some(answer)) => json(status_of(&answer), &answer),
        Ok(None) => refusal(
            StatusCode::FORBIDDEN,
            &Outcome::Refused,
            "nothing is granted to this key",
        ),
        Err(response) => response,
    }
}

/// Does `work`, which asks the vaults for the client `id`, on a thread that may wait for a person.
async fn held<T: Send + 'static>(
    door: Arc<Door>,
    id: PeerId,
    work: impl FnOnce(&dyn Fn(Asking) -> Option<Value>) -> T + Send + 'static,
) -> Result<T, Response> {
    let mine = {
        let mut busy = door
            .busy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Only clients that are known come here, so there are as many of these as the settings name.
        Arc::clone(
            busy.entry(id)
                .or_insert_with(|| Arc::new(Semaphore::new(OF_ONE))),
        )
    };
    let (Ok(mine), Ok(all)) = (
        mine.try_acquire_owned(),
        Arc::clone(&door.all).try_acquire_owned(),
    ) else {
        let why = "too many requests wait for an answer";
        return Err(refusal(
            StatusCode::TOO_MANY_REQUESTS,
            &Outcome::Unavailable,
            why,
        ));
    };
    let answered = tokio::task::spawn_blocking(move || {
        let _held = (mine, all);
        work(&|asking| {
            door.serving
                .grants(&id, Protocol::Secrets)
                .then(|| door.serving.secrets(&id, asking))?
        })
    });
    answered.await.map_err(|_| {
        refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            &Outcome::Unavailable,
            "it could not be answered",
        )
    })
}

/// One message of an agent. Each stands alone: there is no session, and nothing is sent that was not asked for.
async fn agent(
    State(door): State<Arc<Door>>,
    Extension(id): Extension<PeerId>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let revision = headers.get("mcp-protocol-version");
    if revision.is_some_and(|said| !mcp::REVISIONS.iter().any(|known| said == known)) {
        return wrong("that revision of the protocol is not spoken here");
    }
    let its = Arc::clone(&door);
    let answered = held(door, id, move |ask| {
        let text = core::str::from_utf8(&body).unwrap_or_default();
        let runs = (its.runs)(&id).map(|agents| (agents, &*its.stop));
        Session::new(&Granted { ask, runs }).answer(text)
    });
    match answered.await {
        Ok(Some(answer)) => json(StatusCode::OK, &answer),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(response) => response,
    }
}

type Pairs = Query<Vec<(String, String)>>;

async fn vaults(State(door): State<Arc<Door>>, Extension(id): Extension<PeerId>) -> Response {
    ask(door, id, Asking::vaults(Vaulting::default())).await
}

fn listing(pairs: Vec<(String, String)>) -> Option<Listing> {
    let mut listing = Listing::default();
    for (name, value) in pairs {
        match name.as_str() {
            "query" => listing.query = Some(value),
            "host" => listing.host = Some(value),
            "after" => listing.after = Some(value),
            "limit" => listing.limit = Some(value.parse().ok()?),
            "under" => listing.under = Some(Place::parse(&value)),
            "deep" => listing.deep = value.parse().ok()?,
            _ => return None,
        }
    }
    Some(listing)
}

async fn list(
    State(door): State<Arc<Door>>,
    Extension(id): Extension<PeerId>,
    Query(pairs): Pairs,
) -> Response {
    match listing(pairs) {
        Some(listing) => ask(door, id, Asking::list(listing)).await,
        None => wrong("a listing takes query, host, under, deep, after and limit"),
    }
}

async fn look(
    State(door): State<Arc<Door>>,
    Extension(id): Extension<PeerId>,
    Path(item): Path<String>,
) -> Response {
    let mut looking = Looking::default();
    looking.item = item;
    ask(door, id, Asking::look(looking)).await
}

async fn read(
    State(door): State<Arc<Door>>,
    Extension(id): Extension<PeerId>,
    Path(item): Path<String>,
    Query(pairs): Pairs,
) -> Response {
    let mut reading = Reading::default();
    reading.item = item;
    for (name, value) in pairs {
        match name.as_str() {
            "name" => reading.fields.push(value),
            "unless_revision" => reading.unless_revision = Some(value),
            _ => return wrong("a read takes name, once for each field, and unless_revision"),
        }
    }
    ask(door, id, Asking::read(reading)).await
}

/// The [`Writing`] in `body`. Whom it came through is not a client's to say.
fn writing(body: &Bytes) -> Option<Writing> {
    let text = core::str::from_utf8(body).ok()?;
    let read = guatiao_serde::text::json::from_str(text, Alloc::wiping(), Presentation::new());
    let mut writing = Writing::from_value(&read.ok()?).ok()?;
    writing.caller = Caller::default();
    Some(writing)
}

const NO_WRITING: &str = "the body is not an item to write, in JSON";

async fn add(
    State(door): State<Arc<Door>>,
    Extension(id): Extension<PeerId>,
    body: Bytes,
) -> Response {
    match writing(&body) {
        Some(writing) => ask(door, id, Asking::write(writing)).await,
        None => wrong(NO_WRITING),
    }
}

async fn change(
    State(door): State<Arc<Door>>,
    Extension(id): Extension<PeerId>,
    Path(item): Path<String>,
    body: Bytes,
) -> Response {
    let Some(mut writing) = writing(&body) else {
        return wrong(NO_WRITING);
    };
    if writing.item.as_ref().is_some_and(|named| *named != item) {
        return wrong("the body names another item than the address");
    }
    writing.item = Some(item);
    ask(door, id, Asking::write(writing)).await
}

async fn remove(
    State(door): State<Arc<Door>>,
    Extension(id): Extension<PeerId>,
    Path(item): Path<String>,
    Query(pairs): Pairs,
) -> Response {
    let mut removing = Removing::default();
    removing.item = item;
    for (name, value) in pairs {
        match name.as_str() {
            "expect" => removing.expect = Some(value),
            _ => return wrong("a removal takes expect"),
        }
    }
    ask(door, id, Asking::remove(removing)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_of_a_key_made_here_and_never_the_plain_digest_of_what_is_presented() {
        let (key, id) = new_key().expect("a key");
        assert_eq!(id_of(key.expose()), Some(id));
        let plain = format!("sha256:{}", secret::hash(key.expose(), None));
        assert_ne!(id.to_string(), plain);
        for not in ["", KEY_PREFIX, "guacara_short", &key.expose()[1..]] {
            assert_eq!(id_of(not), None, "{not}");
        }
    }

    #[test]
    fn an_address_is_always_ours_and_a_name_when_it_is_listed() {
        let mut reach = Reach::default();
        for ours in [
            "localhost",
            "LOCALHOST:7723",
            "127.0.0.1:1",
            "[::1]:7723",
            "10.0.0.1:7723",
        ] {
            assert!(reach.is_ours(ours), "{ours}");
        }
        let named = "Desk.example.org:7723";
        for not in ["", named, "localhost.example.org", "127.0.0.1.example.org"] {
            assert!(!reach.is_ours(not), "{not}");
        }
        reach.hosts = vec!["desk.example.org".to_owned()];
        assert!(reach.is_ours(named) && !reach.is_ours("example.org"));
        reach.hosts = vec!["*".to_owned()];
        assert!(reach.is_ours("example.org"));
    }
}
