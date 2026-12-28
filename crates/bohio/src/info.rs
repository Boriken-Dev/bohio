//! This host's capabilities, as `info` reports them.

#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::path::Path;

use bohio_proto::PROTOCOL_VERSION;
use bohio_proto::info::{Info, ShellInfo, Vouched};
use bohio_proto::shell::ShellKind;

use crate::config::NodeConfig;
use crate::platform::find_program;

/// What this host offers under `config`: the operating system, the shells found on `path` (the host's
/// own `PATH`), what the filesystem supports and the configured bounds.
///
/// `host_id` stays empty: a link fills it once it has proven an identity.
pub fn collect(config: &NodeConfig, path: &OsStr) -> Info {
    // A node that serves no shell lists none: the ones on `PATH` are not offered. Nor are they the shells of another machine.
    let shells = if config.shell.enabled && config.made_for.is_none() {
        ShellKind::KNOWN
            .into_iter()
            .filter_map(|kind| {
                find_program(kind.program(), path)
                    .map(|found| ShellInfo::new(kind, display(&found)))
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut info = Info::default();
    info.protocol = PROTOCOL_VERSION;
    info.service.name = config.name.clone();
    info.service.version = env!("CARGO_PKG_VERSION").to_owned();
    info.os = std::env::consts::OS.to_owned();
    info.arch = std::env::consts::ARCH.to_owned();
    info.shells = shells;
    if let Some(machine) = &config.made_for {
        info.os = machine.os.clone().unwrap_or_default();
        info.arch = machine.arch.clone().unwrap_or_default();
        info.vouched = Some(Vouched::new(machine.by.to_string(), machine.kind.clone()));
    }

    let files = &mut info.filesystem;
    files.enabled = config.filesystem.enabled;
    files.symlinks = true;
    files.unix_modes = cfg!(unix);
    files.windows_attributes = cfg!(windows);
    files.case_sensitive = !cfg!(any(windows, target_os = "macos"));
    files.separator = std::path::MAIN_SEPARATOR.to_string();
    if let Some(machine) = &config.made_for {
        // The paths are that machine's. One whose system is not known is taken for a Unix, as most are.
        let system = machine.os.as_deref().unwrap_or_default();
        let is_windows = system == "windows";
        files.unix_modes = !is_windows;
        files.windows_attributes = is_windows;
        files.case_sensitive = !(is_windows || system == "macos");
        files.separator = if is_windows { "\\" } else { "/" }.to_owned();
        (info.exec.signals, info.shell.signals) = crate::platform::signals_of(is_windows);
    } else {
        info.exec.signals = crate::platform::exec_signals();
        info.shell.signals = crate::platform::terminal_signals();
    }

    info.exec.enabled = config.execution.enabled;
    info.shell.enabled = config.shell.enabled;

    let sessions = &mut info.sessions;
    sessions.enabled = config.sessions.enabled;
    sessions.scrollback = config.sessions.scrollback as u64;
    sessions.max_scrollback = config.sessions.max_scrollback as u64;
    sessions.linger_ms = u64::try_from(config.sessions.linger.0.as_millis()).unwrap_or(u64::MAX);

    info.limits.max_streams = Some(config.link.max_streams as u64);
    info.limits.max_processes = Some(config.execution.max_processes as u64);
    info.limits.max_sessions = Some(config.shell.max_sessions as u64);

    let transfer = &mut info.transfer;
    if config.filesystem.enabled {
        transfer.hashes = config.hash.algorithms.clone();
    }
    transfer.hash_limits.max_streams = config.hash.max_streams as u64;
    transfer.hash_limits.rate = config.hash.rate;
    let caps = config.compression.caps();
    transfer.compression = config
        .compression
        .allowed
        .iter()
        .filter_map(|codec| caps.describe(codec))
        .collect();
    transfer.compression_default = config
        .compression
        .allowed
        .contains(&config.compression.default.algorithm)
        .then(|| caps_default(&config.compression));
    transfer.prepared = config.filesystem.enabled && config.compression.prepare_dir.is_some();
    transfer.walk = config.filesystem.enabled;
    transfer.search = config.filesystem.enabled;
    transfer.follow = config.filesystem.enabled;
    transfer.bundles = config.filesystem.enabled;
    transfer.resume = config.filesystem.enabled && !config.filesystem.resume_ttl.0.is_zero();
    if config.filesystem.enabled {
        transfer.walk_limits.max_streams = config.walk.max_streams as u64;
        transfer.walk_limits.max_entries = config.walk.max_entries;
        let search = &mut transfer.search_limits;
        search.max_searches = config.search.max_searches as u64;
        search.max_file_bytes = config.search.max_file_bytes;
        search.max_line_bytes = config.search.max_line_bytes as u64;
        search.max_matches = config.search.max_matches;
        search.max_files = config.search.max_files;
        search.max_context = config.search.max_context;
        search.deadline_ms =
            u64::try_from(config.search.deadline.0.as_millis()).unwrap_or(u64::MAX);
        let delta = &mut transfer.delta;
        delta.rolling = vec![bohio_proto::fs::ROLLING_RSYNC.to_owned()];
        delta.min_block = u64::from(config.delta.min_block);
        delta.max_block = u64::from(config.delta.max_block);
        delta.min_size = config.delta.min_size;
        delta.max_signature_bytes = config.delta.max_signature_bytes;
    }

    info.forward.enabled = config.forward.enabled;
    if config.forward.enabled {
        info.forward.connect = crate::forward::connect_kinds();
        info.forward.listen = crate::forward::listen_kinds();
    }
    info.gui.enabled = config.gui.enabled;
    info.gui.formats = config.gui.formats.clone();
    // The access sources are asked at every `info`, never cached: the control stream fills them in.
    info
}

/// What `auto` means, after the caps: the level the host would use.
fn caps_default(config: &crate::config::CompressionConfig) -> bohio_proto::compress::Compression {
    config
        .caps()
        .clamp(&config.default)
        .unwrap_or_else(|_| config.default.clone())
}

fn display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
