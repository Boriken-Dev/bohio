# guacara

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

**One way to obtain secrets from many providers, with no secret kept by this crate.** It builds named instances of
Guatiao providers of the kind `guacara_secrets` from a configuration, resolves references
(`secret:<instance>/<item>#<field>`), unlocks a locked instance with the secret of another or through the host's
own prompt, and keeps an optional cache in memory. It names no provider: a host links or loads the ones it wants.

## Features

- **Instances from settings.** Each is a provider id and that provider's settings, checked against its schema before
  it is built. A setting the provider marks sensitive may be written as a reference and is read through another
  instance first; a circle of instances is refused with an error that names them.
- **Answers are data.** Locked, missing, waiting, refused and unreachable come back as an `Outcome` inside the
  provider's own model; an `Error` is for what stopped the call.
- **Nobody is prompted by the library.** A locked instance is opened by `unlock_with` (the secret of another
  instance), by the host's `Asker` for an attended caller, or by letting the system show its own window; otherwise
  it answers `Locked` with `needs_person` and returns at once.
- **A cache in memory**, off unless the settings turn it on: entries in wiped memory, dropped at the sooner of the
  provider's end and the host's ceiling, asked about again at `ask_again_in`, emptied by `lock`, never holding a
  read made under a lease. With the feature `cache-file`, an offline copy in a sealed file keeps the entries across
  restarts, opened by a password or a key and answering when a provider is unreachable.
- **Providers loaded or linked.** Libraries are loaded from directories the settings name, or linked in with
  `Builder::library`, and the registry is the caller's to share; one that fails to load is in the report and takes
  nothing else down. The library treats every provider alike and depends on none.
- **A host that runs programs** with `std::process` by default, for providers that drive a command.
- **Tools for agents.** `guacara mcp` serves list, look, add, update, use and (only where the settings allow it) read over the
  Model Context Protocol; `agents` in the settings says what an agent may write, run and read, and it is nothing until
  it says so.
- **Use without reading.** `inject` runs a program with secrets in its environment, on its input or in a file, and
  masks them in its output; `guacara run` is that on the command line.
- **An SSH agent.** `guacara ssh-agent` lets `ssh`, `git` and `ssh-add -l` use the SSH keys the instances hold: a key is
  read for one signature inside this process and is never handed out, and only the keys the settings name are offered.
- **Between two machines.** `guacara serve` lets a paired machine do what its settings say: `access` (none, read, modify or
  full) over every instance, and single keys, secrets and places to write by name. A person is asked at every signature,
  read, change and removal unless told not to.

The `guacara` command over it is
[`guacara-cli`](https://github.com/Boriken-Dev/guacara/tree/main/crates/guacara-cli).

## Installation

```bash
cargo add guacara --git https://github.com/Boriken-Dev/guacara
```

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `cache-file` | the cache's offline copy in a sealed file (`cache.file`) | cache entries across restarts | off |
| `http` | `ProcessHost::fetch`: HTTP exchanges for providers, through the system's proxy and certificate verifier (`ureq` with `coqui-syshttp`), and `fetch_through` an agent of your own | a host whose providers talk to servers | off |
| `routes` | a route to the network of its own for an instance (`Settings::routes`): a proxy that is named, a script that chooses one, or none (`batey-net`); implies `http` | a host whose vaults are behind different proxies | off |
| `installation` | `Builder::installation`: one id for this installation, kept in a file and given to the providers whose server knows its clients by one | a host whose providers sign in to servers | off |
| `config-file` | `Settings::from_file`, `from_slice`, `default_path` (`guacara.cfg`: TOML, or JSON where its first line says `#!json`; through anycfg) | reading a configuration file | off |
| `sign` | `Guacara::sign` with the SSH key an item holds, and `Guacara::public_keys` | a host that signs | off |
| `ssh-agent` | `guacara::ssh_agent`: the SSH agent protocol over those keys; implies `sign` | a host that serves an SSH agent | off |
| `peers` | `guacara::peers`: that agent, reads and changes for paired machines; implies `ssh-agent` | a host that serves other machines | off |
| `serve` | `guacara::serve`: letting programs of this computer in, a person asked, and serving them, paired machines and SSH clients from a host's own settings; implies `peers` (`sysinfo`) | a program that shares its vaults | off |
| `near` | `guacara::near`: telling the local network that this machine shares vaults, and hearing which others do (mDNS; `batey`, `mdns-sd`, `sysinfo`) | a host that finds machines to pair with | off |

A default build depends on `guacara-api`, `guatiao` and `tracing` only.

## Quick start

```rust
use guacara::{Error, Guacara, Settings};
use guacara_api::{Caller, Reference};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let guacara = Guacara::builder().settings(Settings::default()).build()?;
let reference: Reference = "secret:vault/github#password".parse()?;
// No instance is configured, so there is nothing to ask: an error of the library's own.
let error = guacara.resolve(&reference, &Caller::new("my-service")).unwrap_err();
assert_eq!(error, Error::UnknownInstance { name: "vault".into() });
# Ok(())
# }
```

A configuration names instances; `settings` is the provider's own:

```toml
libraries = ["providers"]            # directories provider libraries are loaded from

[cache]
enabled = true                       # off unless turned on
ceiling = 300                        # the most seconds an entry lives
serve_when_unreachable = true        # an unreachable provider is answered from an entry that has not ended

[cache.file]                         # feature `cache-file`: the entries also kept in a sealed file
path = "cache.sealed"
key = "secret:keys/cache#key"        # 32 bytes in base64 that open it; without it, `cache_unlock` with a password
# ask = true                         # ask a person for the password when a read first needs it; off unless turned on

[instances.keys]
provider = "guacara_secrets_memory"

[instances.vault]
provider = "guacara_secrets_memory"
unlock_with = "secret:keys/master#password"   # the secret of another instance opens this one
[instances.vault.settings]
password = "secret:keys/master#password"      # a sensitive setting written as a reference

[routes.office]                      # feature `routes`: an instance takes it with `route = "office"`; `route = "direct"` takes no proxy
provider = "manual"                  # or "pac", with the script's `url`
[routes.office.settings]
https_proxy = "proxy.example:8080"
user = "ana"
password_secret = "secret:keys/proxy#password"   # where the proxy's password is kept; never the password
```

## API overview

| Item | Purpose |
| --- | --- |
| `Guacara`, `Builder` | the instances and every operation; `Guacara::builder()` |
| `Settings`, `InstanceSettings`, `RouteSettings`, `CacheSettings`, `CacheFileSettings` | what it is built from, described by Guatiao |
| `CacheState` | where the cache's offline copy stands: `cache_state`, `cache_unlock`, `cache_lock`, `cache_clear` |
| `Asker`, `Ask`, `Asked` | the host's callback for a person |
| `ProcessHost` | the default host: runs programs, a time or output limit ending the whole process tree; with `http`, makes HTTP exchanges through the system's proxy and certificate verifier |
| `Report`, `ProviderEntry`, `InstanceInfo` | what loaded, what is offered, what is configured |
| `Library`, `Builder::library` | a library linked in: what `guatiao::local_providers!` writes |
| `Error`, `field_of` | the library's errors, and the field a reference names in an answer |
| `ssh_agent` | the SSH agent (feature `ssh-agent`) |
| `PeerSettings`, `ServeSettings`, `peers` | paired machines and what each may use (feature `peers` to serve them) |

## Development

```bash
cargo test -p guacara --all-features
```

The tests load the memory provider's plugin library from beside the test binary and count the reads that reach a
provider to test the cache.

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
