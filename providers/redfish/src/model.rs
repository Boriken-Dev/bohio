//! What of Redfish's resources is read, and what is written. Every member may be missing, null or of another kind than the
//! schema says: controllers stray from it, and one stray member is no reason to lose the rest.

use bohio_api::guatiao::{FromValue, MapError, ToValue, Value};

/// The most characters kept of a text a controller says, for a person to read.
const MOST_WORDS: usize = 256;
/// The longest link that is followed, in bytes.
pub(crate) const MOST_LINK: usize = 2048;

/// A member that is read where it holds what is expected, and left out where it does not.
pub(crate) struct Lax<T>(pub(crate) Option<T>);

impl<T> Default for Lax<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: FromValue> FromValue for Lax<T> {
    fn from_value(value: &Value) -> Result<Self, MapError> {
        Ok(Self(T::from_value(value).ok()))
    }
}

/// `text` without what moves a terminal or turns the reading direction, at most `most` characters; `None` when nothing is
/// left. Firmware says `""` for what it has no value for.
pub(crate) fn clean(text: &str, most: usize) -> Option<String> {
    let kept: String = text
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(most)
        .collect();
    Some(kept.trim().to_owned()).filter(|kept| !kept.is_empty())
}

impl Lax<String> {
    /// The text, for a person.
    pub(crate) fn words(&self) -> Option<String> {
        clean(self.0.as_deref()?, MOST_WORDS)
    }

    /// The text as a link, as it was said.
    pub(crate) fn link(&self) -> Option<&str> {
        self.0
            .as_deref()
            .filter(|link| !link.is_empty() && link.len() <= MOST_LINK)
    }
}

impl<T> Lax<Vec<Lax<T>>> {
    /// The items that could be read.
    pub(crate) fn items(&self) -> impl Iterator<Item = &T> {
        self.0.iter().flatten().filter_map(|item| item.0.as_ref())
    }
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Link {
    #[map(rename = "@odata.id")]
    pub(crate) id: Lax<String>,
}

impl Lax<Link> {
    pub(crate) fn path(&self) -> Option<&str> {
        self.0.as_ref().and_then(|link| link.id.link())
    }
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Root {
    #[map(rename = "RedfishVersion")]
    pub(crate) version: Lax<String>,
    #[map(rename = "Systems")]
    pub(crate) systems: Lax<Link>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Collection {
    #[map(rename = "Members")]
    pub(crate) members: Lax<Vec<Lax<Link>>>,
    #[map(rename = "Members@odata.nextLink")]
    pub(crate) next: Lax<String>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct System {
    #[map(rename = "Id")]
    pub(crate) id: Lax<String>,
    #[map(rename = "Name")]
    pub(crate) name: Lax<String>,
    /// The name the operating system gives itself, where the controller sees it.
    #[map(rename = "HostName")]
    pub(crate) host_name: Lax<String>,
    #[map(rename = "PowerState")]
    pub(crate) power: Lax<String>,
    #[map(rename = "Manufacturer")]
    pub(crate) maker: Lax<String>,
    #[map(rename = "Model")]
    pub(crate) model: Lax<String>,
    #[map(rename = "SerialNumber")]
    pub(crate) serial: Lax<String>,
    /// The service tag, on a Dell.
    #[map(rename = "SKU")]
    pub(crate) sku: Lax<String>,
    #[map(rename = "Status")]
    pub(crate) status: Lax<Health>,
    #[map(rename = "Actions")]
    pub(crate) actions: Lax<SystemActions>,
    #[map(rename = "Links")]
    pub(crate) links: Lax<SystemLinks>,
    #[map(rename = "VirtualMedia")]
    pub(crate) media: Lax<Link>,
}

impl System {
    /// Whether it is a Dell, by the standard's own members. `Manufacturer` is optional, and firmware leaves it out, so a
    /// model that only Dell has counts too.
    pub(crate) fn is_dell(&self) -> bool {
        let says = |member: &Lax<String>, word: &str| {
            member
                .0
                .as_ref()
                .is_some_and(|text| text.to_ascii_lowercase().contains(word))
        };
        says(&self.maker, "dell") || says(&self.model, "poweredge")
    }

    pub(crate) fn health(&self) -> Option<String> {
        self.status.0.as_ref()?.health.words()
    }
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Health {
    #[map(rename = "Health")]
    pub(crate) health: Lax<String>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct SystemActions {
    #[map(rename = "#ComputerSystem.Reset")]
    pub(crate) reset: Lax<ResetAction>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct ResetAction {
    pub(crate) target: Lax<String>,
    #[map(rename = "ResetType@Redfish.AllowableValues")]
    pub(crate) allowed: Lax<Vec<Lax<String>>>,
    #[map(rename = "@Redfish.ActionInfo")]
    pub(crate) info: Lax<String>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct ActionInfo {
    #[map(rename = "Parameters")]
    pub(crate) parameters: Lax<Vec<Lax<Parameter>>>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Parameter {
    #[map(rename = "Name")]
    pub(crate) name: Lax<String>,
    #[map(rename = "AllowableValues")]
    pub(crate) allowed: Lax<Vec<Lax<String>>>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct SystemLinks {
    #[map(rename = "ManagedBy")]
    pub(crate) managed_by: Lax<Vec<Lax<Link>>>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Manager {
    #[map(rename = "VirtualMedia")]
    pub(crate) media: Lax<Link>,
}

/// One slot of virtual media.
#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Medium {
    #[map(rename = "Id")]
    pub(crate) id: Lax<String>,
    #[map(rename = "Image")]
    pub(crate) image: Lax<String>,
    #[map(rename = "ImageName")]
    pub(crate) image_name: Lax<String>,
    #[map(rename = "Inserted")]
    pub(crate) inserted: Lax<bool>,
    #[map(rename = "Actions")]
    pub(crate) actions: Lax<MediumActions>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct MediumActions {
    #[map(rename = "#VirtualMedia.InsertMedia")]
    pub(crate) insert: Lax<Action>,
    #[map(rename = "#VirtualMedia.EjectMedia")]
    pub(crate) eject: Lax<Action>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Action {
    pub(crate) target: Lax<String>,
}

/// What a refusal says (DSP0266, "Error responses").
#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Refusal {
    pub(crate) error: Lax<RefusalBody>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct RefusalBody {
    pub(crate) message: Lax<String>,
    #[map(rename = "@Message.ExtendedInfo")]
    pub(crate) extended: Lax<Vec<Lax<Extended>>>,
}

#[derive(FromValue, Default)]
#[map(crate = ::bohio_api::guatiao, default)]
pub(crate) struct Extended {
    #[map(rename = "Message")]
    pub(crate) message: Lax<String>,
}

/// The body of `ComputerSystem.Reset`.
#[derive(ToValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct Reset {
    #[map(rename = "ResetType")]
    pub(crate) reset_type: String,
}

/// The body of `VirtualMedia.InsertMedia`.
#[derive(ToValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct Insert {
    #[map(rename = "Image")]
    pub(crate) image: String,
}

/// The body of an action that takes nothing, which some controllers want all the same.
#[derive(ToValue)]
#[map(crate = ::bohio_api::guatiao)]
pub(crate) struct Nothing {}

#[cfg(test)]
mod tests {
    use bohio_api::guatiao::value::Alloc;
    use guatiao_serde::Presentation;
    use guatiao_serde::text::json;

    use super::*;

    fn read<T: FromValue>(text: &str) -> T {
        let value = json::from_str(text, Alloc::rust(), Presentation::new()).unwrap();
        T::from_value(&value).unwrap()
    }

    /// The shape a real iDRAC9 answers, cut to what is read and what stands beside it.
    #[test]
    fn a_service_root_of_an_idrac_reads() {
        let root: Root = read(
            r##"{"@odata.id":"/redfish/v1","Id":"RootService","Name":"Root Service",
            "Product":"Integrated Dell Remote Access Controller","RedfishVersion":"1.17.0","Vendor":"Dell",
            "Systems":{"@odata.id":"/redfish/v1/Systems"},"Managers":{"@odata.id":"/redfish/v1/Managers"},
            "Oem":{"Dell":{"IsBranded":0,"ServiceTag":"REDACTED"}}}"##,
        );
        assert_eq!(root.version.words().as_deref(), Some("1.17.0"));
        assert_eq!(root.systems.path(), Some("/redfish/v1/Systems"));
    }

    #[test]
    fn what_is_missing_empty_null_or_of_another_kind_is_left_out() {
        let system: System = read(
            r#"{"Name":"","Model":"   ","Manufacturer":null,"SerialNumber":42,"PowerState":["On"],
            "Status":"OK","Links":{"ManagedBy":[7,{"@odata.id":"/redfish/v1/Managers/1"}]},"Unknown":{"a":1}}"#,
        );
        assert_eq!(system.name.words(), None);
        assert_eq!(system.model.words(), None);
        assert_eq!(system.maker.words(), None);
        assert_eq!(system.serial.words(), None);
        assert_eq!(system.power.words(), None);
        assert_eq!(system.health(), None);
        let managers: Vec<_> = system
            .links
            .0
            .unwrap()
            .managed_by
            .items()
            .filter_map(|link| link.id.link().map(str::to_owned))
            .collect();
        assert_eq!(managers, ["/redfish/v1/Managers/1"]);
    }

    #[test]
    fn a_dell_is_known_by_either_standard_member() {
        let dell = |text: &str| read::<System>(text).is_dell();
        for maker in ["Dell Inc.", "DELL INC.", "dell inc."] {
            assert!(dell(&format!(r#"{{"Manufacturer":"{maker}"}}"#)), "{maker}");
        }
        assert!(dell(r#"{"Model":"PowerEdge R440"}"#));
        assert!(!dell(
            r#"{"Manufacturer":"HPE","Model":"ProLiant DL380 Gen10"}"#
        ));
        assert!(!dell(r#"{"Manufacturer":"Supermicro","Model":"X11DPU"}"#));
        assert!(!dell("{}"));
    }

    #[test]
    fn what_a_controller_says_is_cleaned_and_bounded() {
        assert_eq!(clean("a\u{202e}b\u{7}\n c", 99).as_deref(), Some("ab c"));
        assert_eq!(
            clean(&"x".repeat(1000), 256).map(|text| text.len()),
            Some(256)
        );
        assert_eq!(clean(" \t ", 9), None);
    }

    #[test]
    fn the_bodies_are_written_as_the_standard_names_them() {
        let written = |value: &Value| json::to_string(value, Presentation::new()).unwrap();
        let reset = Reset {
            reset_type: "ForceOff".to_owned(),
        };
        assert_eq!(
            written(&reset.to_value().unwrap()),
            r#"{"ResetType":"ForceOff"}"#
        );
        assert_eq!(written(&Nothing {}.to_value().unwrap()), "{}");
    }
}
