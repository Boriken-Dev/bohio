//! Looking for machines, with the providers this program carries.

use std::sync::Arc;
use std::time::Duration;

use bohio_api::Asker;
use bohio_api::discovery::{DiscoverySource, Found, Reachable, Search, SearchWanted};
use bohio_api::vocab;
use bohio_app_collection::{Kind, RecordForm, Resolved};
use cabuya::auth::Identity;
use guatiao::library::{Instance, Object, Offer};
use guatiao::schema::SchemaRef;
use guatiao::{Map, Schema, Value};

use crate::address;
use crate::app::Session;
use crate::behind::{self, GatewayOptions, Look};
use crate::here;
use crate::link::Over;
use crate::model::{Ending, Event, Machine, Open, Seeker, Surface, Way};
use crate::questions::Person;

/// What looks for machines, by the ids of the providers.
const SEEKERS: [&str; 5] = ["mdns", "ssh-config", "adb-phones", "proxmox", "redfish"];

/// The setting for an account's name, which a source keeps as a record does.
const USER: &str = "user";

/// How long one look waits, and so how long a search that is stopped may go on.
const LOOK_MS: u64 = 250;

fn offer(provider: &str) -> Result<Offer<dyn DiscoverySource>, String> {
    let known = SEEKERS.contains(&provider);
    let offer = known.then(|| here::providers().offer::<dyn DiscoverySource>(provider));
    match offer.flatten() {
        Some(Ok(offer)) => Ok(offer),
        Some(Err(why)) => Err(format!("the provider {provider} does not fit: {why:?}")),
        None => Err(format!("nothing here looks for machines as {provider}")),
    }
}

/// What this program can look with.
pub(crate) fn seekers() -> Vec<Seeker> {
    let found = SEEKERS.iter().filter_map(|id| Some((*id, offer(id).ok()?)));
    let found = found.map(|(id, offer)| Seeker {
        provider: id.to_owned(),
        name: offer.display_name().to_owned(),
        needs_settings: needs_settings(&offer),
    });
    let gateways = Seeker {
        provider: behind::SEEKER.to_owned(),
        name: behind::SEEKER_NAME.to_owned(),
        needs_settings: true,
    };
    found.chain([gateways]).collect()
}

fn needs_settings(offer: &Offer<dyn DiscoverySource>) -> bool {
    let schema = offer.config_schema().and_then(SchemaRef::new);
    schema.is_some_and(|schema| schema.fields().any(|field| field.is_required()))
}

/// How a source of each is set up. A secret is not among it: it is asked for when it is needed.
pub(crate) fn forms() -> Result<Vec<(String, RecordForm)>, String> {
    let form = |id: &&str| {
        let offer = offer(id)?;
        let schema = offer.config_schema().ok_or("it describes no settings")?;
        RecordForm::of_settings(schema, |field| field.is_sensitive() || field.key() == USER)
            .map(|form| ((*id).to_owned(), form))
            .map_err(|error| error.to_string())
    };
    let gateways = behind::form().map(|form| (behind::SEEKER.to_owned(), form));
    SEEKERS.iter().map(form).chain([gateways]).collect()
}

/// A search that can begin.
pub(crate) enum Job {
    /// With a provider.
    Offered(Box<Offered>),
    /// Of the machines another node leads to.
    Behind(Box<Look>),
}

/// A search with a provider.
pub(crate) struct Offered {
    offer: Offer<dyn DiscoverySource>,
    settings: Value,
    /// The id of this program, which is not to be found.
    own: String,
    /// The id of the source, when it is kept.
    source: Option<String>,
}

impl Job {
    /// A search with `provider` as it comes.
    pub(crate) fn new(provider: &str, identity: &Identity) -> Result<Self, String> {
        Ok(Self::Offered(Box::new(Offered {
            offer: offer(provider)?,
            settings: Map::new().into(),
            own: identity.peer_id().to_string(),
            source: None,
        })))
    }

    /// A search with the source `id` the person keeps, and what its settings come to; `identity` is this side's.
    pub(crate) fn kept(id: &str, source: &Resolved, identity: &Identity) -> Result<Self, String> {
        let stated = source.options.iter().map(|(name, option)| {
            let stated = option.by.kind == Kind::Source;
            (name, &option.value, stated)
        });
        let mut settings = Map::new();
        if source.scheme == behind::SEEKER {
            let schema = GatewayOptions::schema().map_err(|error| error.to_string())?;
            for (name, value) in here::fit(&source.scheme, Some(&schema), |_| false, stated)? {
                settings.set(&name, value);
            }
            return Look::new(&settings.into(), identity.clone())
                .map(|look| Self::Behind(Box::new(look)));
        }
        let offer = offer(&source.scheme)?;
        for (name, value) in here::fit(&source.scheme, offer.config_schema(), |_| false, stated)? {
            settings.set(&name, value);
        }
        let schema = offer.config_schema().and_then(SchemaRef::new);
        if let Some(user) = &source.username
            && settings.get(USER).is_none()
            && schema.is_some_and(|schema| schema.find(USER).is_some())
        {
            settings.set(USER, Value::from(user.value.as_str()));
        }
        Ok(Self::Offered(Box::new(Offered {
            offer,
            settings: settings.into(),
            own: identity.peer_id().to_string(),
            source: Some(id.to_owned()),
        })))
    }

    /// Whether `address` is on the server this one asks.
    pub(crate) fn is_at(&self, address: &str) -> bool {
        let Self::Offered(with) = self else {
            return false;
        };
        <&Map>::try_from(&with.settings)
            .is_ok_and(|said| here::is_at_server(address, said, with.usual()))
    }

    /// The id of the provider.
    pub(crate) fn provider(&self) -> &str {
        match self {
            Self::Offered(with) => with.offer.id(),
            Self::Behind(_) => behind::SEEKER,
        }
    }

    /// Looks, and tells through `asking` what is found, until there is no more or that one is ended.
    pub(crate) fn run(&self, asking: &Arc<Session>, watch: bool) -> Over {
        let over = match self {
            Self::Offered(with) => with.look(asking, watch),
            Self::Behind(look) => look.run(asking, watch, Duration::from_millis(LOOK_MS)),
        };
        over.unwrap_or_else(|over| over)
    }
}

impl Offered {
    fn look(&self, asking: &Arc<Session>, watch: bool) -> Result<Over, Over> {
        let (_source, search) = self.begin(asking, watch)?;
        let session = asking.id();
        let mut answered = false;
        while !asking.closing() {
            let news = search.next(LOOK_MS).map_err(|why| here::refusal(&why))?;
            // What answers with something took the password.
            if !answered && (news.complete || !news.found.is_empty()) {
                answered = true;
                asking.let_in();
            }
            asking.tell(|queue| {
                for found in news.found {
                    if id_of(&found) != Some(&self.own) {
                        queue.found(session, self.machine(found));
                    }
                }
                for gone in news.gone {
                    queue.gone(session, gone);
                }
                for notice in news.notices {
                    let words = notice.text;
                    queue.push(Event::Notice { session, words });
                }
                if news.complete {
                    queue.latest(Event::Looked { session });
                }
            });
            if let Some(ended) = news.ended {
                let ending = match ended.why.as_str() {
                    vocab::ending::EXITED => Ending::Exited,
                    _ => Ending::Failed,
                };
                return Ok(Over::new(ending, ended.text.unwrap_or_default()));
            }
        }
        Ok(Over::new(Ending::Closed, ""))
    }

    #[expect(clippy::type_complexity, reason = "the source outlives its search")]
    fn begin(
        &self,
        asking: &Arc<Session>,
        watch: bool,
    ) -> Result<(Instance<dyn DiscoverySource>, Object<dyn Search>), Over> {
        let source = self
            .offer
            .instantiate(&self.settings)
            .map_err(here::not_made)?;
        let mut wanted = SearchWanted::default();
        wanted.watch = watch;
        let search = source
            .search(wanted, Person(Arc::clone(asking)).into_object())
            .map_err(|why| here::refusal(&why))?;
        Ok((source, search))
    }

    /// The port of the server it asks, when its settings name none.
    fn usual(&self) -> Option<u16> {
        let schema = self.offer.config_schema().and_then(SchemaRef::new);
        schema
            .and_then(|schema| schema.find("port")?.default())
            .and_then(|port| u16::try_from(port).ok())
    }

    fn machine(&self, found: Found) -> Machine {
        let id = id_of(&found).map(str::to_owned);
        let ways = found.ways.into_iter();
        let mut ways: Vec<Way> = ways.map(|found| way(found, id.as_deref())).collect();
        if let Ok(said) = <&Map>::try_from(&self.settings) {
            let (usual, source) = (self.usual(), self.source.as_deref());
            for way in &mut ways {
                way.open = way
                    .open
                    .take()
                    .map(|open| here::as_found(open, said, usual, source));
            }
        }
        Machine {
            id: found.id,
            name: found.name,
            group: found.group,
            detail: found.detail,
            state: found.state,
            tags: found
                .tags
                .into_iter()
                .filter(|tag| !tag.starts_with(ID))
                .collect(),
            ways,
            advice: found.advice,
        }
    }
}

/// What the tag with the id that a machine says it proves begins with.
const ID: &str = "id:";

fn id_of(found: &Found) -> Option<&str> {
    found.tags.iter().find_map(|tag| tag.strip_prefix(ID))
}

fn way(found: Reachable, id: Option<&str>) -> Way {
    let shown = found.shows.as_deref();
    if shown == Some(vocab::discovery::MACHINES) {
        return Way {
            leads: Some(GatewayOptions::new(&found.address, id)),
            address: found.address,
            name: found.name,
            open: None,
        };
    }
    let open = address::own_scheme(&found.address).and_then(|scheme| {
        let surface = here::usual(&scheme);
        let screen = matches!(surface, Surface::Desktop { .. });
        // One that shows something else there than this program opens with the protocol is none of its ways.
        let same = shown.is_none_or(|shown| (shown == vocab::discovery::DESKTOP) == screen);
        same.then(|| {
            let mut open = Open::new(found.address.clone(), surface);
            let said = found.settings.iter();
            let said = said.map(|(name, value)| (name, value, false));
            if let Ok(settings) = here::fitting(&scheme, said) {
                open.settings = settings;
            }
            open
        })
    });
    Way {
        address: found.address,
        name: found.name,
        open,
        leads: None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use bohio_api::ask::{Identity, Question};
    use bohio_api::discovery::finds;
    use bohio_api::model::SourceInfo;
    use bohio_api::vocab::ask as word;
    use cabuya::auth::Method;
    use guatiao::library::{ProviderError, Registry};
    use guatiao::{FromValue, Provider, Schema, ToValue};

    use crate::BohioApp;
    use crate::model::{Reply, Settings};

    use super::*;

    /// Shows a certificate, asks for a password, and finds a machine called what it was told.
    #[derive(Default, Provider)]
    #[provider(DiscoverySource, id = "curious", name = "Curious", config = NoSettings)]
    struct Curious;

    #[derive(ToValue, FromValue, Schema, Default)]
    struct NoSettings {}

    impl From<NoSettings> for Curious {
        fn from(_: NoSettings) -> Self {
            Self
        }
    }

    guatiao::local_providers!(id = "curious", version = "0", providers = [Curious]);

    fn asked(asker: &Object<dyn Asker>, question: Question) -> Result<Map, ProviderError> {
        let asked = asker.ask(question)?;
        let outcome = asked.outcome(20_000)?;
        assert_eq!(outcome.as_deref(), Some(word::ANSWERED));
        asked.values()
    }

    impl DiscoverySource for Curious {
        fn describe(&self) -> Result<SourceInfo, ProviderError> {
            Ok(SourceInfo::new("curious", &[], &[]))
        }

        fn search(
            &self,
            _wanted: SearchWanted,
            asker: Object<dyn Asker>,
        ) -> Result<Object<dyn Search>, ProviderError> {
            let shown = Identity::new("attic", "x509", "sha256:1234");
            let question = Question::identity("Is this the machine you mean?", shown);
            if !question.trusts(&asked(&asker, question.clone())?) {
                return Err(ProviderError::refused("attic is somebody else"));
            }
            let secret = Question::new(word::PASSWORD, "The password of attic");
            let values = asked(&asker, secret.filling(&[("password", "Password", true)])?)?;
            let (finder, search) = finds();
            let told = bohio_api::ask::text(&values, "password").unwrap_or_default();
            finder.found(Found::new("one", told));
            finder.finish();
            Ok(search)
        }
    }

    fn curious() -> Job {
        let mut all = Registry::new("bohio-app", "0");
        all.register_local("curious", library).unwrap();
        Job::Offered(Box::new(Offered {
            offer: all
                .offer::<dyn DiscoverySource>("curious")
                .unwrap()
                .unwrap(),
            settings: Map::new().into(),
            own: "me".to_owned(),
            source: None,
        }))
    }

    /// The events of a search that is asked, up to its end, each question answered as `answer` says.
    fn heard(core: &BohioApp, answer: impl Fn(&Question) -> Reply) -> Vec<Event> {
        let id = core.look(curious(), false, None).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        let mut heard = Vec::new();
        while !matches!(heard.last(), Some(Event::Ended { .. })) {
            assert!(Instant::now() < until, "{heard:?}");
            for event in core.events(Duration::from_millis(100)) {
                assert_eq!(event.session(), id);
                if let Event::Asked {
                    number, question, ..
                } = &event
                {
                    let reply = answer(question);
                    core.session(id).unwrap().answer(*number, reply).unwrap();
                }
                heard.push(event);
            }
        }
        heard
    }

    fn questions(events: &[Event]) -> usize {
        let asked = |event: &&Event| matches!(event, Event::Asked { .. });
        events.iter().filter(asked).count()
    }

    #[test]
    fn a_search_asks_as_a_session_does_and_remembers_whom_to_trust() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("bohio-app.cfg");
        std::fs::write(&config, "").unwrap();
        let settings = Settings::new(folder.path().join("bohio.key"))
            .collection(folder.path().join("collection.sqlite3"), Some(config));
        let core = BohioApp::new(&settings).unwrap();

        let no = heard(&core, |_| Reply::declined());
        assert_eq!(questions(&no), 1, "{no:?}");
        assert!(
            matches!(
                no.last(),
                Some(Event::Ended {
                    ending: Ending::NotTrusted,
                    ..
                })
            ),
            "{no:?}"
        );

        let answer = |question: &Question| match &question.identity {
            Some(shown) => Reply::trusting(&shown.fingerprint, true),
            None => Reply::filled([("password".to_owned(), "swordfish".into())]),
        };
        for asks in [2, 1] {
            let events = heard(&core, answer);
            assert_eq!(questions(&events), asks, "{events:?}");
            let found = |event: &Event| matches!(event, Event::Found { machine, .. } if machine.name == "swordfish");
            assert!(events.iter().any(found), "{events:?}");
        }
        let history = core.collection().unwrap().history().unwrap();
        assert!(history.is_empty(), "nothing was opened");
    }

    #[test]
    fn what_this_program_opens_is_said_with_each_way() {
        let found = Found::new("attic", "Attic")
            .way("vnc://attic.local:5900", vocab::discovery::DESKTOP)
            .way("ssh://attic.local:22", vocab::discovery::TERMINAL)
            .way("gopher://attic.local:70", vocab::discovery::DESKTOP)
            .way("ssh://attic.local:23", vocab::discovery::DESKTOP);
        let job = Offered {
            offer: offer("mdns").unwrap(),
            settings: Map::new().into(),
            own: "me".to_owned(),
            source: None,
        };
        let ways = job.machine(found).ways;
        let opens: Vec<_> = ways
            .iter()
            .map(|way| way.open.as_ref().map(|open| &open.surface))
            .collect();
        assert_eq!(opens[0], Some(&Surface::Desktop { display: None }));
        assert!(matches!(opens[1], Some(Surface::Terminal { .. })));
        assert_eq!(opens[2..], [None, None]);
        assert_eq!(ways[2].address, "gopher://attic.local:70");
    }

    #[test]
    fn a_host_of_the_ssh_configuration_opens_as_it_says() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config");
        let text = "Host attic\n User ana\n HostName 10.0.0.5\n IdentityFile /keys/attic\n \
                    ConnectTimeout 7\n\
                    Host inner\n ProxyJump attic\n";
        std::fs::write(&file, text).unwrap();
        let mut said = Map::new();
        said.set("file", Value::from(file.to_str().unwrap()));
        let job = Offered {
            offer: offer("ssh-config").unwrap(),
            settings: said.into(),
            own: "me".to_owned(),
            source: None,
        };
        let source = job.offer.instantiate(&job.settings).unwrap();
        let nobody = Asker::into_object(bohio_api::ask::Nobody);
        let search = source.search(SearchWanted::default(), nobody).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let mut opens = Vec::new();
        while opens.len() < 2 {
            assert!(Instant::now() < until, "{opens:?}");
            for found in search.next(100).unwrap().found {
                opens.extend(job.machine(found).ways.remove(0).open);
            }
        }
        assert_eq!(opens[0].address, "ssh://ana@10.0.0.5");
        assert_eq!(opens[0].settings["identity"], "/keys/attic".into());
        assert_eq!(opens[0].settings["connect_timeout"], "7s".into());
        // One that was kept as a number is the same time.
        let kept = ("connect_timeout".to_owned(), Value::from(7_i64));
        let taken = here::fitting("ssh", [(&kept.0, &kept.1, true)].into_iter()).unwrap();
        assert_eq!(taken["connect_timeout"], "7".into());
        // Only the system's own ssh goes through another host as the file says.
        assert_eq!(opens[1].address, "ssh://inner");
        assert_eq!(opens[1].settings["client"], "openssh".into());
        let file = file.to_str().unwrap().to_owned();
        let args = vec!["-F".to_owned(), file].to_value().unwrap();
        assert_eq!(opens[1].settings["ssh_args"], args);
    }

    #[test]
    fn what_leads_to_other_machines_is_a_source_to_look_with_and_not_opened() {
        let mut found =
            Found::new("hut", "Hut").way("tcp://hut.local:7630", vocab::discovery::MACHINES);
        found.tags = vec!["id:the-id".to_owned(), "quiet".to_owned()];
        assert_eq!(id_of(&found), Some("the-id"));
        let job = Offered {
            offer: offer("mdns").unwrap(),
            settings: Map::new().into(),
            own: "me".to_owned(),
            source: None,
        };
        let machine = job.machine(found);
        assert_eq!(machine.tags, ["quiet"]);
        assert_eq!(machine.ways[0].open, None);
        let leads = GatewayOptions::new("tcp://hut.local:7630", Some("the-id"));
        assert_eq!(machine.ways[0].leads, Some(leads));
    }

    #[test]
    fn a_way_to_the_server_that_was_searched_opens_as_the_search_did() {
        let print = format!("sha256:{}", "ab".repeat(32));
        let mut said = Map::new();
        for (name, value) in [
            ("host", "Pve.example"),
            ("user", "me@pam!app"),
            ("fingerprint", &print),
        ] {
            said.set(name, Value::from(value));
        }
        let job = Offered {
            offer: offer("proxmox").unwrap(),
            settings: said.into(),
            own: "me".to_owned(),
            source: None,
        };
        let found = Found::new("vm/100", "attic")
            .way(
                "vnc+pve://pve.example:8006/one/100",
                vocab::discovery::DESKTOP,
            )
            .way(
                "serial+pve://pve.example:8007/one/100",
                vocab::discovery::TERMINAL,
            )
            .way(
                "vnc+pve://other.example:8006/one/100",
                vocab::discovery::DESKTOP,
            );
        let opens = job.machine(found).ways.into_iter();
        let opens: Vec<Open> = opens.map(|way| way.open.unwrap()).collect();
        assert_eq!(opens[0].username.as_deref(), Some("me@pam!app"));
        assert_eq!(
            opens[0].settings.keys().collect::<Vec<_>>(),
            ["fingerprint"]
        );
        // Another port or host is another server, which is told nothing of this one.
        for other in &opens[1..] {
            assert_eq!(other.username, None);
            assert!(other.settings.is_empty());
        }
    }

    #[test]
    fn every_seeker_is_there_with_a_name_and_a_form() {
        let ids: Vec<_> = seekers().into_iter().map(|each| each.provider).collect();
        let (gateways, provided) = ids.split_last().unwrap();
        assert_eq!(
            (provided, gateways.as_str()),
            (&SEEKERS.map(str::to_owned)[..], "bohio")
        );
        let need = seekers().into_iter().filter(|each| each.needs_settings);
        let need: Vec<_> = need.map(|each| each.provider).collect();
        assert_eq!(need, ["proxmox", "redfish", "bohio"]);
        assert_eq!(forms().unwrap().len(), ids.len());
        let identity = cabuya::auth::Identity::generate(Method::DEFAULT).unwrap();
        assert!(Job::new("ssh", &identity).is_err());
    }
}
