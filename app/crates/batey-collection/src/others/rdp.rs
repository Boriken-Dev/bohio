//! What Microsoft's Remote Desktop says of a connection: a `.rdp` file, and the link that holds the same settings.
//!
//! A setting is `name:kind:value` in the file and `name=kind:value` in the link, with `s` for a text and `i` for a number.

use std::collections::BTreeMap;

use guatiao::Value;

use super::{
    At, Error, Found, Taking, Tool, connection, host_name, label, one_line, or_unnamed, port_of,
};

/// The setting that says which machine it is.
const MACHINE: &str = "full address";

/// The sides of a desktop that can be asked for, in pixels.
const SIDES: std::ops::RangeInclusive<i64> = 200..=8192;

/// The settings by their names in lower case, each without its kind.
pub(crate) struct Settings(BTreeMap<String, String>);

/// What the settings say of the connection.
#[derive(Default)]
pub(crate) struct Desktop {
    pub(crate) address: String,
    pub(crate) port: Option<u16>,
    pub(crate) username: Option<String>,
    pub(crate) options: BTreeMap<String, Value>,
    /// The settings that hold a password.
    pub(crate) secrets: Vec<String>,
    /// What has no place, by the setting's name, and why.
    pub(crate) left: Vec<(&'static str, &'static str)>,
}

impl Settings {
    /// Takes `name` with `typed`, its kind and its value.
    fn add(&mut self, name: &str, typed: &str) {
        if let Some((_, value)) = typed.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            self.0.insert(name, value.trim().to_owned());
        }
    }

    fn of_file(text: &str) -> Self {
        let mut settings = Self(BTreeMap::new());
        for line in text.lines() {
            if let Some((name, typed)) = line.split_once(':') {
                settings.add(name, typed);
            }
        }
        settings
    }

    /// The settings of a link, already apart and decoded. `None` when they name no machine: then it is another address.
    pub(crate) fn of_link<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Self> {
        let mut settings = Self(BTreeMap::new());
        pairs.for_each(|(name, typed)| settings.add(name, typed));
        settings.0.contains_key(MACHINE).then_some(settings)
    }

    fn get(&self, name: &str) -> &str {
        self.0.get(name).map_or("", String::as_str)
    }

    /// # Errors
    ///
    /// The setting that keeps it from being a connection, and why.
    pub(crate) fn desktop(&self) -> Result<Desktop, (&'static str, &'static str)> {
        let mut desktop = Desktop::default();
        let whole = self.get(MACHINE);
        // One colon is a port's; more are an IPv6 address, in brackets when a port follows.
        let (host, port) = match whole.rsplit_once(':') {
            Some((host, port)) if host.ends_with(']') || !host.contains(':') => (host, port),
            _ => (whole, self.get("server port")),
        };
        if host.trim().is_empty() {
            return Err((MACHINE, "no machine is saved"));
        }
        let host = host_name(host).ok_or((MACHINE, "it is no host name"))?;
        host.clone_into(&mut desktop.address);
        desktop.port = port_of(port).map_err(|()| (MACHINE, "it has no port"))?;
        if self.get("remoteapplicationmode") == "1" {
            let words = "it opens one program there, and only a whole desktop can be opened";
            return Err(("remoteapplicationmode", words));
        }
        // 1 is always and 2 when there is no other way.
        let gateway = ["1", "2"].contains(&self.get("gatewayusagemethod"));
        if gateway && !self.get("gatewayhostname").is_empty() {
            let words = "it goes through a gateway, which is not taken over";
            desktop.left.push(("gatewayhostname", words));
        }
        match self.get("username") {
            "" => {}
            user => match one_line(user) {
                Some(user) => desktop.username = Some(user.to_owned()),
                None => desktop.left.push(("username", "it is no user name")),
            },
        }
        match self.get("domain") {
            "" => {}
            domain => match one_line(domain) {
                Some(domain) => {
                    let domain = Value::from(domain);
                    desktop.options.insert("domain".to_owned(), domain);
                }
                None => desktop.left.push(("domain", "it is no domain")),
            },
        }
        for (name, side) in [("desktopwidth", "width"), ("desktopheight", "height")] {
            match self.get(name).parse::<i64>() {
                // Some write 0 for a desktop that fills the screen.
                Err(_) | Ok(0) => {}
                Ok(pixels) if SIDES.contains(&pixels) => {
                    desktop.options.insert(side.to_owned(), pixels.into());
                }
                Ok(_) => desktop
                    .left
                    .push((name, "a desktop's side is 200 to 8192 pixels")),
            }
        }
        // 0 plays it here, 1 there and 2 nowhere.
        if self.get("audiomode") == "0" {
            desktop.options.insert("sound".to_owned(), true.into());
        }
        for (name, usual, words) in [
            (
                "alternate shell",
                "",
                "a program in the desktop's place is not opened",
            ),
            ("use multimon", "0", "one screen is shown"),
            ("drivestoredirect", "", "no drives are lent"),
        ] {
            if !["", usual].contains(&self.get(name)) {
                desktop.left.push((name, words));
            }
        }
        let secrets = self
            .0
            .iter()
            .filter(|(name, value)| name.contains("password") && !value.is_empty());
        desktop.secrets = secrets.map(|(name, _)| name.clone()).collect();
        Ok(desktop)
    }
}

pub(super) fn is_file(text: &str) -> bool {
    text.lines().any(|line| {
        let mut parts = line.splitn(3, ':');
        let mut next = || parts.next().unwrap_or("").trim();
        next().eq_ignore_ascii_case(MACHINE) && next().eq_ignore_ascii_case("s")
    })
}

pub(super) fn read(text: &str, file: &str) -> Result<Found, Error> {
    let name = file.strip_suffix(".rdp").unwrap_or(file);
    let name = or_unnamed(label(name));
    let at = At {
        name: &name,
        number: 1,
    };
    let mut taking = Taking::default();
    match Settings::of_file(text).desktop() {
        Err((field, words)) => taking.left(at, field, words),
        Ok(desktop) => {
            for secret in &desktop.secrets {
                taking.password(at, secret);
            }
            for (field, words) in desktop.left {
                taking.left(at, field, words);
            }
            let mut connection = connection(name.clone(), "rdp");
            connection.address = Some(desktop.address);
            connection.port = desktop.port;
            connection.username = desktop.username;
            connection.options = desktop.options;
            taking.connection(connection);
        }
    }
    taking.done(Tool::RemoteDesktop)
}
