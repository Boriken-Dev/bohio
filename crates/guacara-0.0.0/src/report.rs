//! What loading providers did, and what the registry offers.

#[cfg(not(target_family = "wasm"))]
use guacara_api::guatiao::library::LoadReport;
use guacara_api::guatiao::library::Skipped;

/// One line of a [`Report`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The file or place it is about (`<name>` for a library linked in).
    pub source: String,
    /// What happened: the library's key when it loaded, the reason otherwise.
    pub what: String,
}

/// What loading provider libraries did. One that failed never takes the others down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Libraries that loaded, each with the key the registry filed it under.
    pub loaded: Vec<Line>,
    /// Files passed over, and why: not a library, another kind, already loaded.
    pub skipped: Vec<Line>,
    /// Files that looked like libraries and could not be used, and places that could not be read.
    pub failed: Vec<Line>,
}

impl Report {
    /// Whether nothing failed.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.failed.is_empty()
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn absorb(&mut self, scan: LoadReport) {
        for (path, key) in scan.loaded {
            self.loaded.push(Line {
                source: path.display().to_string(),
                what: key,
            });
        }
        for (path, why) in scan.skipped {
            self.skipped.push(Line {
                source: path.display().to_string(),
                what: why.to_string(),
            });
        }
        for (path, error) in scan.failed {
            self.failed.push(Line {
                source: path.display().to_string(),
                what: error.to_string(),
            });
        }
        for (path, error) in scan.unreadable {
            self.failed.push(Line {
                source: path.display().to_string(),
                what: error.to_string(),
            });
        }
    }

    /// Adds what `other` tells.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn join(&mut self, other: Self) {
        self.loaded.extend(other.loaded);
        self.skipped.extend(other.skipped);
        self.failed.extend(other.failed);
    }

    pub(crate) fn skipped(&mut self, source: &str, why: &Skipped) {
        self.skipped.push(Line {
            source: source.to_owned(),
            what: why.to_string(),
        });
    }
}

/// A provider the registry offers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderEntry {
    /// The id an instance's `provider` names.
    pub id: String,
    /// Its name for people.
    pub name: String,
    /// Its version, empty when it says none.
    pub version: String,
    /// The library it came from, when it came from one.
    pub library: Option<String>,
    /// Whether it can run here.
    pub available: bool,
    /// Why it cannot, when it cannot.
    pub why: Option<String>,
}

/// An instance as configured and as it stands. Never holds a setting.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InstanceInfo {
    /// The instance's name.
    pub name: String,
    /// The provider id it names.
    pub provider: String,
    /// The provider's title for it, when the instance could be built.
    pub title: Option<String>,
    /// Whether it is locked, when it could be built and asked.
    pub state: Option<guacara_api::LockState>,
    /// Why it is locked or why it could not be built or asked.
    pub why: Option<String>,
    /// The reference of the instance that unlocks it, as text, when one is configured.
    pub unlock_with: Option<String>,
}
