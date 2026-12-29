//! The sources against a Redfish service in the test's own process, over TLS on the loopback, with a certificate of its
//! own making.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use bohio_api::ask::Nobody;
use bohio_api::contract::{self, ContractSettings};
use bohio_api::discovery::{DiscoverySource, Found, Search, SearchNews, SearchWanted};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Map, Status, Value};
use bohio_api::model::{Ending, Notice};
use bohio_api::testing::{FakeAnswer, FakeAsker, Questions};
use bohio_api::vocab::{ending, power as action};
use bohio_api::{Asker, Interval, MediaSource, PowerSource};
use bohio_redfish::{Redfish, RedfishConfig};
use guatiao::library::registry::Registry;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(20);
/// `root:calvin` as HTTP Basic writes it.
const RIGHT: &str = "Basic cm9vdDpjYWx2aW4=";

const ONE: &str = "/redfish/v1/Systems/System.Embedded.1";
const VMEDIA: &str = "/redfish/v1/Managers/iDRAC.Embedded.1/VirtualMedia";

// --- the service -------------------------------------------------------------

#[derive(Debug, Clone)]
struct Request {
    method: String,
    path: String,
    authorization: Option<String>,
    body: String,
}

enum Body {
    Text(String),
    /// Nothing until this long has passed.
    Late(Duration),
    /// Never ends.
    Endless,
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Body,
}

fn ok(body: impl Into<String>) -> Answer {
    status(200, body)
}

fn status(code: u16, body: impl Into<String>) -> Answer {
    Answer {
        status: code,
        headers: Vec::new(),
        body: Body::Text(body.into()),
    }
}

fn moved(to: &str) -> Answer {
    let mut answer = status(302, "");
    answer.headers.push(("Location".to_owned(), to.to_owned()));
    answer
}

/// What changes while a controller runs.
#[derive(Default)]
struct State {
    power: String,
    /// The power it has after this many more reads of the system.
    next: Option<(u32, String)>,
    /// The image in the `CD` slot.
    image: Option<String>,
    /// Said of every signed request, in place of what is asked for.
    refusal: Option<u16>,
    /// The systems there are.
    systems: Vec<String>,
}

type Handler = dyn Fn(&Request, &mut State) -> Answer + Send + Sync;

struct Controller {
    port: u16,
    fingerprint: String,
    seen: Arc<Mutex<Vec<Request>>>,
    state: Arc<Mutex<State>>,
}

impl Controller {
    fn seen(&self) -> Vec<Request> {
        self.seen.lock().unwrap().clone()
    }

    /// The requests that carried an account.
    fn signed(&self) -> Vec<Request> {
        let signed = |request: &Request| request.authorization.is_some();
        self.seen().into_iter().filter(signed).collect()
    }

    fn posts(&self) -> Vec<(String, String)> {
        let posted = |request: &Request| request.method == "POST";
        let seen = self.seen().into_iter().filter(posted);
        seen.map(|request| (request.path, request.body)).collect()
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap());
    }

    fn config(&self) -> RedfishConfig {
        RedfishConfig {
            host: "127.0.0.1".to_owned(),
            port: self.port,
            user: Some("root".to_owned()),
            password: Some("calvin".to_owned()),
            tls: "system".to_owned(),
            ca_file: None,
            fingerprint: Some(self.fingerprint.clone()),
            timeout: Interval::from_secs(10),
            system: None,
            every: Interval::from_millis(100),
        }
    }

    fn source(&self) -> Redfish {
        Redfish::try_from(self.config()).unwrap()
    }
}

fn read(stream: &mut impl Read) -> std::io::Result<Request> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        head.extend(byte);
    }
    let head = String::from_utf8(head).map_err(std::io::Error::other)?;
    let mut first = head.split_whitespace();
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let header = |name: &str| {
        head.lines()
            .filter_map(|line| line.split_once(": "))
            .find(|(each, _)| each.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.to_owned())
    };
    let length = header("content-length").and_then(|length| length.parse().ok());
    let mut body = vec![0; length.unwrap_or(0)];
    stream.read_exact(&mut body)?;
    Ok(Request {
        method,
        path,
        authorization: header("authorization"),
        body: String::from_utf8(body).map_err(std::io::Error::other)?,
    })
}

fn write(stream: &mut impl Write, answer: Answer) -> std::io::Result<()> {
    write!(stream, "HTTP/1.1 {} Said\r\n", answer.status)?;
    for (name, value) in &answer.headers {
        write!(stream, "{name}: {value}\r\n")?;
    }
    match answer.body {
        Body::Text(body) => {
            write!(stream, "Content-Length: {}\r\n\r\n{body}", body.len())?;
            stream.flush()
        }
        Body::Late(time) => {
            thread::sleep(time);
            write!(stream, "Content-Length: 2\r\n\r\n{{}}")?;
            stream.flush()
        }
        Body::Endless => {
            write!(stream, "Transfer-Encoding: chunked\r\n\r\n")?;
            let part = vec![b' '; 64 * 1024];
            loop {
                write!(stream, "{:x}\r\n", part.len())?;
                stream.write_all(&part)?;
                write!(stream, "\r\n")?;
            }
        }
    }
}

fn serve(handler: impl Fn(&Request, &mut State) -> Answer + Send + Sync + 'static) -> Controller {
    let own = rcgen::generate_simple_self_signed(["bmc".to_owned()]).unwrap();
    let key = own.signing_key.serialize_der().try_into().unwrap();
    #[allow(deprecated, reason = "ring is the provider this workspace builds with")]
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![own.cert.der().clone()], key)
            .unwrap();
    let digest = Sha256::digest(own.cert.der());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let controller = Controller {
        port: listener.local_addr().unwrap().port(),
        fingerprint: format!("sha256:{hex}"),
        seen: Arc::default(),
        state: Arc::new(Mutex::new(State {
            power: "On".to_owned(),
            systems: vec![ONE.to_owned()],
            ..State::default()
        })),
    };
    let (seen, state) = (Arc::clone(&controller.seen), Arc::clone(&controller.state));
    let (config, handler): (_, Arc<Handler>) = (Arc::new(config), Arc::new(handler));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            // An answer goes out in small parts, and Linux would hold each back until the one before is acknowledged.
            stream.set_nodelay(true).unwrap();
            let link = ServerConnection::new(Arc::clone(&config)).unwrap();
            let (seen, state) = (Arc::clone(&seen), Arc::clone(&state));
            let handler = Arc::clone(&handler);
            thread::spawn(move || answer(StreamOwned::new(link, stream), &seen, &state, &*handler));
        }
    });
    controller
}

fn answer(
    mut stream: StreamOwned<ServerConnection, TcpStream>,
    seen: &Mutex<Vec<Request>>,
    state: &Mutex<State>,
    handler: &Handler,
) -> std::io::Result<()> {
    loop {
        let request = read(&mut stream)?;
        seen.lock().unwrap().push(request.clone());
        let answer = {
            let mut state = state.lock().unwrap();
            match (&request.authorization, state.refusal) {
                (Some(_), Some(code)) => status(code, ""),
                // Only the root is read without an account.
                (None, _) if request.path != "/redfish/v1/" => status(401, ""),
                (Some(given), _) if given != RIGHT => status(401, ""),
                _ => handler(&request, &mut state),
            }
        };
        write(&mut stream, answer)?;
    }
}

// --- the controllers ---------------------------------------------------------

fn root(more: &str) -> Answer {
    ok(format!(
        r##"{{"@odata.id":"/redfish/v1","Id":"RootService","RedfishVersion":"1.17.0",{more}
        "Systems":{{"@odata.id":"/redfish/v1/Systems"}}}}"##
    ))
}

fn collection(members: &[String]) -> Answer {
    let members: Vec<String> = members
        .iter()
        .map(|link| format!(r#"{{"@odata.id":"{link}"}}"#))
        .collect();
    ok(format!(r#"{{"Members":[{}]}}"#, members.join(",")))
}

fn dell_system(state: &mut State) -> Answer {
    if let Some((reads, power)) = state.next.take() {
        match reads {
            0 => state.power = power,
            more => state.next = Some((more - 1, power)),
        }
    }
    ok(format!(
        r##"{{"@odata.id":"{ONE}","Id":"System.Embedded.1","Name":"System","HostName":"attic",
        "PowerState":"{}","Manufacturer":"Dell Inc.","Model":"PowerEdge R440","SerialNumber":"CN747",
        "SKU":"ABC1234","Status":{{"Health":"OK","State":"Enabled"}},"Boot":{{"Unknown":[1,2]}},
        "Actions":{{"#ComputerSystem.Reset":{{"target":"{ONE}/Actions/ComputerSystem.Reset",
        "ResetType@Redfish.AllowableValues":["On","ForceOff","ForceRestart","GracefulRestart",
        "GracefulShutdown","PushPowerButton","Nmi","PowerCycle"]}}}},
        "Links":{{"ManagedBy":[{{"@odata.id":"/redfish/v1/Managers/iDRAC.Embedded.1"}}]}}}}"##,
        state.power
    ))
}

fn slot(name: &str, image: Option<&str>) -> Answer {
    let held = image.map_or_else(
        || r#""Inserted":false,"Image":null,"ConnectedVia":"NotConnected""#.to_owned(),
        |image| format!(r#""Inserted":true,"Image":"{image}","ConnectedVia":"URI""#),
    );
    ok(format!(
        r##"{{"@odata.id":"{VMEDIA}/{name}","Id":"{name}",{held},"Actions":{{
        "#VirtualMedia.InsertMedia":{{"target":"{VMEDIA}/{name}/Actions/VirtualMedia.InsertMedia"}},
        "#VirtualMedia.EjectMedia":{{"target":"{VMEDIA}/{name}/Actions/VirtualMedia.EjectMedia"}}}}}}"##
    ))
}

/// The answer of a Dell's iDRAC9 with one system.
fn idrac(request: &Request, state: &mut State) -> Answer {
    let path = request.path.as_str();
    match (request.method.as_str(), path) {
        ("GET", "/redfish/v1/") => root(
            r#""Vendor":"Dell","Product":"Integrated Dell Remote Access Controller",
            "Oem":{"Dell":{"ServiceTag":"ABC1234"}},"#,
        ),
        ("GET", "/redfish/v1/Systems") => collection(&state.systems),
        ("GET", ONE) => dell_system(state),
        ("GET", "/redfish/v1/Managers/iDRAC.Embedded.1") => ok(format!(
            r#"{{"Id":"iDRAC.Embedded.1","VirtualMedia":{{"@odata.id":"{VMEDIA}"}}}}"#
        )),
        ("GET", VMEDIA) => collection(&[format!("{VMEDIA}/CD"), format!("{VMEDIA}/RemovableDisk")]),
        ("GET", _) if path == format!("{VMEDIA}/CD") => slot("CD", state.image.as_deref()),
        ("GET", _) if path == format!("{VMEDIA}/RemovableDisk") => slot("RemovableDisk", None),
        ("POST", _) if path.ends_with("/ComputerSystem.Reset") => {
            let off =
                request.body.contains("ForceOff") || request.body.contains("GracefulShutdown");
            state.next = Some((1, if off { "Off" } else { "On" }.to_owned()));
            status(204, "")
        }
        ("POST", _) if path.ends_with("CD/Actions/VirtualMedia.InsertMedia") => {
            if request.body.contains("missing.iso") {
                // It repeats what it was given.
                return status(
                    400,
                    format!(
                        r#"{{"error":{{"message":"General","@Message.ExtendedInfo":[{{"Message":
                        "Unable to locate {}"}}]}}}}"#,
                        "https://ana:s3cret@files.example/missing.iso"
                    ),
                );
            }
            let image = request.body.split('"').nth(3).unwrap_or_default();
            state.image = Some(image.to_owned());
            status(204, "")
        }
        ("POST", _) if path.ends_with("CD/Actions/VirtualMedia.EjectMedia") => {
            assert_eq!(request.body, "{}");
            state.image = None;
            status(204, "")
        }
        _ => status(404, "<html>Not Found</html>"),
    }
}

/// Another maker's controller, with two systems of which the second fails.
fn other(request: &Request, _: &mut State) -> Answer {
    match request.path.as_str() {
        "/redfish/v1/" => root(""),
        "/redfish/v1/Systems" => collection(&[
            "/redfish/v1/Systems/1".to_owned(),
            "/redfish/v1/Systems/2".to_owned(),
        ]),
        "/redfish/v1/Systems/1" => ok(
            r##"{"Id":"1","Name":"blade-1","PowerState":"Off","Manufacturer":"HPE",
            "Model":"ProLiant DL380 Gen10","SerialNumber":"CZ1","SKU":"868703-B21",
            "Actions":{"#ComputerSystem.Reset":{"target":"/redfish/v1/Systems/1/Actions/ComputerSystem.Reset",
            "@Redfish.ActionInfo":"/redfish/v1/Systems/1/ResetActionInfo"}}}"##,
        ),
        "/redfish/v1/Systems/1/ResetActionInfo" => {
            ok(r#"{"Parameters":[{"Name":"ResetType","AllowableValues":["On","ForceOff"]}]}"#)
        }
        "/redfish/v1/Systems/2" => {
            status(500, r#"{"error":{"message":"The blade does not answer."}}"#)
        }
        _ => status(404, ""),
    }
}

// --- a search ----------------------------------------------------------------

/// Somebody who trusts the certificate and gives these accounts, one after the other.
fn person(accounts: &[(&str, &str)]) -> (Object<dyn Asker>, Arc<Questions>) {
    let left: Vec<(String, String)> = accounts
        .iter()
        .map(|(user, password)| ((*user).to_owned(), (*password).to_owned()))
        .collect();
    let left = Mutex::new(left.into_iter());
    FakeAsker::answering("ana", move |question| {
        if question.identity.is_some() {
            return FakeAnswer::Trusts;
        }
        match left.lock().unwrap().next() {
            Some((user, password)) => {
                FakeAnswer::Fills(vec![("username", user), ("password", password)])
            }
            None => FakeAnswer::Ends("declined"),
        }
    })
}

fn nobody() -> Object<dyn Asker> {
    Asker::into_object(Nobody)
}

#[derive(Default)]
struct Told {
    found: Vec<Found>,
    gone: Vec<String>,
    notices: Vec<Notice>,
    complete: bool,
    ended: Option<Ending>,
}

impl Told {
    fn take(&mut self, news: SearchNews) {
        self.found.extend(news.found);
        self.gone.extend(news.gone);
        self.notices.extend(news.notices);
        self.complete |= news.complete;
        self.ended = self.ended.take().or(news.ended);
    }

    /// What `search` tells until `enough`.
    #[track_caller]
    fn until(&mut self, search: &Object<dyn Search>, enough: impl Fn(&Self) -> bool) {
        let end = Instant::now() + WAIT;
        while !enough(self) {
            assert!(Instant::now() < end, "it never came: {:?}", self.ended);
            self.take(search.next(50).unwrap());
        }
    }

    fn why(&self) -> (&str, &str) {
        let ended = self.ended.as_ref().unwrap();
        (&ended.why, ended.text.as_deref().unwrap_or(""))
    }
}

/// Everything a search that does not watch tells.
fn search(source: &Redfish, asker: Object<dyn Asker>) -> Told {
    let search = source.search(SearchWanted::default(), asker).unwrap();
    let mut told = Told::default();
    told.until(&search, |told| told.ended.is_some());
    told
}

fn watch(source: &Redfish, asker: Object<dyn Asker>) -> Object<dyn Search> {
    source.search(SearchWanted::watching(), asker).unwrap()
}

#[test]
fn a_dell_is_told_with_both_of_its_consoles() {
    let controller = serve(idrac);
    let mut config = controller.config();
    config.fingerprint = None;
    let (asker, questions) = person(&[]);
    let told = search(&Redfish::try_from(config).unwrap(), asker);

    assert_eq!(told.why(), (ending::EXITED, ""));
    assert!(told.complete && told.notices.is_empty());
    let asked = questions.asked();
    assert_eq!(asked.len(), 1, "the settings have the account");
    let identity = asked[0].identity.as_ref().unwrap();
    assert_eq!(identity.fingerprint, controller.fingerprint);
    assert_eq!(identity.machine, format!("127.0.0.1:{}", controller.port));

    let [found] = &told.found[..] else {
        panic!("{:?}", told.found);
    };
    let authority = format!("127.0.0.1:{}", controller.port);
    assert_eq!(found.id, format!("redfish/{authority}{ONE}"));
    assert_eq!(found.name, "attic");
    assert_eq!(found.group.as_deref(), Some(authority.as_str()));
    assert_eq!(found.detail.as_deref(), Some("Dell Inc. PowerEdge R440"));
    assert_eq!(found.state.as_deref(), Some("on, ok"));
    assert_eq!(found.tags, ["serial:CN747", "service_tag:ABC1234"]);
    assert_eq!(found.advice, None);
    let ways: Vec<_> = found
        .ways
        .iter()
        .map(|way| (way.address.as_str(), way.shows.as_deref().unwrap()))
        .collect();
    assert_eq!(
        ways,
        [
            (&*format!("vnc+idrac://root@{authority}"), "desktop"),
            ("ipmi://root@127.0.0.1", "terminal"),
        ]
    );
    assert!(!format!("{found:?}").contains("calvin"));

    // The root without an account; each of the others signed by itself, and no session opened.
    let seen = controller.seen();
    assert_eq!(seen[0].path, "/redfish/v1/");
    assert_eq!(seen[0].authorization, None);
    assert!(
        seen[1..]
            .iter()
            .all(|r| r.authorization.as_deref() == Some(RIGHT))
    );
    assert!(seen.iter().all(|r| r.method == "GET"));
}

#[test]
fn another_makers_systems_are_told_without_a_way_and_a_failed_one_beside_them() {
    let controller = serve(other);
    let told = search(&controller.source(), nobody());

    assert_eq!(told.why(), (ending::EXITED, ""));
    let [found] = &told.found[..] else {
        panic!("{:?}", told.found);
    };
    assert_eq!(found.name, "blade-1");
    assert_eq!(found.state.as_deref(), Some("off"));
    assert_eq!(found.detail.as_deref(), Some("HPE ProLiant DL380 Gen10"));
    assert_eq!(found.tags, ["serial:CZ1"], "a SKU is a tag of a Dell alone");
    assert!(found.ways.is_empty());
    assert!(
        found
            .advice
            .as_deref()
            .unwrap()
            .contains("no console protocol")
    );
    let [notice] = &told.notices[..] else {
        panic!("{:?}", told.notices);
    };
    assert_eq!(notice.code, "system_unreadable");
    assert!(
        notice.text.contains("system 2") && notice.text.contains("The blade does not answer."),
        "{}",
        notice.text
    );
}

#[test]
fn an_account_the_settings_lack_is_asked_for_until_it_is_right() {
    let controller = serve(idrac);
    let mut config = controller.config();
    (config.user, config.password) = (None, None);
    let source = Redfish::try_from(config).unwrap();
    let (asker, questions) = person(&[("root", "wrong"), ("root", "calvin")]);
    let told = search(&source, asker);
    assert_eq!(told.why(), (ending::EXITED, ""));
    let asked = questions.asked();
    assert_eq!(asked.len(), 2);
    assert!(!asked[0].again && asked[1].again);
    assert_eq!(
        told.found[0].ways[1].address, "ipmi://root@127.0.0.1",
        "the name that was given stands in the address"
    );

    let controller = serve(idrac);
    let mut config = controller.config();
    config.password = None;
    let source = Redfish::try_from(config).unwrap();
    let wrong = [
        ("root", "one"),
        ("root", "two"),
        ("root", "three"),
        ("root", "four"),
    ];
    let (asker, questions) = person(&wrong);
    let told = search(&source, asker);
    let (why, words) = told.why();
    assert_eq!(why, ending::REFUSED);
    assert!(words.contains("wrong account"), "{words}");
    assert!(!words.contains("three"), "{words}");
    assert_eq!(questions.asked().len(), 3);
    assert_eq!(controller.signed().len(), 3, "an account locks after a few");
}

#[test]
fn a_wrong_password_of_the_settings_is_sent_once() {
    let controller = serve(idrac);
    let mut config = controller.config();
    config.password = Some("hunter2".to_owned());
    let (asker, questions) = person(&[("root", "calvin")]);
    let told = search(&Redfish::try_from(config).unwrap(), asker);
    let (why, words) = told.why();
    assert_eq!(why, ending::REFUSED);
    assert!(words.contains("wrong account"), "{words}");
    assert!(!words.contains("hunter2"), "{words}");
    assert!(questions.asked().is_empty());
    assert_eq!(controller.signed().len(), 1);
    assert!(told.found.is_empty() && !told.complete);
}

#[test]
fn a_role_that_is_too_narrow_is_not_called_a_wrong_password() {
    let controller = serve(idrac);
    controller.change(|state| state.refusal = Some(403));
    let told = search(&controller.source(), nobody());
    let (why, words) = told.why();
    assert_eq!(why, ending::REFUSED);
    assert!(
        words.contains("role") && !words.contains("wrong account"),
        "{words}"
    );

    // Listed and not readable: the same, and no empty result.
    let controller = serve(|request, state| match request.path.as_str() {
        ONE => status(403, ""),
        _ => idrac(request, state),
    });
    let told = search(&controller.source(), nobody());
    assert_eq!(told.why().0, ending::REFUSED);
    assert!(told.why().1.contains("role"), "{}", told.why().1);
}

#[test]
fn without_anybody_to_ask_it_says_what_is_missing() {
    let controller = serve(idrac);
    let mut config = controller.config();
    config.fingerprint = None;
    let told = search(&Redfish::try_from(config).unwrap(), nobody());
    let (why, words) = told.why();
    assert_eq!(why, ending::REFUSED);
    assert!(
        words.contains("not trusted") && words.contains(&controller.fingerprint),
        "{words}"
    );
    assert!(controller.seen().is_empty(), "nothing is sent to it");

    for (user, password, missing) in [
        (None, None, "set `user` and `password`"),
        (Some("root"), None, "set `password`"),
        (None, Some("calvin"), "set `user`"),
    ] {
        let mut config = controller.config();
        config.user = user.map(str::to_owned);
        config.password = password.map(str::to_owned);
        let told = search(&Redfish::try_from(config).unwrap(), nobody());
        let (why, words) = told.why();
        assert_eq!(why, ending::REFUSED);
        assert!(words.contains(missing), "{words}");
    }
    assert!(controller.signed().is_empty());
}

#[test]
fn a_certificate_that_is_not_the_known_one_is_refused() {
    let controller = serve(idrac);
    let mut config = controller.config();
    config.fingerprint = Some(format!("sha256:{}", "ab".repeat(32)));
    let (asker, questions) = person(&[]);
    let told = search(&Redfish::try_from(config).unwrap(), asker);
    let (why, words) = told.why();
    assert_eq!(why, ending::REFUSED);
    assert!(words.contains("not the machine"), "{words}");
    assert!(questions.asked().is_empty());
    assert!(controller.seen().is_empty());

    // Told to look at nothing, it asks nothing.
    let mut config = controller.config();
    (config.tls, config.fingerprint) = ("insecure".to_owned(), None);
    let told = search(&Redfish::try_from(config).unwrap(), nobody());
    assert_eq!(told.why().0, ending::EXITED);
}

/// How a search ends at a place whose settings are otherwise a controller's.
fn lost_at(port: u16, fingerprint: &str) -> String {
    let controller = serve(idrac);
    let mut config = controller.config();
    config.port = port;
    config.fingerprint = Some(fingerprint.to_owned());
    let told = search(&Redfish::try_from(config).unwrap(), nobody());
    let (why, words) = told.why();
    assert_eq!(why, ending::LOST, "{words}");
    words.to_owned()
}

#[test]
fn nothing_there_and_something_else_there_are_told_apart() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let any = format!("sha256:{}", "0".repeat(64));
    let words = lost_at(port, &any);
    assert!(words.contains("nothing answers there"), "{words}");

    // One that speaks no TLS.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.write_all(b"SSH-2.0-OpenSSH_9.9\r\n");
            let _ = stream.read(&mut [0; 1024]);
        }
    });
    let words = lost_at(port, &any);
    assert!(words.contains("not a Redfish service"), "{words}");

    for (code, page) in [
        (404, "<html>Not Found</html>"),
        (200, "<html>Welcome</html>"),
        (200, r#"{"Name":"some other API"}"#),
        (200, "[1,2]"),
        (401, ""),
    ] {
        let web = serve(move |_, _| status(code, page));
        let told = search(&web.source(), nobody());
        let (why, words) = told.why();
        assert_eq!(why, ending::LOST, "{words}");
        assert!(words.contains("not a Redfish service"), "{words}");
        assert!(web.signed().is_empty(), "it gets no password");
    }
}

#[test]
fn an_answer_that_is_slow_or_endless_is_given_up() {
    let slow = serve(|request, state| match request.path.as_str() {
        "/redfish/v1/Systems" => Answer {
            status: 200,
            headers: Vec::new(),
            body: Body::Late(Duration::from_secs(5)),
        },
        _ => idrac(request, state),
    });
    let mut config = slow.config();
    config.timeout = Interval::from_secs(1);
    let start = Instant::now();
    let told = search(&Redfish::try_from(config).unwrap(), nobody());
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(told.why().1.contains("in time"), "{}", told.why().1);

    let endless = serve(|request, state| match request.path.as_str() {
        "/redfish/v1/Systems" => Answer {
            status: 200,
            headers: Vec::new(),
            body: Body::Endless,
        },
        _ => idrac(request, state),
    });
    let told = search(&endless.source(), nobody());
    assert!(told.why().1.contains("longer than"), "{}", told.why().1);

    // Pages of a collection that never end.
    let pages = serve(|request, state| {
        let path = request.path.as_str();
        match path.strip_prefix("/redfish/v1/Systems?page=") {
            None if path != "/redfish/v1/Systems" => idrac(request, state),
            page => {
                let next: u32 = page.map_or(0, |page| page.parse().unwrap()) + 1;
                ok(format!(
                    r#"{{"Members":[],"Members@odata.nextLink":"/redfish/v1/Systems?page={next}"}}"#
                ))
            }
        }
    });
    let told = search(&pages.source(), nobody());
    assert!(told.why().1.contains("more links"), "{}", told.why().1);
}

#[test]
fn nothing_is_followed_to_another_host() {
    let elsewhere = serve(idrac);
    let away = format!("https://127.0.0.1:{}/redfish/v1/Systems", elsewhere.port);
    for member in [false, true] {
        let to = away.clone();
        let controller = serve(move |request, state| match request.path.as_str() {
            "/redfish/v1/Systems" if member => collection(std::slice::from_ref(&to)),
            "/redfish/v1/Systems" => moved(&to),
            _ => idrac(request, state),
        });
        let told = search(&controller.source(), nobody());
        assert!(told.why().1.contains("another host"), "{}", told.why().1);
    }
    assert!(
        elsewhere.seen().is_empty(),
        "neither a request nor a password"
    );

    // On its own host, one is followed.
    let controller = serve(|request, state| match request.path.as_str() {
        "/redfish/v1/Systems" => moved("/redfish/v1/Systems/"),
        "/redfish/v1/Systems/" => collection(&state.systems),
        _ => idrac(request, state),
    });
    let told = search(&controller.source(), nobody());
    assert_eq!(told.found.len(), 1, "{:?}", told.why());
}

#[test]
fn a_search_that_watches_tells_what_changes_and_goes() {
    let controller = serve(idrac);
    let search = watch(&controller.source(), nobody());
    let mut told = Told::default();
    told.until(&search, |told| told.complete);
    assert_eq!(told.found.len(), 1);
    assert!(told.ended.is_none());

    // Nothing changed, so nothing is told, however often it asks.
    let reads = controller.seen().len();
    let end = Instant::now() + WAIT;
    while controller.seen().len() < reads + 9 {
        assert!(Instant::now() < end, "it did not ask again");
        assert!(search.next(50).unwrap().is_empty());
    }

    controller.change(|state| state.power = "Off".to_owned());
    told.until(&search, |told| told.found.len() == 2);
    assert_eq!(told.found[1].id, told.found[0].id);
    assert_eq!(told.found[1].state.as_deref(), Some("off, ok"));

    // A round that fails is told once, and the search goes on.
    controller.change(|state| state.refusal = Some(500));
    told.until(&search, |told| !told.notices.is_empty());
    for _ in 0..10 {
        told.take(search.next(100).unwrap());
    }
    assert_eq!(told.notices.len(), 1, "{:?}", told.notices);
    assert!(told.ended.is_none() && told.gone.is_empty());

    controller.change(|state| {
        state.refusal = None;
        state.systems = Vec::new();
    });
    told.until(&search, |told| !told.gone.is_empty());
    assert_eq!(told.gone, [told.found[0].id.clone()]);

    // The password was changed: it is not sent again and again.
    controller.change(|state| state.refusal = Some(401));
    told.until(&search, |told| told.ended.is_some());
    assert_eq!(told.why().0, ending::REFUSED);
    let signed = controller.signed().len();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(controller.signed().len(), signed);
}

#[test]
fn a_system_that_stays_unreadable_is_told_once() {
    let controller = serve(other);
    let search = watch(&controller.source(), nobody());
    let mut told = Told::default();
    told.until(&search, |told| told.complete);
    let reads = controller.seen().len();
    let end = Instant::now() + WAIT;
    while controller.seen().len() < reads + 12 {
        assert!(Instant::now() < end, "it did not ask again");
        told.take(search.next(50).unwrap());
    }
    assert_eq!(told.notices.len(), 1, "{:?}", told.notices);
    assert_eq!(told.found.len(), 1);
}

#[test]
fn a_search_that_is_let_go_of_stops_asking() {
    let controller = serve(idrac);
    let search = watch(&controller.source(), nobody());
    Told::default().until(&search, |told| told.complete);
    drop(search);
    thread::sleep(Duration::from_millis(500));
    let reads = controller.seen().len();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(controller.seen().len(), reads);
}

#[test]
fn a_certificate_that_was_trusted_is_asked_about_once() {
    let controller = serve(idrac);
    let mut config = controller.config();
    config.fingerprint = None;
    let (asker, questions) = person(&[]);
    let search = watch(&Redfish::try_from(config).unwrap(), asker);
    Told::default().until(&search, |told| told.complete);
    let reads = controller.seen().len();
    let end = Instant::now() + WAIT;
    while controller.seen().len() < reads + 9 {
        assert!(Instant::now() < end, "it did not ask again");
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(questions.asked().len(), 1);
}

// --- power -------------------------------------------------------------------

fn error<T: std::fmt::Debug>(answer: Result<T, ProviderError>) -> (Status, String) {
    let why = answer.unwrap_err();
    (why.status, why.message().to_string())
}

#[test]
fn power_does_what_the_system_allows() {
    let controller = serve(idrac);
    let source = controller.source();
    let info = PowerSource::describe(&source).unwrap();
    assert!(info.available, "{:?}", info.reason);
    assert_eq!(
        info.offers,
        ["status", "on", "off", "soft_off", "cycle", "reset", "nmi"]
    );
    assert!(info.lacks.is_empty());

    let state = source.state().unwrap();
    assert_eq!((state.state.as_str(), state.done), ("on", true));
    // What is already so is not asked of the controller, which would refuse it.
    assert_eq!(source.act(action::ON).unwrap().state, "on");
    assert!(controller.posts().is_empty());

    // The state is read until the action shows in it.
    let off = source.act(action::SOFT_OFF).unwrap();
    assert_eq!((off.state.as_str(), off.done), ("off", true));
    let on = source.act(action::ON).unwrap();
    assert_eq!((on.state.as_str(), on.done), ("on", true));
    for word in [action::RESET, action::CYCLE, action::OFF, action::NMI] {
        controller.change(|state| state.power = "On".to_owned());
        source.act(word).unwrap();
    }
    let target = format!("{ONE}/Actions/ComputerSystem.Reset");
    let sent: Vec<_> = controller
        .posts()
        .into_iter()
        .map(|(path, body)| {
            assert_eq!(path, target);
            body
        })
        .collect();
    let types = [
        "GracefulShutdown",
        "On",
        "ForceRestart",
        "PowerCycle",
        "ForceOff",
        "Nmi",
    ];
    assert_eq!(
        sent,
        types.map(|kind| format!(r#"{{"ResetType":"{kind}"}}"#))
    );

    let (status, words) = error(source.act("sleep"));
    assert_eq!(status, Status::GUATIAO_ERR_BAD_VALUE);
    assert!(words.contains("sleep"), "{words}");
}

#[test]
fn what_the_system_does_not_list_is_unsupported_in_words() {
    let controller = serve(other);
    let mut config = controller.config();
    config.system = Some("1".to_owned());
    let source = Redfish::try_from(config).unwrap();
    let info = PowerSource::describe(&source).unwrap();
    assert_eq!(info.offers, ["status", "on", "off"]);
    assert_eq!(info.lacks, ["soft_off", "cycle", "reset", "nmi"]);
    let (status, words) = error(source.act(action::CYCLE));
    assert_eq!(status, Status::GUATIAO_ERR_UNSUPPORTED);
    assert!(
        words.contains("PowerCycle") && words.contains("On, ForceOff"),
        "{words}"
    );
    assert_eq!(source.state().unwrap().state, "off");
    assert!(controller.posts().is_empty());
}

#[test]
fn with_several_systems_the_settings_say_which() {
    let controller = serve(other);
    let (status, words) = error(controller.source().state());
    assert_eq!(status, Status::GUATIAO_ERR_BAD_VALUE);
    assert!(words.contains("set `system` to one of 1, 2"), "{words}");

    let mut config = controller.config();
    config.system = Some("9".to_owned());
    let (status, words) = error(Redfish::try_from(config).unwrap().state());
    assert_eq!(status, Status::GUATIAO_ERR_NOT_FOUND, "{words}");

    let mut config = controller.config();
    config.system = Some("/redfish/v1/Systems/1".to_owned());
    assert_eq!(
        Redfish::try_from(config).unwrap().state().unwrap().state,
        "off"
    );
}

#[test]
fn power_and_media_without_an_account_or_a_certificate_say_so() {
    let controller = serve(idrac);
    let mut config = controller.config();
    config.password = None;
    let source = Redfish::try_from(config).unwrap();
    for info in [
        PowerSource::describe(&source).unwrap(),
        MediaSource::describe(&source).unwrap(),
    ] {
        assert!(!info.available);
        assert!(info.reason.unwrap().contains("set `password`"));
    }
    let (status, words) = error(source.state());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED, "{words}");

    let mut config = controller.config();
    config.fingerprint = None;
    let (status, words) = error(Redfish::try_from(config).unwrap().status());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains(&controller.fingerprint), "{words}");
    assert!(controller.signed().is_empty());
}

// --- media -------------------------------------------------------------------

#[test]
fn an_image_is_inserted_by_its_address_and_ejected() {
    let controller = serve(idrac);
    let source = controller.source();
    let info = MediaSource::describe(&source).unwrap();
    assert_eq!(info.offers, ["status", "insert_url", "eject"]);
    assert_eq!(info.lacks, ["insert_reader"]);
    let slots = source.status().unwrap();
    let names: Vec<_> = slots.iter().map(|slot| slot.slot.as_str()).collect();
    assert_eq!(names, ["CD", "RemovableDisk"]);
    assert!(
        slots
            .iter()
            .all(|slot| !slot.inserted && slot.image.is_none())
    );

    let url = "https://ana:s3cret@files.example/install.iso?token=t0k3n";
    let held = source.insert_url("CD", url).unwrap();
    assert!(held.inserted);
    assert_eq!(
        held.image.as_deref(),
        Some("https://ana@files.example/install.iso")
    );
    assert_eq!(controller.posts()[0].1, format!(r#"{{"Image":"{url}"}}"#));

    let (status, words) = error(source.insert_url("CD", url));
    assert_eq!(status, Status::GUATIAO_ERR_BUSY);
    assert!(!words.contains("s3cret"), "{words}");

    let empty = source.eject("CD").unwrap();
    assert!(!empty.inserted && empty.image.is_none());
    assert_eq!(controller.posts().len(), 2);
    source.eject("CD").unwrap();
    assert_eq!(controller.posts().len(), 2, "an empty slot is left alone");

    assert_eq!(
        error(source.eject("floppy")).0,
        Status::GUATIAO_ERR_NOT_FOUND
    );
    assert_eq!(
        error(source.insert_url("floppy", url)).0,
        Status::GUATIAO_ERR_NOT_FOUND
    );
}

#[test]
fn an_image_that_is_refused_keeps_its_password_to_itself() {
    let controller = serve(idrac);
    let source = controller.source();
    let (status, words) =
        error(source.insert_url("CD", "https://ana:s3cret@files.example/missing.iso"));
    assert_eq!(status, Status::GUATIAO_ERR_INTERNAL);
    assert!(words.contains("Unable to locate"), "{words}");
    assert!(!words.contains("s3cret"), "{words}");

    for image in ["install.iso", "s3cret", "https://files.example/a b.iso"] {
        let (status, words) = error(source.insert_url("CD", image));
        assert_eq!(status, Status::GUATIAO_ERR_BAD_VALUE);
        assert!(!words.contains("s3cret"), "{words}");
    }
}

#[test]
fn a_controller_without_virtual_media_says_so() {
    let controller = serve(other);
    let mut config = controller.config();
    config.system = Some("1".to_owned());
    let source = Redfish::try_from(config).unwrap();
    let info = MediaSource::describe(&source).unwrap();
    assert!(!info.available);
    assert!(info.reason.unwrap().contains("no virtual media"));
    assert_eq!(error(source.status()).0, Status::GUATIAO_ERR_UNSUPPORTED);
}

// --- the kinds ---------------------------------------------------------------

#[test]
fn the_contract_of_discovery() {
    let controller = serve(idrac);
    contract::discovery(&controller.source(), &ContractSettings::default());
}

#[test]
fn the_contract_of_power() {
    let controller = serve(idrac);
    let settings = ContractSettings {
        power_actions: &action::ACTIONS,
        ..ContractSettings::default()
    };
    contract::power(&controller.source(), &settings);
}

#[test]
fn the_contract_of_media() {
    let controller = serve(idrac);
    contract::media(&controller.source(), &ContractSettings::default());
}

#[test]
fn one_provider_serves_the_three_kinds_and_hides_its_password() {
    let controller = serve(idrac);
    let mut registry = Registry::new("test", "0");
    registry
        .register_local("bohio-redfish", bohio_redfish::library)
        .unwrap();
    let mut config = Map::new();
    config.set("host", Value::from("127.0.0.1"));
    config.set("port", Value::from(i64::from(controller.port)));
    config.set("user", Value::from("root"));
    config.set("password", Value::from("calvin"));
    config.set("fingerprint", Value::from(controller.fingerprint.as_str()));
    let config: Value = config.into();

    let power = registry
        .offer::<dyn PowerSource>("redfish")
        .unwrap()
        .unwrap();
    let schema =
        bohio_api::guatiao::schema::SchemaRef::new(power.config_schema().unwrap()).unwrap();
    assert!(schema.find("password").unwrap().is_sensitive());
    assert_eq!(
        power.instantiate(&config).unwrap().state().unwrap().state,
        "on"
    );
    let media = registry
        .offer::<dyn MediaSource>("redfish")
        .unwrap()
        .unwrap();
    assert_eq!(
        media.instantiate(&config).unwrap().status().unwrap().len(),
        2
    );
    let found = registry.offer::<dyn DiscoverySource>("redfish").unwrap();
    assert!(found.is_ok());
}
