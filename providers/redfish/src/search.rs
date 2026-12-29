//! A search: the systems a controller manages, read once, or again and again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use bohio_api::Asker;
use bohio_api::discovery::{Finder, Found, Search, finds};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{Ending, Notice};
use bohio_api::{unavailable, vocab};
use reqwest::Url;

use crate::Settings;
use crate::bmc::{Bmc, Failure};
use crate::model::{Root, System, clean};
use crate::system::{self, MOST_SYSTEMS};
use crate::trust::Gate;

/// The code of a notice about one system that could not be read.
const UNREAD: &str = "system_unreadable";
/// The code of a notice about a whole look that failed, in a search that watches.
const FAILED: &str = "search_failed";

/// What a person can do about a system that no way is told of.
const NO_WAY: &str =
    "Redfish names no console protocol: open its console by the address its maker gives it.";

pub(crate) fn start(
    settings: Arc<Settings>,
    watch: bool,
    asker: Object<dyn Asker>,
) -> Result<Object<dyn Search>, ProviderError> {
    let runtime = system::runtime().map_err(|why| unavailable(&why))?;
    let (finder, search) = finds();
    let mut look = Look {
        gate: Gate::new(Arc::clone(&settings), asker),
        settings,
        finder,
        told: BTreeMap::new(),
        said: BTreeSet::new(),
    };
    std::thread::Builder::new()
        .name("redfish".to_owned())
        .spawn(move || {
            let mut first = true;
            while look.finder.wanted_after(Duration::ZERO) {
                match runtime.block_on(look.round(first)) {
                    Ok(()) => {}
                    // What refused the account once must not get it again and again.
                    Err(why) if first || why.is_refusal() => return look.end(&why),
                    Err(why) => look.notice(FAILED, &why.to_string()),
                }
                if !watch {
                    return look.finder.finish();
                }
                if std::mem::take(&mut first) {
                    look.finder.complete();
                }
                if !look.finder.wanted_after(look.settings.every) {
                    return;
                }
            }
        })
        .map_err(|why| unavailable(&why.to_string()))?;
    Ok(search)
}

struct Look {
    settings: Arc<Settings>,
    gate: Gate,
    finder: Finder,
    /// What was told, by the system's link.
    told: BTreeMap<String, Found>,
    /// The notices that stand, by their code and words.
    said: BTreeSet<(&'static str, String)>,
}

impl Look {
    fn end(&self, why: &Failure) {
        let word = if why.is_refusal() {
            vocab::ending::REFUSED
        } else {
            vocab::ending::LOST
        };
        self.finder.end(Ending {
            why: word.to_owned(),
            text: Some(format!("{}: {why}", self.settings.machine())),
        });
    }

    /// Tells something that went wrong, once while it stays.
    fn notice(&mut self, code: &'static str, words: &str) {
        let text = format!("{}: {words}", self.settings.machine());
        if self.said.insert((code, text.clone())) {
            self.finder.notice(Notice {
                severity: vocab::severity::WARNING.to_owned(),
                code: code.to_owned(),
                text,
            });
        }
    }

    /// Tells what is wrong of one kind now: what was told and stands is not told again, and what was mended may be.
    fn notices(&mut self, code: &'static str, now: &[String]) {
        let machine = self.settings.machine();
        self.said.retain(|(kind, text)| {
            *kind != code
                || now
                    .iter()
                    .any(|words| *text == format!("{machine}: {words}"))
        });
        for words in now {
            self.notice(code, words);
        }
    }

    /// The links of the systems, signed. A refused account is asked for again where that may help.
    async fn members(&mut self, bmc: &mut Bmc, root: &Root) -> Result<Vec<String>, Failure> {
        loop {
            let finder = self.finder.clone();
            bmc.sign(self.gate.login(&|| finder.wanted_after(Duration::ZERO))?);
            match system::links(bmc, root).await {
                Ok((links, more)) => {
                    if more {
                        let words = format!(
                            "it manages more than {MOST_SYSTEMS} systems; the rest is not shown"
                        );
                        self.notice("too_many", &words);
                    }
                    return Ok(links);
                }
                Err(Failure::Account) if self.gate.turned_down() => {}
                Err(why) => return Err(why),
            }
        }
    }

    /// Reads everything once and tells what is new, changed and gone. Of the `first` one, it is a failure when no system
    /// could be read of those there are.
    async fn round(&mut self, first: bool) -> Result<(), Failure> {
        let finder = self.finder.clone();
        let wanted = move || finder.wanted_after(Duration::ZERO);
        let trust = self.gate.certificate(&wanted).await?;
        let mut bmc = Bmc::new(&self.settings, trust)?;
        let root = system::root(&mut bmc).await?;
        let links = self.members(&mut bmc, &root).await?;

        let mut unread = Vec::new();
        let mut read = 0;
        for link in &links {
            if !wanted() {
                return Ok(());
            }
            match bmc.get::<System>(link).await {
                Ok(system) => {
                    read += 1;
                    let found = found(&self.settings, link, &system, self.gate.user());
                    if self.told.get(link) != Some(&found) {
                        self.finder.found(found.clone());
                        self.told.insert(link.clone(), found);
                    }
                }
                // Going on would send a refused password once more for each system.
                Err(Failure::Account) => return Err(Failure::Account),
                Err(why) => unread.push((link, why)),
            }
        }
        if first
            && read == 0
            && let Some((_, why)) = unread.first()
        {
            let count = unread.len();
            return Err(match why {
                why if why.is_refusal() => why.clone(),
                why => Failure::Unreadable(format!(
                    "none of its {count} systems could be read. The first: {why}"
                )),
            });
        }
        let unread: Vec<String> = unread
            .into_iter()
            .map(|(link, why)| {
                let name = clean(system::name_of(link), 64).unwrap_or_default();
                format!("the system {name} could not be read: {why}")
            })
            .collect();
        self.notices(UNREAD, &unread);
        self.notices(FAILED, &[]);
        let gone: Vec<String> = self
            .told
            .keys()
            .filter(|link| !links.contains(link))
            .cloned()
            .collect();
        for link in gone {
            if let Some(found) = self.told.remove(&link) {
                self.finder.gone(&found.id);
            }
        }
        Ok(())
    }
}

/// An address of the controller with `scheme`, the account in it and never the password.
fn address(scheme: &str, authority: &str, user: Option<&str>) -> Option<String> {
    let mut url = Url::parse(&format!("{scheme}://{authority}")).ok()?;
    if let Some(user) = user {
        // A `%` is left as it is by the URL, and would be read as the start of an escape.
        url.set_username(&user.replace('%', "%25")).ok()?;
    }
    Some(url.into())
}

/// How a system is told.
fn found(settings: &Settings, link: &str, system: &System, user: Option<&str>) -> Found {
    let authority = settings.authority();
    let name = system
        .host_name
        .words()
        .or_else(|| system.name.words())
        .or_else(|| system.id.words())
        .or_else(|| clean(system::name_of(link), 64))
        .unwrap_or_else(|| authority.clone());
    let mut found = Found::new(&format!("redfish/{authority}{link}"), &name);
    found.group = Some(authority.clone());
    let detail: Vec<String> = [system.maker.words(), system.model.words()]
        .into_iter()
        .flatten()
        .collect();
    found.detail = Some(detail.join(" ")).filter(|detail| !detail.is_empty());
    let power = system::power_words(system);
    found.state = Some(match system.health() {
        Some(health) => format!("{power}, {}", health.to_ascii_lowercase()),
        None => power,
    });
    if let Some(serial) = system.serial.words() {
        found.tags.push(format!("serial:{serial}"));
    }
    if !system.is_dell() {
        found.advice = Some(NO_WAY.to_owned());
        return found;
    }
    if let Some(tag) = system.sku.words() {
        found.tags.push(format!("service_tag:{tag}"));
    }
    let host = settings.bracketed();
    // Both are offers: a controller without the licence has no graphical console, and only opening it tells.
    let ways = [
        // The controller's web pages are on the port of its Redfish service.
        (
            "vnc+idrac",
            &authority,
            vocab::discovery::DESKTOP,
            "Graphical console",
        ),
        // IPMI has a port of its own (UDP 623), so none is said.
        ("ipmi", &host, vocab::discovery::TERMINAL, "Text console"),
    ];
    for (scheme, authority, shows, name) in ways {
        if let Some(address) = address(scheme, authority, user) {
            found = found.way(&address, shows);
            if let Some(way) = found.ways.last_mut() {
                way.name = Some(name.to_owned());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_holds_the_account_and_nothing_secret() {
        let of = |scheme, authority, user| address(scheme, authority, user).unwrap();
        assert_eq!(
            of("vnc+idrac", "bmc:8443", Some("root")),
            "vnc+idrac://root@bmc:8443"
        );
        assert_eq!(of("ipmi", "[::1]", None), "ipmi://[::1]");
        // A directory's account, whose `@` and `\` would otherwise move where the host begins.
        let principal = of("ipmi", "bmc", Some("ADMIN\\a@b.example %"));
        assert_eq!(principal, "ipmi://ADMIN%5Ca%40b.example%20%25@bmc");
    }
}
