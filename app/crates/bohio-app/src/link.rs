//! Reaching a node and proving both ends.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bohio_client::Error;
use bohio_client::connect::Connection;
use bohio_client::dial::Endpoint;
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
    pub(crate) endpoint: &'a Endpoint,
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
            let words = format!("could not connect to {}: {failure}", reach.address);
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

fn dial(endpoint: &Endpoint, identity: &Identity, trust: Trust) -> Result<Connection, Error> {
    let proof = Proof::builder(identity.clone())
        .responders(trust)
        .build()
        .map_err(|error| Error::Link(error.to_string()))?;
    Connection::connect(endpoint, DIAL, &proof, &Settings::default())
}
