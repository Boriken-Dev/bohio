//! The host as one instance is lent it: the program's own, with that instance's route for its requests.

use alloc::collections::BTreeMap;

use guacara_api::guatiao::Value;
use guacara_api::guatiao::library::ProviderError;
use guacara_api::{Caller, Carry, Fetch, Filing, Host, Run};

use crate::settings::RouteSettings;
use crate::{Error, Guacara};

/// The routes a library was built with, and those that are open.
#[derive(Default)]
pub(crate) struct Routes {
    settings: BTreeMap<String, RouteSettings>,
    #[cfg(feature = "routes")]
    built_in: std::sync::OnceLock<guacara_api::guatiao::library::Registry>,
    #[cfg(feature = "routes")]
    open: std::sync::Mutex<BTreeMap<String, alloc::sync::Arc<open::Way>>>,
}

impl Routes {
    pub(crate) fn new(settings: BTreeMap<String, RouteSettings>) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    /// The settings of a route: as configured, or a kind of route by its own id.
    fn named(&self, name: &str) -> RouteSettings {
        let kind = || RouteSettings {
            provider: name.to_owned(),
            ..RouteSettings::default()
        };
        self.settings.get(name).cloned().unwrap_or_else(kind)
    }
}

/// The host for one call to one instance.
pub(crate) struct Lent<'a> {
    guacara: &'a Guacara,
    route: Option<&'a str>,
    caller: Caller,
}

impl Host for Lent<'_> {
    fn run(&self, run: Run) -> Result<Value, ProviderError> {
        self.guacara.host.run(run)
    }

    fn fetch(&self, fetch: Fetch) -> Result<Value, ProviderError> {
        match self.route {
            None => self.guacara.host.fetch(fetch),
            Some(route) => self.guacara.fetch_by(route, fetch, &self.caller),
        }
    }

    fn carry(&self, carry: Carry) -> Result<Value, ProviderError> {
        self.guacara.host.carry(carry)
    }

    fn file(&self, filing: Filing) -> Result<Value, ProviderError> {
        self.guacara.host.file(filing)
    }
}

fn refused(route: &str, why: impl Into<String>) -> Error {
    Error::Route {
        route: route.to_owned(),
        why: why.into(),
    }
}

impl Guacara {
    /// The host for a call `caller` makes to `instance`.
    pub(crate) fn lent<'a>(&'a self, instance: &str, caller: &Caller) -> Lent<'a> {
        let slot = self.instances.get(instance);
        Lent {
            guacara: self,
            route: slot.and_then(|slot| slot.settings.route.as_deref()),
            caller: caller.clone(),
        }
    }

    /// Whether `instance` may name `route`. A provider that connects to a machine by itself takes no route, and is refused one:
    /// it would go another way than its settings say.
    pub(crate) fn check_way(
        &self,
        instance: &str,
        route: &str,
        schema: Option<&Value>,
    ) -> Result<(), Error> {
        use guacara_api::SettingUse;
        let connects =
            schema.is_some_and(|schema| SettingUse::MachineAddress.find(schema).is_some());
        if connects {
            return Err(Error::Settings {
                instance: instance.to_owned(),
                why: "its provider connects by itself and takes no `route`".to_owned(),
            });
        }
        self.check_route(route, &self.routes.named(route))
    }
}

#[cfg(not(feature = "routes"))]
impl Guacara {
    pub(crate) fn check_route(&self, route: &str, _: &RouteSettings) -> Result<(), Error> {
        Err(refused(route, "this program was built without routes"))
    }

    pub(crate) fn needs_of_route(&self, _: &str) -> Vec<String> {
        Vec::new()
    }

    fn fetch_by(&self, _: &str, _: Fetch, _: &Caller) -> Result<Value, ProviderError> {
        Err(guacara_api::error::unsupported(
            "this program was built without routes",
        ))
    }
}

#[cfg(feature = "routes")]
pub(crate) use open::KIND;
#[cfg(feature = "routes")]
pub use open::RouteKind;

#[cfg(feature = "routes")]
mod open {
    use alloc::sync::Arc;
    use std::sync::PoisonError;

    use batey_net::network::Network;
    use batey_net::route::{HostVariable, NetworkRoute, OpenRequest, RouteInfo, RouteLease};
    use guacara_api::Reference;
    use guacara_api::error::unreachable;
    use guacara_api::guatiao::library::{Object, Offer, Registry};
    use guacara_api::guatiao::{Alloc, TryAsRef};

    use super::*;

    guacara_api::guatiao::local_providers!(
        id = "guacara-routes",
        version = ::core::env!("CARGO_PKG_VERSION"),
        providers = [
            batey_net::routes::SystemRoute,
            batey_net::routes::DirectRoute,
            batey_net::routes::ManualRoute,
            batey_net::routes::PacRoute,
        ],
    );

    /// The name a library declares the kind with.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub(crate) const KIND: &str = <dyn NetworkRoute as guacara_api::guatiao::library::Kind>::NAME;

    impl Routes {
        /// The kinds that come with this library. In a registry of their own: a provider of secrets may have the same id.
        fn built_in(&self) -> &Registry {
            self.built_in.get_or_init(|| {
                let mut registry = Registry::new("guacara", env!("CARGO_PKG_VERSION"));
                if let Err(error) = registry.register_local("guacara-routes", library) {
                    tracing::warn!(%error, "the kinds of route that are built in are not offered");
                }
                registry
            })
        }
    }

    /// A route that is open, and what it opened, which ends with it.
    pub(crate) struct Way {
        network: Network,
        _lease: Object<dyn RouteLease>,
    }

    /// A kind of route there is: what [`RouteSettings::provider`] names, and what its settings are.
    #[derive(Debug)]
    #[non_exhaustive]
    pub struct RouteKind {
        /// Its id.
        pub id: String,
        /// Its name for people.
        pub title: String,
        /// What it does, in a line.
        pub description: Option<String>,
        /// The schema of its settings, when it has any.
        pub settings: Option<Value>,
        /// The settings that take a reference to where a secret is kept (`secret:<instance>/<item>#<field>`).
        pub references: Vec<String>,
        /// Whether an instance may name it as it is, with no settings.
        pub ready: bool,
    }

    impl Guacara {
        /// What there is to make a route with, each id once: what is built in comes first.
        fn route_offers(&self) -> Vec<Offer<dyn NetworkRoute>> {
            let mut found: Vec<Offer<dyn NetworkRoute>> = Vec::new();
            let registry = self.registry();
            let lent = self.lent_registries().iter().map(|lent| &**lent);
            let all = [self.routes.built_in(), &*registry].into_iter().chain(lent);
            for offer in all.flat_map(Registry::offers::<dyn NetworkRoute>) {
                if !found.iter().any(|each| each.id() == offer.id()) {
                    found.push(offer);
                }
            }
            found
        }

        /// The kinds of route this program has.
        #[must_use]
        pub fn route_kinds(&self) -> Vec<RouteKind> {
            let offers = self.route_offers().into_iter();
            let kinds = offers.filter(|offer| offer.available().is_ok());
            let mut kinds: Vec<RouteKind> = kinds
                .map(|offer| RouteKind {
                    id: offer.id().to_owned(),
                    title: offer.display_name().to_owned(),
                    description: None,
                    settings: offer
                        .config_schema()
                        .and_then(|schema| schema.clone_in(Alloc::rust()).ok()),
                    references: Vec::new(),
                    ready: false,
                })
                .collect();
            for kind in &mut kinds {
                let plain = RouteSettings {
                    provider: kind.id.clone(),
                    ..RouteSettings::default()
                };
                if let Ok((_, info)) = self.route_of(&kind.id, &plain) {
                    kind.title = info.title;
                    kind.description = info.description;
                    kind.references = info.secret_refs;
                }
                kind.ready = self.check_route(&kind.id, &plain).is_ok();
            }
            kinds
        }

        /// The configured routes, by name.
        #[must_use]
        pub fn routes(&self) -> &BTreeMap<String, RouteSettings> {
            &self.routes.settings
        }

        /// Checks that a route could be opened with `settings`, as far as that is known with nothing sent and no secret read.
        ///
        /// # Errors
        ///
        /// [`Error::Route`], naming the setting and never its value.
        pub fn check_route(&self, name: &str, settings: &RouteSettings) -> Result<(), Error> {
            let (route, info) = self.route_of(name, settings)?;
            let mut request = OpenRequest::new("host");
            request.variables = variables(&info, settings);
            for (key, reference) in references(name, &info, settings)? {
                if !self.instances.contains_key(reference.instance()) {
                    return Err(refused(
                        name,
                        format!("{key} names an instance that is not there"),
                    ));
                }
                // That it is there is all a check needs of a secret.
                request
                    .variables
                    .push(HostVariable::new(reference.to_string(), "set"));
            }
            let found = route
                .check(request)
                .map_err(|error| refused(name, error.message()))?;
            match found.problems.first() {
                None => Ok(()),
                Some(_) => Err(refused(name, found.problems.join("; "))),
            }
        }

        /// Puts `routes` in the place of those there are, for this handle. A request on its way ends as it began.
        ///
        /// # Errors
        ///
        /// [`Error::Route`] for one that is refused or that an instance still names, and [`Error::Loop`] when a route's password
        /// would be read through the route itself; nothing changes then.
        pub fn set_routes(&mut self, routes: BTreeMap<String, RouteSettings>) -> Result<(), Error> {
            for (name, settings) in &routes {
                self.check_route(name, settings)?;
            }
            let before = core::mem::replace(&mut self.routes, Arc::new(Routes::new(routes)));
            let mut named = self
                .instances
                .values()
                .filter_map(|slot| slot.settings.route.as_deref());
            let checked = named
                .try_for_each(|route| self.check_route(route, &self.routes.named(route)))
                .and_then(|()| self.refuse_circles());
            if checked.is_err() {
                self.routes = before;
            }
            checked
        }

        /// The instances a route reads a secret from.
        pub(crate) fn needs_of_route(&self, name: &str) -> Vec<String> {
            let settings = self.routes.named(name);
            self.route_of(name, &settings)
                .and_then(|(_, info)| references(name, &info, &settings))
                .map(|found| {
                    found
                        .into_iter()
                        .map(|(_, each)| each.instance().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        }

        fn route_of(
            &self,
            name: &str,
            settings: &RouteSettings,
        ) -> Result<(impl NetworkRoute + use<>, RouteInfo), Error> {
            let mut offers = self.route_offers().into_iter();
            let offer = offers
                .find(|offer| offer.id() == settings.provider)
                .ok_or_else(|| {
                    let why = format!("there is no kind of route {:?}", settings.provider);
                    refused(name, why)
                })?;
            let value = settings
                .settings
                .clone_in(Alloc::rust())
                .map(Value::from)
                .map_err(|_| refused(name, "the settings could not be copied"))?;
            let route = offer.instantiate(&value).map_err(|error| {
                use guacara_api::guatiao::library::InstantiateError as E;
                match &error {
                    E::Invalid(invalid) => refused(name, invalid.to_string()),
                    E::Refused(fault) => refused(name, fault.message()),
                    _ => refused(name, "it cannot be made here"),
                }
            })?;
            let info = route
                .describe()
                .map_err(|error| refused(name, error.message()))?;
            Ok((route, info))
        }

        /// The route `name`, open: the first request opens it, and the others share it.
        fn way(&self, name: &str, caller: &Caller) -> Result<Arc<Way>, Error> {
            let routes = &self.routes;
            let held = || routes.open.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(way) = held().get(name) {
                return Ok(Arc::clone(way));
            }
            let settings = routes.named(name);
            let (route, info) = self.route_of(name, &settings)?;
            let mut request = OpenRequest::new("host");
            request.variables = variables(&info, &settings);
            for (key, reference) in references(name, &info, &settings)? {
                let read = self.resolve_in(&reference, caller, &mut Vec::new())?;
                if !read.outcome.is_done() {
                    let from = reference.instance();
                    return Err(refused(
                        name,
                        format!(
                            "{key} is read from {from:?}, which answered {:?}",
                            read.outcome
                        ),
                    ));
                }
                let field = crate::resolve::field_of(&read, &reference)?;
                let value = field.value.expose().as_str();
                request
                    .variables
                    .push(HostVariable::new(reference.to_string(), value));
            }
            let failed = |error: ProviderError| refused(name, error.message());
            let lease = route.open(request).map_err(failed)?;
            let reach = lease.reach().map_err(failed)?;
            let network =
                Network::from_reach(&reach).map_err(|error| refused(name, error.to_string()))?;
            let way = Arc::new(Way {
                network,
                _lease: lease,
            });
            // Two that open it at once leave one: the other's ends with its request.
            Ok(Arc::clone(held().entry(name.to_owned()).or_insert(way)))
        }

        /// A request by the route `name`. A route that cannot be opened is no way to the server, and no other is tried.
        pub(super) fn fetch_by(
            &self,
            name: &str,
            fetch: Fetch,
            caller: &Caller,
        ) -> Result<Value, ProviderError> {
            let way = self
                .way(name, caller)
                .map_err(|error| unreachable(error.to_string()))?;
            let agent = way
                .network
                .agent(ureq::Agent::config_builder().build())
                .map_err(|error| unreachable(refused(name, error.to_string()).to_string()))?;
            crate::fetch::fetch_through(&agent, fetch)
        }
    }

    fn text<'a>(settings: &'a RouteSettings, key: &str) -> Option<&'a str> {
        settings
            .settings
            .get(key)
            .and_then(TryAsRef::<str>::try_as_ref)
    }

    /// The environment variables the settings name, those that are set.
    fn variables(info: &RouteInfo, settings: &RouteSettings) -> Vec<HostVariable> {
        let names = info.secrets.iter().filter_map(|key| text(settings, key));
        names
            .filter_map(|name| Some(HostVariable::new(name, std::env::var(name).ok()?)))
            .collect()
    }

    /// The secrets the settings name, each with the key it is under.
    fn references(
        route: &str,
        info: &RouteInfo,
        settings: &RouteSettings,
    ) -> Result<Vec<(String, Reference)>, Error> {
        let named = info
            .secret_refs
            .iter()
            .filter_map(|key| Some((key, text(settings, key)?)));
        named
            .map(|(key, text)| match text.parse::<Reference>() {
                Ok(reference) => Ok((key.clone(), reference)),
                Err(_) => Err(refused(
                    route,
                    format!("{key} is a reference to where the secret is kept (`secret:<instance>/<item>#<field>`)"),
                )),
            })
            .collect()
    }
}
