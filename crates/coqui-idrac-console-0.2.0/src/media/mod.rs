//! Virtual media: a file here is a CD or a disk of the server's.
//!
//! The file stays here. The server reads it block by block, and [`msd::MappedMedia::serve`] answers for as long as it is to have
//! the media; an unanswered read is a broken disk to the server.
//!
//! A controller has **one** place for virtual media, and does not take it back by itself. [`VmediaSession::close`] gives it
//! back; without it the next one is refused with [`VmediaStatus::MaxSessionCnt`] until somebody ends the session with
//! [`Session::reclaim_oem_sessions`](crate::Session::reclaim_oem_sessions) or in the web pages.
//!
//! It has nothing in common with the console but the login. A message fills one of the WebSocket's, and is made of numbers of 32
//! bits with the lowest byte first.

pub mod msd;

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{self, Message};

use crate::error::{Error, Result};
use crate::socket::{self, Place};
use crate::tls::{self, TlsStream};
use crate::web::Session;

/// Every message opens with this many bytes: four `u32` words
/// (`msgType`, `imageType`, `msgLen`, `vmToken`).
pub(crate) const HEADER_WORDS: usize = 4;
/// [`HEADER_WORDS`] in bytes.
pub(crate) const HEADER_BYTES: usize = HEADER_WORDS * 4;

/// Server → client message types.
///
/// A bare module of constants rather than an enum: the firmware may add
/// types, and an unknown type must be *traced and skipped*, never an error.
/// An enum with a `TryFrom` would push every caller into handling a
/// conversion failure for a message it is going to ignore anyway.
pub(crate) mod server_msg {
    /// Media is mapped; send these blocks.
    pub const READ_REQUEST: u32 = 0x0001;
    /// The **host** ejected the media; the client confirms by unmapping.
    pub const EJECT: u32 = 0x0008;
    /// Ready to accept a mount. Words 4.. carry a refreshed key2 as ASCII.
    pub const CONNECTED: u32 = 0x0010;
    /// Success or error; the code is in **word 4**.
    pub const STATUS: u32 = 0x0100;
    /// Authenticate with key2.
    pub const AUTH_KEY2: u32 = 0x2000;
}

/// Client → server message types.
pub(crate) mod client_msg {
    /// Header for a block-read response, followed by the raw data.
    pub const READ_DATA: u32 = 0x0001;
    /// Unmap one device; `imageType` selects CD(1) or removable(2).
    pub const UNMAP: u32 = 0x0008;
    /// Inquiry response — declares the mapped media's geometry.
    pub const MAP: u32 = 0x0020;
    /// Reset the virtual USB device.
    pub const USB_RESET: u32 = 0x0200;
    /// Graceful session close. **Not optional** — see the module docs.
    pub const CLOSE: u32 = 0x0400;
    /// Authentication response.
    pub const AUTH_KEY2: u32 = 0x2000;
}

/// What kind of media word 1 declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum ImageType {
    /// No media.
    None = 0,
    /// CD/DVD — 2048-byte blocks, zeroed geometry. **The verified path.**
    CdDvd = 1,
    /// Removable disk — 512-byte blocks and *real* MBR-derived geometry.
    ///
    /// **Implemented but never exercised against hardware.** See
    /// [`msd::MediaGeometry::removable`].
    Removable = 2,
    /// USB.
    Usb = 3,
}

impl ImageType {
    /// The `u32` this type occupies in word 1.
    pub fn as_word(self) -> u32 {
        self as u32
    }

    /// Reads word 1 back. Returns `None` for a value the firmware invented,
    /// which callers trace and skip rather than treating as an error.
    ///
    /// An explicit `match`: a word off the wire may hold any value.
    pub fn from_word(word: u32) -> Option<Self> {
        match word {
            0 => Some(Self::None),
            1 => Some(Self::CdDvd),
            2 => Some(Self::Removable),
            3 => Some(Self::Usb),
            _ => None,
        }
    }

    /// The block size this media presents. 2048 for a CD/DVD, 512 for
    /// everything else.
    pub fn default_block_size(self) -> u32 {
        match self {
            Self::CdDvd => 2048,
            _ => 512,
        }
    }
}

/// A status code from a `0x0100 STATUS` message.
///
/// Only the codes that actually turn up are named; anything else arrives as
/// [`VmediaStatusCode::Unknown`] rather than being invented. Codes 2–37 in
/// Dell's own table are internal driver failures a client can only log.
///
/// The code is the **discriminant**, written once. `code()` is then a cast
/// and cannot drift from [`VmediaStatus::from_code`].
///
/// Why the unknown case is not a variant here: an enum with a
/// data-carrying `Other(u32)` cannot give its other variants explicit
/// discriminants at all, which is what forced this type to carry two
/// hand-written 23-arm tables — one mapping code→variant and one back. They
/// had no compiler-enforced link, so adding a code to one and not the other
/// compiled cleanly and produced a value that round-trips to a *different*
/// number. The unknown code now lives in [`VmediaStatusCode`], one level
/// out, so the named codes can be declared once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VmediaStatus {
    /// 0 — `MSD_SUCCESS`.
    Success = 0,
    /// 1 — `MSD_FAILED`.
    Failed = 1,
    /// 4 — the server will not present this `imageType`.
    UnsupportedImageType = 4,
    /// 12 — `DATA_READ_ERROR`.
    DataReadError = 12,
    /// 17 — `HEADER_DATA_RD_FAILED`. **In practice: the priming chunk was
    /// missing.** See [`msd::MappedMedia`].
    HeaderDataReadFailed = 17,
    /// 22 — `PRE_RD_HDR_IMAGE_TYPE_MISMATCH`. In practice: something that
    /// was not a `u32` header was sent where one was expected — e.g. the
    /// 20 TOC bytes, which must be declared and *not* transmitted.
    PreReadHeaderImageTypeMismatch = 22,
    /// 23 — `VirtualMedia.1.Enable` is `Disabled`.
    VmediaDisabled = 23,
    /// 24 / 25 — eject request failed / succeeded.
    EjectRequestFailed = 24,
    /// See [`VmediaStatus::EjectRequestFailed`].
    EjectRequestSuccess = 25,
    /// 26 / 27 — USB reset failed / succeeded.
    UsbResetFailed = 26,
    /// See [`VmediaStatus::UsbResetFailed`].
    UsbResetSuccess = 27,
    /// 38 — media is already mapped.
    VmediaMapped = 38,
    /// 39 — `LICENSE_ERR`.
    LicenseError = 39,
    /// 40 — `VirtualMedia.1.Attached` is `Detached`.
    VmediaModeDetached = 40,
    /// 41 — `MaxSessions` is zero.
    MaxSessionZero = 41,
    /// 42 — **a previous virtual-media session is still held.** With
    /// `MaxSessions` at 1 and no timeout, this does not clear on its own.
    MaxSessionCnt = 42,
    /// 70 — `PARTITION_MOUNTED` (Dell spells it `VEMDIA_`). **This is the
    /// success signal after a MAP**, not a warning.
    PartitionMounted = 70,
    /// 83 — `AIM_SESSION_KILLED`.
    AimSessionKilled = 83,
    /// 84 — `LICENSE_DISABLED`.
    LicenseDisabled = 84,
    /// 89 — **wrong token for this channel**, e.g. a console `VCSID2`.
    LoginDenied = 89,
    /// 96 — the legacy Java client is connected.
    JavaClientConnect = 96,
    /// 98 — the user lacks privilege bit `0x40` (Access Virtual Media).
    UserNotPrivileged = 98,
    /// 100 — `VirtualMedia.1.FloppyEmulation` is enabled.
    FloppyEmulationEnabled = 100,
}

/// A status word as it arrived: either a code this crate names, or one it
/// does not.
///
/// Codes 2–37 in Dell's own table are internal driver failures a client can
/// only log, and a firmware revision may add more — so an unrecognised code
/// is data to report, never an error to raise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmediaStatusCode {
    /// A code named in [`VmediaStatus`].
    Known(VmediaStatus),
    /// Anything else, kept as its raw code.
    Unknown(u32),
}

impl VmediaStatusCode {
    /// The numeric code, whether or not it is named.
    pub fn code(self) -> u32 {
        match self {
            Self::Known(status) => status.code(),
            Self::Unknown(code) => code,
        }
    }

    /// Whether this code means the session cannot continue.
    ///
    /// **An unknown code is fatal.** The four non-fatal codes are all
    /// named, so anything unrecognised is either a driver failure or a
    /// state this crate does not model — and continuing into a state it
    /// cannot reason about is how a client ends up holding the single
    /// virtual-media slot while making no progress.
    pub fn is_fatal(self) -> bool {
        match self {
            Self::Known(status) => status.is_fatal(),
            Self::Unknown(_) => true,
        }
    }

    /// Dell's own constant name, or `"UNKNOWN"` for a code this crate does
    /// not name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Known(status) => status.name(),
            Self::Unknown(_) => "UNKNOWN",
        }
    }

    /// The named status, if this code is one this crate knows.
    ///
    /// Lets a caller branch on a specific code without matching on the
    /// wrapper — this crate's own status-to-`Error` conversion uses it for
    /// exactly that.
    pub fn known(self) -> Option<VmediaStatus> {
        match self {
            Self::Known(status) => Some(status),
            Self::Unknown(_) => None,
        }
    }

    /// See [`VmediaStatus::advice`]. An unknown code reports itself, rather
    /// than flattening to "unknown failure" — the raw number is the only
    /// diagnostic an internal driver failure ever has.
    pub fn advice(self) -> String {
        match self {
            Self::Known(status) => status.advice(),
            Self::Unknown(code) => format!(
                "status {code}, which this crate does not name. Dell's codes 2-37 are \
                 internal driver failures a client can only log; see initVMediaStatus() \
                 in the vmedia client bundle for the full table"
            ),
        }
    }
}

impl std::fmt::Display for VmediaStatusCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Known(known) => known.fmt(f),
            Self::Unknown(code) => write!(f, "{code} (UNKNOWN)"),
        }
    }
}

impl From<VmediaStatus> for VmediaStatusCode {
    fn from(status: VmediaStatus) -> Self {
        Self::Known(status)
    }
}

impl VmediaStatus {
    /// Maps word 4 of a `0x0100 STATUS` message.
    ///
    /// The one place the code→variant direction is written, as an explicit
    /// `match`: a word off the wire may hold any value.
    pub fn from_code(code: u32) -> VmediaStatusCode {
        let known = match code {
            0 => Self::Success,
            1 => Self::Failed,
            4 => Self::UnsupportedImageType,
            12 => Self::DataReadError,
            17 => Self::HeaderDataReadFailed,
            22 => Self::PreReadHeaderImageTypeMismatch,
            23 => Self::VmediaDisabled,
            24 => Self::EjectRequestFailed,
            25 => Self::EjectRequestSuccess,
            26 => Self::UsbResetFailed,
            27 => Self::UsbResetSuccess,
            38 => Self::VmediaMapped,
            39 => Self::LicenseError,
            40 => Self::VmediaModeDetached,
            41 => Self::MaxSessionZero,
            42 => Self::MaxSessionCnt,
            70 => Self::PartitionMounted,
            83 => Self::AimSessionKilled,
            84 => Self::LicenseDisabled,
            89 => Self::LoginDenied,
            96 => Self::JavaClientConnect,
            98 => Self::UserNotPrivileged,
            100 => Self::FloppyEmulationEnabled,
            other => return VmediaStatusCode::Unknown(other),
        };
        VmediaStatusCode::Known(known)
    }

    /// The numeric code, for logging and for round-tripping. A cast: the
    /// discriminant *is* the code.
    pub fn code(self) -> u32 {
        self as u32
    }

    /// Dell's own constant name, for a log line. Its spelling is kept
    /// (`VEMDIA_PARTITION_MOUNTED`, `USER_NOT_PRIVILIGED`), so that a search
    /// for the name finds it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Success => "MSD_SUCCESS",
            Self::Failed => "MSD_FAILED",
            Self::UnsupportedImageType => "UNSUPPORTED_IMAGE_TYPE",
            Self::DataReadError => "DATA_READ_ERROR",
            Self::HeaderDataReadFailed => "HEADER_DATA_RD_FAILED",
            Self::PreReadHeaderImageTypeMismatch => "PRE_RD_HDR_IMAGE_TYPE_MISMATCH",
            Self::VmediaDisabled => "VMEDIA_DISABLED",
            Self::EjectRequestFailed => "VMEDIA_EJECT_REQUEST_FAILED",
            Self::EjectRequestSuccess => "VMEDIA_EJECT_REQUEST_SUCCESS",
            Self::UsbResetFailed => "VMEDIA_USB_RESET_FAILED",
            Self::UsbResetSuccess => "VMEDIA_USB_RESET_SUCCESS",
            Self::VmediaMapped => "VMEDIA_MAPPED",
            Self::LicenseError => "LICENSE_ERR",
            Self::VmediaModeDetached => "VMEDIA_MODE_DETACHED",
            Self::MaxSessionZero => "VMEDIA_MAX_SESSION_ZERO",
            Self::MaxSessionCnt => "VMEDIA_MAX_SESSION_CNT",
            Self::PartitionMounted => "VEMDIA_PARTITION_MOUNTED",
            Self::AimSessionKilled => "AIM_SESSION_KILLED",
            Self::LicenseDisabled => "LICENSE_DISABLED",
            Self::LoginDenied => "LOGIN_DENIED",
            Self::JavaClientConnect => "VMEDIA_JAVA_CLIENT_CONNECT",
            Self::UserNotPrivileged => "VMEDIA_USER_NOT_PRIVILIGED",
            Self::FloppyEmulationEnabled => "VMEDIA_FLOPPY_EMULATION_ENABLED",
        }
    }

    /// Whether this code means the session cannot continue.
    pub fn is_fatal(self) -> bool {
        !matches!(
            self,
            Self::Success
                | Self::PartitionMounted
                | Self::EjectRequestSuccess
                | Self::UsbResetSuccess
        )
    }

    /// A message that says what to *do*, for the codes where the number
    /// alone has already cost time.
    ///
    /// 42 and 89 are the two that matter. Both were debugged as bare
    /// numbers during the protocol work, and neither is guessable:
    ///
    /// - **42** looks like a transient "busy" and is not — it never clears.
    /// - **89** looks like bad credentials and is not — the login was fine
    ///   and the *wrong kind of token* was presented.
    pub fn advice(self) -> String {
        match self {
            Self::MaxSessionCnt => "a previous virtual-media session is still held \
                 (VirtualMedia.1.MaxSessions is 1 and sessions never time out); \
                 delete the SessionType: OEM entry under \
                 /redfish/v1/SessionService/Sessions/ before retrying -- retrying \
                 without clearing it will fail identically forever"
                .to_string(),
            Self::LoginDenied => "wrong token type: this looks like a console token. \
                 The virtual-media channel needs the VMSID/VMSID2 pair from \
                 /sysmgmt/2018/server/vmedia, not the VCSID/VCSID2 pair from \
                 /sysmgmt/2015/server/vconsole"
                .to_string(),
            Self::HeaderDataReadFailed => "the server did not get the priming chunk: \
                 immediately after MAP the client must send blocks \
                 0..min(32, totalNumBlocks)-1 unsolicited"
                .to_string(),
            Self::PreReadHeaderImageTypeMismatch => "a message that was not a uint32 \
                 header was sent where one was expected -- the 20 TOC bytes are \
                 declared in tocDataLen and must NOT be transmitted"
                .to_string(),
            Self::VmediaDisabled => "VirtualMedia.1.Enable is Disabled on this BMC".to_string(),
            Self::VmediaModeDetached => {
                "VirtualMedia.1.Attached is Detached; set it to AutoAttach".to_string()
            }
            Self::UserNotPrivileged => "this user lacks privilege bit 0x40 \
                 (Access Virtual Media)"
                .to_string(),
            other => format!("status {} ({})", other.code(), other.name()),
        }
    }
}

impl std::fmt::Display for VmediaStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.code(), self.name())
    }
}

/// Packs an ASCII token into `u32` words, **4 characters per word, least
/// significant byte first**.
///
/// ```text
/// word = c[0] | c[1]<<8 | c[2]<<16 | c[3]<<24
/// ```
///
/// This is the single most error-prone constant in the protocol. It is
/// little-endian *character* packing, not the big-endian byte order RFB
/// uses elsewhere in this crate, and a token packed the other way round
/// produces [`VmediaStatus::LoginDenied`] — indistinguishable from a wrong
/// token.
///
/// A short final group is NUL-padded to four characters. 24 digits
/// therefore occupy exactly 6 words.
pub(crate) fn pack_key(key: &str) -> Vec<u32> {
    key.as_bytes()
        .chunks(4)
        .map(|chunk| {
            let mut word = 0u32;
            for (i, &byte) in chunk.iter().enumerate() {
                word |= (byte as u32) << (8 * i);
            }
            word
        })
        .collect()
}

/// Serialises `u32` words into the little-endian bytes the wire wants.
pub(crate) fn pack_words(words: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(words.len() * 4);
    for &word in words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

/// Reads a frame back into `u32` words, discarding a trailing partial word.
///
/// A partial word is dropped rather than erroring: the payload half of a
/// read-data reply is raw block data of arbitrary length, and this is also
/// used to peek at whatever a frame turns out to be.
pub(crate) fn unpack_words(payload: &[u8]) -> Vec<u32> {
    payload
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// A parsed inbound message, as far as this layer cares.
///
/// Deliberately not exhaustive over the firmware's opcodes: an unrecognised
/// type is [`ServerMessage::Unknown`] and is *traced and skipped*, because
/// a firmware revision may add types and a client that errors on one it has
/// never seen is a client that breaks on upgrade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ServerMessage {
    /// `0x2000` — the server wants key2. Carries the `vmToken` to echo.
    AuthKey2 { vm_token: u32 },
    /// `0x0010` — connected and ready to accept a mount.
    Connected {
        vm_token: u32,
        /// The refreshed key2, which replaces `VMSID2` for a reconnect.
        /// ASCII, NUL-terminated in words 4...
        refreshed_key2: String,
    },
    /// `0x0001` — send these blocks.
    ReadRequest(ReadRequest),
    /// `0x0008` — the **host** ejected; confirm with a matching unmap.
    Eject { image_type: u32 },
    /// `0x0100` — a status code, named or not. An unrecognised code
    /// reaches the caller as [`VmediaStatusCode::Unknown`] rather than
    /// being flattened to a generic failure: codes 2–37 are internal
    /// driver failures whose raw number is the only diagnostic there is.
    Status(VmediaStatusCode),
    /// Anything else, kept whole so a caller can trace it.
    Unknown { msg_type: u32, words: Vec<u32> },
}

/// A `0x0001 READ_REQUEST`: the server asking for blocks.
///
/// Every field except `end_block`/`data_len` is **echoed back** in the
/// reply header — see [`msd::read_data_header`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReadRequest {
    /// Echoed into word 0 of the reply.
    pub msg_type: u32,
    /// Echoed into word 1.
    pub image_type: u32,
    /// Echoed into word 3. Note the reference client falls back to the
    /// session's own `vmToken` when the request carries zero.
    pub vm_token: u32,
    /// First block requested.
    pub start_block: u32,
    /// How many blocks.
    pub req_num_blocks: u32,
    /// Block size **from the request**, not from the media — the server is
    /// authoritative here.
    pub block_size: u32,
}

/// Parses one whole WebSocket frame as a virtual-media message.
///
/// **One message occupies exactly one frame.** There is no length-prefixed
/// stream to resynchronise, which is why this takes a `&[u8]` frame rather
/// than reading from a buffer.
pub(crate) fn parse_message(frame: &[u8]) -> Option<ServerMessage> {
    let words = unpack_words(frame);
    let msg_type = *words.first()?;

    Some(match msg_type {
        server_msg::AUTH_KEY2 => ServerMessage::AuthKey2 {
            vm_token: words.get(3).copied().unwrap_or(0),
        },
        server_msg::CONNECTED => ServerMessage::Connected {
            vm_token: words.get(3).copied().unwrap_or(0),
            refreshed_key2: ascii_until_nul(frame.get(HEADER_BYTES..).unwrap_or(&[])),
        },
        server_msg::READ_REQUEST => ServerMessage::ReadRequest(ReadRequest {
            msg_type,
            image_type: words.get(1).copied().unwrap_or(0),
            vm_token: words.get(3).copied().unwrap_or(0),
            start_block: words.get(4).copied().unwrap_or(0),
            req_num_blocks: words.get(5).copied().unwrap_or(0),
            // The reference client reads block size from word 6 and falls
            // back to the CD block size when the request is short. Word 6
            // is `endBlock` in the *reply* layout; in a request the server
            // puts the block size there.
            block_size: words.get(6).copied().unwrap_or(2048),
        }),
        server_msg::EJECT => ServerMessage::Eject {
            image_type: words.get(1).copied().unwrap_or(0),
        },
        server_msg::STATUS => {
            ServerMessage::Status(VmediaStatus::from_code(words.get(4).copied().unwrap_or(0)))
        }
        other => ServerMessage::Unknown {
            msg_type: other,
            words,
        },
    })
}

/// Reads a NUL-terminated ASCII run out of a byte slice.
///
/// Non-ASCII is replaced rather than erroring: this is a diagnostic field,
/// and a garbled refreshed key2 must not fail an otherwise healthy
/// handshake.
fn ascii_until_nul(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// A bare 4-word header: `[msgType, imageType, msgLen, vmToken]`.
pub(crate) fn header(msg_type: u32, image_type: u32, msg_len: u32, vm_token: u32) -> Vec<u32> {
    vec![msg_type, image_type, msg_len, vm_token]
}

/// The `0x2000` authentication response.
///
/// 12 words / 48 bytes: the 4-word header with `msgLen = 0x20`, then key2
/// packed into 6 words, then **two zero words**. That 32-byte field is why
/// `msgLen` is `0x20` — 24 digits do not fill it, and the padding is part
/// of the message, not an accident.
pub(crate) fn auth_response(vm_token: u32, key2: &str) -> Vec<u32> {
    let mut words = header(client_msg::AUTH_KEY2, 0, 0x20, vm_token);
    words.extend(pack_key(key2));
    // Pad the key field out to 8 words (32 bytes) regardless of the token's
    // length, rather than hardcoding "two zero words" for the 24-digit
    // case. Same bytes for a real token; correct if one is ever shorter.
    while words.len() < HEADER_WORDS + 8 {
        words.push(0);
    }
    words
}

/// How long to wait for the server's next message during the handshake.
///
/// Generous: the BMC is slow, and a timeout here is reported as a protocol
/// failure, so being wrong in this direction is expensive.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

/// An authenticated virtual-media session: the WebSocket plus the `0x2000`
/// handshake, up to `0x10 CONNECTED`.
///
/// Mapping media is [`VmediaSession::map`], which hands ownership to a
/// [`msd::MappedMedia`].
///
/// # Closing is not optional
///
/// `MaxSessions` is **1** and sessions do not time out. [`Self::close`]
/// sends `0x400` and drains; `Drop` warns when it did not run, but a
/// warning cannot recover the slot. A session leaked here blocks every
/// later connection with status 42 until someone deletes the OEM session by
/// hand.
pub struct VmediaSession<S> {
    ws: tokio_tungstenite::WebSocketStream<S>,
    vm_token: u32,
    refreshed_key2: String,
    closed: bool,
}

/// Leaks neither the token nor the refreshed key.
impl<S> std::fmt::Debug for VmediaSession<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VmediaSession")
            // The vmToken is a session handle, not a secret, but it is
            // machine-correlatable; a boolean is what a reader needs.
            .field("authenticated", &(self.vm_token != 0))
            .field(
                "refreshed_key2",
                &format_args!("<{} bytes>", self.refreshed_key2.len()),
            )
            .field("closed", &self.closed)
            .finish()
    }
}

impl VmediaSession<TlsStream> {
    /// Takes the virtual media of the server that `web` is logged in to.
    ///
    /// # Errors
    ///
    /// [`Error::SessionsExhausted`] where somebody else has them, [`Error::Http`] where the account may not.
    pub async fn open(web: &Session) -> Result<Self> {
        let tokens = web.mint_vmedia_tokens().await?;
        let tls = tls::config(web.trust())?;
        let stream = web
            .dialer()
            .connect(web.host(), tokens.kvmport, &tls)
            .await?;
        let place = Place {
            host: web.host(),
            port: tokens.kvmport,
            path: "/vnc/vmedia",
            parameter: "vmk",
            token: &tokens.vcsid,
            cookie: web.cookie(),
        };
        let opened = socket::upgrade(stream, place);
        let ws = tokio::time::timeout(HANDSHAKE_TIMEOUT, opened)
            .await
            .map_err(|_| Error::Protocol("the controller opened no WebSocket in time".into()))??;
        Self::begin(ws, &tokens.vcsid2).await
    }
}

impl<S> VmediaSession<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Says who is there, on a WebSocket that is open, and waits until the controller agrees.
    async fn begin(ws: WebSocketStream<S>, second_token: &str) -> Result<Self> {
        let mut session = Self {
            ws,
            vm_token: 0,
            refreshed_key2: String::new(),
            closed: false,
        };
        match session.handshake(second_token).await {
            Ok(()) => Ok(session),
            Err(why) => {
                // It may have been taken already, and there is only one.
                let _ = session.close().await;
                Err(why)
            }
        }
    }

    /// The `0x2000` exchange, through to `0x10 CONNECTED`.
    ///
    /// The server speaks first here, exactly as the console's `F7 B3` gate
    /// does. A timeout waiting for `0x2000` therefore says so in words: it
    /// is not a generic read failure, and calling it one has already cost
    /// time on the console side.
    async fn handshake(&mut self, key2: &str) -> Result<()> {
        loop {
            let frame = self
                .next_frame_timeout(
                    "the server never sent 0x2000 AUTH_KEY2 -- it speaks first on this \
                 channel, so silence here means the upgrade succeeded but the \
                 session was not accepted",
                )
                .await?;

            match parse_message(&frame) {
                Some(ServerMessage::AuthKey2 { vm_token }) => {
                    self.vm_token = vm_token;
                    let reply = auth_response(vm_token, key2);
                    self.send_words(&reply).await?;
                    tracing::debug!(
                        words = reply.len(),
                        "sent the 0x2000 authentication response"
                    );
                }
                Some(ServerMessage::Connected {
                    vm_token,
                    refreshed_key2,
                }) => {
                    self.vm_token = vm_token;
                    self.refreshed_key2 = refreshed_key2;
                    tracing::info!(
                        refreshed_key2_bytes = self.refreshed_key2.len(),
                        "virtual media CONNECTED"
                    );
                    return Ok(());
                }
                Some(ServerMessage::Status(status)) => {
                    return Err(status_error(status));
                }
                Some(other) => {
                    tracing::debug!(?other, "ignoring a message during the vmedia handshake");
                }
                None => {
                    tracing::debug!(bytes = frame.len(), "ignoring a short vmedia frame");
                }
            }
        }
    }

    /// The session token the server assigned. Echoed in every message from
    /// `CONNECTED` onward — **except** unmap, USB reset and close, where the
    /// reference client leaves it zero.
    pub fn vm_token(&self) -> u32 {
        self.vm_token
    }

    /// The refreshed key2 the server sent with `CONNECTED`. It replaces
    /// `VMSID2` for a reconnect on the same session.
    pub fn refreshed_key2(&self) -> &str {
        &self.refreshed_key2
    }

    /// Maps `source` as virtual media and primes the pipeline.
    ///
    /// Sends the `0x20` MAP message and then, **immediately and
    /// unsolicited**, the priming chunk — blocks `0..min(32, total)`. Both
    /// halves are mandatory: without the chunk the server answers status 17
    /// and closes. See [`msd::MappedMedia`] for the measured evidence.
    /// On failure the session is **handed back** in
    /// [`msd::MapFailed::session`] rather than dropped — MAP can fail with
    /// the socket still healthy (a rejected priming chunk answers status
    /// 17), and dropping it there holds the BMC's only virtual-media slot
    /// until someone deletes the OEM session by hand. Close it.
    pub async fn map<B: msd::BlockSource>(
        self,
        source: B,
        geometry: msd::MediaGeometry,
    ) -> std::result::Result<msd::MappedMedia<S, B>, Box<msd::MapFailed<S>>> {
        msd::MappedMedia::map(self, source, geometry).await
    }

    /// Sends one message, as one binary frame.
    pub(crate) async fn send_words(&mut self, words: &[u32]) -> Result<()> {
        self.send_bytes(pack_words(words)).await
    }

    /// Sends raw bytes as one binary frame — the payload half of a
    /// read-data reply.
    pub(crate) async fn send_bytes(&mut self, bytes: Vec<u8>) -> Result<()> {
        self.ws
            .send(Message::Binary(bytes.into()))
            .await
            .map_err(|e| {
                Error::Protocol(format!(
                    "writing to the virtual-media socket failed: {}",
                    redact_ws_error(&e)
                ))
            })
    }

    /// Reads the next **binary** frame, skipping control frames.
    ///
    /// Returns `Ok(None)` at a clean end of stream. Ping/pong are handled
    /// by the library; text frames are an error, for the same reason
    /// `coqui-vnc` treats them as one — a base64 dialect handed to a
    /// `u32`-word parser decodes as garbage geometry rather than failing.
    pub(crate) async fn next_frame(&mut self) -> Result<Option<Vec<u8>>> {
        while let Some(message) = self.ws.next().await {
            let message = message.map_err(|e| {
                Error::Protocol(format!(
                    "reading from the virtual-media socket failed: {}",
                    redact_ws_error(&e)
                ))
            })?;
            match message {
                Message::Binary(bytes) => return Ok(Some(bytes.to_vec())),
                Message::Close(_) => return Ok(None),
                Message::Text(_) => {
                    return Err(Error::Protocol(
                        "the virtual-media channel sent a TEXT frame; this protocol is \
                         binary only, and a base64 dialect would decode as garbage \
                         geometry rather than failing"
                            .to_string(),
                    ));
                }
                // Ping/Pong/Frame: the library answers pings itself.
                _ => continue,
            }
        }
        Ok(None)
    }

    /// [`Self::next_frame`] with a handshake timeout and a message that
    /// says what was being waited for.
    async fn next_frame_timeout(&mut self, waiting_for: &str) -> Result<Vec<u8>> {
        match tokio::time::timeout(HANDSHAKE_TIMEOUT, self.next_frame()).await {
            Ok(Ok(Some(frame))) => Ok(frame),
            Ok(Ok(None)) => Err(Error::Protocol(format!(
                "the virtual-media socket closed while waiting: {waiting_for}"
            ))),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Protocol(format!(
                "timed out after {}s: {waiting_for}",
                HANDSHAKE_TIMEOUT.as_secs()
            ))),
        }
    }

    /// Resets the virtual USB device (`0x200`).
    ///
    /// **Implemented from the specification and never exercised against
    /// hardware.** The expected answer is status 27
    /// (`VMEDIA_USB_RESET_SUCCESS`), but that has not been observed.
    pub async fn usb_reset(&mut self) -> Result<()> {
        // vmToken is left zero here, matching the reference client.
        self.send_words(&header(client_msg::USB_RESET, 0, 0, 0))
            .await?;
        tracing::info!("sent 0x0200 USB_RESET (implemented, never verified live)");
        Ok(())
    }

    /// Unmaps one device (`0x8`).
    ///
    /// `vmToken` is left **zero**, matching the reference client — this is
    /// one of the three messages that does not echo it.
    pub async fn unmap(&mut self, image_type: ImageType) -> Result<()> {
        self.send_words(&header(client_msg::UNMAP, image_type.as_word(), 0, 0))
            .await?;
        tracing::info!(image_type = ?image_type, "sent 0x0008 UNMAP");
        Ok(())
    }

    /// Closes the session gracefully: `0x400`, then **drain**.
    ///
    /// # The drain is the point
    ///
    /// Sending is not enough. As on the console channel, the write can sit
    /// unflushed or unread while the socket is torn down, and the server
    /// then never sees the close — leaving the one virtual-media slot held
    /// forever, since `TimeoutEnable` is off. So this flushes, waits for
    /// the server's own reaction, and only then drops the socket.
    ///
    /// Takes `self` so a closed session cannot be used again.
    pub async fn close(mut self) -> Result<()> {
        self.closed = true;
        self.send_words(&header(client_msg::CLOSE, 0, 0, 0)).await?;
        tracing::info!("sent 0x0400 graceful close");

        // Drain briefly: give the server time to act on the close and
        // surface anything it says while doing so. A timeout here is
        // expected and is not a failure -- the server usually just closes.
        let drain = Duration::from_millis(1500);
        let _ = tokio::time::timeout(drain, async {
            while let Ok(Some(frame)) = self.next_frame().await {
                if let Some(ServerMessage::Status(status)) = parse_message(&frame) {
                    tracing::debug!(%status, "status during close");
                }
            }
        })
        .await;

        // A WebSocket Close frame on top of the protocol-level close, so
        // the TCP teardown is orderly rather than a reset.
        let _ = self.ws.close(None).await;
        Ok(())
    }
}

impl<S> Drop for VmediaSession<S> {
    /// Warns when a session was dropped without [`VmediaSession::close`].
    ///
    /// It cannot *fix* anything — a `Drop` cannot await the close — and
    /// saying so is the point: the slot is already leaked by the time this
    /// runs, and with `MaxSessions` at 1 the next connection anywhere on
    /// this BMC will fail with status 42 until the OEM session is deleted
    /// by hand.
    fn drop(&mut self) {
        if !self.closed {
            tracing::warn!(
                "a virtual-media session was dropped without close(): the BMC's ONE \
                 virtual-media slot is now held and does not time out. The next \
                 connection will fail with status 42 until the SessionType: OEM entry \
                 under /redfish/v1/SessionService/Sessions/ is deleted by hand"
            );
        }
    }
}

/// Turns a fatal status into an error carrying its actionable advice.
///
/// Takes the code *as received*, so an unrecognised one keeps its raw
/// number in the message. Flattening it to "unknown failure" would discard
/// the only diagnostic an internal driver failure (codes 2–37) ever has.
pub(crate) fn status_error(status: VmediaStatusCode) -> Error {
    let known = match status {
        VmediaStatusCode::Known(known) => known,
        VmediaStatusCode::Unknown(code) => {
            return Error::Protocol(format!(
                "virtual media status {code}: not a code this crate names. Dell's codes 2-37 \
                 are internal driver failures a client can only report; check the firmware \
                 bundle's initVMediaStatus() for this number"
            ));
        }
    };
    match known {
        // The single-slot exhaustion case has its own variant, because the
        // remedy is "clear the leaked session", not "retry".
        VmediaStatus::MaxSessionCnt | VmediaStatus::MaxSessionZero => {
            Error::SessionsExhausted(format!("virtual media status {known}: {}", known.advice()))
        }
        VmediaStatus::LoginDenied => Error::Auth(format!("status {known}: {}", known.advice())),
        other => Error::Protocol(format!("virtual media status {other}: {}", other.advice())),
    }
}

/// Renders a tungstenite error without any URI it may carry.
///
/// `tungstenite::Error`'s `Display` can include the request URI, which for
/// this channel contains **the token and the host address**. Neither may
/// reach a log line.
fn redact_ws_error(e: &tungstenite::Error) -> String {
    match e {
        tungstenite::Error::ConnectionClosed => "the connection was closed".to_string(),
        tungstenite::Error::AlreadyClosed => "the connection was already closed".to_string(),
        // The kind ALONE is not enough, and that cost a live debugging
        // session: a TLS alert arrives here as `ErrorKind::Other`, so
        // `io.kind()` rendered "I/O: other error" for what was actually
        // `received fatal alert: BadRecordMac`. The message is the only
        // thing that names the real fault. An `io::Error` from a TLS
        // stream carries an alert description, not a URI or a credential,
        // so including it does not weaken the redaction this function
        // exists for.
        tungstenite::Error::Io(io) => format!("I/O: {} ({io})", io.kind()),
        tungstenite::Error::Tls(_) => "TLS error".to_string(),
        tungstenite::Error::Capacity(_) => "message too large".to_string(),
        tungstenite::Error::Protocol(p) => format!("WebSocket protocol error: {p}"),
        tungstenite::Error::Utf8(_) => "invalid UTF-8 in a text frame".to_string(),
        // `Http`/`HttpFormat` carry the response, which can echo the
        // request line. Report the status only.
        tungstenite::Error::Http(response) => {
            format!(
                "the server refused the upgrade with HTTP {}",
                response.status()
            )
        }
        _ => "the WebSocket layer reported an error".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vmedia token from `docs/vmedia.md`'s captured `Location`. It is
    /// one-shot and long dead.
    const VMSID2: &str = "167195054186094045087181";

    /// The load-bearing packing test: 4 ASCII characters per word, **least
    /// significant byte first**.
    ///
    /// Hand-computed from the documented formula
    /// `word = c[0] | c[1]<<8 | c[2]<<16 | c[3]<<24`, not from this
    /// implementation — a test that runs the code under test to produce its
    /// own expectation proves only self-consistency, and a
    /// wrong-but-consistent packing agrees with itself while the firmware
    /// answers status 89.
    #[test]
    fn the_key_packs_four_ascii_chars_per_word_least_significant_byte_first() {
        // "1671" -> '1'=0x31 '6'=0x36 '7'=0x37 '1'=0x31
        //        -> 0x31 | 0x36<<8 | 0x37<<16 | 0x31<<24 = 0x31373631
        let words = pack_key(VMSID2);
        assert_eq!(words.len(), 6, "24 digits occupy exactly 6 words");
        assert_eq!(words[0], 0x3137_3631, "0x{:08X}", words[0]);

        // Every word, computed by hand from the ASCII digits:
        //   1671 9505 4186 0940 4508 7181
        assert_eq!(
            words,
            vec![
                0x3137_3631, // "1671"
                0x3530_3539, // "9505"
                0x3638_3134, // "4186"
                0x3034_3930, // "0940"
                0x3830_3534, // "4508"
                0x3138_3137, // "7181"
            ]
        );
    }

    /// The byte order is the thing. A big-endian packing of the same digits
    /// is a *different* 32-bit value, and the server answers 89 to it —
    /// indistinguishable from a wrong token. Pin the direction explicitly.
    #[test]
    fn the_key_packing_is_little_endian_not_big_endian() {
        let word = pack_key("1671")[0];
        assert_eq!(word, 0x3137_3631, "little-endian: c[0] is the LOW byte");
        assert_ne!(word, 0x3136_3731, "this is the big-endian packing");
    }

    /// A short final group is NUL-padded rather than producing a short
    /// word — the high bytes stay zero.
    #[test]
    fn a_short_final_group_is_nul_padded_into_the_high_bytes() {
        // "12" -> 0x31 | 0x32<<8, high two bytes zero.
        assert_eq!(pack_key("12"), vec![0x0000_3231]);
        assert_eq!(pack_key("123"), vec![0x0033_3231]);
        assert_eq!(pack_key(""), Vec::<u32>::new());
    }

    /// The `0x2000` response is 12 words / 48 bytes: header, 6 key words,
    /// **two zero words**. `msgLen` is `0x20` because the key field is 32
    /// bytes, not 24 — the padding is part of the message.
    #[test]
    fn the_auth_response_is_forty_eight_bytes_with_a_thirty_two_byte_key_field() {
        let words = auth_response(0xDEAD_BEEF, VMSID2);
        assert_eq!(words.len(), 12, "4 header + 8 key words");
        assert_eq!(pack_words(&words).len(), 48);

        assert_eq!(words[0], client_msg::AUTH_KEY2);
        assert_eq!(words[1], 0, "imageType is 0 during authentication");
        assert_eq!(words[2], 0x20, "msgLen is the 32-byte key field");
        assert_eq!(words[3], 0xDEAD_BEEF, "the vmToken is echoed");

        assert_eq!(&words[4..10], &pack_key(VMSID2)[..]);
        assert_eq!(&words[10..], &[0, 0], "two trailing zero words");
    }

    /// Words go on the wire little-endian, like the key packing and unlike
    /// RFB's big-endian integers elsewhere in this crate.
    #[test]
    fn words_serialise_little_endian() {
        assert_eq!(
            pack_words(&[0x2000, 0, 0x20, 0]),
            vec![0x00, 0x20, 0, 0, 0, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            unpack_words(&pack_words(&[1, 2, 0xFFFF_FFFF])),
            vec![1, 2, 0xFFFF_FFFF]
        );
    }

    /// A trailing partial word is dropped rather than erroring — block
    /// payload is arbitrary-length raw data.
    #[test]
    fn unpacking_drops_a_trailing_partial_word() {
        assert_eq!(unpack_words(&[1, 0, 0, 0, 9, 9]), vec![1]);
        assert_eq!(unpack_words(&[9]), Vec::<u32>::new());
    }

    /// The documented first server message: `[0x2000, 0, 0, 0]`, 16 bytes,
    /// `vmToken` still zero.
    #[test]
    fn the_servers_opening_auth_request_parses() {
        let frame = pack_words(&[0x2000, 0, 0, 0]);
        assert_eq!(frame.len(), 16);
        assert_eq!(
            parse_message(&frame),
            Some(ServerMessage::AuthKey2 { vm_token: 0 })
        );
    }

    /// `CONNECTED` carries the `vmToken` in word 3 and a refreshed key2 as
    /// NUL-terminated ASCII from byte 16.
    #[test]
    fn connected_yields_the_token_and_the_refreshed_key() {
        let mut frame = pack_words(&[0x10, 0, 0x20, 0x1234_5678]);
        frame.extend_from_slice(VMSID2.as_bytes());
        frame.extend_from_slice(&[0u8; 8]); // NUL padding to 32 bytes
        assert_eq!(frame.len(), 48);

        assert_eq!(
            parse_message(&frame),
            Some(ServerMessage::Connected {
                vm_token: 0x1234_5678,
                refreshed_key2: VMSID2.to_string(),
            })
        );
    }

    /// A `READ_REQUEST` takes its block size from **word 6**, which is
    /// where the server puts it in a request (word 6 is `endBlock` in the
    /// client's *reply* layout — the two are not the same field).
    #[test]
    fn a_read_request_reads_block_size_from_word_six() {
        let frame = pack_words(&[0x1, 1, 28, 0xABCD, 64, 2, 2048]);
        assert_eq!(
            parse_message(&frame),
            Some(ServerMessage::ReadRequest(ReadRequest {
                msg_type: 1,
                image_type: 1,
                vm_token: 0xABCD,
                start_block: 64,
                req_num_blocks: 2,
                block_size: 2048,
            }))
        );
    }

    /// Status codes come from **word 4**, not word 2 or 3.
    #[test]
    fn a_status_message_carries_its_code_in_word_four() {
        let frame = pack_words(&[0x100, 0, 0, 0, 70]);
        assert_eq!(
            parse_message(&frame),
            Some(ServerMessage::Status(VmediaStatusCode::Known(
                VmediaStatus::PartitionMounted
            )))
        );
    }

    /// A status code this crate does not name survives as its raw number
    /// rather than being flattened or rejected. Dell's codes 2–37 are
    /// internal driver failures whose number is the only diagnostic there
    /// is, and a firmware revision may add more.
    #[test]
    fn an_unnamed_status_code_keeps_its_number_and_is_treated_as_fatal() {
        let frame = pack_words(&[0x100, 0, 0, 0, 7]);
        let Some(ServerMessage::Status(code)) = parse_message(&frame) else {
            panic!("expected a status message");
        };
        assert_eq!(code, VmediaStatusCode::Unknown(7));
        assert_eq!(code.code(), 7);
        assert_eq!(code.name(), "UNKNOWN");
        assert_eq!(code.known(), None);
        // Unknown is fatal: every non-fatal code is named, so an
        // unrecognised one is error space. Serving on through a state the
        // client cannot reason about is how the single slot gets held while
        // making no progress.
        assert!(code.is_fatal());
        assert!(code.advice().contains('7'), "{}", code.advice());
        assert!(matches!(status_error(code), Error::Protocol(_)));
    }

    /// An unknown opcode is preserved, not rejected — a firmware revision
    /// may add types, and a client that errors on an unseen one breaks on
    /// upgrade.
    #[test]
    fn an_unknown_message_type_is_kept_rather_than_erroring() {
        let frame = pack_words(&[0x7777, 1, 2, 3]);
        assert_eq!(
            parse_message(&frame),
            Some(ServerMessage::Unknown {
                msg_type: 0x7777,
                words: vec![0x7777, 1, 2, 3],
            })
        );
        // An empty frame yields nothing at all rather than a bogus type 0.
        assert_eq!(parse_message(&[]), None);
    }

    /// The four bare 4-word headers, byte for byte from `docs/vmedia.md`.
    /// **`vmToken` is zero in all of them**, which is the exception worth
    /// pinning: from `CONNECTED` onward every *other* message echoes it.
    #[test]
    fn unmap_reset_and_close_are_bare_headers_with_a_zero_token() {
        assert_eq!(header(client_msg::UNMAP, 1, 0, 0), vec![0x0008, 1, 0, 0]);
        assert_eq!(header(client_msg::UNMAP, 2, 0, 0), vec![0x0008, 2, 0, 0]);
        assert_eq!(
            header(client_msg::USB_RESET, 0, 0, 0),
            vec![0x0200, 0, 0, 0]
        );
        assert_eq!(header(client_msg::CLOSE, 0, 0, 0), vec![0x0400, 0, 0, 0]);
        // Each is exactly 16 bytes on the wire.
        for words in [
            header(client_msg::UNMAP, 1, 0, 0),
            header(client_msg::CLOSE, 0, 0, 0),
        ] {
            assert_eq!(pack_words(&words).len(), HEADER_BYTES);
        }
    }

    /// 42 and 89 must have distinct, actionable messages: both have already
    /// cost time as bare numbers, and neither is guessable from the code.
    #[test]
    fn the_two_expensive_status_codes_carry_actionable_advice() {
        let held = VmediaStatus::from_code(42);
        assert_eq!(held, VmediaStatusCode::Known(VmediaStatus::MaxSessionCnt));
        let advice = held.advice();
        assert!(
            advice.contains("/redfish/v1/SessionService/Sessions/"),
            "{advice}"
        );
        assert!(advice.contains("still held"), "{advice}");

        let denied = VmediaStatus::from_code(89);
        assert_eq!(denied, VmediaStatusCode::Known(VmediaStatus::LoginDenied));
        let advice = denied.advice();
        assert!(advice.contains("console token"), "{advice}");
        assert!(advice.contains("VMSID"), "{advice}");

        // And they are not the same message.
        assert_ne!(held.advice(), denied.advice());
    }

    /// 42 maps to the crate's `SessionsExhausted` variant, not a generic
    /// protocol error: the remedy is clearing the leaked session, and a
    /// caller has to be able to branch on that.
    #[test]
    fn a_held_session_is_a_sessions_exhausted_error_not_a_protocol_one() {
        assert!(matches!(
            status_error(VmediaStatus::MaxSessionCnt.into()),
            Error::SessionsExhausted(_)
        ));
        assert!(matches!(
            status_error(VmediaStatus::MaxSessionZero.into()),
            Error::SessionsExhausted(_)
        ));
        assert!(matches!(
            status_error(VmediaStatus::LoginDenied.into()),
            Error::Auth(_)
        ));
        assert!(matches!(
            status_error(VmediaStatus::VmediaDisabled.into()),
            Error::Protocol(_)
        ));
    }

    /// 70 `PARTITION_MOUNTED` is the *success* signal after a MAP, so it
    /// must not be fatal. Getting this backwards would abort every
    /// successful mount.
    #[test]
    fn partition_mounted_is_success_not_a_failure() {
        assert!(!VmediaStatus::PartitionMounted.is_fatal());
        assert!(!VmediaStatus::Success.is_fatal());
        assert!(VmediaStatus::MaxSessionCnt.is_fatal());
        assert!(VmediaStatus::HeaderDataReadFailed.is_fatal());
    }

    #[test]
    fn dells_misspellings_are_preserved_so_the_names_stay_greppable() {
        assert_eq!(
            VmediaStatus::PartitionMounted.name(),
            "VEMDIA_PARTITION_MOUNTED"
        );
        assert_eq!(
            VmediaStatus::UserNotPrivileged.name(),
            "VMEDIA_USER_NOT_PRIVILIGED"
        );
    }

    /// Every named status round-trips through its code.
    #[test]
    fn every_named_status_round_trips_through_its_code() {
        const NAMED: [u32; 23] = [
            0, 1, 4, 12, 17, 22, 23, 24, 25, 26, 27, 38, 39, 40, 41, 42, 70, 83, 84, 89, 96, 98,
            100,
        ];
        for code in NAMED {
            let parsed = VmediaStatus::from_code(code);
            assert_eq!(parsed.code(), code, "code {code}");
            assert!(parsed.known().is_some(), "code {code} should be named");
        }
        // And a code outside the table round-trips too, as Unknown.
        for code in [7, 37, 12345] {
            let parsed = VmediaStatus::from_code(code);
            assert_eq!(parsed.code(), code, "code {code}");
            assert_eq!(parsed.known(), None, "code {code} should not be named");
        }
    }

    #[test]
    fn image_types_map_both_ways_without_a_transmute() {
        assert_eq!(ImageType::from_word(1), Some(ImageType::CdDvd));
        assert_eq!(ImageType::from_word(2), Some(ImageType::Removable));
        assert_eq!(
            ImageType::from_word(99),
            None,
            "an invented value is not a type"
        );
        assert_eq!(ImageType::CdDvd.as_word(), 1);
        assert_eq!(ImageType::CdDvd.default_block_size(), 2048);
        assert_eq!(ImageType::Removable.default_block_size(), 512);
    }
}
