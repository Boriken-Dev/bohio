//! The machines another node leads to: how they are looked for, and how one is opened.

use std::sync::Arc;
use std::time::Duration;

use bohio_api::ask::{Identity as Shown, Question};
use bohio_app_collection::RecordForm;
use bohio_client::Error;
use bohio_client::connect::Connection;
use bohio_client::gateway::{self, Change, Reached, Watch};
use bohio_client::link::Settings;
use bohio_proto::gateway::{Machine as Row, Reach as Answers};
use cabuya::auth::Identity;
use coqui_peer::PeerId;
use guatiao::{FromValue, Schema, ToValue, Value};
use guatiao_intake::Form;

use crate::address;
use crate::app::Session;
use crate::link::{self, Over, Reach};
use crate::model::{Ending, Event, Machine, Open, Surface, Way};
use crate::queue::Queue;
use crate::{here, saved};

/// What looks for them, among the providers that look for machines.
pub(crate) const SEEKER: &str = "bohio";
/// What a person calls it.
pub(crate) const SEEKER_NAME: &str = "Another app or node";

/// What a node must allow this side for them.
const NEEDS: &str = "machines";
/// How long the node may take to answer.
const WAIT: Duration = Duration::from_secs(20);
/// How long a machine behind another app may take to open something: somebody may have to type a password there.
pub(crate) const PATIENCE: Duration = Duration::from_secs(150);

/// Where the machines of a source are.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct GatewayOptions {
    /// The host and the port, as in `hut.lan:7630`, where another Bohío app listens, or a whole address such as
    /// `wss://hut.lan/bohio`
    #[schema(title = "Address", min_length = 1)]
    pub address: String,
    /// The id it must prove. Without one the person is asked whether to trust it.
    #[schema(title = "Its id")]
    pub node: Option<String>,
}

impl GatewayOptions {
    /// What listens at `address`, and proves `node`.
    pub(crate) fn new(address: &str, node: Option<&str>) -> Self {
        Self {
            address: address.to_owned(),
            node: node.map(str::to_owned),
        }
    }
}

pub(crate) fn form() -> Result<RecordForm, String> {
    RecordForm::of::<GatewayOptions>().map_err(|error| error.to_string())
}

/// A look at the machines of one gateway.
pub(crate) struct Look {
    /// Its address with the carrier and the port, which it is known by.
    gateway: String,
    expected: Option<PeerId>,
    identity: Identity,
}

impl Look {
    pub(crate) fn new(settings: &Value, identity: Identity) -> Result<Self, String> {
        let settings = GatewayOptions::from_value(settings)
            .map_err(|error| format!("the settings of the source do not read: {error}"))?;
        if address::behind(&settings.address)?.1.is_some() {
            return Err(
                "that is the address of one machine, and not of what leads to it".to_owned(),
            );
        }
        let expected = settings.node.filter(|node| !node.is_empty());
        Ok(Self {
            gateway: address::full(&settings.address)?,
            expected: expected
                .map(|node| node.parse())
                .transpose()
                .map_err(|_| "that is not the id of a node".to_owned())?,
            identity,
        })
    }

    /// Looks, and tells through `asking` what is found, until there is no more or that one is ended.
    pub(crate) fn run(
        &self,
        asking: &Arc<Session>,
        watch: bool,
        wait: Duration,
    ) -> Result<Over, Over> {
        let endpoint = address::endpoint(&self.gateway)
            .map_err(|words| Over::new(Ending::Unreachable, words))?;
        let reach = Reach {
            endpoint: &endpoint,
            address: &self.gateway,
            identity: &self.identity,
            expected: self.expected,
            needs: NEEDS,
        };
        let ask = {
            let (session, known_as) = (Arc::clone(asking), self.gateway.clone());
            move |node| session.ask(node, &known_as)
        };
        // The first of it is part of the attempt: a node that does not allow this says so only then.
        let (link, (news, first)) = link::open(&reach, ask, |link| {
            let news = Watch::start(link)?;
            let first = news.next(Some(WAIT))?;
            Ok((news, first))
        })?;
        let node = link.host();
        let mut next = Ok(first);
        while !asking.closing() {
            match next {
                Ok(Some(change)) => {
                    let all = matches!(change, Change::Complete { .. });
                    asking.tell(|queue| self.told(asking.id(), node, change, queue));
                    if all && !watch {
                        return Ok(Over::new(Ending::Exited, ""));
                    }
                }
                Err(Error::Timeout) => {}
                Ok(None) => return Err(Over::lost(&node, &Error::Closed)),
                Err(error) => return Err(Over::lost(&node, &error)),
            }
            next = news.next(Some(wait));
        }
        Ok(Over::new(Ending::Closed, ""))
    }

    fn told(&self, session: u64, node: PeerId, change: Change, queue: &Queue) {
        match change {
            Change::Machine(row) => match self.machine(node, *row) {
                Ok(machine) => queue.found(session, machine),
                Err(words) => queue.push(Event::Notice { session, words }),
            },
            Change::Left(gone) => queue.gone(session, gone.id),
            Change::Complete { untold } => {
                if untold > 0 {
                    let words = format!("it has {untold} more machines, which it does not list");
                    queue.push(Event::Notice { session, words });
                }
                queue.latest(Event::Looked { session });
            }
            _ => {}
        }
    }

    fn machine(&self, node: PeerId, row: Row) -> Result<Machine, String> {
        let address = address::leading(&self.gateway, &row.id)?;
        let away = row.reach == Answers::Away;
        // Of a machine that is a node itself only that node knows what this side may do there.
        let may = |act: &str| row.acts.iter().any(|held| held == act);
        let unknown = row.acts.is_empty() && !row.made;
        let way = |name: &str, surface| Way {
            address: address.clone(),
            name: Some(name.to_owned()),
            open: Some(Open::new(address.clone(), surface).node(node.to_string())),
            leads: None,
        };
        let mut ways = Vec::new();
        if !away && (unknown || may("shell")) {
            ways.push(way("Terminal", here::usual(saved::SCHEME)));
        }
        if !away && (unknown || may("gui.view")) {
            ways.push(way("Screen", Surface::Desktop { display: None }));
        }
        let nothing = (!away && ways.is_empty())
            .then(|| "Neither a terminal nor a screen of it is shared with this app".to_owned());
        Ok(Machine {
            id: row.id,
            name: row.name,
            group: (!row.group.is_empty()).then(|| row.group.join(" / ")),
            detail: row.reason,
            state: match row.reach {
                Answers::Up => Some("answers".to_owned()),
                Answers::Away => Some("away".to_owned()),
                _ => None,
            },
            tags: [row.kind, row.os, row.arch].into_iter().flatten().collect(),
            ways,
            advice: nothing,
        })
    }
}

/// The machine behind a gateway that is to be opened.
pub(crate) struct Behind {
    /// Its id there.
    pub(crate) id: String,
    /// Its whole address, which it is known by.
    pub(crate) known_as: String,
}

impl Behind {
    /// Opens the machine through the gateway at `address`, once `ask` says that it is the one that is meant.
    pub(crate) fn open(
        &self,
        reach: &Reach<'_>,
        ask_gateway: impl Fn(PeerId) -> bool + Send + Sync + 'static,
        ask: impl FnOnce(Question) -> bool,
    ) -> Result<Connection, Over> {
        let reach = Reach {
            needs: NEEDS,
            ..*reach
        };
        let (gateway, listing) =
            link::open(&reach, ask_gateway, |link| gateway::list(link, Some(WAIT)))?;
        let row = listing.machines.into_iter().find(|row| row.id == self.id);
        let name = row.map_or_else(|| self.id.clone(), |row| row.name);
        let Reached { link, made, .. } = gateway::open(
            Arc::new(gateway),
            &self.id,
            None,
            reach.identity,
            &Settings::default(),
            Some(WAIT),
        )
        .map_err(|error| self.not_reached(&error, &name, reach.identity))?;
        if ask(self.question(&link, made, &name, reach.address)) {
            Ok(link)
        } else {
            let words = format!("{name} is not trusted");
            Err(Over::new(Ending::NotTrusted, words))
        }
    }

    /// Whether what proved itself is the machine that is meant: only the gateway says so, whom the person may not believe.
    fn question(&self, link: &Connection, made: bool, name: &str, gateway: &str) -> Question {
        let key = if made { "bohio-made" } else { "bohio" };
        let shown = Shown::new(&self.known_as, key, &link.host().to_string());
        let mut question = Question::identity("Is this the machine you mean?", shown);
        question.detail = Some(if made {
            format!("{gateway} calls it {name:?}, opens it for you and sees what is done there")
        } else {
            format!(
                "{gateway} calls it {name:?} and leads to it, and cannot see what is done there"
            )
        });
        question
    }

    fn not_reached(&self, error: &Error, name: &str, identity: &Identity) -> Over {
        match error {
            Error::Remote(body) => Over::new(Ending::Refused, body.to_string()),
            Error::OtherKey { .. } | Error::GatewayItself => {
                Over::new(Ending::NotTrusted, format!("{name}: {error}"))
            }
            Error::Timeout => Over::new(Ending::Unreachable, format!("{name} did not answer")),
            error if link::ended(error) => Over::new(
                Ending::Refused,
                format!(
                    "{name} ended the link, which a node does without a word to a client it has not accepted. \
                     Approve this one there: bohio peer approve {}",
                    identity.peer_id()
                ),
            ),
            error => Over::new(Ending::Failed, format!("{name} was not opened: {error}")),
        }
    }
}

/// Why the machine opened nothing.
pub(crate) fn refusal(error: &Error, address: &str, needs: &str) -> Over {
    match error {
        Error::Remote(body) => Over::new(Ending::Refused, body.to_string()),
        Error::Transport(coqui_transport::Failure::Permission) => Over::new(
            Ending::Refused,
            format!("{address} does not allow this app to do that: {needs}"),
        ),
        Error::Timeout => Over::new(
            Ending::Unreachable,
            format!("{address} did not answer. Somebody may have to answer a question there"),
        ),
        error => Over::new(
            Ending::Failed,
            format!("{address} did not open that: {error}"),
        ),
    }
}
