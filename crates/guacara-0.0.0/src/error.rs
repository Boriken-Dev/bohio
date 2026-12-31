//! The library's own errors. What a provider answers (missing, locked, refused) is data in its answer; an `Error`
//! is for what stopped the library from asking at all, or for a provider's fault. No message holds a value.

use core::fmt;

use guacara_api::guatiao::library::ProviderError;

/// What stopped a call. A message names an instance, an item, a field or a setting, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// No instance of this name is configured.
    UnknownInstance {
        /// The name asked for.
        name: String,
    },
    /// Instances need each other in a circle: through `unlock_with` or through a setting that is a reference.
    Loop {
        /// The instances in the circle, in the order each needs the next, the first named again at the end.
        instances: Vec<String>,
    },
    /// The instance names a provider the registry does not offer.
    UnknownProvider {
        /// The instance.
        instance: String,
        /// The provider id it names.
        provider: String,
    },
    /// The provider is offered but cannot be built or run here.
    ProviderUnavailable {
        /// The instance.
        instance: String,
        /// The provider id.
        provider: String,
        /// Why, in the provider's or the registry's words.
        why: String,
    },
    /// The instance's settings do not fit its provider's schema, or the provider refused them.
    Settings {
        /// The instance.
        instance: String,
        /// What was refused: a key or a rule, never a value.
        why: String,
    },
    /// The way to the network an instance names is not there, or its settings are refused.
    Route {
        /// The route.
        route: String,
        /// What was refused: a setting or a rule, never a value.
        why: String,
    },
    /// A secret the instance needs from another instance was not given: it is locked, missing or refused.
    NotGiven {
        /// The instance that needs it.
        instance: String,
        /// What the other instance answered, in words.
        why: String,
    },
    /// The provider answered done, but the item has no such field.
    NoField {
        /// The instance.
        instance: String,
        /// The item.
        item: String,
        /// The field named; `None` when the reference named none and the item has no main field to give.
        field: Option<String>,
    },
    /// A provider's fault. `unsupported` is true when it does not offer the slot.
    Fault {
        /// The instance.
        instance: String,
        /// Whether the provider says it does not offer what was asked.
        unsupported: bool,
        /// The provider's own words, which by contract hold no value.
        message: String,
    },
    /// The configuration could not be read: its path and what was wrong, never a line's content.
    Config {
        /// What failed.
        why: String,
    },
    /// The cache's offline copy could not be opened, written or cleared.
    Cache {
        /// What failed: a setting or a state, never a value.
        why: String,
    },
    /// Serving could not start or a peer could not be reached.
    Serve {
        /// What failed: an endpoint, an address or a setting, never a value.
        why: String,
    },
}

impl Error {
    pub(crate) fn fault(instance: &str, error: &ProviderError) -> Self {
        Self::Fault {
            instance: instance.to_owned(),
            unsupported: guacara_api::error::is_unsupported(error),
            message: error.message().to_owned(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownInstance { name } => write!(f, "no instance named {name:?} is configured"),
            Self::Loop { instances } => {
                write!(
                    f,
                    "instances need each other in a circle: {}",
                    instances.join(" -> ")
                )
            }
            Self::UnknownProvider { instance, provider } => write!(
                f,
                "instance {instance:?} names provider {provider:?}, which is not offered"
            ),
            Self::ProviderUnavailable {
                instance,
                provider,
                why,
            } => write!(
                f,
                "provider {provider:?} of instance {instance:?} is unavailable: {why}"
            ),
            Self::Settings { instance, why } => {
                write!(
                    f,
                    "the settings of instance {instance:?} are refused: {why}"
                )
            }
            Self::Route { route, why } => write!(f, "route {route:?}: {why}"),
            Self::NotGiven { instance, why } => write!(
                f,
                "instance {instance:?} needs a secret that was not given: {why}"
            ),
            Self::NoField {
                instance,
                item,
                field: Some(field),
            } => write!(
                f,
                "item {item:?} of instance {instance:?} has no field {field:?}"
            ),
            Self::NoField {
                instance,
                item,
                field: None,
            } => write!(
                f,
                "item {item:?} of instance {instance:?} has no main field to give"
            ),
            Self::Fault {
                instance,
                unsupported: true,
                ..
            } => write!(f, "instance {instance:?} does not offer that"),
            Self::Fault {
                instance, message, ..
            } => write!(f, "instance {instance:?} failed: {message}"),
            Self::Config { why } => write!(f, "configuration: {why}"),
            Self::Cache { why } => write!(f, "the cache file: {why}"),
            Self::Serve { why } => f.write_str(why),
        }
    }
}

impl core::error::Error for Error {}
