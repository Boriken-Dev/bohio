//! Which of the vaults the instances reach are one vault, reached in more than one way.

use alloc::string::String;
use alloc::vec::Vec;

use guacara_api::{Caller, VaultInfo};

use crate::guacara::Guacara;

/// A way to a vault: an instance, and the vault within it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Way {
    /// The instance.
    pub instance: String,
    /// How the instance's item ids begin for what the vault holds, before a `/`; empty for an instance that is one vault.
    pub within: String,
}

/// The vaults of `reached` that more than one way leads to, the ways in the order they come.
fn joined(reached: impl IntoIterator<Item = (Way, VaultInfo)>) -> Vec<Vec<Way>> {
    let mut vaults: Vec<(VaultInfo, Vec<Way>)> = Vec::new();
    for (way, vault) in reached {
        match vaults.iter_mut().find(|(held, _)| held.is_same(&vault)) {
            Some((_, ways)) => ways.push(way),
            None => vaults.push((vault, Vec::from([way]))),
        }
    }
    vaults
        .into_iter()
        .map(|(_, ways)| ways)
        .filter(|ways| ways.len() > 1)
        .collect()
}

impl Guacara {
    /// The vaults that more than one way leads to, such as one kept here that another machine shares too: for each, its ways,
    /// this computer's own before another machine's. They hold the same content now, as their providers tell it
    /// ([`VaultInfo::is_same`]), so a list for people can show them as one; what is read or written goes the way that was asked.
    /// Nothing is unlocked for it and nobody is asked, and an instance that cannot answer is left out. An instance of another
    /// machine is asked over its link.
    #[must_use]
    pub fn ways(&self, caller: &Caller) -> Vec<Vec<Way>> {
        let mut caller = caller.clone();
        caller.attended = false;
        let instances = self.instances(&caller).into_iter();
        let mut instances: Vec<(bool, String)> = instances
            .filter_map(|instance| {
                let info = self.describe(&instance.name, &caller).ok()?;
                info.can_tell_vaults.then_some((info.relays, instance.name))
            })
            .collect();
        instances.sort_by_key(|(relays, _)| *relays);
        joined(instances.into_iter().flat_map(|(_, instance)| {
            let told = self.vaults(&instance, &caller);
            let vaults = told.map(|told| told.vaults).unwrap_or_default();
            vaults.into_iter().map(move |vault| {
                let way = Way {
                    instance: instance.clone(),
                    within: vault.name.clone(),
                };
                (way, vault)
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use guacara_api::LockState;

    use super::*;

    fn way(instance: &str, within: &str) -> Way {
        Way {
            instance: instance.into(),
            within: within.into(),
        }
    }

    #[test]
    fn ways_are_joined_by_id_and_content_and_by_nothing_less() {
        let vault = |id: Option<&str>, revision: Option<&str>| {
            let mut vault = VaultInfo::new("", LockState::Unlocked);
            vault.id = id.map(Into::into);
            vault.revision = revision.map(Into::into);
            vault
        };
        let reached = [
            (way("home", ""), vault(Some("a"), Some("1"))),
            (way("memory", ""), vault(None, None)),
            (way("odd", ""), vault(Some("b"), None)),
            (way("desk", "home"), vault(Some("a"), Some("1"))),
            (way("desk", "copy"), vault(Some("a"), Some("2"))),
            (way("desk", "odd"), vault(Some("b"), None)),
            (way("lab", "memory"), vault(None, None)),
            (way("lab", "home"), vault(Some("a"), Some("1"))),
        ];
        assert_eq!(
            joined(reached),
            [[way("home", ""), way("desk", "home"), way("lab", "home")]]
        );
    }
}
