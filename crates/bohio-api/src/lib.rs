// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The provider kinds of Bohío.
//!
//! A node reaches a system through a **source**: a configured instance of a **provider**. A provider serves a
//! **capability**, and each capability is one `guatiao` kind: [`TerminalSource`] (a console), [`DesktopSource`]
//! (a screen with input), [`PowerSource`] and [`MediaSource`] (virtual media), [`ExecSource`] (programs),
//! [`FilesSource`] (a directory tree) and [`DiscoverySource`] (what can be reached). The host (`bohio`) and every provider compile against this crate and nothing
//! else of Bohío's; it re-exports [`guatiao`], and a provider names guatiao only through it, so the two sides cannot
//! drift to different versions.
//!
//! `native`, the node's own pseudo-terminal and screen, is a provider of these kinds like any other.
//!
//! What a provider needs to know while it opens something (a password, whether to trust a machine) it asks of the
//! [`Asker`] the host gives it ([`ask`]).
//!
//! Every optional method has a default body that answers `unsupported`, and a kind grows only by appending
//! methods with a default body after the existing ones. [`contract`] holds the suite every provider of a kind
//! passes, and `bohio-api.kinds.json` describes the kinds for a provider written in another language.

#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub use guatiao;

pub mod ask;
pub mod clipboard;
pub mod contract;
pub mod desktop;
pub mod discovery;
pub mod exec;
pub mod files;
pub mod interval;
pub mod media;
pub mod model;
pub mod pixels;
pub mod power;
#[cfg(feature = "shared-password")]
pub mod sign_in;
pub mod sound;
pub mod terminal;
#[cfg(feature = "testing")]
#[cfg_attr(docsrs, doc(cfg(feature = "testing")))]
pub mod testing;
pub mod video;
pub mod vocab;
mod waiting;

pub use ask::{Asked, Asker, Identity, Question};
pub use clipboard::{ClipboardContents, ClipboardFormat, ClipboardFormats, ClipboardItem};
pub use desktop::{DesktopSession, DesktopSource};
pub use discovery::{DiscoverySource, Found, Reachable, Search, SearchNews, SearchWanted};
pub use exec::{ExecSource, Process};
pub use files::{DirReader, Directory, File, FilesSource};
pub use interval::Interval;
pub use media::{BlockReader, MediaSource};
pub use model::{
    ChangedArea, Delivery, DesktopNews, DesktopOpen, DirEntryModel, DisplayModel, Ending, EnvVar,
    ExecStart, FileStat, FrameHeader, InputModel, KeyLocks, LineModel, MediaSlot, Notice,
    OpenModel, PointerModel, PowerState, ProgramSpec, RectModel, SourceInfo, StateModel,
    TerminalExit, TerminalOpen, TimeModel, VfsStat,
};
pub use power::PowerSource;
pub use sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession, SoundWanted};
pub use terminal::{Terminal, TerminalSource};
pub use video::{VideoFormat, VideoPacket, VideoSeen, VideoSession, VideoWanted};
pub use waiting::wait_for;

use guatiao::Status;
use guatiao::library::ProviderError;

/// A refusal because the source cannot be used now (a device that is gone, a service that does not answer): status
/// `GONE`, which the
/// host reports it as `unavailable`, with this text.
#[must_use]
pub fn unavailable(why: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_GONE, why)
}

/// The host and port of a provider's `connect_to` setting: `HOST:PORT`, an IPv6 address in brackets. It is where
/// to dial in place of the machine's own `host` and `port`, which stay what it is called and proven by.
pub fn connect_to(text: &str) -> Result<(String, u16), ProviderError> {
    let read = text.rsplit_once(':').and_then(|(host, port)| {
        let host = match host.strip_prefix('[') {
            Some(bracketed) => bracketed.strip_suffix(']')?,
            None if host.contains(':') => return None,
            None => host,
        };
        let port = port.parse::<u16>().ok().filter(|port| *port != 0)?;
        (!host.is_empty()).then(|| (host.to_owned(), port))
    });
    read.ok_or_else(|| {
        let why = format!("`connect_to` is HOST:PORT, not `{text}`");
        ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, &why)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn connect_to_is_a_host_and_a_port() {
        let read = |text| super::connect_to(text).ok();
        assert_eq!(read("127.0.0.1:5900"), Some(("127.0.0.1".to_owned(), 5900)));
        assert_eq!(read("[::1]:22"), Some(("::1".to_owned(), 22)));
        for text in ["", "host", "host:", ":22", "host:0", "::1:22", "[::1:22"] {
            assert_eq!(read(text), None, "{text}");
        }
    }
}
