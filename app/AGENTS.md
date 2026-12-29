# Batey: for who works on it

A small Rust core and a Flutter app over it. The core decides and connects; the app shows. `README.md` lists the parts.

## How the parts fit

- `crates/batey-core` opens every session. What happens in all of them goes into one bounded queue that the app reads with a wait;
  the core never calls the app. The app acts on a session by its number.
- Everything that reaches a machine is a provider of [Bohío](https://github.com/Boriken-Dev/bohio)'s kinds (`bohio-api`): terminal,
  desktop, discovery, power. A new way to reach a machine is a provider in Bohío's
  repository (`bohio-rdp`, `bohio-vnc`, …) and one entry in `crates/batey-core/src/here.rs`; the app has no code for
  it, since a provider describes its settings and the app draws the form.
- `crates/batey-collection` is what the person keeps, in columns of a coqui-db database. It holds references to secrets, never a
  secret.
- `crates/batey-core/describes` is the interface between core and app: Guatiao kinds and models, written from the Rust types.
  `app/lib/src/core/*.g.dart` is written from those files.
- `app` is built on [caney](https://github.com/Boriken-Dev/caney) for windows, panels, shortcuts, notices and dialogs. Use its pieces
  before writing one.

## After a change

| Changed | Do |
| --- | --- |
| a kind or model in `batey-core` | `GUATIAO_WRITE_HEADER=1 cargo test --workspace --all-features --test kinds`, then `dart run tool/generate.dart` in `app` |
| `Cargo.lock` | `python app/tool/notices.py` |
| the logo | `python app/tool/icons.py` |
| a revision of a Boriken Dev library | the same one everywhere it is named: `Cargo.toml` here, `app/pubspec.yaml` for the Dart packages |

Flutter does not see that `Cargo.toml` or `Cargo.lock` at the root changed, and packs the native file it built before. Run
`flutter clean` in `app` after such a change.

## Checks

`CONTRIBUTING.md` has the commands. Rust 1.94; `FLUTTER_WINDOWING=true` for everything Flutter does. Tests run real nodes and played
machines on loopback only, make no window and touch no clipboard. `BATEY_HOME` and `BATEY_CONFIG` keep a run away from the person's
own files.

## Android

Android 8 (API 26) is the oldest. `MainActivity` hands the application's context to `crates/batey-native/src/android.rs` before the
core starts: checking certificates and sound need it. An app may not make hard links in its own folder.

A release is signed with the key that `app/android/key.local.properties` names (`storeFile`, `storePassword`, `keyAlias`,
`keyPassword`), or with the debug key when there is no such file.
