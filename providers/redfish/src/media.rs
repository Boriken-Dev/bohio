//! The virtual media of the controller that manages a system: a slot takes an image the controller fetches from a URL.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{MediaSlot, SourceInfo};
use bohio_api::vocab::media as word;
use reqwest::Url;

use crate::Settings;
use crate::bmc::{Bmc, Failure};
use crate::model::{Insert, MOST_LINK, Manager, Medium, Nothing, clean};
use crate::system::{self, Missing, Reached, name_of};

/// The most slots of one controller that are read.
const MOST_SLOTS: usize = 16;
/// How long a change is waited for to show in the slot.
const SETTLE: Duration = Duration::from_secs(10);
/// How often it is looked at meanwhile.
const LOOK: Duration = Duration::from_millis(500);

/// One slot as it was read.
struct Slot {
    link: String,
    name: String,
    medium: Medium,
}

impl Slot {
    fn new(link: &str, medium: Medium) -> Self {
        let name = medium
            .id
            .words()
            .or_else(|| clean(name_of(link), 64))
            .unwrap_or_else(|| link.to_owned());
        Self {
            link: link.to_owned(),
            name,
            medium,
        }
    }

    fn inserted(&self) -> bool {
        self.medium
            .inserted
            .0
            .unwrap_or_else(|| self.medium.image.words().is_some())
    }

    fn insert(&self) -> Option<&str> {
        self.medium
            .actions
            .0
            .as_ref()?
            .insert
            .0
            .as_ref()?
            .target
            .link()
    }

    fn eject(&self) -> Option<&str> {
        self.medium
            .actions
            .0
            .as_ref()?
            .eject
            .0
            .as_ref()?
            .target
            .link()
    }

    fn told(&self) -> MediaSlot {
        let image = self
            .inserted()
            .then(|| {
                let image = self.medium.image.words().and_then(|url| shown(&url));
                image.or_else(|| self.medium.image_name.words().and_then(|name| shown(&name)))
            })
            .flatten();
        MediaSlot {
            slot: self.name.clone(),
            inserted: self.inserted(),
            image,
            size: None,
        }
    }
}

/// `url` for a person: without its query and without a password.
fn shown(url: &str) -> Option<String> {
    match Url::parse(url) {
        Ok(mut url) if url.has_host() => {
            url.set_query(None);
            url.set_fragment(None);
            let _ = url.set_password(None);
            clean(url.as_str(), 256)
        }
        // What is no URL with a host may still hold one's query or account.
        _ => clean(url.split(['?', '#']).next()?, 256).filter(|text| !text.contains('@')),
    }
}

/// The slots of the manager's virtual media. Newer controllers have it under the system instead.
async fn slots(reached: &mut Reached) -> Result<Vec<Slot>, Missing> {
    let Reached { bmc, system, .. } = reached;
    let manager = system
        .links
        .0
        .as_ref()
        .and_then(|links| links.managed_by.items().find_map(|link| link.id.link()));
    let mut collection = None;
    if let Some(manager) = manager {
        let manager: Manager = bmc.get(manager).await?;
        collection = manager.media.path().map(str::to_owned);
    }
    let Some(collection) = collection.or_else(|| system.media.path().map(str::to_owned)) else {
        let words = "it has no virtual media".to_owned();
        return Err(Missing::Which(Status::GUATIAO_ERR_UNSUPPORTED, words));
    };
    let (links, _) = bmc.members(&collection, MOST_SLOTS).await?;
    let mut slots: Vec<Slot> = Vec::new();
    for link in links {
        let slot = Slot::new(&link, bmc.get(&link).await?);
        if !slots.iter().any(|known| known.name == slot.name) {
            slots.push(slot);
        }
    }
    Ok(slots)
}

/// The connection and the slots, for one call.
async fn read(settings: &Arc<Settings>) -> Result<(Reached, Vec<Slot>), Missing> {
    let mut reached = system::reach(settings).await?;
    let slots = slots(&mut reached).await?;
    Ok((reached, slots))
}

pub(crate) fn describe(settings: &Arc<Settings>) -> SourceInfo {
    let read = system::run(settings, async || {
        let (_, slots) = read(settings).await?;
        let takes = slots.iter().any(|slot| slot.insert().is_some());
        let gives = slots.iter().any(|slot| slot.eject().is_some());
        Ok((takes, gives))
    });
    match read {
        Ok((takes, gives)) => {
            let mut offers = vec![word::STATUS];
            let mut lacks = vec![word::INSERT_READER];
            for (action, has) in [(word::INSERT_URL, takes), (word::EJECT, gives)] {
                if has {
                    offers.push(action);
                } else {
                    lacks.push(action);
                }
            }
            SourceInfo::new("redfish", &offers, &lacks)
        }
        Err(why) => SourceInfo::new("redfish", &[word::STATUS], &[word::INSERT_READER])
            .unavailable(why.message()),
    }
}

pub(crate) fn status(settings: &Arc<Settings>) -> Result<Vec<MediaSlot>, ProviderError> {
    system::run(settings, async || {
        let (_, slots) = read(settings).await?;
        Ok(slots.iter().map(Slot::told).collect())
    })
}

/// The slot called `name` among `slots` that can all take `action`'s kind of request.
fn pick(
    slots: Vec<Slot>,
    name: &str,
    action: fn(&Slot) -> Option<&str>,
    cannot: &str,
) -> Result<Slot, Missing> {
    let unsupported = || Missing::Which(Status::GUATIAO_ERR_UNSUPPORTED, cannot.to_owned());
    if !slots.iter().any(|slot| action(slot).is_some()) {
        return Err(unsupported());
    }
    let names: Vec<&str> = slots.iter().map(|slot| slot.name.as_str()).collect();
    let words = format!(
        "it has no slot `{}`; it has {}",
        name.escape_debug(),
        names.join(", ")
    );
    slots
        .into_iter()
        .find(|slot| slot.name == name)
        .ok_or(Missing::Which(Status::GUATIAO_ERR_NOT_FOUND, words))
}

/// The slot as it is once it shows `inserted`, or as it is when the wait is over.
async fn settled(
    bmc: &mut Bmc,
    slot: &Slot,
    inserted: bool,
    limit: Duration,
) -> Result<MediaSlot, Failure> {
    let until = Instant::now() + SETTLE.min(limit);
    loop {
        let now = Slot::new(&slot.link, bmc.get(&slot.link).await?);
        if now.inserted() == inserted || Instant::now() >= until {
            return Ok(now.told());
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// Takes the image's address out of what a controller says. It may repeat it cut or rewritten, so where the address
/// holds a secret, words that still quote one are not passed on.
fn scrubbed(why: Failure, image: &str, url: &Url) -> Failure {
    let Failure::Status(code, Some(said)) = why else {
        return why;
    };
    let said = said
        .replace(image, "the image")
        .replace(url.as_str(), "the image");
    let secrets: Vec<&str> = [url.password(), url.query()]
        .into_iter()
        .flatten()
        .filter(|secret| !secret.is_empty())
        .collect();
    let quoted = !secrets.is_empty()
        && (said.contains("://")
            || said.contains(['@', '?'])
            || secrets.iter().any(|secret| said.contains(secret)));
    Failure::Status(code, (!quoted).then_some(said))
}

pub(crate) fn insert(
    settings: &Arc<Settings>,
    name: &str,
    image: &str,
) -> Result<MediaSlot, ProviderError> {
    // Never said back: an address may hold a password.
    let url = Url::parse(image)
        .ok()
        .filter(|url| url.has_host() && image.len() <= MOST_LINK)
        .filter(|_| !image.chars().any(|c| c.is_control() || c.is_whitespace()))
        .ok_or_else(|| {
            ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "an image is named by a URL with a host, such as https://files/image.iso",
            )
        })?;
    system::run(settings, async || {
        let (mut reached, slots) = read(settings).await?;
        let slot = pick(slots, name, Slot::insert, "it takes no image from a URL")?;
        if slot.inserted() {
            let words = format!("the slot {} holds an image: eject it first", slot.name);
            return Err(Missing::Which(Status::GUATIAO_ERR_BUSY, words));
        }
        let Some(target) = slot.insert() else {
            let words = format!("the slot {} takes no image from a URL", slot.name);
            return Err(Missing::Which(Status::GUATIAO_ERR_UNSUPPORTED, words));
        };
        let body = Insert {
            image: image.to_owned(),
        };
        reached
            .bmc
            .post(target, &body)
            .await
            .map_err(|why| scrubbed(why, image, &url))?;
        Ok(settled(&mut reached.bmc, &slot, true, settings.limit).await?)
    })
}

pub(crate) fn eject(settings: &Arc<Settings>, name: &str) -> Result<MediaSlot, ProviderError> {
    system::run(settings, async || {
        let (mut reached, slots) = read(settings).await?;
        let slot = pick(slots, name, Slot::eject, "its images cannot be ejected")?;
        if !slot.inserted() {
            return Ok(slot.told());
        }
        let Some(target) = slot.eject() else {
            let words = format!("the slot {} cannot be ejected", slot.name);
            return Err(Missing::Which(Status::GUATIAO_ERR_UNSUPPORTED, words));
        };
        reached.bmc.post(target, &Nothing {}).await?;
        Ok(settled(&mut reached.bmc, &slot, false, settings.limit).await?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_shown_without_its_secrets() {
        assert_eq!(
            shown("https://ana:secret@files.example/a.iso?token=1#x").as_deref(),
            Some("https://ana@files.example/a.iso")
        );
        assert_eq!(shown("a.iso?token=1").as_deref(), Some("a.iso"));
        assert_eq!(shown("ana:secret@files/a.iso"), None);
        assert_eq!(shown("//ana:secret@files/a.iso"), None);
    }

    #[test]
    fn what_a_controller_says_of_an_image_holds_no_password() {
        let image = "smb://ana:s3cret@files/a.iso";
        let url = Url::parse(image).unwrap();
        let words = |said: &str| {
            let why = Failure::Status(400, Some(said.to_owned()));
            scrubbed(why, image, &url).to_string()
        };
        let whole = words("cannot mount smb://ana:s3cret@files/a.iso");
        assert!(whole.contains("cannot mount the image"), "{whole}");
        // Cut short, or said by itself: nothing of it is passed on.
        for said in ["cannot mount smb://ana:s3c", "s3cret was refused"] {
            let words = words(said);
            assert!(!words.contains("s3c"), "{words}");
        }
    }
}
