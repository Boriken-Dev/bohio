//! A connection that goes through a relay: another kept connection, a Bohío node or an ssh machine. The relay carries
//! its bytes from a port of this computer to where it is, and is given nothing of it.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use bohio_api::ask::Question;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::vocab::ask as word;
use bohio_api::{Asked, Asker};
use bohio_app_collection::{Resolved, Shelf};
use bohio_client::Error;
use bohio_client::connect::Connection;
use bohio_client::forward::{self, ForwardSettings};
use bohio_ssh::{Ssh, SshSettings};
use cabuya::auth::Identity;
use coqui_transport::Failure;
use guatiao::FromValue;

use crate::address::{self, Place};
use crate::app::{Job, Memory, Session, ToNode, Way};
use crate::behind;
use crate::here::{self, Target};
use crate::link::{self, Over, Reach};
use crate::model::Ending;
use crate::saved;
use crate::vault::Keeper;

/// What a node relay must allow this app.
const NEEDS: &str = "forward.connect";
/// How long a node has to say what it offers.
const WAIT: Duration = Duration::from_secs(20);
/// How often the port looks for a connection, and whether it is to stop.
const POLL: Duration = Duration::from_millis(20);

/// What the person is asked and keeps for one relay: under its own name, not that of what goes through it.
pub(crate) struct Relayed {
    pub(crate) name: String,
    pub(crate) memory: Option<Memory>,
    pub(crate) keeper: Option<Keeper>,
}

impl Relayed {
    /// `question`, saying which machine asks.
    pub(crate) fn told(&self, mut question: Question) -> Question {
        let whose = format!(
            "For the relay {}, which this connection goes through.",
            self.name
        );
        question.detail = Some(match question.detail.take() {
            Some(detail) => format!("{whose} {detail}"),
            None => whose,
        });
        question
    }
}

/// A relay of a connection, as it is kept.
pub(crate) struct Hop {
    pub(crate) kept: bohio_app_collection::Connection,
    pub(crate) resolved: Resolved,
    pub(crate) job: Job,
}

/// The relays the connection `own`, which resolves to `resolved` and opens `target`, goes through: the one that is
/// reached directly first.
///
/// # Errors
///
/// Why it cannot be opened through them, for a person.
pub(crate) fn chain(
    shelf: &Shelf,
    own: &str,
    resolved: &Resolved,
    target: &Job,
    identity: &Identity,
) -> Result<Vec<Hop>, String> {
    let mut seen = vec![own.to_owned()];
    let mut hops = Vec::new();
    let mut next = saved::through(resolved).map(str::to_owned);
    while let Some(id) = next {
        if seen.contains(&id) {
            return Err("the relays of this connection go in a circle".to_owned());
        }
        let kept = shelf
            .connections
            .get(&id)
            .ok_or("the relay of this connection is not among the kept connections")?;
        seen.push(id);
        let resolved = shelf.resolve(kept);
        if resolved.scheme != saved::SCHEME && resolved.scheme != "ssh" {
            return Err(format!(
                "{} is a {} connection, which cannot be a relay: a Bohío node or an ssh machine can",
                kept.name, resolved.scheme
            ));
        }
        let named = |words: String| format!("the relay {}: {words}", kept.name);
        let mut request = saved::request(&resolved).map_err(named)?;
        // Only the way to it is used, whatever it opens by itself.
        request.surface = here::usual(&resolved.scheme);
        let job = Job::new(request, identity.clone()).map_err(|why| named(why.to_string()))?;
        next = saved::through(&resolved).map(str::to_owned);
        hops.push(Hop {
            kept: kept.clone(),
            resolved,
            job,
        });
    }
    hops.reverse();
    if !hops.is_empty() {
        for hop in &hops[1..] {
            let named = |words| format!("the relay {}: {words}", hop.kept.name);
            hop.job.may_go_through().map_err(named)?;
        }
        target.may_go_through()?;
    }
    Ok(hops)
}

/// A relay that is to be opened.
pub(crate) struct Via {
    pub(crate) relay: Arc<Relayed>,
    pub(crate) job: Job,
}

/// A port of this computer that is carried through a relay until this is let go.
pub(crate) struct Carrying {
    at: SocketAddr,
    name: String,
    to: String,
    stop: Arc<AtomicBool>,
    /// Why the last connection was not carried.
    trouble: Arc<Mutex<Option<String>>>,
}

impl Carrying {
    fn trouble(&self) -> Option<String> {
        let why = self.trouble.lock().unwrap_or_else(PoisonError::into_inner);
        why.as_ref().map(|why| {
            format!(
                "the relay {} did not carry the connection to {}: {why}",
                self.name, self.to
            )
        })
    }
}

impl Drop for Carrying {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Opens `relays` in turn, each through the one before it, and has `job` go through the last. It goes there or nowhere.
pub(crate) fn open(
    session: &Arc<Session>,
    relays: Vec<Via>,
    job: &mut Job,
) -> Result<Vec<Carrying>, Over> {
    let mut carried: Vec<Carrying> = Vec::new();
    let mut relays = relays.into_iter().peekable();
    while let Some(mut via) = relays.next() {
        if session.closing() {
            return Err(Over::new(Ending::Closed, ""));
        }
        let name = via.relay.name.clone();
        let next = relays.peek().map_or(&*job, |next| &next.job).place();
        let through = match carried.last() {
            Some(before) => via.job.through(before.at),
            None => Ok(()),
        };
        let opened = through
            .and(next)
            .map_err(|words| Over::new(Ending::Failed, words))
            .and_then(|to| via.carry(session, to))
            .map_err(|over| {
                let over = session.said_no().unwrap_or_else(|| blame(&carried, over));
                Over::new(over.ending, format!("the relay {name}: {}", over.words))
            })?;
        carried.push(opened);
    }
    if let Some(last) = carried.last() {
        job.through(last.at)
            .map_err(|words| Over::new(Ending::Failed, words))?;
    }
    Ok(carried)
}

/// `over`, or that a relay did not carry what was last tried through it.
pub(crate) fn blame(carried: &[Carrying], over: Over) -> Over {
    // Not only the failures: to a protocol with no greeting, a connection that was not carried is one that was closed.
    let kept = matches!(over.ending, Ending::Closed | Ending::NotTrusted);
    match carried.iter().find_map(Carrying::trouble) {
        Some(words) if !kept => Over::new(Ending::Refused, words),
        _ => over,
    }
}

impl Via {
    /// Reaches the relay and listens for what is to go to `to` through it.
    fn carry(self, session: &Arc<Session>, to: Place) -> Result<Carrying, Over> {
        match &self.job.way {
            Way::Here(target) => by_ssh(session, &self.relay, target, to),
            Way::Node(node) => by_node(session, &self.relay, node, to),
        }
    }
}

fn by_ssh(
    session: &Arc<Session>,
    relay: &Arc<Relayed>,
    target: &Target,
    to: Place,
) -> Result<Carrying, Over> {
    let settings = SshSettings::from_value(&target.settings)
        .map_err(|why| Over::new(Ending::Failed, why.to_string()))?;
    let asker = Asker::into_object(Relaying {
        session: Arc::clone(session),
        relay: Arc::clone(relay),
    });
    let ssh = Ssh::attended(settings, asker).map_err(|why| here::refusal(&why))?;
    let connection = ssh.connection().map_err(|why| here::refusal(&why))?;
    // In full: the source tells that to whom it asks, and to nobody else.
    let full = |ssh: &Ssh, why: &ProviderError| {
        let mut over = here::refusal(why);
        if let Some(words) = ssh.trouble() {
            over.words = words;
        }
        over
    };
    connection.connect().map_err(|why| full(&ssh, &why))?;
    session.let_in_relay(relay);
    listen(relay, to, move |stream, to| {
        connection
            .forward_tcp(stream, &to.host, to.port)
            .map_err(|why| full(&ssh, &why).words)
    })
}

fn by_node(
    session: &Arc<Session>,
    relay: &Arc<Relayed>,
    node: &ToNode,
    to: Place,
) -> Result<Carrying, Over> {
    let endpoint =
        address::endpoint(&node.dial).map_err(|words| Over::new(Ending::Unreachable, words))?;
    let reach = Reach {
        endpoint: &endpoint,
        address: &node.address,
        identity: &node.identity,
        expected: node.expected,
        needs: NEEDS,
    };
    let ask = {
        let (session, relay) = (Arc::clone(session), Arc::clone(relay));
        let known_as = node.known_as.clone();
        move |id| session.ask_for(id, &known_as, Some(&relay))
    };
    // A node that does not forward for this app says so here, and not at the first connection.
    let first = |link: &Connection| {
        let offers = link.opener().capabilities(WAIT)?.offers;
        if offers
            .iter()
            .any(|one| one == bohio_proto::protocol::CONNECT)
        {
            Ok(())
        } else {
            Err(Error::Transport(Failure::Permission))
        }
    };
    let link = match &node.machine {
        None => link::open(&reach, ask, first)?.0,
        Some(machine) => {
            let link = machine.open(&reach, ask, |question| {
                session.trusts_for(&question, Some(relay))
            })?;
            first(&link).map_err(|why| behind::refusal(&why, &machine.known_as, NEEDS))?;
            link
        }
    };
    session.let_in_relay(relay);
    let settings = ForwardSettings::default();
    listen(relay, to, move |stream, to| {
        let target = forward::Target::Tcp {
            host: to.host.clone(),
            port: to.port,
        };
        let tunnel = forward::connect(&link, &target, &settings).map_err(|why| match why {
            Error::Transport(Failure::Permission) => {
                format!("it does not allow this app to do that: allow {NEEDS} for it there")
            }
            Error::Remote(body) => body.to_string(),
            why => why.to_string(),
        })?;
        thread::Builder::new()
            .name("app-relayed".to_owned())
            .spawn(move || tunnel.pump_tcp(&stream))
            .map(drop)
            .map_err(|why| why.to_string())
    })
}

/// Listens on a port of this computer and has `carry` take each connection to `to`, until what is answered is let go.
fn listen(
    relay: &Relayed,
    to: Place,
    mut carry: impl FnMut(TcpStream, &Place) -> Result<(), String> + Send + 'static,
) -> Result<Carrying, Over> {
    let failed = |why: std::io::Error| Over::new(Ending::Failed, why.to_string());
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
    listener.set_nonblocking(true).map_err(failed)?;
    let carrying = Carrying {
        at: listener.local_addr().map_err(failed)?,
        name: relay.name.clone(),
        to: address::join("", &to.host, Some(to.port), "")
            .trim_start_matches("://")
            .to_owned(),
        stop: Arc::default(),
        trouble: Arc::default(),
    };
    let (stop, trouble) = (Arc::clone(&carrying.stop), Arc::clone(&carrying.trouble));
    let serve = move || {
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else {
                thread::sleep(POLL);
                continue;
            };
            // Windows hands the listener's mode on to what it takes.
            let held = stream
                .set_nonblocking(false)
                .and_then(|()| stream.try_clone());
            let Ok(held) = held else {
                continue;
            };
            let why = carry(stream, &to).err();
            *trouble.lock().unwrap_or_else(PoisonError::into_inner) = why;
            // Only now does the other end hear of it: why is known by then.
            drop(held);
        }
    };
    thread::Builder::new()
        .name("app-relay".to_owned())
        .spawn(serve)
        .map_err(failed)?;
    Ok(carrying)
}

/// The person who opened a session, as the provider of one of its relays asks them.
struct Relaying {
    session: Arc<Session>,
    relay: Arc<Relayed>,
}

impl Asker for Relaying {
    fn who(&self) -> Result<String, ProviderError> {
        Ok(format!(
            "session {} through {}",
            self.session.id(),
            self.relay.name
        ))
    }

    fn answered_by(&self) -> Result<String, ProviderError> {
        Ok(word::PERSON.to_owned())
    }

    fn ask(&self, question: Question) -> Result<Object<dyn Asked>, ProviderError> {
        let id = self.session.put_for(question, Some(&self.relay));
        Ok(crate::questions::Put::new(&self.session, id).into_object())
    }
}
