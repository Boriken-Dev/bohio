//! A whole address, as a person types or pastes it, and as it is given out.

use std::collections::BTreeMap;

use guamo::connection::{Builder, Place};
use guamo::dialect::{Dialect, HostRule};
use guamo::{ConnectionString, Error, Problem, scheme_of};
use guatiao::schema::SchemaRef;
use guatiao::{FromValue, Schema, Secret, ToValue, Value};

use crate::Resolved;
use crate::others::rdp;

/// A whole address taken apart into the fields of a connection.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Typed {
    /// The protocol, when the address names one.
    pub scheme: Option<String>,
    /// The name or the IP address, without the brackets of an IPv6 one.
    pub address: Option<String>,
    /// The port.
    pub port: Option<u16>,
    /// What follows: the path, the query and the fragment, as written.
    pub path: Option<String>,
    /// The user name.
    pub username: Option<String>,
    /// Settings the address says by its protocol.
    #[map(default)]
    pub options: BTreeMap<String, Value>,
    /// The names of the secrets that were in it. They are in none of the fields.
    #[map(default)]
    pub left_out: Vec<String>,
    /// What it says that is not taken over, and why: a sentence each, for a person.
    #[map(default)]
    pub not_taken: Vec<String>,
}

/// Every protocol read alike: a host, or a path in place of one, such as a device's.
struct Any;

impl Dialect for Any {
    fn host(&self) -> HostRule {
        HostRule::UnlessPath
    }
}

/// Whether an option of this name may be shown and kept as it is: its name does not say that it holds a secret.
#[must_use]
pub fn may_be_shown(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    !["pass", "secret", "token", "credential"]
        .iter()
        .any(|word| key.contains(word))
}

/// What is wrong with an address, for a person.
fn words(error: &Error) -> String {
    match error {
        Error::NoHost => "the address names no host",
        Error::At { problem, .. } => match problem {
            Problem::Port => "the port is no number up to 65535",
            Problem::Bracket => "an IPv6 address goes in brackets, as in [fe80::1]:22",
            Problem::Escape | Problem::Utf8 => {
                "a % in the address stands for a character, and this one does not"
            }
            Problem::Marker => "*** stands in the address for a secret that was left out",
            _ => return error.to_string(),
        },
        _ => return error.to_string(),
    }
    .to_owned()
}

impl Typed {
    /// Takes `text` apart: `scheme://user@host:port/path?query#fragment`, or `host` and `host:port` alone.
    ///
    /// # Errors
    ///
    /// Why it does not read, for a person. It never repeats a password.
    pub fn read(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if let Some(link) = remote_desktop(text) {
            return link;
        }
        let named = text.contains("://");
        // Read alone, `host:22` would be a protocol and what is for it.
        let whole = if named {
            text.to_owned()
        } else {
            format!("host://{text}")
        };
        let whole = ConnectionString::parse(&whole, &Any).map_err(|error| words(&error))?;
        let saved = whole.saved(may_be_shown);
        let kept = ConnectionString::parse(saved.text(), &Any).map_err(|error| words(&error))?;
        let mut path = kept.path_as_written().to_owned();
        if let Some(query) = kept.query() {
            path.push('?');
            path.push_str(query);
        }
        if let Some((_, fragment)) = saved.text().split_once('#') {
            path.push('#');
            path.push_str(fragment);
        }
        let host = kept.host();
        let mut typed = Self {
            scheme: scheme_of(text)
                .filter(|_| named)
                .map(str::to_ascii_lowercase),
            address: host
                .map(|host| host.name().into_owned())
                .filter(|name| !name.is_empty()),
            port: host.and_then(|host| host.port()),
            path: Some(path).filter(|path| !path.is_empty()),
            username: kept.user().map(|user| user.into_owned()),
            options: BTreeMap::new(),
            left_out: saved
                .taken()
                .iter()
                .map(|taken| match taken.place() {
                    Place::Option(name) | Place::Rest(name) => name.clone(),
                    _ => "password".to_owned(),
                })
                .collect(),
            not_taken: Vec::new(),
        };
        if typed.scheme.as_deref() == Some("vnc") {
            typed.as_vnc()?;
        }
        Ok(typed)
    }

    /// Reads what addresses of VNC say in their own way: a small port is the number of a display, and the names of RFC 7869
    /// are settings.
    fn as_vnc(&mut self) -> Result<(), String> {
        if let Some(display @ 0..100) = self.port {
            self.port = Some(5900 + display);
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        let whole = after_a_host(path)?;
        let mut rest = Vec::new();
        for option in whole.options() {
            let (key, value) = (option.key(), option.value().unwrap_or("true"));
            match key.to_ascii_lowercase().as_str() {
                "vncusername" => self.username = Some(value.to_owned()),
                "viewonly" => {
                    let only = matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes");
                    self.options.insert("view_only".to_owned(), only.into());
                }
                "qualitylevel" => {
                    let quality = value.parse::<u8>().ok().filter(|quality| *quality <= 9);
                    let quality = quality.ok_or("QualityLevel is from 0 to 9")?;
                    self.options
                        .insert("quality".to_owned(), i64::from(quality).into());
                }
                "securitytype" => {
                    // The kinds that ask for a password alone; the others here ask for an account.
                    let with = match value {
                        "2" | "258" | "261" => "password",
                        "30" | "113" | "256" | "259" | "262" => "account",
                        _ => continue,
                    };
                    self.options.insert("sign_in".to_owned(), with.into());
                }
                // They change nothing here.
                "connectionname" | "colorlevel" | "compressionlevel" | "applicationid"
                | "saveconnection" | "savelocally" | "channelsecurity" => {}
                _ => rest.push((key.to_owned(), option.value().map(str::to_owned))),
            }
        }
        if rest.len() < whole.options().count() {
            let mut left = Builder::new("any").host("host", None);
            for (key, value) in &rest {
                left = match value {
                    Some(value) => left.option(key, value),
                    None => left.option(key, "true"),
                };
            }
            let left = left.build(&Any).map_err(|error| words(&error))?;
            let left = left.as_str_with_secrets();
            let query = left.find('?').map_or("", |at| &left[at..]);
            let fragment = path.find('#').map_or("", |at| &path[at..]);
            let front = whole.path_as_written();
            let path = format!("{front}{query}{fragment}");
            self.path = Some(path).filter(|path| !path.is_empty() && path != "/");
        }
        Ok(())
    }
}

/// What `text` says when it is a link of Microsoft's Remote Desktop, `rdp://full%20address=s:HOST&...`, which has its
/// settings where the host is.
fn remote_desktop(text: &str) -> Option<Result<Typed, String>> {
    let (scheme, said) = text.split_once("://")?;
    let said = said.trim_end_matches('/');
    if !scheme.eq_ignore_ascii_case("rdp") || !said.split(['/', '?']).next()?.contains('=') {
        return None;
    }
    let whole = ConnectionString::parse(&format!("any://host/?{said}"), &Any).ok()?;
    let pairs: Vec<_> = whole.options().collect();
    let pairs = pairs.iter();
    let pairs = pairs.filter_map(|pair| Some((pair.key(), pair.value()?)));
    let desktop = rdp::Settings::of_link(pairs)?.desktop();
    Some(
        desktop
            .map_err(|(_, words)| words.to_owned())
            .map(|desktop| Typed {
                scheme: Some("rdp".to_owned()),
                address: Some(desktop.address),
                port: desktop.port,
                path: None,
                username: desktop.username,
                options: desktop.options,
                left_out: desktop.secrets,
                not_taken: desktop
                    .left
                    .iter()
                    .map(|(name, why)| format!("{name}: {why}"))
                    .collect(),
            }),
    )
}

/// What follows an address, `path`, as its path and the options it says after a `?`, by their names.
///
/// # Errors
///
/// Why it does not read, for a person.
pub fn options_of(path: &str) -> Result<(String, Vec<(String, String)>), String> {
    let whole = after_a_host(path)?;
    let options = whole
        .options()
        .map(|option| {
            // One without a value is switched on.
            let value = option.value().unwrap_or("true");
            (option.key().to_owned(), value.to_owned())
        })
        .collect();
    Ok((whole.path_as_written().to_owned(), options))
}

/// The path in what follows an address, `path`, with what is escaped in it as what it stands for.
///
/// # Errors
///
/// Why it does not read, for a person.
pub fn path_of(path: &str) -> Result<String, String> {
    Ok(after_a_host(path)?.path().into_owned())
}

/// The options in what follows an address, `path`, as the values `schema` describes, by their names.
///
/// # Errors
///
/// Which option is not one of the schema's or not as it says, for a person. It never repeats what was given.
pub fn settings_of(path: &str, schema: SchemaRef<'_>) -> Result<Value, String> {
    guatiao_guamo::read(after_a_host(path)?.options(), schema).map_err(|error| error.to_string())
}

/// What follows the `#` of an address, as what it stands for; `None` when it has none.
///
/// # Errors
///
/// Why it does not read, for a person.
pub fn fragment_of(address: &str) -> Result<Option<String>, String> {
    let Some(at) = address.find('#') else {
        return Ok(None);
    };
    let whole = after_a_host(&address[at..])?;
    Ok(whole.fragment().map(|fragment| fragment.into_owned()))
}

/// `text` as it follows an address, with the `#`.
///
/// # Errors
///
/// Why no address holds it, for a person.
pub fn fragment(text: &str) -> Result<String, String> {
    let whole = Builder::new("any").host("host", None).fragment(text);
    let whole = whole.build(&Any).map_err(|error| words(&error))?;
    let whole = whole.as_str_with_secrets();
    let at = whole
        .find('#')
        .ok_or("the address names nothing after its #")?;
    Ok(whole[at..].to_owned())
}

/// `path`, what follows an address, without the secrets it says; as it is when there are none.
pub(crate) fn without_secrets(path: &str) -> String {
    let slash = if path.starts_with(['/', '?', '#']) {
        ""
    } else {
        "/"
    };
    match Typed::read(&format!("any://host{slash}{path}")) {
        Ok(read) if !read.left_out.is_empty() => read.path.unwrap_or_default(),
        _ => path.to_owned(),
    }
}

fn after_a_host(path: &str) -> Result<ConnectionString, String> {
    let slash = if path.is_empty() || path.starts_with(['/', '?', '#']) {
        ""
    } else {
        "/"
    };
    ConnectionString::parse(&format!("any://host{slash}{path}"), &Any)
        .map_err(|error| words(&error))
}

impl Resolved {
    /// The whole address of what this opens, without any secret and without its other settings.
    ///
    /// # Errors
    ///
    /// Why it has none, for a person.
    pub fn uri(&self) -> Result<String, String> {
        let front = self.front(None)?;
        let tail = self.path.as_ref().map_or("", |path| &path.value);
        let slash = if tail.is_empty() || tail.starts_with(['/', '?', '#']) {
            ""
        } else {
            "/"
        };
        // What was kept by hand may hold a secret still.
        let whole = ConnectionString::parse(&format!("{front}{slash}{tail}"), &Any)
            .map_err(|error| words(&error))?;
        Ok(whole.saved(may_be_shown).text().to_owned())
    }

    /// [`Resolved::uri`] with `password` in it, for a person who asked for that.
    ///
    /// # Errors
    ///
    /// Why it has none, for a person.
    pub fn uri_with(&self, password: &str) -> Result<Secret<String>, String> {
        let whole = self.uri()?;
        let bare = self.front(None)?;
        let tail = whole
            .strip_prefix(&bare)
            .ok_or("its address cannot hold a password")?;
        let mut held = self.front(Some(password))?;
        held.push_str(tail);
        Ok(Secret::new(held))
    }

    /// The address as far as the path, which is not in it.
    fn front(&self, password: Option<&str>) -> Result<String, String> {
        let mut parts = Builder::new(&self.scheme);
        if let Some(user) = self.username.as_ref().filter(|user| !user.value.is_empty()) {
            parts = parts.user(&user.value);
        }
        if let Some(password) = password {
            parts = parts.password(password);
        }
        parts = match &self.address {
            Some(address) => parts.host(&address.value, self.port.as_ref().map(|port| port.value)),
            None if self.path.is_some() => parts.empty_authority(),
            None => return Err("it has no address yet".to_owned()),
        };
        let front = parts.path("/").build(&Any).map_err(|error| words(&error))?;
        Ok(front.as_str_with_secrets().trim_end_matches('/').to_owned())
    }
}

#[cfg(test)]
mod tests {
    use guatiao_serde::Presentation;
    use guatiao_serde::text::json;

    use super::*;
    use crate::{Connection, Contents, Shelf};

    #[test]
    fn a_name_that_says_it_holds_a_secret_is_not_shown() {
        for key in [
            "password",
            "Passphrase",
            "client_secret",
            "Token",
            "credentials",
        ] {
            assert!(!may_be_shown(key), "{key}");
        }
        for key in ["agent", "known_hosts", "identity", "show"] {
            assert!(may_be_shown(key), "{key}");
        }
    }

    #[test]
    fn what_follows_a_hash_is_escaped_and_read_back() {
        for text in ["attic", "a/b#c", "50 %", "Büro", "a?b=c&d"] {
            let held = format!("tcp://hut:7620{}", fragment(text).unwrap());
            assert_eq!(held.matches('#').count(), 1, "{held}");
            assert_eq!(fragment_of(&held).unwrap().as_deref(), Some(text));
        }
        assert_eq!(fragment_of("tcp://hut").unwrap(), None);
        assert!(fragment_of("tcp://hut#%zz").is_err());
    }

    #[test]
    fn a_whole_address_is_taken_apart() {
        let it = Typed::read(" SSH://root@Attic.lan:2222/srv?compression=yes#top ").unwrap();
        assert_eq!(it.scheme.as_deref(), Some("ssh"));
        assert_eq!(it.address.as_deref(), Some("Attic.lan"));
        assert_eq!(it.port, Some(2222));
        assert_eq!(it.path.as_deref(), Some("/srv?compression=yes#top"));
        assert_eq!(it.username.as_deref(), Some("root"));
        assert!(it.left_out.is_empty());
    }

    #[test]
    fn an_address_of_vnc_may_name_a_display_and_the_settings_of_its_standard() {
        let read = |text| Typed::read(text).unwrap();
        assert_eq!(read("vnc://attic:1").port, Some(5901));
        assert_eq!(read("vnc://attic:5999").port, Some(5999));
        assert_eq!(read("ssh://attic:1").port, Some(1));

        let it = read(
            "vnc://attic:5900/?VncUsername=ana&VncPassword=no&ViewOnly=true&QualityLevel=4&SecurityType=2\
             &ColorLevel=2&ConnectionName=Attic&shared=false",
        );
        assert_eq!(it.username.as_deref(), Some("ana"));
        assert_eq!(it.left_out, ["VncPassword"]);
        let options = [
            ("quality", 4_i64.into()),
            ("sign_in", "password".into()),
            ("view_only", true.into()),
        ];
        let options = options.map(|(name, value): (_, Value)| (name.to_owned(), value));
        assert_eq!(it.options, BTreeMap::from(options));
        assert_eq!(it.path.as_deref(), Some("/?shared=false"));
        assert_eq!(read("vnc://attic/?ViewOnly=1").path, None);
        assert!(Typed::read("vnc://attic/?QualityLevel=best").is_err());
    }

    #[test]
    fn a_link_of_remote_desktop_is_taken_apart() {
        let it = Typed::read(
            "RDP://full%20address=s:%5B2001:db8::1%5D:3390&username=s:LAB%5Cana&desktopwidth=i:1280&audiomode=i:0\
             &domain=s:LAB&password%2051=b:01000000&screen%20mode%20id=i:2",
        )
        .unwrap();
        assert_eq!(it.scheme.as_deref(), Some("rdp"));
        assert_eq!(it.address.as_deref(), Some("2001:db8::1"));
        assert_eq!((it.port, it.path), (Some(3390), None));
        assert_eq!(it.username.as_deref(), Some("LAB\\ana"));
        assert_eq!(it.left_out, ["password 51"]);
        let options = [
            ("domain", "LAB".into()),
            ("sound", true.into()),
            ("width", 1280_i64.into()),
        ];
        let options = options.map(|(name, value): (_, Value)| (name.to_owned(), value));
        assert_eq!(it.options, BTreeMap::from(options));
        assert!(it.not_taken.is_empty(), "{:?}", it.not_taken);
        let lost = Typed::read("rdp://full%20address=s:a&use%20multimon=i:1").unwrap();
        assert_eq!(lost.not_taken, ["use multimon: one screen is shown"]);

        let why = Typed::read("rdp://full%20address=s:a&remoteapplicationmode=i:1").unwrap_err();
        assert!(why.contains("program"), "{why}");
        let usual = Typed::read("rdp://ana@attic:3390/?width=800").unwrap();
        assert_eq!(usual.address.as_deref(), Some("attic"));
        assert_eq!(usual.path.as_deref(), Some("/?width=800"));
    }

    #[test]
    fn a_host_alone_names_no_protocol() {
        let it = Typed::read("attic:22").unwrap();
        assert_eq!((it.scheme, it.port), (None, Some(22)));
        assert_eq!(it.address.as_deref(), Some("attic"));
        let it = Typed::read("[fe80::1]:5900").unwrap();
        assert_eq!(it.address.as_deref(), Some("fe80::1"));
        assert_eq!(it.port, Some(5900));
        assert_eq!(
            Typed::read("serial:///dev/ttyS0").unwrap().path.as_deref(),
            Some("/dev/ttyS0")
        );
    }

    #[test]
    fn a_secret_is_named_and_is_nowhere() {
        let it = Typed::read("vnc://me:hunter2@attic/?quality=7&api-token=hunter3").unwrap();
        assert_eq!(it.left_out, ["password", "api-token"]);
        assert_eq!(it.username.as_deref(), Some("me"));
        assert_eq!(it.path.as_deref(), Some("/?quality=7"));
        assert!(
            !json::to_string_pretty(&it.to_value().unwrap(), Presentation::new())
                .unwrap()
                .contains("hunter")
        );
        for wrong in ["vnc://me:hunter2@attic:99999", "vnc://me:hunter2@[::1", ""] {
            let why = Typed::read(wrong).unwrap_err();
            assert!(!why.contains("hunter") && !why.contains("byte"), "{why}");
        }
    }

    #[test]
    fn the_options_of_an_address_are_told_from_its_path() {
        let of = |path: &str| options_of(path).unwrap();
        assert_eq!(of(""), (String::new(), Vec::new()));
        let (path, options) = of("/dev/ttyS0?baud_rate=9600&parity=e%76en");
        assert_eq!(path, "/dev/ttyS0");
        let options: Vec<_> = options.iter().map(|(k, v)| (&**k, &**v)).collect();
        assert_eq!(options, [("baud_rate", "9600"), ("parity", "even")]);
    }

    #[test]
    fn what_a_connection_opens_is_given_out_and_reads_back() {
        let mut connection = Connection {
            id: "c".to_owned(),
            scheme: "vnc".to_owned(),
            ..Connection::default()
        };
        let shelf = Shelf::from(Contents::default());
        assert!(shelf.resolve(&connection).uri().is_err());
        connection.address = Some("fe80::1".to_owned());
        connection.port = Some(5901);
        connection.username = Some("a b".to_owned());
        connection.path = Some("?quality=7&password=hunter2".to_owned());
        let uri = shelf.resolve(&connection).uri().unwrap();
        assert_eq!(uri, "vnc://a%20b@[fe80::1]:5901?quality=7");
        let held = shelf.resolve(&connection).uri_with("p@ss/w:rd").unwrap();
        assert_eq!(
            held.expose(),
            "vnc://a%20b:p%40ss%2Fw%3Ard@[fe80::1]:5901?quality=7"
        );
        let back = Typed::read(&uri).unwrap();
        assert_eq!(back.address, connection.address);
        assert_eq!(back.username, connection.username);
        assert_eq!(back.port, connection.port);
        assert_eq!(back.path.as_deref(), Some("?quality=7"));
    }
}
