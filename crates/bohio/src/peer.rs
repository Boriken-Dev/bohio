//! The host's keys and peers: its identity, the waiting list, the peers of `bohio.cfg` and the commands
//! that change them.
//!
//! A peer is a `[peer.<id>]` table in `bohio.cfg`, which is what accepts its key; `allow` says what it may
//! do. The data directory holds what is state, not configuration: `identity` (this host's key) and
//! `peers/waiting/`, the proven keys that were not accepted, until [`approve`] or [`revoke`] decides them.

#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use cabuya::auth::{Identity, Method};
use coqui_peer::storage::{Access, Folder, Storage as _};
use coqui_peer::{KeyMaterial, PeerId, TrustStore};
use toml_edit::{DocumentMut, Item, Table};

use crate::config::{ConfigError, Layers};
use crate::link::{Grants, GrantsError, Keys, KeysError};
use crate::policy::{Grant, Peers};

/// Why a key or peer operation failed. Never holds a key, a PIN or a secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PeerError {
    /// The identity could not be read or made.
    #[error("the identity cannot be used: {0}")]
    Identity(String),
    /// The waiting list could not be opened or changed.
    #[error("the trust store cannot be used: {0}")]
    Store(String),
    /// A configuration layer could not be read or understood.
    #[error("{0}")]
    Config(ConfigError),
    /// A configuration file could not be written.
    #[error("{0}")]
    Write(String),
    /// No configuration file can be written, and none was named to make.
    #[error("no configuration file can be written: name one with --config")]
    NoLayer,
    /// No accepted or waiting peer has that id.
    #[error("no accepted or waiting peer has that id")]
    NoSuchPeer,
}

impl From<ConfigError> for PeerError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

/// The folder of the trust store in the data directory.
const PEERS: &str = "peers";

/// A host's data directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Data {
    dir: PathBuf,
    waiting: Option<coqui_peer::WaitingSettings>,
}

impl Data {
    /// The data directory `dir`; nothing is created until it is used.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            waiting: None,
        }
    }

    /// This directory with the waiting list held to `config` (`[waiting]`) instead of the trust store's defaults.
    #[must_use]
    pub fn with_waiting(mut self, config: &crate::config::WaitingConfig) -> Self {
        self.waiting = Some(config.settings());
        self
    }

    /// The directory itself.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where this host's key is kept.
    pub fn identity_path(&self) -> PathBuf {
        self.dir.join("identity")
    }

    /// This host's identity, made (a Noise key) when none exists yet.
    ///
    /// # Errors
    ///
    /// [`PeerError::Identity`] when the directory or the file cannot be used.
    pub fn identity(&self) -> Result<Identity, PeerError> {
        let (folder, name) = Folder::of_file(self.identity_path())
            .map_err(|error| PeerError::Identity(error.to_string()))?;
        Identity::open_or_create(&folder, &name, Method::DEFAULT)
            .map_err(|error| PeerError::Identity(error.to_string()))
    }

    /// The waiting list (the trust store; its `accepted/` is not read), made when none exists yet.
    ///
    /// # Errors
    ///
    /// [`PeerError::Store`] when the directory cannot be used.
    pub fn store(&self) -> Result<TrustStore, PeerError> {
        std::fs::create_dir_all(&self.dir).map_err(|error| PeerError::Store(error.to_string()))?;
        let store = TrustStore::open(Folder::at(self.dir.join(PEERS)));
        Ok(match self.waiting {
            Some(settings) => store.waiting_queue(settings),
            None => store,
        })
    }
}

/// An accepted peer and what it may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The peer's id.
    pub id: PeerId,
    /// Its grant: nothing when its table has no `allow`.
    pub grant: Grant,
    /// Where this node dials the peer, when its table has an `endpoint`.
    pub endpoint: Option<String>,
}

/// A proven key that is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The key's id.
    pub id: PeerId,
    /// Where it connected from, when known.
    pub source: Option<SocketAddr>,
}

/// Everything `bohio peer list` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The accepted peers.
    pub accepted: Vec<Accepted>,
    /// The proven keys waiting to be approved.
    pub waiting: Vec<Waiting>,
}

/// The accepted peers of the layers `files` and the keys waiting in `data`.
///
/// # Errors
///
/// [`PeerError::Config`] for a layer that cannot be read, [`PeerError::Store`] for the waiting list.
pub fn list(files: &[PathBuf], data: &Data) -> Result<Listing, PeerError> {
    let peers = Layers::peers(files)?;
    let accepted = peers
        .ids()
        .filter_map(|name| {
            name.parse::<PeerId>().ok().map(|id| Accepted {
                grant: peers.grant_for(name),
                endpoint: peers
                    .table(name)
                    .and_then(|table| table.endpoint().map(str::to_owned)),
                id,
            })
        })
        .collect();
    let waiting = data
        .store()?
        .waiting()
        .map_err(|error| PeerError::Store(error.to_string()))?
        .into_iter()
        .map(|entry| Waiting {
            id: entry.id,
            source: entry.source,
        })
        .collect();
    Ok(Listing { accepted, waiting })
}

/// The peers of the layers `files`, read again at every question, as a node's [`Keys`] and [`Grants`]: a
/// hand edit of any layer applies at the next open or re-check. A layer that cannot be read or parsed
/// refuses everything, and says so once for each distinct error. A proven stranger is recorded as waiting
/// in the data directory's trust store.
#[derive(Debug)]
pub struct LayeredPeers {
    files: Vec<PathBuf>,
    create: Option<PathBuf>,
    data: Data,
    store: TrustStore,
    reported: Mutex<Option<String>>,
}

impl LayeredPeers {
    /// The peers of `files` (lowest layer first; one that does not exist is skipped, so a layer made
    /// later applies), strangers recorded in `data`.
    ///
    /// # Errors
    ///
    /// [`PeerError::Store`] when the waiting list cannot be opened.
    pub fn new(files: Vec<PathBuf>, data: &Data) -> Result<Self, PeerError> {
        Ok(Self {
            files,
            create: None,
            data: data.clone(),
            store: data.store()?,
            reported: Mutex::new(None),
        })
    }

    /// The file a paired peer's table is written to when no layer can take it: see [`approve`].
    #[must_use]
    pub fn with_create(mut self, create: Option<PathBuf>) -> Self {
        self.create = create;
        self
    }

    fn current(&self) -> Result<Peers, GrantsError> {
        match Layers::peers(&self.files) {
            Ok(peers) => {
                *self.reported.lock().unwrap_or_else(PoisonError::into_inner) = None;
                Ok(peers)
            }
            Err(error) => {
                let text = error.to_string();
                let mut last = self.reported.lock().unwrap_or_else(PoisonError::into_inner);
                if last.as_deref() != Some(text.as_str()) {
                    tracing::warn!("every peer is refused until this is fixed: {text}");
                    *last = Some(text.clone());
                }
                Err(GrantsError::new(text))
            }
        }
    }
}

impl Keys for LayeredPeers {
    fn is_accepted(&self, peer: &PeerId) -> bool {
        self.current()
            .is_ok_and(|peers| peers.has(&peer.to_string()))
    }

    fn stranger(&self, _peer: &PeerId, key: &KeyMaterial, source: Option<SocketAddr>) {
        self.store.record_waiting(key, source);
    }

    fn paired(&self, peer: &PeerId, _key: &KeyMaterial) -> Result<(), KeysError> {
        approve(
            &self.files,
            self.create.as_deref(),
            &self.data,
            peer,
            None,
            None,
        )
        .map(|_| ())
        .map_err(|error| KeysError::new(error.to_string()))
    }
}

impl crate::forward::Declarations for LayeredPeers {
    fn declared(&self) -> Result<Vec<crate::forward::Declared>, String> {
        self.current()
            .map(|peers| crate::forward::Declared::from_peers(&peers))
            .map_err(|error| error.to_string())
    }
}

impl Grants for LayeredPeers {
    fn grant(&self, peer: &PeerId) -> Result<Grant, GrantsError> {
        Ok(self.current()?.grant_for(&peer.to_string()))
    }

    fn roots(&self) -> Vec<std::path::PathBuf> {
        self.current()
            .map(|peers| peers.all_roots())
            .unwrap_or_default()
    }
}

/// Where [`approve`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approved {
    /// The layer file that holds the peer's table now.
    pub file: PathBuf,
    /// Whether the file was made by this call.
    pub made: bool,
    /// What the peer's table held and the new grant took away (`allow: exec, info`, `fs_roots: /srv`), one phrase per kind.
    /// Empty when nothing was lost, and always for [`approve_adding`].
    pub dropped: Vec<String>,
}

/// Accepts `id`: its `[peer.<id>]` table is written to a layer, and its waiting entry (and any stored key)
/// removed. With `grant` the table holds exactly that grant (and keeps its `endpoint` and `[dial]`; what the old grant held and
/// this one does not is in [`Approved::dropped`]); without one an existing table stays as it is
/// and a new peer holds nothing. `endpoint`, when given, is written as the table's `endpoint`: this node then dials the
/// peer. Every other byte of the file, its comments and layout, stays.
///
/// The layer is the one that already holds the table; else the last of `files` this account can write; else
/// `create` (parents made, readable by the owner alone).
///
/// # Errors
///
/// [`PeerError::NoLayer`] when no file can take the table, [`PeerError::Write`] for a file that cannot be
/// written, [`PeerError::Config`] for a layer that is not valid TOML, or a store error.
pub fn approve(
    files: &[PathBuf],
    create: Option<&Path>,
    data: &Data,
    id: &PeerId,
    grant: Option<&Grant>,
    endpoint: Option<&str>,
) -> Result<Approved, PeerError> {
    approve_with(files, create, data, id, grant, endpoint, false)
}

/// As [`approve`], but `grant` is added to what the peer's table already holds instead of replacing it: every permission,
/// root, environment variable, forward rule and source of `grant` joins the old ones and nothing is taken away. A table that
/// lists no programs stays open to any program (a program list narrows, so adding one is not an addition).
///
/// # Errors
///
/// As [`approve`].
pub fn approve_adding(
    files: &[PathBuf],
    create: Option<&Path>,
    data: &Data,
    id: &PeerId,
    grant: Option<&Grant>,
    endpoint: Option<&str>,
) -> Result<Approved, PeerError> {
    approve_with(files, create, data, id, grant, endpoint, true)
}

fn approve_with(
    files: &[PathBuf],
    create: Option<&Path>,
    data: &Data,
    id: &PeerId,
    grant: Option<&Grant>,
    endpoint: Option<&str>,
    adding: bool,
) -> Result<Approved, PeerError> {
    let name = id.to_string();
    let (file, made) = target(files, create, &name)?;
    let mut document = if made {
        DocumentMut::new()
    } else {
        read_document(&file)?
    };
    let before = document.to_string();
    let mut dropped = Vec::new();
    let merged;
    let grant = match grant {
        Some(new) if !made => {
            let held = Layers::peers(std::slice::from_ref(&file))?.grant_for(&name);
            if adding {
                merged = held.merged_with(new);
                Some(&merged)
            } else {
                dropped = held.lost_to(new);
                Some(new)
            }
        }
        other => other,
    };
    set_peer(&mut document, &name, grant, endpoint)?;
    let after = document.to_string();
    if made || after != before {
        write_document(&file, &after, made)?;
    }
    data.store()?
        .remove(id)
        .map_err(|error| PeerError::Store(error.to_string()))?;
    Ok(Approved {
        file,
        made,
        dropped,
    })
}

/// What [`revoke`] removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revoked {
    /// The layers whose `[peer.<id>]` table was removed.
    pub files: Vec<PathBuf>,
    /// Layers that hold the table and cannot be written: the key stays accepted there.
    pub unwritable: Vec<PathBuf>,
    /// The key waiting or stored in the data directory.
    pub key: bool,
}

/// Takes away everything `id` has: its table from every layer that holds one, then its waiting entry. A
/// running stream ends at the next re-check, even before the link notices the key is gone.
///
/// # Errors
///
/// [`PeerError::NoSuchPeer`] when nothing was removed and no layer holds it, [`PeerError::Write`] for a file
/// that cannot be replaced, or a layer or store error.
pub fn revoke(files: &[PathBuf], data: &Data, id: &PeerId) -> Result<Revoked, PeerError> {
    let name = id.to_string();
    let (mut removed, mut unwritable) = (Vec::new(), Vec::new());
    for file in files.iter().rev() {
        if !file.is_file() {
            continue;
        }
        let mut document = read_document(file)?;
        if !remove_peer(&mut document, &name) {
            continue;
        }
        if writable(file) {
            write_document(file, &document.to_string(), false)?;
            removed.push(file.clone());
        } else {
            unwritable.push(file.clone());
        }
    }
    let key = data
        .store()?
        .remove(id)
        .map_err(|error| PeerError::Store(error.to_string()))?;
    let key = !key.is_empty();
    if removed.is_empty() && unwritable.is_empty() && !key {
        return Err(PeerError::NoSuchPeer);
    }
    Ok(Revoked {
        files: removed,
        unwritable,
        key,
    })
}

/// The file `approve` writes, and whether it is to be made.
fn target(
    files: &[PathBuf],
    create: Option<&Path>,
    name: &str,
) -> Result<(PathBuf, bool), PeerError> {
    for file in files.iter().rev() {
        if file.is_file() && holds(file, name)? {
            return if writable(file) {
                Ok((file.clone(), false))
            } else {
                Err(PeerError::Write(format!(
                    "{} holds this peer and cannot be written",
                    file.display()
                )))
            };
        }
    }
    if let Some(file) = files
        .iter()
        .rev()
        .find(|file| file.is_file() && writable(file))
    {
        return Ok((file.clone(), false));
    }
    match create {
        Some(path) if path.is_file() => {
            if writable(path) {
                Ok((path.to_owned(), false))
            } else {
                Err(PeerError::Write(format!(
                    "{} cannot be written",
                    path.display()
                )))
            }
        }
        Some(path) => Ok((path.to_owned(), true)),
        None => Err(PeerError::NoLayer),
    }
}

/// Whether this account can change `path` (opened for appending, so nothing is truncated).
fn writable(path: &Path) -> bool {
    std::fs::OpenOptions::new().append(true).open(path).is_ok()
}

fn read_document(path: &Path) -> Result<DocumentMut, PeerError> {
    let label = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|error| {
        PeerError::Config(ConfigError::Read {
            path: label.clone(),
            reason: error.kind().to_string(),
        })
    })?;
    text.parse::<DocumentMut>().map_err(|error| {
        let (line, column) = error
            .span()
            .map_or((1, 1), |span| crate::config::position(&text, span.start));
        PeerError::Config(ConfigError::Parse {
            path: label,
            line,
            column,
            key: None,
            message: error.message().to_owned(),
        })
    })
}

fn holds(path: &Path, name: &str) -> Result<bool, PeerError> {
    let document = read_document(path)?;
    Ok(document
        .get("peer")
        .and_then(Item::as_table_like)
        .is_some_and(|peers| peers.contains_key(name)))
}

/// Sets `[peer.<name>]` to `grant`, or makes it empty when it is absent and `grant` is `None`; `endpoint`, when
/// given, is written as the table's `endpoint`. A table that is replaced keeps its `endpoint` and `[dial]`.
fn set_peer(
    document: &mut DocumentMut,
    name: &str,
    grant: Option<&Grant>,
    endpoint: Option<&str>,
) -> Result<(), PeerError> {
    let peers = document
        .as_table_mut()
        .entry("peer")
        .or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_mut()
        .ok_or_else(|| PeerError::Write("`peer` in that file is not a table".to_owned()))?;
    match grant {
        Some(grant) => {
            let text = toml::to_string(grant)
                .map_err(|_| PeerError::Write("the grant cannot be written".to_owned()))?;
            let mut table = text
                .parse::<DocumentMut>()
                .map_err(|_| PeerError::Write("the grant cannot be written".to_owned()))?
                .into_table();
            // A table written inline (`name = { endpoint = "..." }`) is the same table, so it keeps these too.
            if let Some(old) = peers.get(name).and_then(Item::as_table_like) {
                // The old table's own comments and place in the file stay, and what says where it is dialed.
                if let Some(written) = peers.get(name).and_then(Item::as_table) {
                    *table.decor_mut() = written.decor().clone();
                    table.set_position(written.position());
                }
                for key in ["endpoint", "dial"] {
                    if let Some(kept) = old.get(key) {
                        table.insert(key, kept.clone());
                    }
                }
                // As are the forwards this node keeps toward the peer: they are not part of what the peer may do.
                for key in ["local", "remote"] {
                    if let Some(kept) = old
                        .get("forward")
                        .and_then(Item::as_table_like)
                        .and_then(|forward| forward.get(key))
                    {
                        if table.get("forward").and_then(Item::as_table).is_none() {
                            table.insert("forward", Item::Table(Table::new()));
                        }
                        if let Some(forward) = table.get_mut("forward").and_then(Item::as_table_mut)
                        {
                            forward.insert(key, kept.clone());
                        }
                    }
                }
            }
            peers.insert(name, Item::Table(table));
        }
        None => {
            if !peers.contains_key(name) {
                peers.insert(name, Item::Table(Table::new()));
            }
        }
    }
    if let Some(endpoint) = endpoint {
        peers
            .get_mut(name)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| PeerError::Write(format!("`peer.{name}` is not a table")))?
            .insert("endpoint", toml_edit::value(endpoint));
    }
    Ok(())
}

/// Removes `[peer.<name>]` (and an emptied `[peer]`); `true` when it was there.
fn remove_peer(document: &mut DocumentMut, name: &str) -> bool {
    let Some(peers) = document.get_mut("peer").and_then(Item::as_table_mut) else {
        return false;
    };
    let removed = peers.remove(name).is_some();
    if removed && peers.is_empty() {
        document.as_table_mut().remove("peer");
    }
    removed
}

/// Writes `text` over `path`. A replaced file on Windows goes through `ReplaceFileW`, which keeps its own access list
/// (a layer narrowed below its folder stays narrowed); everything else is `coqui_peer`'s atomic replace.
fn replace_file(path: &Path, text: &str, made: bool) -> std::io::Result<()> {
    #[cfg(windows)]
    if !made && path.is_file() {
        use std::io::Write as _;
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{}.part", std::process::id()));
        let temporary = std::path::PathBuf::from(name);
        let written = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })();
        let done = written
            .and_then(|()| crate::platform::winacl::replace_keeping_access(path, &temporary));
        if done.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        return done;
    }
    #[cfg(not(windows))]
    let _ = made;
    let (folder, name) = Folder::of_file(path)?;
    folder.replace(&name, text.as_bytes(), Access::OwnerOnly)
}

/// Replaces `path` (or makes it) with `text`, atomically through a temporary sibling. A new file is readable
/// by its owner alone; a replaced one keeps its mode, owner and group on Unix (as far as this account may give them back;
/// a link is written through to its target) and takes its directory's inherited access list on Windows.
fn write_document(path: &Path, text: &str, made: bool) -> Result<(), PeerError> {
    #[cfg(unix)]
    let linked = path
        .is_symlink()
        .then(|| std::fs::canonicalize(path).ok())
        .flatten();
    #[cfg(unix)]
    let path = linked.as_deref().unwrap_or(path);
    #[cfg(unix)]
    let before = std::fs::metadata(path).ok();
    replace_file(path, text, made).map_err(|error| {
        PeerError::Write(format!(
            "{} cannot be written: {}",
            path.display(),
            error.kind()
        ))
    })?;
    #[cfg(unix)]
    if !made && let Some(before) = before {
        use std::os::unix::fs::MetadataExt as _;
        // Best effort: a caller that is not root may give the file back only a group it belongs to.
        let _ = std::os::unix::fs::chown(path, Some(before.uid()), Some(before.gid()));
        let _ = std::fs::set_permissions(path, before.permissions());
    }
    #[cfg(not(unix))]
    let _ = made;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    /// A group of the caller other than its effective one, when it has one.
    fn another_group() -> Option<u32> {
        let own = rustix::process::getegid().as_raw();
        rustix::process::getgroups()
            .ok()?
            .into_iter()
            .map(rustix::process::Gid::as_raw)
            .find(|group| *group != own)
    }

    #[test]
    fn a_layer_keeps_its_group_and_mode_when_it_is_rewritten_and_a_link_is_written_through() {
        let Some(group) = another_group() else {
            eprintln!("SKIPPED: the account belongs to no group besides its own");
            return;
        };
        let directory = tempfile::tempdir().expect("a directory");
        let file = directory.path().join("layer.cfg");
        std::fs::write(
            &file, "# layer
",
        )
        .expect("the layer");
        std::os::unix::fs::chown(&file, None, Some(group)).expect("a group of the account");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).expect("mode");

        super::write_document(
            &file,
            "# layer
[peer.x]
",
            false,
        )
        .expect("written");
        let meta = std::fs::metadata(&file).expect("the layer");
        assert_eq!(meta.gid(), group, "the group is kept");
        assert_eq!(meta.mode() & 0o777, 0o640, "the mode is kept");

        let link = directory.path().join("link.cfg");
        std::os::unix::fs::symlink(&file, &link).expect("a link");
        super::write_document(
            &link,
            "# layer
[peer.y]
",
            false,
        )
        .expect("written");
        assert!(link.is_symlink(), "the link stays a link");
        assert!(
            std::fs::read_to_string(&file)
                .expect("read")
                .contains("peer.y")
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    #[test]
    fn a_rewritten_layer_keeps_its_own_access_list() {
        // `icacls` is a child of this process: not while a test holds connections open.
        let _quiet = crate::platform::SPAWN_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = tempfile::tempdir().expect("a directory");
        let file = directory.path().join("layer.cfg");
        std::fs::write(&file, "# layer\n").expect("the layer");
        let me = crate::platform::winacl::read(&file).expect("the list").me;
        // Narrowed below its folder: no inheritance, this account and one named group only.
        let icacls = |args: &[&str]| {
            let status = std::process::Command::new("icacls")
                .arg(&file)
                .args(args)
                .stdout(std::process::Stdio::null())
                .status()
                .expect("icacls runs");
            assert!(status.success(), "icacls {args:?}");
        };
        let mine = format!("*{me}:F");
        icacls(&[
            "/inheritance:r",
            "/grant:r",
            &mine,
            "/grant",
            "*S-1-5-32-551:(R)",
        ]);
        let before = crate::platform::winacl::read(&file)
            .expect("the list")
            .allowed;
        assert!(
            before.iter().any(|(sid, _, _)| sid == "S-1-5-32-551"),
            "{before:?}"
        );

        super::write_document(&file, "# layer\n[peer.x]\n", false).expect("written");
        assert!(
            std::fs::read_to_string(&file)
                .expect("read")
                .contains("peer.x")
        );
        let after = crate::platform::winacl::read(&file)
            .expect("the list")
            .allowed;
        assert_eq!(before, after, "the file's own access list is kept");
        let leftovers: Vec<_> = std::fs::read_dir(directory.path())
            .expect("a listing")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(leftovers.len(), 1, "no temporary file stays: {leftovers:?}");
    }
}

#[cfg(test)]
mod set_tests {
    use toml_edit::DocumentMut;

    use super::set_peer;
    use crate::policy::{Grant, Permission};

    #[test]
    fn a_peer_written_inline_keeps_its_endpoint_dial_and_forwards_when_it_is_approved() {
        let mut document: DocumentMut = concat!(
            "[peer]\n",
            "p = { endpoint = \"tcp://host.example:7620\", dial = { retry_min = \"2s\" }, forward = { local = [\"a\"], remote = [\"b\"] } }\n",
        )
        .parse()
        .unwrap();
        let grant = Grant::allowing([Permission::Info]);
        set_peer(&mut document, "p", Some(&grant), None).unwrap();
        let text = document.to_string();
        assert!(text.contains("tcp://host.example:7620"), "{text}");
        assert!(text.contains("retry_min"), "{text}");
        assert!(text.contains("local") && text.contains("remote"), "{text}");
        assert!(text.contains("info"), "{text}");
    }
}
