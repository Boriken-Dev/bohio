# guamo

[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guamo/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guamo/test.yml)](https://github.com/Boriken-Dev/guamo/actions/workflows/test.yml)

**One way to read an address: a scheme always, which alone picks the kind, and after it that
kind's own form as written.** A `ConnectionString` says what to connect to and keeps its secrets
out of everything shown; a `Uri` names a file or a folder and has an algebra over its path,
with no I/O. No dependency by default, no `unsafe`, and `no_std` with `alloc`. The public API, item by item,
is in [`AGENTS.md`](https://github.com/Boriken-Dev/guamo/blob/main/AGENTS.md).

> **Status: alpha.** Unreleased: depend on a git revision; the API may change at any commit.

## Features

- **The kind's own form** — a dialect says whether all that follows the scheme is its own
  (`sqlite:/data/a#b.db` names that file), whether a host is needed, the letter case of keys,
  `+` as a space, a repeated option, and which options pass undeclared.
- **Nothing normalised** — the text goes back as it came; the accessors decode.
- **Secrets kept out of what is shown** — `Display` and `Debug` hide the password and every
  option a dialect does not declare safe; saving takes the secrets out and hands them back by
  key, for a keychain. A shown string does not parse, and no error quotes the address.
- **Options by a schema** — with the feature `guatiao`, a schema says which options there are,
  which are secret and what each takes: a misspelled one is refused by name, and the rest is a
  typed value.
- **A path algebra** — `child`, `join`, `parent`, `name`, `relative_to` and `is_under`, all on
  decoded components: `%2e%2e` is `..`, and an encoded `/` stays inside its name.
- **Local paths at the door** — `file:` to and from a local path by one function each way:
  Windows drives, UNC paths, and Unix names that are not UTF-8, the rules of each system
  testable on the other.

## Installation

```bash
cargo add guamo --git https://github.com/Boriken-Dev/guamo
```

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `std` | `Uri::from_path` and `Uri::to_path` | converting with `std::path` | yes |
| `guatiao` | the module `schema`; needs Rust 1.89 | checking options against a guatiao schema | no |

With `default-features = false` the crate is `no_std` with `alloc`; the conversions of
Windows and Unix paths as text stay.

## Quick start

A connection string, read by a dialect, shown without its secrets:

```rust
use guamo::{ConnectionString, Standard};

let text = "postgres://app:s3cret@db1:5432,db2/app?sslmode=require";
struct Postgres;
impl guamo::Dialect for Postgres {
    fn several_hosts(&self) -> bool { true }
}
let target = ConnectionString::parse(text, &Postgres)?;
assert_eq!(target.user().as_deref(), Some("app"));
assert_eq!(target.hosts().count(), 2);
assert_eq!(target.option("sslmode").as_deref(), Some("require"));
assert_eq!(target.to_string(), "postgres://app:***@db1:5432,db2/app?sslmode=***");
assert_eq!(target.shown(|key| key == "sslmode"), "postgres://app:***@db1:5432,db2/app?sslmode=require");
assert!(ConnectionString::parse(&target.to_string(), &Standard).is_err());
# Ok::<(), guamo::Error>(())
```

Saved, the secrets are handed beside the text, and put back:

```rust
use guamo::{ConnectionString, Standard};

let target: ConnectionString = "vnc://alice:hunter2@host?api-key=k&quality=3".parse()?;
let saved = target.saved(|key| key == "quality");
assert_eq!(saved.text(), "vnc://alice@host?quality=3");
assert_eq!(saved.taken().len(), 2);
let again = ConnectionString::restore(saved.text(), saved.taken(), &Standard)?;
assert_eq!(again.password().as_deref(), Some("hunter2"));
assert_eq!(again.option("api-key").as_deref(), Some("k"));
# Ok::<(), guamo::Error>(())
```

With the feature `guatiao`, a schema declares the options:

```rust
# #[cfg(feature = "guatiao")] {
use guamo::ConnectionString;
use guamo::schema::{SchemaDialect, read};
use guatiao::schema::{FieldBuilder, KindBuilder, SchemaBuilder, SchemaRef};

let schema = SchemaBuilder::new()
    .field(FieldBuilder::new("quality", KindBuilder::int_range(0, 9)))
    .field(FieldBuilder::new("view-only", KindBuilder::bool()))
    .field(FieldBuilder::new("api-key", KindBuilder::string()).sensitive())
    .finish()
    .unwrap();
let schema = SchemaRef::new(&schema).unwrap();
let dialect = SchemaDialect::new(schema);

let target = ConnectionString::parse("vnc://host?quality=3&view-only&api-key=k", &dialect).unwrap();
assert_eq!(target.to_string(), "vnc://host?quality=3&view-only&api-key=***");
let mut expected = guatiao::Map::new();
expected.set("quality", 3i64);
expected.set("view-only", true);
expected.set("api-key", "k");
assert_eq!(read(target.options(), schema).unwrap(), guatiao::Value::from(expected));

let target = ConnectionString::parse("vnc://host?quality=10", &dialect).unwrap();
let why = read(target.options(), schema).unwrap_err().to_string();
assert!(why.contains("quality") && why.contains('9'));
# }
```

A path address, extended and compared by component:

```rust
use guamo::Uri;

let base: Uri = "hf://o/n?ref=main".parse()?;
let file = base.child("ggml base.bin")?;
assert_eq!(file.as_str(), "hf://o/n/ggml%20base.bin?ref=main");
assert!(file.is_under(&base));
let api: Uri = "https://h/api/".parse()?;
assert!("https://h/api/org%2Frepo".parse::<Uri>()?.is_under(&api));
assert!(!"https://h/api/..%2Fx".parse::<Uri>()?.is_under(&api));
assert_eq!(Uri::from_windows_path(r"C:\data\a b.db")?.as_str(), "file:///C:/data/a%20b.db");
# Ok::<(), guamo::Error>(())
```

## API overview

| Module | Holds |
| --- | --- |
| `guamo` (root) | `ConnectionString`, `Uri`, `Dialect`, `Resolver`, `Standard`, `Error`, `scheme_of` |
| `guamo::connection` | `Builder`, `Host`, `Pair`, `Saved`, `Taken`, `Place`, `HIDDEN` |
| `guamo::dialect` | the `Dialect` and `Resolver` traits and the answers a dialect gives |
| `guamo::schema` (feature `guatiao`) | `SchemaDialect`, `read`, `read_in`, `OptionError` |
| `guamo::uri` | `Uri` and its `Component` |

The shipped `AGENTS.md` is the header of every public item.

## Development

```bash
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo clippy --all-targets --no-default-features -- -D warnings
cargo test --all-features
cargo test --no-default-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## License

Mozilla Public License 2.0: see [LICENSE](https://github.com/Boriken-Dev/guamo/blob/main/LICENSE).
