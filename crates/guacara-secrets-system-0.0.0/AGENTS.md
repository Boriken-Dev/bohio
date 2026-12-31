# `guacara-secrets-system` — API header

Header-file-style reference for the `guacara-secrets-system` crate: every public item with its signature, contract
and gotchas, so the crate can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

No Cargo features. MSRV 1.89, edition 2024. A default build depends on `guacara-api`, `percent-encoding`, `zeroize`
and `keyring-core`, and on one store crate for the system it is built for: `windows-native-keyring-store`,
`apple-native-keyring-store` or `zbus-secret-service-keyring-store` (with `secret-service`, to read the lock). The crate forbids `unsafe`. The crate root
exports everything below; there are no public modules.

```rust
#[derive(Provider)]   // id "system", name "System store", config = SystemSettings
pub struct System { /* private */ }            // SecretProvider; Debug
impl TryFrom<SystemSettings> for System { type Error = ProviderError; }

pub struct SystemSettings { pub service: String, pub others: bool }   // Default: "guacara", false; ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq
pub const NO_REAL_STORE: &str = "GUACARA_NO_REAL_STORE";
```

`SystemSettings` refuses an unknown key. `TryFrom` is a bad value for a `service` that is empty once trimmed, holds a
control character or is over 64 characters once escaped. Building an instance opens nothing: the store is opened on
the first call that needs it.

## Slots

| Slot | Answer |
| --- | --- |
| `describe` | title `System store`; `can_look` and `can_write` true; `can_list` true where the system's store can name its entries (Windows, macOS, Linux with D-Bus) and false elsewhere; `can_lock` true (the system locks its store; see Locked) `can_act`, `can_place` and `can_write_places` false: an item sits at the top, and `places` and a write's `places` are unsupported and ignored. Never opens the store |
| `state` | reads the lock first, by a call that never prompts (see Locked): `Locked` with `takes_secret: false` (also when there is no keyring yet); `Unlocked` when the store answers, or when the system gives no way to read its lock (macOS); `Unavailable` with a why when there is no store, the variable below is set, or it did not answer |
| `read`, `look` | one item; `Missing` for one not there; `unless_revision` answers `unchanged` |
| `vaults` | one, as `state` stands, where every act is allowed; no `id`, since nothing tells one computer's store from another's for certain |
| `list` | items by id, a page at a time (default 100, most 1000), `query` loose over id, title, user name and hosts, `host` equal to one host without regard to case; unsupported when `can_list` is false |
| `write` | makes or changes an item; `Written::item` is its id; a new id is `item-<32 hex digits>` |
| `remove` | `Missing` for an item not there |
| `hold` | the holds of an item, in entries of the store beside it, so every program of this user goes by them |
| `unlock` | asks the system to open its store; see Locked. A secret opens it on Linux with GNOME Keyring and is `Refused` elsewhere |
| `lock`, `act`, `watch` | unsupported |

Every slot that needs the store answers, as data and never a fault: `Locked` with `needs_person` (the store is locked,
and only a person at the system can open it), `Unavailable` (no store, or refused: see below), `Unreachable` (the
store did not answer just now) or `Refused` (the store refused an entry). A fault (`internal`) is an entry the store
holds under this service that is not one this provider wrote. A `why` never quotes the system's own words.

## Behaviour

- **Items.** An item is a `kind` (default `login`), a `title`, `hosts` and fields in order. A field is kept with its
  kind (from its name when the request names none: `password`, `url`, `totp`, `totp_seed`, else `text`), `public` and
  `encoding`. No field named reads the main field: `password`, else the first secret field; never a `totp_seed` or a
  `key`. Fields not named by a write stay; `drop` takes fields away; `hosts` absent leaves them, a list replaces
  them, an empty list clears them. `options` is a bad value.
- **Revisions.** One counter of the service, in the store; every write takes the next number. It is never a digest of
  a value, never repeats, and survives a removed item written again. Removing the
  last item takes the counter away (where the store can list), so a service that is empty leaves nothing behind; a new
  counter starts at the time in milliseconds, past every revision before it unless the clock was set back; a store that
  cannot list keeps the counter. `expect` and `create_only` are checked with the
  write under a lock file shared by every process using the service: `Conflict` with the revision held, nothing
  changed.
- **Entries.** Under the escaped service: `h/<id>` (the head: revision, chunk count, length), `c/<id>/<revision>/<n>`
  (the record in Guatiao's wire encoding, in chunks of 2,048 bytes) and `n/revision`. The service and the id are
  percent-escaped except letters, digits, `-` and `_`. An id is at most 200 characters once escaped (a bad value for a
  write, `Missing` for a read). A write puts the chunks, then the head, then takes the old chunks away.
- **Other programs' entries.** With `others` they are listed after the same order of ids, as `other:<name>`, marked `foreign`: the
  target name on Windows, `service/user` elsewhere. The kind is not said, there is no revision, and the one secret field is
  `password`: text, also where it was written as UTF-16, else base64 with `encoding`. They are read and removed; a write or a hold is
  `Refused`. Another instance's entries, of another `service`, show up there as they are. Reading one may have the Keychain ask the
  person, and listing them may have the Secret Service ask for the password of another keyring that is locked.
- **The lock file.** `<escaped service>.lock` in `%LOCALAPPDATA%\guacara`, `~/Library/Application Support/guacara` or
  `$XDG_DATA_HOME/guacara` (else `~/.local/share/guacara`; the temporary directory when none is known). It is empty.
  A writer waits up to 15 seconds for another, then answers `Unreachable`.
- **Locked.** Only the system locks its store, so `lock` is unsupported and `unlock` asks the system to open it. It
  takes no secret (`Refused`), but where GNOME Keyring runs: `state` then says `takes_secret`, and `unlock` hands it the password at
  its control socket (`$GNOME_KEYRING_CONTROL/control`, else `$XDG_RUNTIME_DIR/keyring/control`), as a login does, then looks at
  the store again: `Refused` when it is still locked. It makes the keyring where there is none yet. Unattended it answers `Locked` with `needs_person` and shows nothing; attended it asks
  for the system's window and answers `Waiting` once the system has the request, without waiting for the person
  (one window at a time; a request that could not be made is `Unreachable`; one closed without opening the store
  is `Refused` once). A slot that needs the store answers `Locked` with `needs_person` without making the call that
  would wait for a person.
  - Windows (run): never locked for a person who is logged on; `state` unlocked, `unlock` done.
  - macOS (run on x86-64, macOS 15, with a throwaway keychain made the default): `state` calls nothing and answers
    unlocked, also while the keychain is locked, and `unlock` answers `Locked` with `needs_person` and a why saying the
    system's prompt appears when the store is next used. That call waits for the person, so call from a thread of your
    own. At the screen `guacara get` on a locked keychain brought up the system's window and gave the value once the
    password was typed. A window closed, or another password given, answers `Refused` and is not asked again. Where
    nobody sits at the screen (a remote shell) a locked keychain fails every call at once with
    `errSecInteractionNotAllowed` (-25308), which answers `Locked` with `needs_person` with no retry. A read of an item
    that is not there, and a list, still answer (`Missing`, empty): the search needs no unlock.
    Why `state` does not say more: `SecKeychainSetUserInteractionAllowed(false)` keeps the window away over a remote shell
    but not at the screen, where both a read and `SecKeychainUnlock` showed it all the same. `SecKeychainGetStatus` does
    answer with no window in both, and no crate wraps it safely; this one has no `unsafe` of its own.
    Restoring the default: `security default-keychain -s` the login keychain and `security list-keychains -d user -s`
    the login keychain alone; passing the System keychain too, as `security list-keychains` prints it, lists it twice.
  - Linux Secret Service (run: GNOME Keyring 50 on Fedora 44, aarch64, under `dbus-run-session`): the default
    collection's `Locked` property is read on the session bus before each call (kept 2 s); a locked collection, or a
    bus with no keyring yet, answers `Locked`; `unlock` attended runs the collection's unlock on a thread of its own
    and answers `Waiting` when the prompt has answered that it is starting (at most 5 s). Whether the keyring keeps
    its window up after the program that asked has ended was not seen. A call that goes ahead is limited to 30 s. Seen: no keyring yet, `state` locked in 150 ms
    (the first call starts the daemon); unlocked, every slot answers in 50 to 500 ms and the real store test passes;
    locked, `state` and every slot answer `Locked` with `needs_person` in under 50 ms and the item is still there
    after the daemon is started again with the password. With no desktop, attended `unlock` through the library answers `Waiting`
    (or `Locked`) at once and nothing is shown.
  - Linux without a keyring daemon (aarch64, run under `dbus-run-session`): the `unavailable` test passed and the
    command's `state` and `set` answered status 7. The `unlocked`, `locked` and `none` tests, and an attended `unlock`
    with a desktop's window, need a keyring daemon and a desktop session and were not run there.
  - No Secret Service on the bus, or no session bus (Linux, run): every slot answers `Unavailable` at once (4 to 40 ms
    a call, status 7 from the command) and the answer is kept for 10 s. A name the bus can start but whose server
    never appears is the slow case: the probe ends at 3 s and counts as none, in every process that asks. The library
    that reaches the bus falls back to `/run/user/<uid>/bus` when `DBUS_SESSION_BUS_ADDRESS` is not set, so a user
    bus with a Secret Service it can start answers as that service does.
- **Tests of the Secret Service.** `src/tests/real.rs` holds an ignored test that needs a session bus and
  `GUACARA_TEST_SECRET_SERVICE` set to the state to expect: `unlocked`, `locked`, `none` or `unavailable`. All four
  passed on Linux. A bus without a desktop: under `dbus-run-session`, `none` is the bus's own start of the daemon, so
  nothing is started first; for `unlocked` start the daemon with a login keyring made from a throwaway password
  (`printf %s <password> | gnome-keyring-daemon --unlock --components=secrets`, as the first daemon on that bus: a
  daemon started by the bus has no keyring); `locked` is a D-Bus `Lock` of `/org/freedesktop/secrets/collection/login`
  (a second `--unlock` does not open a running daemon: stop it and start it again, the keyring file stays);
  `unavailable` needs a bus with no such name, or no bus at all. The store test of the real store passed on Linux
  (unlocked) and on macOS (a throwaway keychain made the default).
- **Refusing the real store.** In a test process of this crate, and in any process with `GUACARA_NO_REAL_STORE=1`,
  every slot that needs the store answers `Unavailable`; `describe` still answers.

## Gotchas

- Entries other programs wrote under the same service are not listed; give each installation a service of its own.
- A service that contains a `.` or `/` is escaped, so it differs from the same text in another tool's entries.
- State lives in the system's store: two instances with one `service` share it.
- The plugin library offers one provider; build instances from a configuration, there is no default instance.
