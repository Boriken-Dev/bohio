//! The API: signing in, one request and its bounded answer, and what the answers mean.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Alloc, FromValue, Map, Secret, TryAsRef, Value};
use bohio_api::{Asker, unavailable};
use coqui_syshttp::tls::Tls;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode, Url};

use crate::asking::{Asking, Login};
use crate::trust::{look, tls};
use crate::{Reach, is_node_name};

const FORM: &str = "application/x-www-form-urlencoded";

/// The most an answer holds. A cluster's lists are far below it.
const ANSWER_LIMIT: usize = 8 * 1024 * 1024;

/// The most of an error's words that are told.
const WORDS_LIMIT: usize = 300;

/// The most entries of one list that are looked at.
pub(crate) const LIST_LIMIT: usize = 10_000;

/// How many times what was asked for may be turned down.
const TRIES: usize = 3;

/// How old an account's ticket becomes before it is exchanged for a new one. The node takes it for two hours.
const TICKET_AGE: Duration = Duration::from_secs(60 * 60);

/// What a request needs the account to be allowed.
#[derive(Clone, Copy)]
pub(crate) enum Right {
    Audit,
    Console,
    Power,
}

impl Right {
    fn name(self) -> &'static str {
        match self {
            Self::Audit => "VM.Audit",
            Self::Console => "VM.Console",
            Self::Power => "VM.PowerMgmt",
        }
    }
}

/// Why a request came to nothing. The words name no secret.
pub(crate) enum Failure {
    /// The node did not take the password or the token.
    Login(String),
    /// The node or a person said no.
    Refused(String),
    /// Not reached, or what came is no answer.
    Gone(String),
}

impl Failure {
    pub(crate) fn words(&self) -> &str {
        match self {
            Self::Login(words) | Self::Refused(words) | Self::Gone(words) => words,
        }
    }
}

impl From<Failure> for ProviderError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Login(words) | Failure::Refused(words) => Self::refused(&words),
            Failure::Gone(words) => unavailable(&words),
        }
    }
}

impl From<ProviderError> for Failure {
    fn from(error: ProviderError) -> Self {
        Self::Gone(error.message().to_string())
    }
}

/// What shows a node who asks.
enum Pass {
    Token,
    /// What an account was given for its password, and what a request that changes something carries beside it.
    Ticket {
        ticket: Secret<String>,
        against_forgery: String,
        since: Instant,
    },
}

/// What every connection to one cluster needs, once its certificate and who signs in were settled.
#[derive(Clone)]
pub(crate) struct Access {
    pub(crate) reach: Reach,
    /// The node that was trusted, or none.
    pub(crate) tls: Arc<Tls>,
    pub(crate) login: Login,
    pass: Arc<Mutex<Pass>>,
}

impl Access {
    /// The headers that say who asks. Nothing prints them.
    pub(crate) fn headers(&self) -> Result<HeaderMap, Failure> {
        let mut headers = HeaderMap::new();
        let mut put = |name: HeaderName, words: &str| {
            let mut value = HeaderValue::from_str(words)
                .map_err(|_| Failure::Login("what signs in does not fit in a header".to_owned()))?;
            value.set_sensitive(true);
            headers.insert(name, value);
            Ok::<_, Failure>(())
        };
        match &*self.pass.lock().unwrap_or_else(PoisonError::into_inner) {
            Pass::Token => put(
                AUTHORIZATION,
                &format!(
                    "PVEAPIToken={}={}",
                    self.login.user,
                    self.login.secret.expose()
                ),
            )?,
            Pass::Ticket {
                ticket,
                against_forgery,
                ..
            } => {
                put(COOKIE, &form(&[("PVEAuthCookie", ticket.expose())]))?;
                put(
                    HeaderName::from_static("csrfpreventiontoken"),
                    against_forgery,
                )?;
            }
        }
        Ok(headers)
    }

    fn take(&self, given: TicketAnswer) -> bool {
        let (Some(ticket), Some(against_forgery)) = (given.ticket, given.against_forgery) else {
            return false;
        };
        *self.pass.lock().unwrap_or_else(PoisonError::into_inner) = Pass::Ticket {
            ticket,
            against_forgery,
            since: Instant::now(),
        };
        true
    }

    /// The ticket, when it is time for a new one. Whoever gets it here is the one who exchanges it.
    fn aged(&self) -> Option<Secret<String>> {
        match &mut *self.pass.lock().unwrap_or_else(PoisonError::into_inner) {
            Pass::Ticket { ticket, since, .. } if since.elapsed() > TICKET_AGE => {
                *since = Instant::now();
                Some(ticket.clone())
            }
            _ => None,
        }
    }
}

/// `fields` as a form's body, or a cookie whose value needs escaping.
fn form(fields: &[(&str, &str)]) -> String {
    let mut url = Url::parse("form:/").expect("a constant address");
    url.query_pairs_mut().extend_pairs(fields);
    url.query().unwrap_or_default().to_owned()
}

/// What an account gets for its password. With a second factor the first ticket opens nothing but the question for it.
#[derive(FromValue)]
#[map(crate = ::bohio_api::guatiao)]
struct TicketAnswer {
    ticket: Option<Secret<String>>,
    #[map(rename = "CSRFPreventionToken")]
    against_forgery: Option<String>,
    /// `1` when a second factor is wanted.
    #[map(rename = "NeedTFA")]
    second_factor: Option<Value>,
}

/// Settles the certificate, before anything secret is sent, and then who signs in.
pub(crate) async fn sign_in(reach: &Reach, asker: Object<dyn Asker>) -> Result<Access, Failure> {
    let asking = Asking::new(asker, reach);
    let shown = look(reach).await?;
    let tls = tls(asking.trusts(reach, shown)?)?;
    let asked = reach.user.is_none() || reach.secret.is_none();
    let mut tries = 0;
    loop {
        tries += 1;
        let access = Access {
            reach: reach.clone(),
            tls: Arc::clone(&tls),
            login: asking.login(reach, tries > 1)?,
            pass: Arc::new(Mutex::new(Pass::Token)),
        };
        let api = Api::new(&access)?;
        let entered = if access.login.is_token() {
            // Any token the node knows may ask for the version.
            api.check().await
        } else {
            api.enter(&asking).await
        };
        match entered {
            Ok(()) => return Ok(access),
            Err(Failure::Login(_)) if asked && tries < TRIES => {}
            Err(why) => return Err(why),
        }
    }
}

/// A node's entry in the cluster's list.
#[derive(FromValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct NodeEntry {
    pub(crate) node: Option<String>,
    pub(crate) status: Option<String>,
}

/// A machine's or a container's entry in a node's list.
#[derive(FromValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct GuestEntry {
    /// A number; some versions write it as text.
    pub(crate) vmid: Option<Value>,
    pub(crate) name: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) tags: Option<String>,
    pub(crate) template: Option<Value>,
}

impl GuestEntry {
    pub(crate) fn number(&self) -> Option<u32> {
        u32::try_from(number(self.vmid.as_ref()?)?)
            .ok()
            .filter(|vmid| *vmid != 0)
    }

    pub(crate) fn is_template(&self) -> bool {
        self.template.as_ref().and_then(number) == Some(1)
    }

    pub(crate) fn is_running(&self) -> bool {
        self.status.as_deref() == Some("running")
    }
}

/// One setting of a machine: `value` is what the running machine has; a change that waits for a restart has none.
#[derive(FromValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct PendingEntry {
    pub(crate) key: Option<String>,
    pub(crate) value: Option<Value>,
}

/// Whether a running machine has a serial port that Proxmox's terminal reaches: a `serialN` that is a socket, or a
/// display that is one. Looked at in what is pending, since a port added to a running machine is in its settings at
/// once and in the machine only after a restart.
pub(crate) fn has_serial(entries: &[PendingEntry]) -> bool {
    entries.iter().any(|entry| {
        let value = entry
            .value
            .as_ref()
            .and_then(|value| String::from_value(value).ok())
            .unwrap_or_default();
        match entry.key.as_deref() {
            Some("serial0" | "serial1" | "serial2" | "serial3") => value == "socket",
            Some("vga") => value.starts_with("serial"),
            _ => false,
        }
    })
}

/// What a console's door answers: where to connect and with what, for one connection.
#[derive(FromValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct ProxyAnswer {
    /// A number, or the same as text.
    pub(crate) port: Option<Value>,
    pub(crate) ticket: Option<bohio_api::guatiao::Secret<String>>,
    /// The password the screen's VNC asks for, when it is not the ticket.
    pub(crate) password: Option<bohio_api::guatiao::Secret<String>>,
    pub(crate) user: Option<String>,
}

/// How a task on a node is.
#[derive(FromValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct TaskStatus {
    pub(crate) status: Option<String>,
    pub(crate) exitstatus: Option<String>,
}

#[derive(FromValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct GuestStatus {
    pub(crate) status: Option<String>,
}

/// A number, or text that is one.
pub(crate) fn number(value: &Value) -> Option<u64> {
    u64::from_value(value)
        .ok()
        .or_else(|| String::from_value(value).ok()?.parse().ok())
}

/// A virtual machine or a container.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Qemu,
    Lxc,
}

impl Kind {
    pub(crate) fn path(self) -> &'static str {
        match self {
            Self::Qemu => "qemu",
            Self::Lxc => "lxc",
        }
    }
}

/// A client of one cluster's API. Its connections belong to the runtime it is used on.
pub(crate) struct Api {
    http: reqwest::Client,
    base: Url,
    access: Access,
    machine: String,
}

impl Api {
    pub(crate) fn new(access: &Access) -> Result<Self, Failure> {
        let machine = access.reach.machine();
        let gone = |why: &dyn std::fmt::Display| Failure::Gone(format!("{machine}: {why}"));
        let (dialer, limit) = (&access.reach.dialer, access.reach.limit);
        let config = access
            .tls
            .client_config(&access.reach.host)
            .map_err(|why| gone(&why))?;
        let http = coqui_syshttp::reqwest::builder()
            .resolver(dialer.resolver().clone())
            .connector(dialer.connector().clone())
            .tls_config(config)
            .configure(move |client| {
                client
                    .https_only(true)
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(limit)
                    .timeout(limit)
            })
            .build()
            .map_err(|why| gone(&why))?;
        let base = Url::parse(&format!("https://{machine}/api2/json")).map_err(|why| gone(&why))?;
        Ok(Self {
            http,
            base,
            access: access.clone(),
            machine,
        })
    }

    /// The URL of `segments` under the API's root, each escaped as a path needs it.
    pub(crate) fn url(&self, segments: &[&str]) -> Result<Url, Failure> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| Failure::Gone(format!("{}: no address", self.machine)))?
            .extend(segments);
        Ok(url)
    }

    fn gone(&self, why: impl std::fmt::Display) -> Failure {
        Failure::Gone(format!("{}: {why}", self.machine))
    }

    /// Why a request was not answered, without its URL.
    fn broke(&self, why: reqwest::Error) -> Failure {
        if why.is_timeout() {
            return self.gone("it did not answer in time");
        }
        let why = why.without_url();
        let mut cause: &dyn std::error::Error = &why;
        while let Some(deeper) = cause.source() {
            cause = deeper;
        }
        self.gone(cause)
    }

    /// Signs in with the account's password, and with its second factor where the node wants one.
    async fn enter(&self, asking: &Asking) -> Result<(), Failure> {
        let (user, secret) = (self.access.login.name(), &self.access.login.secret);
        let mut given = self
            .ticket(&[("username", &user), ("password", secret.expose())])
            .await?;
        if given.second_factor.as_ref().and_then(number) == Some(1) {
            let challenge = given
                .ticket
                .take()
                .ok_or_else(|| self.gone("its answer is not the API's"))?;
            let mut tries = 0;
            given = loop {
                tries += 1;
                let code = asking.code(&user, tries > 1)?;
                // A recovery key is written in groups, and a code is digits.
                let kind = if code.expose().contains('-') {
                    "recovery"
                } else {
                    "totp"
                };
                let answer = format!("{kind}:{}", code.expose());
                let said = self
                    .ticket(&[
                        ("username", &user),
                        ("tfa-challenge", challenge.expose()),
                        ("password", &answer),
                    ])
                    .await;
                match said {
                    Ok(given) => break given,
                    Err(Failure::Login(_)) if tries < TRIES => {}
                    // The password was right: it is not asked for again.
                    Err(why) => return Err(Failure::Refused(why.words().to_owned())),
                }
            };
        }
        if self.access.take(given) {
            return Ok(());
        }
        Err(self.gone("it gave no ticket"))
    }

    async fn ticket(&self, fields: &[(&str, &str)]) -> Result<TicketAnswer, Failure> {
        let url = self.url(&["access", "ticket"])?;
        let request = self
            .http
            .request(Method::POST, url)
            .header(CONTENT_TYPE, FORM)
            .body(form(fields));
        self.data(&self.answer(request, Right::Audit).await?)
    }

    /// Exchanges an account's ticket before the node takes it no more. Where that fails the old one is used as long as it lasts.
    async fn renew(&self) {
        if let Some(old) = self.access.aged() {
            let user = self.access.login.name();
            let fields = [("username", user.as_str()), ("password", old.expose())];
            if let Ok(given) = self.ticket(&fields).await {
                self.access.take(given);
            }
        }
    }

    async fn request(
        &self,
        method: Method,
        segments: &[&str],
        form: Option<&'static str>,
        right: Right,
    ) -> Result<Vec<u8>, Failure> {
        self.renew().await;
        let mut request = self
            .http
            .request(method, self.url(segments)?)
            .headers(self.access.headers()?);
        if let Some(form) = form {
            request = request.header(CONTENT_TYPE, FORM).body(form);
        }
        self.answer(request, right).await
    }

    async fn answer(
        &self,
        request: reqwest::RequestBuilder,
        right: Right,
    ) -> Result<Vec<u8>, Failure> {
        let mut response = request.send().await.map_err(|why| self.broke(why))?;
        let status = response.status();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|why| self.broke(why))? {
            if body.len() + chunk.len() > ANSWER_LIMIT {
                return Err(self.gone("its answer is too large"));
            }
            body.extend_from_slice(&chunk);
        }
        if status == StatusCode::OK {
            return Ok(body);
        }
        if status.is_redirection() {
            return Err(Failure::Refused(format!(
                "{} sent the request elsewhere, which is not followed",
                self.machine
            )));
        }
        let said = self.said(&body);
        let and = |words: &str| {
            if said.is_empty() {
                words.to_owned()
            } else {
                format!("{words}: {said}")
            }
        };
        Err(match status {
            StatusCode::UNAUTHORIZED => {
                let what = if self.access.login.is_token() {
                    "refused the API token"
                } else {
                    "refused the user name or the password"
                };
                Failure::Login(format!("{} {}", self.machine, and(what)))
            }
            StatusCode::FORBIDDEN => Failure::Refused(format!(
                "{} {}",
                self.machine,
                and(&format!(
                    "refused this: the account or token lacks the right {}",
                    right.name()
                ))
            )),
            other => self.gone(and(&format!("HTTP {}", other.as_u16()))),
        })
    }

    /// The `message` of an error's answer, in words that are safe to tell.
    fn said(&self, body: &[u8]) -> String {
        let said = json(body)
            .and_then(|value| {
                let map: &Map = value.try_as_ref()?;
                String::from_value(map.get("message")?).ok()
            })
            .unwrap_or_default();
        if said.contains(self.access.login.secret.expose().as_str()) {
            return String::new();
        }
        printable(&said, WORDS_LIMIT)
    }

    /// The `data` of an answer, read into `T`. What an answer holds is never in an error: it may hold a ticket.
    fn data<T: FromValue>(&self, body: &[u8]) -> Result<T, Failure> {
        let value = json(body);
        value
            .as_ref()
            .and_then(|value| {
                let map: &Map = value.try_as_ref()?;
                T::from_value(map.get("data")?).ok()
            })
            .ok_or_else(|| self.gone("its answer is not the API's"))
    }

    pub(crate) async fn get<T: FromValue>(
        &self,
        segments: &[&str],
        right: Right,
    ) -> Result<T, Failure> {
        let body = self.request(Method::GET, segments, None, right).await?;
        self.data(&body)
    }

    /// A list, without the entries that cannot be read.
    pub(crate) async fn list<T: FromValue>(
        &self,
        segments: &[&str],
        right: Right,
    ) -> Result<Vec<T>, Failure> {
        let entries: Vec<Value> = self.get(segments, right).await?;
        Ok(entries
            .iter()
            .take(LIST_LIMIT)
            .filter_map(|entry| T::from_value(entry).ok())
            .collect())
    }

    pub(crate) async fn post<T: FromValue>(
        &self,
        segments: &[&str],
        form: &'static str,
        right: Right,
    ) -> Result<T, Failure> {
        let body = self
            .request(Method::POST, segments, Some(form), right)
            .await?;
        self.data(&body)
    }

    /// Whether the node takes the token.
    async fn check(&self) -> Result<(), Failure> {
        self.request(Method::GET, &["version"], None, Right::Audit)
            .await
            .map(drop)
    }

    /// The cluster's nodes. Who may see nothing is answered with none, not with a refusal.
    pub(crate) async fn nodes(&self) -> Result<Vec<NodeEntry>, Failure> {
        let mut nodes: Vec<NodeEntry> = self.list(&["nodes"], Right::Audit).await?;
        nodes.retain(|entry| entry.node.as_deref().is_some_and(is_node_name));
        if nodes.is_empty() {
            return Err(Failure::Refused(format!(
                "{} shows no node: the account or token lacks the right to see them (VM.Audit on /vms, Sys.Audit on /nodes)",
                self.machine
            )));
        }
        Ok(nodes)
    }

    pub(crate) async fn guests(&self, node: &str, kind: Kind) -> Result<Vec<GuestEntry>, Failure> {
        self.list(&["nodes", node, kind.path()], Right::Audit).await
    }

    /// The machine or container `vmid` of `node`, as the node lists it.
    pub(crate) async fn find(&self, node: &str, vmid: u32) -> Result<(Kind, GuestEntry), Failure> {
        for kind in [Kind::Qemu, Kind::Lxc] {
            let guests = self.guests(node, kind).await?;
            if let Some(guest) = guests
                .into_iter()
                .find(|guest| guest.number() == Some(vmid))
            {
                return Ok((kind, guest));
            }
        }
        Err(Failure::Refused(format!(
            "{}: node {node} shows no machine {vmid}. It is elsewhere, or the account or token lacks the right VM.Audit",
            self.machine
        )))
    }

    pub(crate) async fn pending(
        &self,
        node: &str,
        vmid: u32,
    ) -> Result<Vec<PendingEntry>, Failure> {
        let vmid = vmid.to_string();
        self.list(&["nodes", node, "qemu", &vmid, "pending"], Right::Audit)
            .await
    }

    /// The WebSocket that carries the console which `port` and `ticket` of a proxy's answer open.
    pub(crate) fn console(
        &self,
        node: &str,
        kind: Kind,
        vmid: u32,
        answer: &ProxyAnswer,
    ) -> Result<Url, Failure> {
        let (Some(port), Some(ticket)) = (answer.port.as_ref().and_then(number), &answer.ticket)
        else {
            return Err(self.gone("it gave no ticket for the console"));
        };
        let vmid = vmid.to_string();
        let mut url = self.url(&["nodes", node, kind.path(), &vmid, "vncwebsocket"])?;
        url.query_pairs_mut()
            .append_pair("port", &port.to_string())
            .append_pair("vncticket", ticket.expose());
        url.set_scheme("wss")
            .map_err(|()| self.gone("no address"))?;
        Ok(url)
    }
}

/// `body` as a value, when it is JSON.
fn json(body: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(body).ok()?;
    guatiao_serde::text::json::from_str(text, Alloc::rust(), guatiao_serde::Presentation::new())
        .ok()
}

/// `words` without control characters, and no longer than `limit` characters.
pub(crate) fn printable(words: &str, limit: usize) -> String {
    words
        .chars()
        .take(limit)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serial(entries: &str) -> bool {
        let value = json(entries.as_bytes()).unwrap();
        has_serial(&Vec::<PendingEntry>::from_value(&value).unwrap())
    }

    #[test]
    fn a_serial_port_is_a_socket_that_the_running_machine_has() {
        assert!(serial(r#"[{"key":"serial0","value":"socket"}]"#));
        assert!(serial(r#"[{"key":"serial3","value":"socket"}]"#));
        assert!(serial(r#"[{"key":"vga","value":"serial0"}]"#));
        // Staged for the next start.
        assert!(!serial(r#"[{"key":"serial0","pending":"socket"}]"#));
        // A device of the node's, which Proxmox's terminal does not reach.
        assert!(!serial(r#"[{"key":"serial0","value":"/dev/ttyS0"}]"#));
        assert!(!serial(
            r#"[{"key":"vga","value":"std"},{"key":"cores","value":4}]"#
        ));
        assert!(!serial("[]"));
    }
}
