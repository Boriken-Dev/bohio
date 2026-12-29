# Contributing to batey

## Licence

This project is distributed under the **Mozilla Public License 2.0** (`LICENSE`). Its copyleft is per file: a file of this
project that you change is published under the MPL 2.0, and your own files beside it are under whatever licence you choose.

## Contributor licence agreement

A first pull request needs a one-time signature. The bot will comment with the exact sentence to reply with; read
[`CLA.md`](CLA.md) first. It exists so the project can be relicensed later without tracking down every past contributor. You
keep the copyright in everything you write.

## Before you open a pull request

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

The library knows a peer, an act and a row of a list. A word that only one application needs belongs to that application.
[`AGENTS.md`](AGENTS.md) is the API header and ships in the package; keep it current in the same commit. The examples in `README.md` are
tests. Files are LF, on every platform.
