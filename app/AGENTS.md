# The Bohío app: for who works on it

A small Rust core and a Flutter app over it, in a Cargo workspace of its own (`app/Cargo.toml`, `app/Cargo.lock`). It takes Bohío's
crates by path, so a change of theirs is seen here at once: build and test here after changing what the app uses. The core decides and connects; the app shows. `README.md` lists the parts.

## How the parts fit

- `crates/bohio-app` opens every session. What happens in all of them goes into one bounded queue that the app reads with a wait;
  the core never calls the app. The app acts on a session by its number.
- Everything that reaches a machine is a provider of [Bohío](https://github.com/Boriken-Dev/bohio)'s kinds (`bohio-api`): terminal,
  desktop, discovery, power. A new way to reach a machine is a provider in
  `../providers` and one entry in `crates/bohio-app/src/here.rs`; the app has no code for
  it, since a provider describes its settings and the app draws the form.
- A connection with `via` is opened through that relay by `crates/bohio-app/src/relay.rs`; a provider can be reached so
  when it has the setting `connect_to`.
- `bohio-app-cli web` (`crates/bohio-app-cli/src/web.rs`) serves the page, the files of the folder `web` beside the program,
  and the core on one port of 127.0.0.1. A page opens `ws://HOST:PORT/link` of its own address and proves the key that was
  behind `#`; each link has a core of its own. The content policy lets a page load nothing from elsewhere.
- `crates/bohio-app-collection` is what the person keeps, in columns of a coqui-db database. It holds references to secrets, never a
  secret.
- `crates/bohio-app/describes` is the interface between core and app: Guatiao kinds and models, written from the Rust types.
  `ui/lib/src/core/*.g.dart` is written from those files.
- The app has two cores behind `ui/lib/src/core/core.dart`: `native_core.dart`, the core in its own file, and
  `remote_core.dart`, the same kinds called over a link, which a page has. `dart:ffi`, `dart:io` and isolates are reached
  only through the conditional imports of `main.dart`, `about.dart` and their `_native` and `_web` files. What a page has
  not is said by the core (`serves`, `readsFiles`), not asked of the platform.
- `ui` is built on [caney](https://github.com/Boriken-Dev/caney) for windows, panels, shortcuts, notices and dialogs. Use its pieces
  before writing one.

## After a change

| Changed | Do |
| --- | --- |
| a kind or model in `bohio-app` | `GUATIAO_WRITE_HEADER=1 cargo test --workspace --all-features --test kinds`, then `dart run tool/generate.dart` in `ui`, then `dart format lib/src/core`: generated files are formatted after generating |
| `Cargo.lock` | `dart run caney:notices --manifest ../Cargo.toml --package bohio-app-native --package bohio-app-cli` in `ui` |
| the logo | `python ui/tool/icons.py` |
| the revision of caney | also `dart run caney:web` in `ui`, which copies its page files into `ui/web` |
| a revision of a Boriken Dev library | the same one everywhere it is named: `Cargo.toml` here and `../Cargo.toml`, `ui/pubspec.yaml` for the Dart packages |

Flutter does not see that `Cargo.toml` or `Cargo.lock` changed, and packs the native file it built before. Run
`flutter clean` in `ui` after such a change.

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd ui
dart format --output none --set-exit-if-changed lib test tool packages
flutter analyze
flutter test
```

`test/core_tests.dart` holds for both cores; `test/link_test.dart` runs it over a real link to
`crates/bohio-app-cli/examples/link_node.rs`. `flutter build web` (see `README.md`) is a check of its own: analyze does not
see what a browser cannot compile.

Rust 1.100; `FLUTTER_WINDOWING=true` for everything Flutter does. Tests run real nodes and played
machines on loopback only, make no window and touch no clipboard. `BOHIO_APP_HOME` and `BOHIO_APP_CONFIG` keep a run away from the person's
own files.

## Android

Android 8 (API 26) is the oldest. `MainActivity` hands the application's context to `crates/bohio-app-native/src/android.rs` before the
core starts: checking certificates and sound need it. An app may not make hard links in its own folder.

A release is signed with the key that `ui/android/key.local.properties` names (`storeFile`, `storePassword`, `keyAlias`,
`keyPassword`), or with the debug key when there is no such file.
