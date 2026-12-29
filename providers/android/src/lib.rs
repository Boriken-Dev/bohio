//! `bohio-android`: a phone reached over adb, as Bohío sources: its shell, and its screen with sound and clipboard.
//!
//! adb's own server on this machine is asked for the phone, and started when it does not run. The phone has to trust this
//! machine: it asks its owner once. The screen needs the server of the scrcpy project, one file that is put on the phone for as
//! long as it is shown; nothing is installed there.

mod adb;
mod input;
mod phones;
mod picture;
mod screen;
mod server;
mod shell;
mod sound;
mod stream;
mod video;

use std::sync::{Mutex, MutexGuard, PoisonError};

use bohio_api::discovery::{DiscoverySource, Search, SearchWanted, finds};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use bohio_api::model::{DesktopOpen, Ending, SourceInfo, TerminalOpen};
use bohio_api::{Asker, DesktopSession, DesktopSource, Interval, Terminal, TerminalSource, vocab};

use crate::adb::Phone;
use crate::screen::{Session, Settings};
use crate::server::Place;
use crate::shell::Shell;
use crate::video::Quality;

/// Where adb's server listens unless the settings say otherwise.
const ADB: &str = "127.0.0.1:5037";

/// `[source.<name>]` of a phone's shell. Every key is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct AdbShellConfig {
    /// The phone, as `adb devices` names it. Absent, the only one there is.
    #[schema(title = "Phone")]
    pub serial: Option<String>,
    /// The adb program that starts the server. Absent, it is looked for where Android's tools are put.
    #[schema(title = "adb program", advanced)]
    pub adb: Option<String>,
    /// Where adb's server listens. Default `127.0.0.1:5037`.
    #[map(default = ADB.to_owned())]
    #[schema(title = "adb's server", advanced)]
    pub adb_server: String,
    /// How long one request may take (`10s`, `500ms`; a bare number is seconds). Not zero. Default `15s`.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
}

/// `[source.<name>]` of a phone's screen. Every key is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct AndroidConfig {
    /// The phone, as `adb devices` names it. Absent, the only one there is.
    #[schema(title = "Phone")]
    pub serial: Option<String>,
    /// The adb program that starts the server. Absent, it is looked for where Android's tools are put.
    #[schema(title = "adb program", advanced)]
    pub adb: Option<String>,
    /// Where adb's server listens. Default `127.0.0.1:5037`.
    #[map(default = ADB.to_owned())]
    #[schema(title = "adb's server", advanced)]
    pub adb_server: String,
    /// How long one request may take (`10s`, `500ms`; a bare number is seconds). Not zero. Default `15s`.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
    /// The file `scrcpy-server` that comes with scrcpy, 4.0 or later. Absent, it is looked for beside adb and on the search
    /// path.
    #[schema(title = "scrcpy's server file")]
    pub server_file: Option<String>,
    /// The file's version. Absent, it is the one in the file's name, or the one the file itself says.
    #[schema(title = "Version of that file", advanced)]
    pub server_version: Option<String>,
    /// The longer side of the video, at most. Absent, as large as the screen.
    #[schema(title = "Longest side of the picture")]
    pub max_size: Option<u64>,
    /// Pictures of the video a second, at most.
    #[schema(title = "Pictures a second")]
    pub max_fps: Option<u64>,
    /// Bits of the video a second. Absent, 8 million.
    #[schema(title = "Bits a second", advanced)]
    pub bit_rate: Option<u64>,
    /// The phone does not go to sleep while it is shown and charges. Default false.
    #[map(default = false)]
    #[schema(title = "Keep the phone awake")]
    pub stay_awake: bool,
}

pub(crate) fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

fn not_configured() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_NULL, "no phone is configured")
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn phone(
    serial: Option<String>,
    adb: Option<String>,
    server: String,
    limit: Interval,
) -> Result<Phone, ProviderError> {
    if limit.get().is_zero() {
        return Err(refuse(
            "connect_timeout is a time above zero, such as 5s or 500ms",
        ));
    }
    let serial = serial.unwrap_or_default();
    if serial.contains(|letter: char| letter.is_control() || letter.is_whitespace()) {
        return Err(refuse("serial is one word, as `adb devices` prints it"));
    }
    if !server.contains(':') {
        return Err(refuse(
            "adb_server is an address and a port, such as 127.0.0.1:5037",
        ));
    }
    Ok(Phone {
        serial,
        adb: adb.filter(|adb| !adb.is_empty()),
        server,
        limit: limit.get(),
    })
}

/// A phone's shell. Each terminal is one of its own.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    id = "adb-shell",
    name = "Android shell",
    crate = ::bohio_api::guatiao,
    config = AdbShellConfig
)]
pub struct AdbShell {
    phone: Option<Phone>,
}

impl TryFrom<AdbShellConfig> for AdbShell {
    type Error = ProviderError;

    fn try_from(config: AdbShellConfig) -> Result<Self, Self::Error> {
        let phone = phone(
            config.serial,
            config.adb,
            config.adb_server,
            config.connect_timeout,
        )?;
        Ok(Self { phone: Some(phone) })
    }
}

impl TerminalSource for AdbShell {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::terminal as word;
        Ok(SourceInfo::new(
            "adb-shell",
            &[
                word::READ,
                word::WRITE,
                word::PROGRAMS,
                word::RESIZE,
                word::EXIT_STATUS,
            ],
            &[word::SIGNALS, word::BREAK, word::LINE],
        ))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let phone = self.phone.as_ref().ok_or_else(not_configured)?;
        Ok(Shell::open(phone, &request)?.into_object())
    }
}

/// A phone's screen.
#[derive(Default, Provider)]
#[provider(
    DesktopSource,
    id = "android",
    name = "Android",
    crate = ::bohio_api::guatiao,
    config = AndroidConfig
)]
pub struct Android {
    settings: Option<Settings>,
}

impl TryFrom<AndroidConfig> for Android {
    type Error = ProviderError;

    fn try_from(config: AndroidConfig) -> Result<Self, Self::Error> {
        let place = Place {
            file: config.server_file.filter(|file| !file.is_empty()),
            version: config.server_version.filter(|version| !version.is_empty()),
        };
        place.check()?;
        for (name, value) in [
            ("max_size", config.max_size),
            ("max_fps", config.max_fps),
            ("bit_rate", config.bit_rate),
        ] {
            // The server reads them as numbers of 32 bits with a sign.
            if value.is_some_and(|value| value == 0 || i32::try_from(value).is_err()) {
                return Err(refuse(&format!("{name} is a number above zero")));
            }
        }
        Ok(Self {
            settings: Some(Settings {
                phone: phone(
                    config.serial,
                    config.adb,
                    config.adb_server,
                    config.connect_timeout,
                )?,
                place,
                quality: Quality {
                    max_size: config.max_size,
                    max_fps: config.max_fps,
                    bit_rate: config.bit_rate,
                },
                stay_awake: config.stay_awake,
            }),
        })
    }
}

impl DesktopSource for Android {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::desktop as word;
        Ok(SourceInfo::new(
            "android",
            &[
                word::CAPTURE,
                word::INPUT,
                word::CLIPBOARD,
                word::NEWS,
                word::REFRESH,
                word::SOUND,
                word::VIDEO,
            ],
            &[
                word::RESIZE,
                word::POINTER_PICTURE,
                word::CLIPBOARD_FORMATS,
                word::LOCK_DETECTION,
                word::MULTI_DISPLAY,
            ],
        ))
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let settings = self.settings.as_ref().ok_or_else(not_configured)?;
        Ok(Session::open(settings, &DesktopOpen::default())?.into_object())
    }

    fn open_with(
        &self,
        request: DesktopOpen,
        _asker: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let settings = self.settings.as_ref().ok_or_else(not_configured)?;
        Ok(Session::open(settings, &request)?.into_object())
    }
}

/// `[source.<name>]` of the phones there are. Every key is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct AdbPhonesConfig {
    /// The adb program that starts the server. Absent, it is looked for where Android's tools are put.
    #[schema(title = "adb program", advanced)]
    pub adb: Option<String>,
    /// Where adb's server listens. Default `127.0.0.1:5037`.
    #[map(default = ADB.to_owned())]
    #[schema(title = "adb's server", advanced)]
    pub adb_server: String,
    /// How long one request may take (`10s`, `500ms`; a bare number is seconds). Not zero. Default `15s`.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
}

/// The phones adb knows on this machine.
#[derive(Default, Provider)]
#[provider(
    DiscoverySource,
    id = "adb-phones",
    name = "Android phones",
    crate = ::bohio_api::guatiao,
    config = AdbPhonesConfig
)]
pub struct AdbPhones {
    adb: Option<Phone>,
}

impl TryFrom<AdbPhonesConfig> for AdbPhones {
    type Error = ProviderError;

    fn try_from(config: AdbPhonesConfig) -> Result<Self, Self::Error> {
        let adb = phone(None, config.adb, config.adb_server, config.connect_timeout)?;
        Ok(Self { adb: Some(adb) })
    }
}

impl DiscoverySource for AdbPhones {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::discovery as word;
        Ok(SourceInfo::new("adb-phones", &[word::WATCH], &[word::ASKS]))
    }

    fn search(
        &self,
        wanted: SearchWanted,
        _asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Search>, ProviderError> {
        let adb = self.adb.clone().ok_or_else(not_configured)?;
        let (finder, search) = finds();
        std::thread::Builder::new()
            .name("phones".to_owned())
            .spawn(move || match phones::ask(&adb, wanted.watch) {
                Ok(stream) => phones::tell(&finder, stream, wanted.watch),
                // Starting adb's server takes a while, so what is wrong with it is told by the search.
                Err(why) => finder.end(Ending {
                    why: vocab::ending::LOST.to_owned(),
                    text: Some(why.to_string()),
                }),
            })
            .map_err(|why| bohio_api::unavailable(&why.to_string()))?;
        Ok(search)
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-android",
    version = env!("CARGO_PKG_VERSION"),
    providers = [AdbShell, Android, AdbPhones]
);
