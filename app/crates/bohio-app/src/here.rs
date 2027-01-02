//! Machines this program reaches itself, with the providers it carries: they need no Bohío.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use bohio_api::model::{DesktopOpen, EnvVar, ProgramSpec, TerminalOpen};
use bohio_api::{Asker, DesktopSource, Terminal, TerminalSource, vocab};
use bohio_app_collection::{RecordForm, Typed};
use bohio_ssh::SshSettings;
use guatiao::library::registry::Registry;
use guatiao::library::{Instance, InstantiateError, Object, Offer, ProviderError};
use guatiao::schema::validate::read_text;
use guatiao::schema::{FieldRef, SchemaRef};
use guatiao::value::{TryAsMut, TryAsRef};
use guatiao::{Alloc, FromValue, Map, Number, Schema, Status, ToValue, Value};

use crate::desktop::Desktop;
use crate::link::Over;
use crate::local::LocalConfig;
use crate::model::{self, Ending, Open, Protocols, Surface};

/// A protocol, and what opens it.
struct Protocol {
    scheme: &'static str,
    provider: &'static str,
    place: Place,
    shows: Shows,
    in_the_clear: bool,
    /// A machine may also be opened without proving who it is. One that is known by a key has to show it.
    may_lack_key: bool,
}

/// What a machine of a protocol has to show.
#[derive(Clone, Copy, PartialEq)]
enum Shows {
    Terminal,
    Screen,
    /// Its screen, unless a terminal is asked for.
    Either,
}

/// What a connection to a machine that has both opens. It is kept as a [`Surface`] is written.
#[derive(Schema)]
#[map(tag = "surface", rename_all = "snake_case")]
#[expect(dead_code, reason = "only described")]
enum Choice {
    #[schema(title = "A terminal")]
    Terminal,
    #[schema(title = "The screen")]
    Desktop,
}

/// The setting for it, beside the provider's own.
#[derive(Schema)]
#[expect(dead_code, reason = "only described")]
struct Shown {
    /// What to open there; the screen when absent.
    #[schema(title = "Opens")]
    show: Option<Choice>,
}

/// How a session begins, beside the provider's own settings.
#[derive(Schema)]
#[expect(dead_code, reason = "only described")]
struct Begins {
    /// Nothing that is typed or clicked here is sent, until that is switched off in the session.
    #[schema(title = "View only")]
    view_only: Option<bool>,
}

/// The same for a screen.
#[derive(Schema)]
#[expect(dead_code, reason = "only described")]
struct Plays {
    /// Its sound is played here from the start, where it has any.
    #[schema(title = "Play its sound")]
    play_sound: Option<bool>,
}

/// Where an address says the machine is, by the names the provider's settings have for it.
enum Place {
    /// On the network, with an account when the protocol itself has one.
    Host {
        host: &'static str,
        /// Without one, what is served there has ports of its own among the settings.
        port: Option<&'static str>,
        usual: u16,
        user: Option<&'static str>,
        /// It is a guest of the server there, `/NAME/NUMBER`: the settings that say them.
        guest: Option<(&'static str, &'static str)>,
    },
    /// A device of this machine.
    Device(&'static str),
    /// A phone adb knows, by its serial. Nothing is the only one there is.
    Phone(&'static str),
    /// This computer, in the folder its path names. Nothing is the person's own.
    Folder(&'static str),
}

/// A shell of this computer.
pub(crate) const LOCAL: &str = "shell";

/// The setting a provider that dials the machine itself has for where to dial in place of it.
const CONNECT_TO: &str = "connect_to";

const PROTOCOLS: [Protocol; 16] = [
    Protocol {
        scheme: LOCAL,
        provider: "local-shell",
        place: Place::Folder("folder"),
        shows: Shows::Terminal,
        in_the_clear: false,
        may_lack_key: false,
    },
    Protocol {
        scheme: "ssh",
        provider: "ssh",
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual: 22,
            user: Some("user"),
            guest: None,
        },
        shows: Shows::Terminal,
        in_the_clear: false,
        may_lack_key: false,
    },
    Protocol {
        scheme: "telnet",
        provider: "telnet",
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual: 23,
            user: None,
            guest: None,
        },
        shows: Shows::Terminal,
        in_the_clear: true,
        may_lack_key: false,
    },
    Protocol {
        scheme: "serial",
        provider: "serial",
        place: Place::Device("path"),
        shows: Shows::Terminal,
        in_the_clear: false,
        may_lack_key: false,
    },
    on_the_network("rfc2217", "rfc2217", 2217),
    on_the_network("serial+tcp", "serial-tcp", 7003),
    // Another name of the same, which other programs have.
    on_the_network("socket", "serial-tcp", 7003),
    // The serial console of a server, by its management controller.
    Protocol {
        scheme: "ipmi",
        provider: "ipmi",
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual: 623,
            user: Some("user"),
            guest: None,
        },
        shows: Shows::Terminal,
        in_the_clear: false,
        may_lack_key: false,
    },
    Protocol {
        scheme: "vnc",
        provider: "vnc",
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual: 5900,
            user: Some("user"),
            guest: None,
        },
        shows: Shows::Screen,
        // Some are encrypted. One that is not says so once it is open.
        in_the_clear: false,
        may_lack_key: true,
    },
    // The desktop of Windows.
    Protocol {
        scheme: "rdp",
        provider: "rdp",
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual: 3389,
            user: Some("user"),
            guest: None,
        },
        shows: Shows::Screen,
        in_the_clear: false,
        may_lack_key: false,
    },
    // A Windows machine as a whole: its desktop, and a PowerShell prompt over WinRM.
    Protocol {
        scheme: "nt",
        provider: "nt",
        place: Place::Host {
            host: "host",
            port: None,
            usual: 3389,
            user: Some("user"),
            guest: None,
        },
        shows: Shows::Either,
        in_the_clear: false,
        may_lack_key: false,
    },
    // The console of a Dell server, by its management controller.
    Protocol {
        scheme: "vnc+idrac",
        provider: "idrac",
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual: 443,
            user: Some("user"),
            guest: None,
        },
        shows: Shows::Screen,
        in_the_clear: false,
        may_lack_key: false,
    },
    // A machine of a Proxmox VE cluster, by one of its nodes.
    on_proxmox("vnc+pve", "proxmox-screen", Shows::Screen),
    on_proxmox("serial+pve", "proxmox-serial", Shows::Terminal),
    Protocol {
        scheme: "adb",
        provider: "android",
        place: Place::Phone("serial"),
        shows: Shows::Screen,
        in_the_clear: false,
        may_lack_key: false,
    },
    Protocol {
        scheme: "adb+shell",
        provider: "adb-shell",
        place: Place::Phone("serial"),
        shows: Shows::Terminal,
        in_the_clear: false,
        may_lack_key: false,
    },
];

const fn on_proxmox(scheme: &'static str, provider: &'static str, shows: Shows) -> Protocol {
    Protocol {
        scheme,
        provider,
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual: 8006,
            user: Some("user"),
            guest: Some(("node", "vmid")),
        },
        shows,
        in_the_clear: false,
        may_lack_key: false,
    }
}

/// A serial line behind a server.
const fn on_the_network(scheme: &'static str, provider: &'static str, usual: u16) -> Protocol {
    Protocol {
        scheme,
        provider,
        place: Place::Host {
            host: "host",
            port: Some("port"),
            usual,
            user: None,
            guest: None,
        },
        shows: Shows::Terminal,
        in_the_clear: true,
        may_lack_key: false,
    }
}

impl Protocol {
    fn of(scheme: &str) -> Option<&'static Self> {
        PROTOCOLS.iter().find(|known| known.scheme == scheme)
    }

    /// Whether the setting `name` is part of where the machine is, which the address says.
    fn is_place(&self, name: &str) -> bool {
        // Only the app says it, when a relay leads there.
        if name == CONNECT_TO {
            return true;
        }
        match &self.place {
            Place::Host {
                host,
                port,
                user,
                guest,
                ..
            } => {
                *host == name
                    || [*port, *user].contains(&Some(name))
                    || guest.is_some_and(|(of, number)| of == name || number == name)
            }
            Place::Device(place) | Place::Phone(place) | Place::Folder(place) => *place == name,
        }
    }

    /// Its provider, for a terminal when `terminal` and there is a choice.
    fn offer(&self, terminal: bool) -> Result<Source, String> {
        let providers = providers();
        let terminal = match self.shows {
            Shows::Terminal => true,
            Shows::Screen => false,
            Shows::Either => terminal,
        };
        let offer = if terminal {
            providers
                .offer::<dyn TerminalSource>(self.provider)
                .map(|offer| offer.map(Source::Terminal))
        } else {
            providers
                .offer::<dyn DesktopSource>(self.provider)
                .map(|offer| offer.map(Source::Screen))
        };
        match offer {
            Some(Ok(offer)) => Ok(offer),
            Some(Err(why)) => Err(format!(
                "the provider of {} does not fit: {why:?}",
                self.scheme
            )),
            None => Err(format!("there is no provider of {}", self.scheme)),
        }
    }
}

/// The providers this program carries.
pub(crate) fn providers() -> MutexGuard<'static, Registry> {
    static PROVIDERS: OnceLock<Mutex<Registry>> = OnceLock::new();
    let providers = PROVIDERS.get_or_init(|| {
        let mut all = Registry::new("bohio-app", env!("CARGO_PKG_VERSION"));
        all.register_local("bohio-local", crate::local::library)
            .expect("the provider of this computer's shell registers");
        all.register_local("bohio-ssh", bohio_ssh::library)
            .expect("the ssh provider registers");
        all.register_local("bohio-telnet", bohio_telnet::library)
            .expect("the telnet provider registers");
        all.register_local("bohio-serial", bohio_serial::library)
            .expect("the serial provider registers");
        all.register_local("bohio-ipmi", bohio_ipmi::library)
            .expect("the ipmi provider registers");
        all.register_local("bohio-android", bohio_android::library)
            .expect("the android provider registers");
        all.register_local("bohio-vnc", bohio_vnc::library)
            .expect("the vnc provider registers");
        all.register_local("bohio-rdp", bohio_rdp::library)
            .expect("the rdp provider registers");
        all.register_local("bohio-nt", bohio_nt::library)
            .expect("the nt provider registers");
        all.register_local("bohio-mdns", bohio_mdns::library)
            .expect("the mdns provider registers");
        all.register_local("bohio-proxmox", bohio_proxmox::library)
            .expect("the proxmox provider registers");
        all.register_local("bohio-redfish", bohio_redfish::library)
            .expect("the redfish provider registers");
        Mutex::new(all)
    });
    providers.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The provider of a protocol.
enum Source {
    Terminal(Offer<dyn TerminalSource>),
    Screen(Offer<dyn DesktopSource>),
}

impl Source {
    fn config_schema(&self) -> Option<&Value> {
        match self {
            Self::Terminal(offer) => offer.config_schema(),
            Self::Screen(offer) => offer.config_schema(),
        }
    }
}

/// The protocols this program opens itself.
pub(crate) fn schemes() -> impl Iterator<Item = &'static str> {
    PROTOCOLS.iter().map(|known| known.scheme)
}

/// Whether this program opens `scheme` itself.
pub(crate) fn opens(scheme: &str) -> bool {
    Protocol::of(scheme).is_some()
}

/// The protocols this program opens itself, for an app.
pub(crate) fn protocols() -> Protocols {
    let protocols = PROTOCOLS.iter().map(|known| model::Protocol {
        scheme: known.scheme.to_owned(),
        screen: known.shows != Shows::Terminal,
        terminal: known.shows != Shows::Screen,
        in_the_clear: known.in_the_clear,
    });
    Protocols {
        protocols: protocols.collect(),
        seekers: crate::search::seekers(),
    }
}

/// What a machine of `scheme` shows when nothing else is said.
pub(crate) fn usual(scheme: &str) -> Surface {
    if shows_a_screen(scheme) {
        Surface::Desktop { display: None }
    } else {
        Surface::Terminal {
            shell: None,
            folder: None,
            term: None,
            columns: None,
            rows: None,
        }
    }
}

/// Whether machines of `scheme` show a screen.
pub(crate) fn shows_a_screen(scheme: &str) -> bool {
    Protocol::of(scheme).is_some_and(|known| known.shows != Shows::Terminal)
}

/// Whether machines of `scheme` give a terminal.
pub(crate) fn has_a_terminal(scheme: &str) -> bool {
    Protocol::of(scheme).is_some_and(|known| known.shows != Shows::Screen)
}

/// The port on which machines of `scheme` take TCP connections, unless their address names one. `None` when they take none.
pub(crate) fn tcp_port(scheme: &str) -> Option<u16> {
    match &Protocol::of(scheme)?.place {
        // IPMI is spoken over UDP.
        Place::Host { usual, .. } if scheme != "ipmi" => Some(*usual),
        _ => None,
    }
}

/// The port a machine of `scheme` is usually at, over TCP or UDP.
pub(crate) fn usual_port(scheme: &str) -> Option<u16> {
    match Protocol::of(scheme)?.place {
        Place::Host { usual, .. } => Some(usual),
        _ => None,
    }
}

/// Whether a machine of `scheme` may also be opened without proving who it is.
pub(crate) fn may_lack_key(scheme: &str) -> bool {
    Protocol::of(scheme).is_some_and(|known| known.may_lack_key)
}

/// Whether the provider `id` is the one that opens `scheme` here.
pub(crate) fn opened_by(scheme: &str, id: &str) -> bool {
    Protocol::of(scheme).is_some_and(|known| known.provider == id)
}

/// How a connection of each protocol is set up beside its address, by protocol. A secret is not among it: it is asked
/// for.
pub(crate) fn forms() -> Result<Vec<(String, RecordForm)>, String> {
    let form = |known: &Protocol| {
        let offer = known.offer(false)?;
        let schema = offer.config_schema().ok_or("it describes no settings")?;
        let schema = with_ours(known.shows, schema).ok_or("its settings do not read")?;
        RecordForm::of_settings(&schema, |field| {
            known.is_place(field.key()) || field.is_sensitive()
        })
        .map(|form| (known.scheme.to_owned(), form))
        .map_err(|error| error.to_string())
    };
    PROTOCOLS.iter().map(form).collect()
}

/// `schema` with what the app itself is told between its fields: what to open first, and how that begins last.
fn with_ours(shows: Shows, schema: &Value) -> Option<Value> {
    const FIELDS: &str = "properties";
    let mut parts = vec![schema.clone(), Begins::schema().ok()?];
    if shows != Shows::Terminal {
        parts.push(Plays::schema().ok()?);
    }
    if shows == Shows::Either {
        parts.insert(0, Shown::schema().ok()?);
    }
    let mut fields = Map::new();
    for part in &parts {
        let part = TryAsRef::<Map>::try_as_ref(part)?.get(FIELDS)?;
        for field in TryAsRef::<Map>::try_as_ref(part)?.iter() {
            fields.set(field.key(), field.value().clone());
        }
    }
    let mut schema = schema.clone();
    TryAsMut::<Map>::try_as_mut(&mut schema)?.set(FIELDS, fields);
    Some(schema)
}

/// `settings` as the provider of `scheme` takes them. `stated` says whether the connection itself says one, rather than
/// what it is in.
///
/// # Errors
///
/// For a person: a stated one is no setting of it, is a secret or is part of the address.
pub(crate) fn fitting<'a>(
    scheme: &str,
    settings: impl Iterator<Item = (&'a String, &'a Value, bool)>,
) -> Result<BTreeMap<String, Value>, String> {
    let known = Protocol::of(scheme).ok_or_else(|| format!("{scheme} is not opened here"))?;
    let offer = known.offer(false)?;
    fit(
        scheme,
        offer.config_schema(),
        |name| known.is_place(name),
        settings,
    )
}

/// `settings` as `schema` takes them, which is that of `of`; `is_place` says which of its fields the address says.
pub(crate) fn fit<'a>(
    of: &str,
    schema: Option<&Value>,
    is_place: impl Fn(&str) -> bool,
    settings: impl Iterator<Item = (&'a String, &'a Value, bool)>,
) -> Result<BTreeMap<String, Value>, String> {
    let schema = schema.and_then(SchemaRef::new);
    let mut fit = BTreeMap::new();
    for (name, value, stated) in settings {
        // A record from elsewhere may hold a number as its text, and a time as a number of seconds.
        let read = |field: FieldRef<'_>| {
            let number = TryAsRef::<Number>::try_as_ref(value).map(AsRef::<str>::as_ref);
            let number = number.filter(|_| field.declared_type() == Some("string"));
            match TryAsRef::<str>::try_as_ref(value).or(number) {
                Some(text) => read_text(field, text, Alloc::rust()).map_err(|why| why.to_string()),
                None => Ok(value.clone()),
            }
        };
        match setting(of, &is_place, schema, name).and_then(read) {
            Ok(value) => drop(fit.insert(name.clone(), value)),
            Err(words) if stated => return Err(words),
            Err(_) => {}
        }
    }
    Ok(fit)
}

/// The field for the setting `name`, when it may be set.
fn setting<'a>(
    of: &str,
    is_place: impl Fn(&str) -> bool,
    schema: Option<SchemaRef<'a>>,
    name: &str,
) -> Result<FieldRef<'a>, String> {
    if is_place(name) {
        return Err(format!("the setting {name} is part of the address"));
    }
    let field = schema
        .and_then(|schema| schema.find(name))
        .ok_or_else(|| format!("{of} has no setting {name}"))?;
    if field.is_sensitive() {
        return Err(format!(
            "the setting {name} is a secret, which is asked for and not kept here"
        ));
    }
    Ok(field)
}

/// What to open, and how.
pub(crate) struct Target {
    pub(crate) scheme: String,
    pub(crate) settings: Value,
    pub(crate) what: What,
}

pub(crate) enum What {
    Terminal(Offer<dyn TerminalSource>, TerminalOpen),
    Screen(Offer<dyn DesktopSource>, Option<String>),
}

impl Target {
    /// Reads `request`, whose protocol is `scheme`, and answers its address without an account beside it.
    ///
    /// # Errors
    ///
    /// Why it makes no sense, for a person.
    pub(crate) fn new(scheme: &str, request: Open) -> Result<(Self, String), String> {
        let known = Protocol::of(scheme).ok_or_else(|| {
            let known: Vec<_> = schemes().collect();
            format!("{scheme}:// is not one of {}", known.join(", "))
        })?;
        if request.node.is_some() {
            return Err(format!("a machine reached with {scheme} has no id"));
        }
        let typed = Typed::read(&request.address)?;
        if let Some(secret) = typed.left_out.first() {
            return Err(format!(
                "the address holds a {secret}. Leave it out: it is asked for when it is needed"
            ));
        }
        let offer = known.offer(matches!(request.surface, Surface::Terminal { .. }))?;
        let schema = offer.config_schema().and_then(SchemaRef::new);
        let follows = typed.path.as_deref().unwrap_or("");
        let (path, said) = bohio_app_collection::options_of(follows)?;
        for (name, _) in &said {
            // Of `tls.ca` or `tag[0]`, the setting it is in.
            let whole = name.split(['.', '[']).next().unwrap_or(name);
            setting(scheme, |name| known.is_place(name), schema, whole)?;
        }
        let mut settings = match schema {
            Some(schema) => <&Map>::try_from(&bohio_app_collection::settings_of(follows, schema)?)
                .map_err(|why| why.to_string())?
                .clone(),
            None => Map::new(),
        };
        for (name, value) in typed.options.iter().chain(&request.settings) {
            setting(scheme, |name| known.is_place(name), schema, name)?;
            settings.set(name, value.clone());
        }
        let typed_user = typed.username.filter(|user| !user.is_empty());
        let address = match &known.place {
            Place::Host {
                host,
                port,
                usual,
                user: account,
                guest,
            } => {
                let name = typed.address.ok_or("the address names no host")?;
                let follows = path.trim_matches('/');
                let inside = match guest {
                    Some((of, number)) => {
                        let (node, vmid) = guest_of(follows).ok_or_else(|| {
                            format!("an address of {scheme} is {scheme}://HOST/NODE/NUMBER")
                        })?;
                        settings.set(of, Value::from(node));
                        settings.set(number, Value::from(i64::from(vmid)));
                        format!("/{node}/{vmid}")
                    }
                    None if follows.is_empty() => String::new(),
                    None => {
                        return Err(format!(
                            "nothing follows the host in an address of {scheme}"
                        ));
                    }
                };
                let at = port.map(|port| (port, typed.port.unwrap_or(*usual)));
                if at.is_none() && typed.port.is_some() {
                    return Err(format!(
                        "an address of {scheme} has no port: its settings name one for each part"
                    ));
                }
                let whole = crate::address::join(scheme, &name, at.map(|(_, at)| at), &inside);
                settings.set(host, Value::from(name.as_str()));
                if let Some((port, at)) = at {
                    settings.set(port, Value::from(i64::from(at)));
                }
                if let Some(account) = account {
                    let user = request.username.or(typed_user);
                    if let Some(user) = user.filter(|user| !user.is_empty()) {
                        settings.set(account, Value::from(user.as_str()));
                    } else if schema
                        .and_then(|schema| schema.find(account))
                        .is_some_and(|field| field.is_required())
                    {
                        return Err(format!(
                            "{scheme} needs the name of an account, as in {scheme}://USER@{name}"
                        ));
                    }
                } else if typed_user.is_some() {
                    return Err(format!(
                        "{scheme} has no account: the machine asks for it in the terminal"
                    ));
                }
                whole
            }
            Place::Device(device) => {
                if typed_user.is_some() || typed.port.is_some() {
                    return Err("a device has no account and no port".to_owned());
                }
                // `serial:///dev/ttyS0` and `serial://COM3`.
                let name = match typed.address {
                    Some(name) if path.trim_matches('/').is_empty() => name,
                    None if !path.is_empty() => path,
                    _ => return Err("the address names no device".to_owned()),
                };
                settings.set(device, Value::from(name.as_str()));
                format!("{scheme}://{name}")
            }
            Place::Phone(serial) => {
                if typed_user.is_some() || !path.trim_matches('/').is_empty() {
                    return Err("a phone's address is its serial alone".to_owned());
                }
                // One without a cable is named by its address and port.
                let name = match (typed.address, typed.port) {
                    (Some(name), Some(port)) => format!("{name}:{port}"),
                    (name, _) => name.unwrap_or_default(),
                };
                if name.is_empty() {
                    format!("{scheme}:///")
                } else {
                    settings.set(serial, Value::from(name.as_str()));
                    format!("{scheme}://{name}")
                }
            }
            Place::Folder(folder) => {
                if typed.address.is_some() || typed_user.is_some() || typed.port.is_some() {
                    return Err(format!(
                        "{scheme}:// is a shell of this computer and names no other: {scheme}:///FOLDER"
                    ));
                }
                let name = bohio_app_collection::path_of(follows)?;
                // `/C:/work` is a folder of a drive.
                let drive = name.strip_prefix('/').filter(|rest| {
                    cfg!(windows) && rest.as_bytes().get(1).is_some_and(|colon| *colon == b':')
                });
                let name = drive.unwrap_or(&name);
                if !name.is_empty() && name != "/" {
                    settings.set(folder, Value::from(name));
                }
                format!("{scheme}:///{}", path.trim_start_matches('/'))
            }
        };
        let what = match offer {
            Source::Terminal(offer) => What::Terminal(offer, terminal(request.surface)?),
            Source::Screen(offer) => match request.surface {
                Surface::Desktop { display } => What::Screen(offer, display),
                _ => return Err("only the screen can be opened there".to_owned()),
            },
        };
        Ok((
            Self {
                scheme: scheme.to_owned(),
                settings: settings.into(),
                what,
            },
            address,
        ))
    }

    /// The system's ssh in a terminal of this computer, where it can ask, when the settings name that client: what opens it,
    /// and its settings. `open` then says how that terminal is.
    #[expect(
        clippy::type_complexity,
        reason = "what opens the system's ssh, and its settings"
    )]
    fn system_ssh(
        &self,
        open: &mut TerminalOpen,
    ) -> Result<Option<(Offer<dyn TerminalSource>, Value)>, String> {
        if !opened_by(&self.scheme, "ssh") {
            return Ok(None);
        }
        let settings = SshSettings::from_value(&self.settings).map_err(|why| why.to_string())?;
        let run = bohio_ssh::system_ssh(&settings, open.clone());
        let Some((words, env)) = run.map_err(|why| why.message().to_string())? else {
            return Ok(None);
        };
        let local = Protocol::of(LOCAL).ok_or("this program opens no shell of this computer")?;
        let Source::Terminal(offer) = local.offer(true)? else {
            return Err("this computer's shell is no terminal".to_owned());
        };
        let mut words = words.into_iter();
        let started = LocalConfig {
            program: words.next(),
            arguments: words.collect(),
            ..LocalConfig::default()
        };
        (open.env, open.cwd, open.program) = (env, None, None);
        let started = started.to_value().map_err(|why| why.to_string())?;
        Ok(Some((offer, started)))
    }

    /// Whether it can be reached through a relay: its provider has to dial it itself.
    pub(crate) fn may_go_through_a_relay(&self) -> Result<(), String> {
        let schema = match &self.what {
            What::Terminal(offer, _) => offer.config_schema(),
            What::Screen(offer, _) => offer.config_schema(),
        };
        if schema
            .and_then(SchemaRef::new)
            .and_then(|schema| schema.find(CONNECT_TO))
            .is_some()
        {
            Ok(())
        } else {
            Err(format!(
                "this version of Bohío does not open {} connections through a relay",
                self.scheme
            ))
        }
    }

    /// Has its provider dial `at`; what it is called and proven by stays as it was.
    pub(crate) fn through(&mut self, at: SocketAddr) -> Result<(), String> {
        let settings = TryAsMut::<Map>::try_as_mut(&mut self.settings);
        let settings = settings.ok_or("its settings do not read")?;
        settings.set(CONNECT_TO, Value::from(at.to_string().as_str()));
        Ok(())
    }

    /// Opens it. `asker` is asked what only the person knows.
    pub(crate) fn open(&self, asker: Object<dyn Asker>) -> Result<Here, Over> {
        match &self.what {
            What::Terminal(offer, open) => {
                let mut open = open.clone();
                let theirs = self.system_ssh(&mut open);
                let source = match theirs.map_err(|why| Over::new(Ending::Failed, why))? {
                    Some((offer, settings)) => offer.instantiate(&settings),
                    None => offer.instantiate(&self.settings),
                };
                let source = source.map_err(not_made)?;
                let terminal = source
                    .open_asking(open, asker)
                    .map_err(|why| refusal(&why))?;
                let offers = source.describe().map(|source| source.offers);
                Ok(Here::Terminal(HereTerminal {
                    terminal,
                    breaks: offers
                        .is_ok_and(|all| all.iter().any(|one| one == vocab::terminal::BREAK)),
                    _source: source,
                }))
            }
            What::Screen(offer, display) => {
                let source = offer.instantiate(&self.settings).map_err(not_made)?;
                let mut open = DesktopOpen::default();
                open.display.clone_from(display);
                let session = source.open_with(open, asker).map_err(|why| refusal(&why))?;
                Desktop::here(source, session, display.as_deref())
                    .map(|desktop| Here::Screen(Arc::new(desktop)))
                    .map_err(|words| Over::new(Ending::Failed, words))
            }
        }
    }
}

/// The name and the number in `NAME/NUMBER`.
fn guest_of(path: &str) -> Option<(&str, u32)> {
    let (name, number) = path.split_once('/')?;
    let number = number.parse().ok()?;
    (!name.is_empty()).then_some((name, number))
}

/// The name under which a machine opened with `scheme` is trusted. What meets the same server is asked about once: what
/// finds a cluster's machines and what opens them, and the desktop of a Windows machine whichever way it is opened.
pub(crate) fn trusted_by(scheme: &str) -> &str {
    match scheme {
        "vnc+pve" | "serial+pve" => "proxmox",
        "nt" => "rdp",
        other => other,
    }
}

/// What says how a certificate is checked, by the names every provider has for it.
const CERTIFICATE: [&str; 3] = ["tls", "ca_file", "fingerprint"];

/// `open`, a way to a machine that was found, with what the source that found it says of the same server: the account and
/// how its certificate is checked. `said` are the source's settings, and `usual` the port it has when they name none.
/// The id of that source becomes `source`.
pub(crate) fn as_found(
    mut open: Open,
    said: &Map,
    usual: Option<u16>,
    source: Option<&str>,
) -> Open {
    let Some((known, typed)) = at_server(&open.address, said, usual) else {
        return open;
    };
    open.source = source.map(str::to_owned);
    let Place::Host { user, .. } = &known.place else {
        return open;
    };
    if user.is_some() && typed.username.is_none() && open.username.is_none() {
        let user = said.get("user").and_then(TryAsRef::<str>::try_as_ref);
        open.username = user.map(str::to_owned);
    }
    let stated = CERTIFICATE.iter().filter_map(|name| {
        let value = said.get(name)?;
        Some(((*name).to_owned(), value.clone()))
    });
    let stated: BTreeMap<_, _> = stated.collect();
    let stated = stated.iter().map(|(name, value)| (name, value, false));
    if let Ok(settings) = fitting(known.scheme, stated) {
        open.settings.extend(settings);
    }
    open
}

/// Whether `address` is on the server that a source with the settings `said` asks, as [`at_server`] reads it.
pub(crate) fn is_at_server(address: &str, said: &Map, usual: Option<u16>) -> bool {
    at_server(address, said, usual).is_some()
}

/// How `address` is opened and what it says, when it is on the server that a source with the settings `said` asks, whose port is
/// `usual` when they name none.
fn at_server(address: &str, said: &Map, usual: Option<u16>) -> Option<(&'static Protocol, Typed)> {
    let scheme = crate::address::own_scheme(address)?;
    let known = Protocol::of(&scheme)?;
    let Place::Host { usual: port, .. } = &known.place else {
        return None;
    };
    let typed = Typed::read(address).ok()?;
    let host = said.get("host").and_then(TryAsRef::<str>::try_as_ref)?;
    let there = said.get("port").and_then(|port| u16::try_from(port).ok());
    let host = host.trim_matches(['[', ']']);
    let same = typed.address.as_deref()?.eq_ignore_ascii_case(host)
        && Some(typed.port.unwrap_or(*port)) == there.or(usual);
    same.then_some((known, typed))
}

/// The terminal `surface` asks for.
fn terminal(surface: Surface) -> Result<TerminalOpen, String> {
    let Surface::Terminal {
        shell,
        folder,
        term,
        columns,
        rows,
    } = surface
    else {
        return Err("only a terminal can be opened there".to_owned());
    };
    let mut open = TerminalOpen {
        program: shell.map(|kind| ProgramSpec {
            kind: Some(kind),
            ..ProgramSpec::default()
        }),
        cwd: folder,
        ..TerminalOpen::default()
    };
    if let Some(term) = term {
        open.env.push(EnvVar {
            name: "TERM".to_owned(),
            value: Some(term),
        });
    }
    open.cols = columns.unwrap_or(open.cols);
    open.rows = rows.unwrap_or(open.rows);
    Ok(open)
}

pub(crate) fn not_made(error: InstantiateError) -> Over {
    match error {
        InstantiateError::Refused(why) => refusal(&why),
        InstantiateError::Invalid(why) => Over::new(Ending::Failed, why.to_string()),
        other => Over::new(Ending::Failed, format!("{other:?}")),
    }
}

/// Why the provider opened nothing, in its words.
pub(crate) fn refusal(why: &ProviderError) -> Over {
    let ending = match why.status {
        Status::GUATIAO_ERR_GONE => Ending::Unreachable,
        Status::GUATIAO_ERR_REFUSED => Ending::Refused,
        _ => Ending::Failed,
    };
    Over::new(ending, why.message().to_string())
}

/// What was opened.
pub(crate) enum Here {
    Terminal(HereTerminal),
    Screen(Arc<Desktop>),
}

/// An open terminal, with the source it is of.
pub(crate) struct HereTerminal {
    // The terminal goes first.
    pub(crate) terminal: Object<dyn Terminal>,
    /// It takes a Break.
    pub(crate) breaks: bool,
    _source: Instance<dyn TerminalSource>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_is_named_after_the_server_it_is_on() {
        let surface = || Surface::Desktop { display: None };
        let of = |address: &str| {
            Target::new("vnc+pve", Open::new(address, surface()))
                .map(|(target, address)| (target.settings, address))
        };
        let (settings, address) = of("vnc+pve://pve.example/one/100").unwrap();
        assert_eq!(address, "vnc+pve://pve.example:8006/one/100");
        let settings = <&Map>::try_from(&settings).unwrap();
        assert_eq!(settings.get("node"), Some(&Value::from("one")));
        assert_eq!(settings.get("vmid"), Some(&Value::from(100_i64)));
        for no in ["", "/one", "/one/x", "/one/100/2", "//100"] {
            let why = of(&format!("vnc+pve://pve.example{no}")).unwrap_err();
            assert!(why.contains("HOST/NODE/NUMBER"), "{no}: {why}");
        }
    }

    #[test]
    fn a_link_of_remote_desktop_says_how_it_is_opened() {
        let link = "rdp://full%20address=s:win.lan&username=s:ana&desktopwidth=i:1280&domain=s:LAB";
        let mut open = Open::new(link, usual("rdp"));
        open.settings.insert("domain".to_owned(), "OFFICE".into());
        let (target, address) = Target::new("rdp", open).unwrap();
        assert_eq!(address, "rdp://win.lan:3389");
        let settings = <&Map>::try_from(&target.settings).unwrap();
        for (name, value) in [
            ("host", Value::from("win.lan")),
            ("user", "ana".into()),
            ("width", 1280_i64.into()),
            ("domain", "OFFICE".into()),
        ] {
            assert_eq!(settings.get(name), Some(&value), "{name}");
        }
        assert!(matches!(target.what, What::Screen(..)));
    }

    #[test]
    fn a_windows_machine_opens_its_screen_or_a_prompt_with_an_account() {
        let of = |address: &str, surface| Target::new("nt", Open::new(address, surface));
        let (target, address) = of("nt://ana@win.lan", usual("nt")).unwrap();
        assert_eq!(address, "nt://win.lan");
        assert!(matches!(target.what, What::Screen(..)));
        let (target, _) = of("nt://ana@win.lan", usual("ssh")).unwrap();
        assert!(matches!(target.what, What::Terminal(..)));
        let settings = <&Map>::try_from(&target.settings).unwrap();
        assert_eq!(settings.get("user"), Some(&Value::from("ana")));

        assert!(
            of("nt://win.lan", usual("nt"))
                .err()
                .unwrap()
                .contains("nt://USER@win.lan")
        );
        assert!(
            of("nt://ana@win.lan:3390", usual("nt"))
                .err()
                .unwrap()
                .contains("port")
        );

        let forms = forms().unwrap();
        let (_, form) = forms.iter().find(|(scheme, _)| scheme == "nt").unwrap();
        let schema = SchemaRef::new(&form.schema).unwrap();
        let first: Vec<_> = schema
            .fields()
            .map(|field| field.key().to_owned())
            .collect();
        let ours = ["view_only", "play_sound"];
        assert_eq!(first[..5], ["show", "domain", "rdp", "winrm", "smb"]);
        assert_eq!(first[5..], ours);
    }

    #[test]
    fn the_systems_ssh_runs_in_a_terminal_of_this_computer() {
        let started = |address: &str| {
            let (target, _) = Target::new("ssh", Open::new(address, usual("ssh"))).unwrap();
            target.system_ssh(&mut TerminalOpen::default()).unwrap()
        };
        assert!(started("ssh://ana@attic").is_none());

        let address = "ssh://ana@attic:2222?client=openssh&ssh_program=my-ssh";
        let (_, settings) = started(address).unwrap();
        let started = LocalConfig::from_value(&settings).unwrap();
        assert_eq!(started.program.as_deref(), Some("my-ssh"));
        let has = |word: &str| started.arguments.iter().any(|each| each == word);
        assert!(has("ana") && has("2222") && has("attic"), "{started:?}");
        assert!(!has("BatchMode=yes"), "{started:?}");
    }

    /// A box without a name leaves the person to guess from its explanation.
    #[test]
    fn every_setting_a_person_fills_in_has_a_name() {
        let settings = forms().unwrap().into_iter();
        let mut nameless = Vec::new();
        for (of, form) in settings.chain(crate::search::forms().unwrap()) {
            for field in SchemaRef::new(&form.schema).unwrap().fields() {
                if field.title().is_empty() {
                    nameless.push(format!("{of}: {}", field.key()));
                }
            }
        }
        assert!(nameless.is_empty(), "{nameless:#?}");
    }
}
