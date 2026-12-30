//! Reaching a node and proving both ends.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bohio_client::Error;
use bohio_client::connect::Connection;
use bohio_client::dial::{Address, Carrier, Carriers, OpenError};
use bohio_client::link::Settings;
use cabuya::auth::{Identity, Method, Proof, Trust};
use coqui_peer::storage::Folder;
use coqui_peer::{KeyMaterial, PeerId};
use coqui_transport::Failure;

use crate::model::Ending;

/// How long the node's address may take to answer.
const DIAL: Duration = Duration::from_secs(10);

/// Why a session is over, or was never opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Over {
    pub(crate) ending: Ending,
    pub(crate) code: Option<i32>,
    pub(crate) words: String,
}

impl Over {
    pub(crate) fn new(ending: Ending, words: impl Into<String>) -> Self {
        Self {
            ending,
            code: None,
            words: words.into(),
        }
    }

    /// An open session of `node` whose stream failed.
    pub(crate) fn lost(node: &PeerId, error: &Error) -> Self {
        match error {
            Error::Remote(body) => Self::new(Ending::ByNode, body.to_string()),
            error => Self::new(
                Ending::Lost,
                format!("the link to the node {node} was lost: {error}"),
            ),
        }
    }
}

/// The key this side proves itself with, made when the file is not there.
pub(crate) fn identity(path: &Path) -> Result<Identity, String> {
    let shown = path.display();
    // An existing key keeps its own method; only a new one is given the default.
    let unusable =
        |error: &dyn std::fmt::Display| format!("the key file {shown} cannot be used: {error}");
    let (folder, name) = Folder::of_file(path).map_err(|error| unusable(&error))?;
    let kept = Identity::read(&folder, &name).map_err(|error| unusable(&error))?;
    match kept {
        Some(identity) => Ok(identity),
        None => Identity::open_or_create(&folder, &name, Method::DEFAULT)
            .map_err(|error| format!("a key could not be kept in {shown}: {error}")),
    }
}

/// Where to go, who as, and who must be there.
pub(crate) struct Reach<'a> {
    pub(crate) endpoint: &'a Address,
    /// The address as the person wrote it.
    pub(crate) address: &'a str,
    pub(crate) identity: &'a Identity,
    /// The only id to accept, without a question.
    pub(crate) expected: Option<PeerId>,
    /// What the node must allow, as `bohio peer approve` writes it.
    pub(crate) needs: &'static str,
}

/// Connects and makes the first request, `first`; `ask` decides on a node nothing vouches for.
///
/// The question is put while the handshake waits, and the node bounds how long a handshake may take, so a person who
/// thinks about it outlasts the connection. Their yes then opens a second one, which admits exactly the key they were
/// shown. The first request is part of the attempt because this side ends the handshake by sending: a node that had
/// left by then, or that does not know this side's key, is only noticed by what follows.
pub(crate) fn open<T>(
    reach: &Reach<'_>,
    ask: impl Fn(PeerId) -> bool + Send + Sync + 'static,
    first: impl Fn(&Connection) -> Result<T, Error>,
) -> Result<(Connection, T), Over> {
    let expected = reach.expected;
    let answered: Arc<Mutex<Option<(PeerId, bool)>>> = Arc::default();
    let asked = Trust::asked({
        let answered = Arc::clone(&answered);
        move |key: &KeyMaterial, _, _| {
            let node = key.id();
            let trusted = expected.map_or_else(|| ask(node), |only| only == node);
            *answered.lock().unwrap_or_else(PoisonError::into_inner) = Some((node, trusted));
            trusted
        }
    });
    let attempt = |trust| {
        let connection = dial(reach.endpoint, reach.identity, trust)?;
        let made = first(&connection)?;
        Ok((connection, made))
    };
    let failure = match attempt(asked) {
        Ok(opened) => return Ok(opened),
        Err(failure) => failure,
    };
    let answered = *answered.lock().unwrap_or_else(PoisonError::into_inner);
    let node = match (answered, expected) {
        (None, _) => {
            let why = match &failure {
                Error::Unreached(error) => not_reached(error),
                other => other.to_string(),
            };
            let words = format!("could not connect to {}: {why}", reach.address);
            return Err(Over::new(Ending::Unreachable, words));
        }
        (Some((node, false)), Some(only)) => {
            let words = format!(
                "the node at {} proved the id {node}, not the expected {only}",
                reach.address
            );
            return Err(Over::new(Ending::NotTrusted, words));
        }
        (Some((node, false)), None) => {
            let words = format!("the node {node} is not trusted");
            return Err(Over::new(Ending::NotTrusted, words));
        }
        (Some((node, true)), _) => node,
    };
    let failure = if ended(&failure) {
        match attempt(Trust::pinned([node])) {
            Ok(opened) => return Ok(opened),
            Err(failure) => failure,
        }
    } else {
        failure
    };
    Err(refusal(
        &failure,
        &node,
        &reach.identity.peer_id(),
        reach.needs,
    ))
}

/// Why nothing was reached, for a person. The details go to the log.
fn not_reached(error: &OpenError) -> String {
    tracing::info!("a node was not reached: {error}");
    match error {
        OpenError::Unresolved(_) => "no address was found for that name".to_owned(),
        OpenError::Failed(tried) => match error.failure() {
            Failure::Timeout => "it did not answer in time".to_owned(),
            Failure::Certificate => format!(
                "its certificate is not trusted: {}",
                tried.last().map_or("", |tried| tried.why.as_str())
            ),
            _ => "nothing answers there".to_owned(),
        },
        other => other.to_string(),
    }
}

/// Whether `error` says the link ended, rather than what the node answered.
pub(crate) fn ended(error: &Error) -> bool {
    matches!(
        error,
        Error::Closed | Error::Link(_) | Error::Transport(Failure::PathLost)
    )
}

/// Why the node opened nothing, in its own words where it gave any.
fn refusal(error: &Error, node: &PeerId, client: &PeerId, needs: &str) -> Over {
    match error {
        Error::Remote(body) => Over::new(Ending::Refused, body.to_string()),
        Error::Unreached(error) => Over::new(
            Ending::Unreachable,
            format!(
                "the node {node} was there and is not now: {}",
                not_reached(error)
            ),
        ),
        Error::Transport(Failure::Permission) => Over::new(
            Ending::Refused,
            format!(
                "the node {node} does not allow this client to do that. Allow it there: in Bohío under Sharing, or with \
                 bohio peer approve {client} --add --allow {needs}"
            ),
        ),
        error if ended(error) => Over::new(
            Ending::Refused,
            format!(
                "the node {node} ended the link, which it does without a word to a client it has \
                 not accepted. Approve this one there: in Bohío under Sharing, or with \
                 bohio peer approve {client} --allow {needs}"
            ),
        ),
        error => Over::new(
            Ending::Failed,
            format!("the node {node} did not open that: {error}"),
        ),
    }
}

fn dial(endpoint: &Address, identity: &Identity, trust: Trust) -> Result<Connection, Error> {
    let proof = Proof::builder(identity.clone())
        .responders(trust)
        .build()
        .map_err(|error| Error::Link(error.to_string()))?;
    let settings = Settings::default();
    let mut opening = settings.opening();
    opening.within = DIAL;
    // Neither a device nor a program of this machine: the address may be somebody else's words.
    opening.carriers = Carriers::of([Carrier::Tcp, Carrier::WebSocket, Carrier::WebTransport]);
    Connection::connect(endpoint, &opening, &proof, &settings)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    use bohio::config::ListenConfig;
    use bohio_client::dial::{Address, open};
    use bohio_client::link::Settings;

    /// What a person reads of an address that is not opened within `within`.
    fn read(address: &str, within: Duration) -> String {
        let mut opening = Settings::default().opening();
        opening.within = within;
        let address = Address::parse(address).expect("an address");
        match open(&address, &opening) {
            Ok(_) => panic!("{address} was opened"),
            Err(error) => super::not_reached(&error),
        }
    }

    #[test]
    fn a_name_nobody_has_is_told_as_that() {
        assert_eq!(
            read("tcp://nowhere.invalid:7620", Duration::from_secs(10)),
            "no address was found for that name"
        );
    }

    #[test]
    fn a_refused_connection_and_one_without_an_answer_are_told_apart() {
        let silent = TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = format!("ws://{}", silent.local_addr().expect("its address"));
        assert_eq!(
            read(&at, Duration::from_millis(300)),
            "it did not answer in time"
        );
        drop(silent);
        assert_eq!(read(&at, Duration::from_secs(10)), "nothing answers there");
    }

    #[test]
    fn a_certificate_that_is_not_trusted_is_told_with_the_certificate() {
        let entry = ListenConfig {
            endpoint: "webtransport://127.0.0.1:0".to_owned(),
            ..ListenConfig::default()
        };
        let listener = bohio::listen::bind(&entry, &Settings::default(), None).expect("it listens");
        let hash = listener.certificate_hash().expect("a certificate it made");
        let at = listener.address().to_string();
        let dialing = thread::spawn(move || read(&at, Duration::from_secs(10)));
        while !dialing.is_finished() {
            // The handshake is run, as a node does: a connection dropped before it shows no certificate.
            if let Ok(Some(arrival)) = listener.accept(Duration::from_millis(50)) {
                let _ = arrival.open();
            }
        }
        let words = dialing.join().expect("it is refused");
        assert!(
            words.starts_with("its certificate is not trusted: ") && words.contains(&hash),
            "{words}"
        );
    }
}
