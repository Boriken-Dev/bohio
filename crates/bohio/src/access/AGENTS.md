# `bohio::access`, `bohio::power`, `bohio::media` and `bohio::secret` — API header

Part of the `bohio` API header (`../../AGENTS.md` in the crate root): its features, imports and environment variables are there.

Without feature `node` this module is only `Native`, `NativeSettings`, `NATIVE_ID`, `DesktopOf`, `code_of` and `gui_error` (`native*.rs`); the rest, the registry below, is `registry.rs` and its children and needs `node`.

## Sources and access (`bohio::access`, `[source.<name>]`, `[access]`)

```rust
pub struct Sources;     // Default = today's node; the registry of providers (guatiao) lives as long as it
impl Sources {
    pub fn from_config(source: &SourceTables, access: &AccessConfig) -> Result<Self, (String, String)>;   // (key, why)
    pub fn unconfigured() -> Self;                                                  // no source, not even native; built-in providers registered
    pub fn register_library(&self, name, describe) -> Result<(), String>;           // a linked guatiao library (`local_providers!`)
    pub fn load_libraries(&self, config: &ProvidersConfig) -> ProvidersReport;   // maps [providers] paths and starts [[providers.program]] into the registry (Node::new does, before it builds the sources); a library never replaces a built-in provider id
    pub fn libraries(&self) -> ProvidersReport;    // what the start did: { check_access, libraries: Vec<Library { path, state: Loaded|Skipped|Failed, detail, digest: Option<"sha256:..">  }>, programs: Vec<Program { name, path, state: Running|Failed, detail, digest, restarts }> (live: an exit is noticed here) }
    pub fn reconfigure(&self, source, access) -> Result<(), (String, String)>;      // unchanged tables keep their instance; a changed one is rebuilt and the old retired
    pub fn with_terminal / with_desktop / with_power / with_media / with_exec / with_files(self, name, Arc<dyn Kind>) -> Self;   // an embedder's own source; add_terminal / add_desktop / add_power / add_media / add_exec / add_files on &self
    pub fn with_access(self, Capability, names) -> Self;
    pub fn terminal / desktop / power / media / exec / files(&self, name: Option<&str>) -> Result<Source<dyn Kind>, ErrorBody>;   // to open something on now: reads the source's secrets again (`unavailable` when one cannot be read). None: the default; unsupported when none
    pub fn terminal_for / desktop_for / power_for / media_for / exec_for / files_for(&self, &Grant, name) -> …;   // the same for a peer: `denied` before anything is read
    pub fn set_secret_keep(&self, Duration);   // `[secrets] keep`
    pub fn names(&self, Capability) -> Vec<String>;  pub fn fs(&self) -> Switch;  pub fn exec(&self) -> Switch;
}
pub struct Source<K: ?Sized>;   // name(), get(), is_current() (false once its table changed: what runs on it ends `unavailable`, "the source was reconfigured")
```

`[source.<name>]` is `provider = "<id>"` plus that provider's own keys, checked against its schema before the provider is built
(`ConfigError::Invalid` naming `source.<name>.<key>`; an unknown provider lists the known ones; `native` needs no `provider` and takes no other). `[access]`
lists the sources of each capability, the first the default: `terminal` and `desktop` (absent: `["native"]`; `[]` serves none), `power`, `media` (default none), and
`fs` and `exec` (`"native"` or `"none"`, read when the node is built: `"none"` makes the engine `unsupported`). `[source.native]` keys, all optional: `read_chunk` `16384`,
`queue_chunks` `16`, `list_chunk` `256`, `windows_capture` `"auto"`, `windows_frame_wait` `250ms`, `windows_capture_idle` `10s`, `windows_clipboard_wait` `500ms`, `clipboard_max_bytes` `1048576`, `max_repeat` `1000` (the most clicks of one button event and wheel notches of one scroll event, on every desktop; more is `bad_request`), and for the Linux desktop `x11_display`, `x11_wayland` and `x11_session`
(absent: the command fills them from `DISPLAY`, `WAYLAND_DISPLAY` or `XDG_SESSION_TYPE`, and `XDG_SESSION_ID`; `Environment::{display, wayland, session_id}`), `x11_in_wayland` `false`, `x11_system_bus` (absent), `x11_bus_wait` `1s`, `x11_key_wait` `20ms`,
`x11_clipboard_wait` `500ms`, `x11_selection` `"CLIPBOARD"`, `own_session` `"none"` (`none`, `x11`, `wayland`), `own_runtime_dir` (absent: `/run/user/UID`), `own_runtime_dir_check` `true` (the directory must be the node's uid's and mode 0700; `false` keeps only the test that it is not a link, logged `non-default:`), `own_session_check_server` `true` (the X server on the own desktop's abstract socket must be run by the node's uid; `false` is logged `non-default:`), for the Wayland desktop (feature `gui-wayland`; used when the session is Wayland and `x11_in_wayland` is not set) `wayland_persist` `"node"` (`none`, `node`, `always`),
`wayland_restore_file` (absent: the command puts `gui-wayland-restore` in the data directory when `WAYLAND_DISPLAY` is set), `wayland_capture_wait` `5s` (not zero), `wayland_start_wait` `10s`, `wayland_retry` `30s`, `wayland_idle` `60s` (how long the portal session is kept after the last request; `0s` closes it after every request), and for the macOS desktop `macos_capture_wait` `10s` (not zero).
`Node::with_sources(Sources)` replaces them (call it first); `Node::sources()` reaches them for a reload; the desktop is chosen by `[access] desktop`, and the Windows capture keys are `[source.native]` keys, not `[gui]` ones.

## Power, media, secrets and the console

`bohio::power::serve` and `bohio::media::serve(&Arc<dyn Channel>, metadata, &Context)` serve one `bohio-power/1` and `bohio-media/1` stream (one request, one answer; the checks and errors are in `docs/protocol.md`): `Context { grant, config, slots: &Arc<Slots>, sources, peer, events }`. A source call is bounded by `action_timeout` (`power::within`); one that outlives it finishes on its own thread, its answer is dropped, and the thread holds its slot (`Slots::acquire_owned`) until the source returns. `NodeEvent::Power { peer, source, action, outcome }` and `NodeEvent::Media { peer, source, op, slot, outcome }` never name an image. An image path is opened by `fs::open_confined` inside the peer's `fs_roots` and read by the source through a `BlockReader`.

`bohio::secret`: `Secret` (`expose()`, `Debug`/`Display` print `[redacted]`), `SecretResolver::resolve(&self, reference, max_bytes) -> Result<Secret, SecretError>`, `NoSecrets`, `split(reference)` (`file:`, `credential:`, `secret:`; the last is read by the command built with the feature `guacara`). A sensitive setting of a provider's schema holds a reference or is refused naming `source.<name>.<key>`; `Node::new` leaves a source whose settings hold one out until `Node::with_secrets`; `[access]` may name it, and it keeps its place there, so it is found only once it is built.

A terminal source that starts no program is a **console**: `bohio-shell/1` with `Program::Console { source }` is served by `session::Sessions::serve_console` as one session the node owns, `console:<source>` (kept output `[sessions] scrollback`, a newer attach supersedes, a `kill` only detaches, never swept for an owner or a linger); it is listed by `sessions` and read by `bohio-attach/1` for a peer whose grant reaches the source.
