# Contributing to Batey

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
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd app
dart format --output none --set-exit-if-changed lib test tool packages
flutter analyze
flutter test
```

`lib/src/core/*.g.dart` is written by a tool and left as it writes it. [`AGENTS.md`](AGENTS.md) says how the parts fit together.
Files are LF, on every platform.
