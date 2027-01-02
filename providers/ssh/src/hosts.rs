// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hosts an OpenSSH client configuration names (`~/.ssh/config`), as a source of Bohío's discovery kind.
//!
//! It is read as `ssh_config(5)` says: the first value of a keyword counts, `Include` is followed, and a `Host` applies to what
//! its patterns match. A `Match` is taken into account when it says `all`, or names hosts and nothing else.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bohio_api::ask::Asker;
use bohio_api::discovery::{
    DiscoverySource, Finder, Found, Reachable, Search, SearchWanted, finds,
};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Status, ToValue, Value};
use bohio_api::model::{Ending, SourceInfo};
use bohio_api::{Interval, vocab};

use crate::settings::{expand, home};

/// The file that is read when the settings name none.
const USUAL: &str = "~/.ssh/config";

/// The most one file holds.
const FILE_LIMIT: u64 = 1024 * 1024;

/// How deep an `Include` goes, as in OpenSSH, and how many files are read in all.
const DEPTH: usize = 16;
const FILES: usize = 256;

/// The most hosts that are told.
const MOST: usize = 4096;

/// How soon a search that nobody wants any more ends.
const LOOK: Duration = Duration::from_millis(100);

/// Which file is read.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct HostsConfig {
    /// The file (a leading `~/` is the account's home). Default `~/.ssh/config`.
    #[map(default = USUAL.to_owned())]
    #[schema(title = "Configuration file")]
    pub file: String,
    /// How long a search that watches waits before it reads the file again. Not zero. Default `10s`.
    #[map(default = Interval::from_secs(10))]
    #[schema(title = "Look again every", advanced)]
    pub watch_every: Interval,
}

impl Default for HostsConfig {
    fn default() -> Self {
        Self {
            file: USUAL.to_owned(),
            watch_every: Interval::from_secs(10),
        }
    }
}

/// The hosts of an OpenSSH client configuration.
#[derive(Debug, Default, Provider)]
#[provider(
    DiscoverySource,
    id = "ssh-config",
    name = "ssh configuration",
    crate = ::bohio_api::guatiao,
    config = HostsConfig
)]
pub struct SshHosts {
    config: Option<HostsConfig>,
}

impl TryFrom<HostsConfig> for SshHosts {
    type Error = ProviderError;

    fn try_from(config: HostsConfig) -> Result<Self, Self::Error> {
        let refuse = |why: &str| ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, why);
        if config.file.trim().is_empty() {
            return Err(refuse("file is the path of a configuration file of ssh"));
        }
        if config.watch_every.get().is_zero() {
            return Err(refuse("watch_every is a time above zero, such as 10s"));
        }
        Ok(Self {
            config: Some(config),
        })
    }
}

impl DiscoverySource for SshHosts {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::discovery as word;
        Ok(SourceInfo::new("ssh-config", &[word::WATCH], &[word::ASKS]))
    }

    fn search(
        &self,
        wanted: SearchWanted,
        _asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Search>, ProviderError> {
        let config = self.config.clone().unwrap_or_default();
        let (finder, search) = finds();
        std::thread::Builder::new()
            .name("ssh-config".to_owned())
            .spawn(move || tell(&config, wanted.watch, &finder))
            .map_err(|why| bohio_api::unavailable(&why.to_string()))?;
        Ok(search)
    }
}

/// Tells the hosts of the file, and with `watch` what changes in it, until nobody wants to know.
fn tell(config: &HostsConfig, watch: bool, finder: &Finder) {
    let mut told: BTreeMap<String, Found> = BTreeMap::new();
    let mut first = true;
    loop {
        match read(&config.file) {
            Ok(hosts) => {
                let hosts: BTreeMap<_, _> = hosts
                    .into_iter()
                    .map(|host| (host.id.clone(), host))
                    .collect();
                for id in told.keys().filter(|id| !hosts.contains_key(*id)) {
                    finder.gone(id);
                }
                for (id, host) in &hosts {
                    if told.get(id) != Some(host) {
                        finder.found(host.clone());
                    }
                }
                told = hosts;
            }
            // A file that is written anew may be away for a moment.
            Err(_) if !first => {}
            Err(why) => {
                return finder.end(Ending {
                    why: vocab::ending::LOST.to_owned(),
                    text: Some(why),
                });
            }
        }
        if !watch {
            return finder.finish();
        }
        finder.complete();
        first = false;
        let mut left = config.watch_every.get();
        while !left.is_zero() {
            let wait = left.min(LOOK);
            if !finder.wanted_after(wait) {
                return;
            }
            left -= wait;
        }
    }
}

fn read(file: &str) -> Result<Vec<Found>, String> {
    let path = expand(file)?;
    let mut reader = Reader {
        folder: home().map(|home| home.join(".ssh")).unwrap_or_default(),
        sections: Vec::new(),
        files: 0,
    };
    reader
        .file(&path, &[], 0)
        .map_err(|why| format!("{} cannot be read: {why}", path.display()))?;
    let own = (file != USUAL).then(|| path.to_string_lossy().into_owned());
    Ok(found(&reader.sections, own.as_deref()))
}

/// When what follows it applies.
#[derive(Debug, Clone, PartialEq, Eq)]
enum When {
    /// To the hosts that these patterns match.
    Hosts(Vec<String>),
    /// On a condition that is not looked at.
    Unknown,
}

impl When {
    fn holds(&self, name: &str) -> bool {
        let Self::Hosts(patterns) = self else {
            return false;
        };
        let (no, yes): (Vec<_>, Vec<_>) = patterns.iter().partition(|each| each.starts_with('!'));
        yes.iter().any(|pattern| matches(pattern, name))
            && !no.iter().any(|pattern| matches(&pattern[1..], name))
    }
}

/// Settings, and everything that must hold for them.
#[derive(Debug)]
struct Section {
    when: Vec<When>,
    says: Vec<(String, Vec<String>)>,
}

struct Reader {
    /// Where an `Include` without a folder is looked for.
    folder: PathBuf,
    sections: Vec<Section>,
    files: usize,
}

impl Reader {
    fn file(&mut self, path: &Path, around: &[When], depth: usize) -> std::io::Result<()> {
        use std::io::Read as _;
        self.files += 1;
        let mut text = Vec::new();
        std::fs::File::open(path)?
            .take(FILE_LIMIT)
            .read_to_end(&mut text)?;
        self.text(&String::from_utf8_lossy(&text), around, depth);
        Ok(())
    }

    fn text(&mut self, text: &str, around: &[When], depth: usize) {
        let section = |more: Option<When>| Section {
            when: around.iter().cloned().chain(more).collect(),
            says: Vec::new(),
        };
        let mut now = section(None);
        for (keyword, words) in text.trim_start_matches('\u{feff}').lines().filter_map(line) {
            match keyword.as_str() {
                "host" => {
                    let before = std::mem::replace(&mut now, section(Some(When::Hosts(words))));
                    self.sections.push(before);
                }
                "match" => {
                    let when = match words.as_slice() {
                        [all] if all.eq_ignore_ascii_case("all") => {
                            When::Hosts(vec!["*".to_owned()])
                        }
                        [by, hosts]
                            if by.eq_ignore_ascii_case("host")
                                || by.eq_ignore_ascii_case("originalhost") =>
                        {
                            When::Hosts(hosts.split(',').map(str::to_owned).collect())
                        }
                        _ => When::Unknown,
                    };
                    let before = std::mem::replace(&mut now, section(Some(when)));
                    self.sections.push(before);
                }
                "include" => {
                    let next = Section {
                        when: now.when.clone(),
                        says: Vec::new(),
                    };
                    let before = std::mem::replace(&mut now, next);
                    self.sections.push(before);
                    let named: Vec<_> = words.iter().flat_map(|word| self.named(word)).collect();
                    for path in named {
                        if depth < DEPTH && self.files < FILES {
                            // As in OpenSSH, one that is not there says nothing.
                            let _ = self.file(&path, &now.when, depth + 1);
                        }
                    }
                }
                _ => now.says.push((keyword, words)),
            }
        }
        self.sections.push(now);
    }

    /// The files an `Include` means. `*` and `?` are read in the last part of a path.
    fn named(&self, word: &str) -> Vec<PathBuf> {
        let Ok(path) = expand(word) else {
            return Vec::new();
        };
        let path = self.folder.join(path);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let Some(name) = name.filter(|name| name.contains(['*', '?'])) else {
            return vec![path];
        };
        let entries = path.parent().and_then(|folder| folder.read_dir().ok());
        let mut files: Vec<PathBuf> = entries
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|each| {
                let each = each.file_name().map(|each| each.to_string_lossy());
                each.is_some_and(|each| {
                    matches(&name, &each) && (!each.starts_with('.') || name.starts_with('.'))
                })
            })
            .collect();
        files.sort();
        files
    }
}

/// A line's keyword, in small letters, and its words.
fn line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=' || c == '"')?;
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    for c in rest.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            // What follows is a remark.
            '#' if !quoted && word.is_none() => break,
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    (!keyword.is_empty() && !words.is_empty()).then(|| (keyword.to_ascii_lowercase(), words))
}

/// Whether `pattern`, in which `*` is anything and `?` one character, is `text`, in large or small letters.
fn matches(pattern: &str, text: &str) -> bool {
    let fold = |text: &str| text.to_lowercase().chars().collect::<Vec<_>>();
    let (pattern, text) = (fold(pattern), fold(text));
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(c) if *c == '?' || *c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match &mut star {
                Some((at, taken)) => {
                    *taken += 1;
                    (p, t) = (*at + 1, *taken);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// The hosts that are named, and not only matched.
fn found(sections: &[Section], file: Option<&str>) -> Vec<Found> {
    let mut names: Vec<&str> = Vec::new();
    for section in sections {
        if let Some(When::Hosts(patterns)) = section.when.last() {
            for name in patterns {
                // A `-` in front would be an option of the system's own ssh.
                let plain = !name
                    .contains(|c: char| c.is_whitespace() || "*?!@/\\#%[]".contains(c))
                    && !name.starts_with('-');
                if plain && !name.is_empty() && !names.contains(&name.as_str()) {
                    names.push(name);
                }
            }
        }
    }
    names
        .into_iter()
        .take(MOST)
        .filter(|name| {
            // One named within a section that leaves it out is not reached by that name.
            sections
                .iter()
                .any(|each| !each.when.is_empty() && each.when.iter().all(|when| when.holds(name)))
        })
        .map(|name| host(name, sections, file))
        .collect()
}

fn host(name: &str, sections: &[Section], file: Option<&str>) -> Found {
    let said = || {
        let holding = sections
            .iter()
            .filter(|each| each.when.iter().all(|when| when.holds(name)));
        holding.flat_map(|each| &each.says)
    };
    let all = |keyword: &'static str| {
        said()
            .filter(move |(each, _)| each == keyword)
            .filter_map(|(_, words)| words.first())
    };
    let one = |keyword: &'static str| all(keyword).next().map(String::as_str);
    let is_said = |value: Option<&'_ str>| {
        value.is_some_and(|value| !value.is_empty() && !value.eq_ignore_ascii_case("none"))
    };

    let there = one("hostname").map_or_else(
        || name.to_owned(),
        |there| {
            there
                .replace("%%", "\0")
                .replace("%h", name)
                .replace('\0', "%")
        },
    );
    let user = one("user").filter(|user| !user.is_empty());
    let port = one("port")
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0);
    let jump = one("proxyjump").filter(|jump| is_said(Some(jump)));
    let command = is_said(one("proxycommand"));
    // Only the system's own ssh goes another way than straight there, and it knows the host by this name.
    let by_system = jump.is_some() || command;

    let mut settings = BTreeMap::new();
    let mut set = |name: &str, value: Value| settings.insert(name.to_owned(), value);
    if by_system {
        set("client", "openssh".into());
        if let Some(file) = file
            && let Ok(args) = vec!["-F".to_owned(), file.to_owned()].to_value()
        {
            set("ssh_args", args);
        }
    } else {
        if let Some(identity) = identity(all("identityfile")) {
            set("identity", identity.as_str().into());
        }
        match one("identityagent") {
            Some(agent) if agent.eq_ignore_ascii_case("none") => {
                set("agent", false.into());
            }
            // The usual one, or a variable that holds its address.
            Some(agent) if agent == "SSH_AUTH_SOCK" || agent.starts_with('$') => {}
            Some(agent) => {
                set("agent_address", agent.into());
            }
            None => {}
        }
        if let Some(seconds) = one("connecttimeout").and_then(|time| time.parse::<u32>().ok())
            && seconds > 0
            && let Ok(time) = Interval::from_secs(seconds.into()).to_value()
        {
            set("connect_timeout", time);
        }
    }
    let target = if by_system { name } else { &there };
    let mut address = String::from("ssh://");
    if let Some(user) = user {
        address.push_str(&escaped(user));
        address.push('@');
    }
    if target.contains(':') && !target.starts_with('[') {
        address.push_str(&format!("[{target}]"));
    } else {
        address.push_str(target);
    }
    if let Some(port) = port {
        address.push_str(&format!(":{port}"));
    }

    let mut detail = user.map_or_else(|| there.clone(), |user| format!("{user}@{there}"));
    if let Some(port) = port.filter(|port| *port != 22) {
        detail.push_str(&format!(", port {port}"));
    }
    if let Some(jump) = jump {
        detail.push_str(&format!(", through {jump}"));
    } else if command {
        detail.push_str(", through a command");
    }
    let mut found = Found::new(name, name);
    found.detail = Some(detail);
    found.ways.push(Reachable {
        address,
        shows: Some(vocab::discovery::TERMINAL.to_owned()),
        name: None,
        settings,
    });
    found
}

/// The key file to sign in with: of those that are named the first that is there, or the first.
fn identity<'a>(named: impl Iterator<Item = &'a String>) -> Option<String> {
    let home = home();
    let home = home.as_deref().map(Path::to_string_lossy);
    let mut first = None;
    for file in named.filter(|file| !file.eq_ignore_ascii_case("none")) {
        let file = match &home {
            Some(home) => file.replace("%d", home),
            None => file.clone(),
        };
        // What else a `%` stands for is known only once it is opened.
        if file.contains('%') {
            continue;
        }
        if expand(&file).is_ok_and(|path| path.is_file()) {
            return Some(file);
        }
        first.get_or_insert(file);
    }
    first
}

/// `user` as an address has it.
fn escaped(user: &str) -> String {
    let mut text = String::new();
    for byte in user.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Vec<Found> {
        let mut reader = Reader {
            folder: PathBuf::new(),
            sections: Vec::new(),
            files: 0,
        };
        reader.text(text, &[], 0);
        found(&reader.sections, None)
    }

    fn address(found: &Found) -> &str {
        &found.ways[0].address
    }

    #[test]
    fn the_first_value_counts_and_patterns_give_what_the_host_does_not_say() {
        let hosts = of("# mine\n\
             Host attic barn\n  HostName %h.lan\n  User ana\n\
             Host barn\n  User=bea\n  Port \"2200\"\n\
             Host !barn *\n  Port 2022\n\
             host *\n  user root\n  ConnectTimeout 7\n\
             Host ::1 -oops b?rn\n");
        let all: Vec<_> = hosts
            .iter()
            .map(|host| (&*host.name, address(host)))
            .collect();
        assert_eq!(
            all,
            [
                ("attic", "ssh://ana@attic.lan:2022"),
                ("barn", "ssh://ana@barn.lan:2200"),
                ("::1", "ssh://root@[::1]:2022"),
            ]
        );
        assert_eq!(hosts[1].detail.as_deref(), Some("ana@barn.lan, port 2200"));
        assert_eq!(
            hosts[0].ways[0].settings,
            BTreeMap::from([("connect_timeout".to_owned(), Value::from("7s"))])
        );
    }

    #[test]
    fn what_goes_through_another_host_is_left_to_the_systems_ssh() {
        let hosts = of(
            "Host inner\n HostName 10.0.0.5\n User ana\n ProxyJump hut\n\
             Host plain\n ProxyJump none\n IdentityFile ~/.ssh/not-there\n\
             Match exec \"true\"\n User nobody\n\
             Match all\n ProxyJump other\n Port 23\n",
        );
        assert_eq!(address(&hosts[0]), "ssh://ana@inner:23");
        assert_eq!(hosts[0].ways[0].settings["client"], "openssh".into());
        assert_eq!(
            hosts[0].detail.as_deref(),
            Some("ana@10.0.0.5, port 23, through hut")
        );
        assert_eq!(address(&hosts[1]), "ssh://plain:23");
        let settings = &hosts[1].ways[0].settings;
        assert_eq!(settings["identity"], "~/.ssh/not-there".into());
        assert!(!settings.contains_key("client"));
    }

    #[test]
    fn an_included_file_says_its_part_where_it_is_included() {
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = folder.path().join(name);
            std::fs::write(&path, text).unwrap();
            path.to_string_lossy().into_owned()
        };
        file("one.conf", "Host one\n User a\n");
        file("two.conf", "Host two\n User b\n");
        file("more", "User late\n");
        let parts = folder.path().join("*.conf");
        let more = folder.path().join("more");
        let own = file(
            "config",
            &format!(
                "Include \"{}\" missing\nHost three\n Include \"{}\"\n Port 5\nHost *\n User d\n",
                parts.display(),
                more.display()
            ),
        );
        let hosts = read(&own).unwrap();
        let all: Vec<_> = hosts.iter().map(address).collect();
        assert_eq!(all, ["ssh://a@one", "ssh://b@two", "ssh://late@three:5"]);
        // One that names itself ends.
        file("config", &format!("Include \"{own}\"\nHost again\n"));
        assert_eq!(read(&own).unwrap().len(), 1);
    }

    #[test]
    fn a_search_tells_what_changes_and_a_file_that_is_not_there() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config");
        let config = HostsConfig {
            file: path.to_string_lossy().into_owned(),
            watch_every: Interval::from_millis(50),
        };
        let source = SshHosts::try_from(config).unwrap();
        let search = |watch: bool| {
            let mut wanted = SearchWanted::default();
            wanted.watch = watch;
            let nobody = Asker::into_object(bohio_api::ask::Nobody);
            source.search(wanted, nobody).unwrap()
        };
        let until =
            |search: &Object<dyn Search>,
             enough: &dyn Fn(&bohio_api::discovery::SearchNews) -> bool| {
                for _ in 0..200 {
                    let news = search.next(50).unwrap();
                    if enough(&news) {
                        return news;
                    }
                }
                panic!("it was never told");
            };
        let over = until(&search(false), &|news| news.ended.is_some());
        assert!(over.ended.unwrap().text.unwrap().contains("cannot be read"));

        std::fs::write(&path, "Host a b\n").unwrap();
        let watched = search(true);
        assert_eq!(
            until(&watched, &|news| !news.found.is_empty()).found.len(),
            2
        );
        std::fs::write(&path, "Host b\n").unwrap();
        assert_eq!(until(&watched, &|news| !news.gone.is_empty()).gone, ["a"]);
    }
}
