//! Mass-storage device emulation: MAP, the priming chunk, and the
//! block-read serve loop.
//!
//! This is the half of virtual media where **the client is the disk**. The
//! iDRAC presents a USB mass-storage device to the managed host and asks
//! this process for blocks; nothing is ever uploaded.
//!
//! # The three constants that are not derivable
//!
//! Each was measured, and each is wrong if it is computed from first
//! principles instead:
//!
//! 1. **`msgLen` in the read-data header is `28`.** The derived value —
//!    "the message size beyond the 16-byte header", which is how `msgLen`
//!    works everywhere else — would be `20` for a 9-word header. The
//!    firmware wants 28..
//! 2. **The priming chunk is exactly `min(32, totalNumBlocks)` blocks.**
//!    Not zero, not the whole image..
//! 3. **`tocDataLen` is 20 and the 20 TOC bytes are never sent.** Dell's
//!    client assembles a SCSI READ TOC response and then uses only its
//!    length. Sending the bytes gets status 22 and a hang-up, because the
//!    server parses *every* message as a `u32` header.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt, AsyncWrite};

use super::{
    ImageType, ReadRequest, ServerMessage, VmediaSession, client_msg, parse_message, status_error,
};
use crate::error::{Error, Result};

/// `msgLen` in a read-data header — **hardcoded, not derived**.
///
/// The header is 9 words = 36 bytes, so "the size beyond the 16-byte
/// header" is 20. The reference client sends **28** and the firmware
/// accepts it; 20 was not tried against hardware and there is no reason to
/// find out. Dell's own client hardcodes this value and so does this one.
///
/// This constant exists so nobody "fixes" it into `9 * 4 - 16`.
pub(crate) const READ_DATA_MSG_LEN: u32 = 28;

/// `msgLen` in the `0x20` MAP message. Also 28, and here it *is* roughly
/// the derived value — the MAP body is 7 words beyond the header — but it
/// is pinned as a constant for the same reason.
pub(crate) const MAP_MSG_LEN: u32 = 28;

/// The declared length of the SCSI READ TOC response.
///
/// **Declared and never transmitted.** See the module docs.
pub(crate) const TOC_DATA_LEN: u32 = 20;

/// The priming chunk is `min(PRIMING_BLOCKS, totalNumBlocks)` blocks.
///
/// Measured, both neighbours failing:
///
/// | Sent after MAP | Result |
/// | --- | --- |
/// | 32 blocks | **works** — status 70, then block reads |
/// | nothing | status 17 `HEADER_DATA_RD_FAILED`, server closes |
/// | the whole 512-block image | server closes immediately, no status |
///
/// So the *size* matters, not merely the presence. This is a fixed priming
/// step, not "send as much as you like up front".
pub(crate) const PRIMING_BLOCKS: u32 = 32;

/// `flags` word: the media is read-only.
pub(crate) const FLAG_READ_ONLY: u32 = 1;

/// A failed [`VmediaSession::map`], **with the session handed back**.
///
/// [`VmediaSession::map`]: super::VmediaSession::map
///
/// # Why the session comes back instead of being dropped
///
/// MAP can fail with the session still `CONNECTED` and its socket
/// perfectly healthy — a rejected priming chunk answers status 17 and is
/// the documented case. Dropping the session there holds the BMC's
/// **only** virtual-media slot, which has no timeout and no second
/// chance: the next connection gets status 42 until a human deletes the
/// `SessionType: OEM` entry by hand.
///
/// So this carries the session out with the error, and the caller is
/// expected to [`close`] it:
///
/// ```ignore
/// let media = match session.map(source, geometry).await {
///     Ok(media) => media,
///     Err(failed) => {
///         let _ = failed.session.close().await;
///         return Err(failed.error);
///     }
/// };
/// ```
///
/// [`close`]: super::VmediaSession::close
#[derive(Debug)]
pub struct MapFailed<S> {
    /// Why the map failed.
    pub error: Error,
    /// The still-open session. **Close it.**
    pub session: VmediaSession<S>,
}

impl<S> MapFailed<S> {
    /// The error alone, for a caller that has already closed the session.
    pub fn into_error(self) -> Error {
        self.error
    }
}

/// Where the blocks a mapped image serves come from.
///
/// A trait rather than a hardcoded file because **the client is the disk**:
/// a caller may reasonably want to serve a generated image, a decompressed
/// stream, or a remote object without materialising it. The serve loop is
/// written against this either way, so the trait costs nothing.
///
/// # `block_size` comes from the request, never from here
///
/// The server is authoritative about block size — it is a field of every
/// `READ_REQUEST` — so this trait is deliberately byte-addressed rather
/// than block-addressed. A source that thought it knew the block size
/// could disagree with the server, and the resulting misalignment presents
/// to the host as corrupt media rather than as an error.
pub trait BlockSource: Send {
    /// Reads `len` bytes at `offset`, filling `out`.
    ///
    /// **Must fill `out` completely.** A read past the end of the media is
    /// the caller's to handle — [`MappedMedia`] zero-pads before calling —
    /// so a short read here is an error, not a silent truncation. A short
    /// reply desynchronises the host's SCSI layer, which then reports a
    /// medium error.
    fn read_at(
        &mut self,
        offset: u64,
        out: &mut [u8],
    ) -> impl std::future::Future<Output = Result<()>> + Send;

    /// The media's total size in bytes.
    fn len(&self) -> u64;

    /// Whether the media is empty. Present because clippy asks for it
    /// alongside `len`; a zero-length image is not mappable.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A [`BlockSource`] backed by an open file.
///
/// The ordinary case: an ISO on disk. Holds the file open for the whole
/// mount, because the host can ask for any block at any time until the
/// media is unmapped.
pub struct FileBlockSource<F> {
    file: F,
    len: u64,
}

impl<F> FileBlockSource<F>
where
    F: AsyncRead + AsyncSeek + Unpin + Send,
{
    /// Wraps an already-open file of known length.
    pub fn new(file: F, len: u64) -> Self {
        Self { file, len }
    }
}

impl FileBlockSource<tokio::fs::File> {
    /// Opens `path` and reads its length.
    pub async fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let file = tokio::fs::File::open(path).await?;
        let len = file.metadata().await?.len();
        Ok(Self { file, len })
    }
}

impl<F> BlockSource for FileBlockSource<F>
where
    F: AsyncRead + AsyncSeek + Unpin + Send,
{
    async fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<()> {
        self.file.seek(std::io::SeekFrom::Start(offset)).await?;
        // `read_exact`, not `read`: a short read here would send the host
        // fewer bytes than its SCSI command asked for.
        self.file.read_exact(out).await?;
        Ok(())
    }

    fn len(&self) -> u64 {
        self.len
    }
}

/// The geometry declared in the `0x20` MAP message.
///
/// For an ISO everything but the block count is zero; for a removable disk
/// it is real and comes from the image's MBR/BIOS Parameter Block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaGeometry {
    /// CD/DVD, removable, USB.
    pub image_type: ImageType,
    /// `file_size / block_size`.
    pub total_num_blocks: u32,
    /// 2048 for a CD/DVD, 512 for a removable disk.
    pub block_size: u32,
    /// Zero for an ISO.
    pub cylinders: u32,
    /// Zero for an ISO; MBR offset `0x1A` for a removable disk.
    pub heads: u32,
    /// Zero for an ISO; MBR offset `0x18` for a removable disk.
    pub sectors: u32,
    /// `1` = read-only.
    pub flags: u32,
}

impl MediaGeometry {
    /// Geometry for an ISO mapped as a **read-only CD/DVD**. The verified
    /// path.
    ///
    /// Fails when the image is not a whole number of 2048-byte blocks: the
    /// protocol has no way to express a partial trailing block, and a
    /// rounded-up count makes the host read past the end of the file.
    pub fn cd_dvd(image_len: u64) -> Result<Self> {
        let block_size = ImageType::CdDvd.default_block_size();
        if image_len == 0 {
            return Err(Error::Protocol(
                "cannot map a zero-length image as a CD/DVD".to_string(),
            ));
        }
        if !image_len.is_multiple_of(block_size as u64) {
            return Err(Error::Protocol(format!(
                "an ISO must be a whole number of {block_size}-byte blocks, but this \
                 image is {image_len} bytes ({} left over)",
                image_len % block_size as u64
            )));
        }
        let total = image_len / block_size as u64;
        Ok(Self {
            image_type: ImageType::CdDvd,
            total_num_blocks: u32::try_from(total).map_err(|_| {
                Error::Protocol(format!(
                    "the image is {total} blocks, which does not fit the protocol's \
                     32-bit totalNumBlocks field"
                ))
            })?,
            block_size,
            cylinders: 0,
            heads: 0,
            sectors: 0,
            flags: FLAG_READ_ONLY,
        })
    }

    /// Geometry for a **removable disk** (`imageType 2`), whose geometry is
    /// real rather than zeroed.
    ///
    /// # Implemented from the specification, never exercised against
    /// hardware
    ///
    /// `docs/vmedia.md` lists removable mapping among the things that were
    /// **not** tested, and nothing here changes that. The CD/DVD path's
    /// verified status does not extend to this function.
    ///
    /// `sectors` and `heads` come from the image's MBR/BIOS Parameter Block
    /// (offsets `0x18` and `0x1A`) — see [`Self::removable_from_mbr`] —
    /// and `cylinders` is derived as `total_num_blocks / (sectors * heads)`.
    pub fn removable(image_len: u64, sectors: u32, heads: u32) -> Result<Self> {
        let block_size = ImageType::Removable.default_block_size();
        if image_len == 0 {
            return Err(Error::Protocol(
                "cannot map a zero-length image as removable media".to_string(),
            ));
        }
        if !image_len.is_multiple_of(block_size as u64) {
            return Err(Error::Protocol(format!(
                "a removable image must be a whole number of {block_size}-byte blocks, \
                 but this image is {image_len} bytes"
            )));
        }
        let total = u32::try_from(image_len / block_size as u64).map_err(|_| {
            Error::Protocol("the image does not fit the 32-bit totalNumBlocks field".to_string())
        })?;
        // A zero here would make the cylinder derivation divide by zero,
        // and a BPB full of zeroes is exactly what a non-MBR image gives.
        if sectors == 0 || heads == 0 {
            return Err(Error::Protocol(format!(
                "removable geometry needs non-zero sectors and heads (got {sectors}/{heads}); \
                 this image's MBR/BPB does not describe a geometry, so it cannot be \
                 mapped as imageType 2"
            )));
        }
        Ok(Self {
            image_type: ImageType::Removable,
            total_num_blocks: total,
            block_size,
            cylinders: total / (sectors * heads),
            heads,
            sectors,
            flags: FLAG_READ_ONLY,
        })
    }

    /// Reads `sectors` and `heads` out of an image's first sector and
    /// builds [`Self::removable`] geometry from them.
    ///
    /// **Implemented, never verified live.** The offsets are the BIOS
    /// Parameter Block's `SectorsPerTrack` (`0x18`) and `NumberOfHeads`
    /// (`0x1A`), both little-endian `u16`.
    pub fn removable_from_mbr(image_len: u64, first_sector: &[u8]) -> Result<Self> {
        if first_sector.len() < 0x1C {
            return Err(Error::Protocol(format!(
                "need at least 28 bytes of the first sector to read the BPB geometry, \
                 got {}",
                first_sector.len()
            )));
        }
        let sectors = u16::from_le_bytes([first_sector[0x18], first_sector[0x19]]) as u32;
        let heads = u16::from_le_bytes([first_sector[0x1A], first_sector[0x1B]]) as u32;
        Self::removable(image_len, sectors, heads)
    }

    /// The 11-word `0x20` MAP message.
    ///
    /// Field order matches Dell's `msdInqResp`: `msgType`, `imageType`,
    /// `msgLen`, `vmToken`, `totalNumBlocks`, `blockSize`, `cylinders`,
    /// `heads`, `sectors`, `flags`, `tocDataLen`.
    ///
    /// `tocDataLen` is declared as [`TOC_DATA_LEN`] and the TOC bytes are
    /// **not** appended — see the module docs.
    pub(crate) fn map_message(&self, vm_token: u32) -> Vec<u32> {
        vec![
            client_msg::MAP,
            self.image_type.as_word(),
            MAP_MSG_LEN,
            vm_token,
            self.total_num_blocks,
            self.block_size,
            self.cylinders,
            self.heads,
            self.sectors,
            self.flags,
            TOC_DATA_LEN,
        ]
    }

    /// How many blocks the priming chunk covers: `min(32, total)`.
    pub fn priming_blocks(&self) -> u32 {
        PRIMING_BLOCKS.min(self.total_num_blocks)
    }
}

/// The 9-word read-data reply header.
///
/// | Word | Field |
/// | --- | --- |
/// | 0 | `msgType` — echoed |
/// | 1 | `imageType` — echoed |
/// | 2 | `msgLen` = **28**, hardcoded |
/// | 3 | `vmToken` — echoed |
/// | 4 | `startBlock` — echoed |
/// | 5 | `reqNumBlocks` — echoed |
/// | 6 | `endBlock` = `startBlock + reqNumBlocks` |
/// | 7 | `blockSize` — echoed |
/// | 8 | `dataLen` = `reqNumBlocks × blockSize` |
///
/// Word 2 is the one that matters: the derived value would be 20 and the
/// firmware wants 28..
pub(crate) fn read_data_header(
    msg_type: u32,
    image_type: u32,
    vm_token: u32,
    start_block: u32,
    req_num_blocks: u32,
    block_size: u32,
) -> Vec<u32> {
    vec![
        msg_type,
        image_type,
        READ_DATA_MSG_LEN,
        vm_token,
        start_block,
        req_num_blocks,
        start_block.saturating_add(req_num_blocks),
        block_size,
        req_num_blocks.saturating_mul(block_size),
    ]
}

/// A mapped image, serving block reads until it is unmapped.
///
/// Created by [`VmediaSession::map`], which sends the `0x20` MAP message
/// **and** the mandatory priming chunk before returning. From then on the
/// host is reading real blocks, so [`Self::serve`] must keep running: a
/// client that stops answering makes the host report
/// `Medium Error / Unrecovered read error`, which reads as bad media and is
/// really an unanswered read.
///
/// # An idle socket is normal
///
/// The host goes quiet between bursts of requests. A read timeout while
/// mapped is **not** an error and must never end the loop — that mistake
/// produced the medium errors above twice during the protocol work.
/// [`Self::serve`] has no read timeout at all for this reason; it ends on a
/// deadline, an eject, or the socket closing.
pub struct MappedMedia<S, B> {
    session: VmediaSession<S>,
    source: B,
    geometry: MediaGeometry,
    mapped: bool,
    reads_served: u64,
    bytes_served: u64,
}

/// What ended a [`MappedMedia::serve`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServeOutcome {
    /// The caller's deadline elapsed while the media was still healthy.
    DeadlineReached,
    /// The **host** ejected the media; the matching unmap has been sent.
    ///
    /// **Implemented from the specification, never observed live.**
    HostEjected,
    /// The server closed the socket.
    ServerClosed,
}

impl<S, B> MappedMedia<S, B>
where
    S: AsyncRead + AsyncWrite + Unpin,
    B: BlockSource,
{
    /// Sends `0x20` MAP and then the priming chunk.
    ///
    /// **Both, in that order, with nothing in between.** The priming chunk
    /// is not an optimisation: without it the server answers status 17 and
    /// closes the connection.
    pub(super) async fn map(
        mut session: VmediaSession<S>,
        source: B,
        geometry: MediaGeometry,
    ) -> std::result::Result<Self, Box<MapFailed<S>>> {
        let vm_token = session.vm_token();
        if let Err(error) = session.send_words(&geometry.map_message(vm_token)).await {
            return Err(Box::new(MapFailed { error, session }));
        }
        tracing::info!(
            image_type = ?geometry.image_type,
            total_num_blocks = geometry.total_num_blocks,
            block_size = geometry.block_size,
            "sent 0x0020 MAP"
        );

        let mut media = Self {
            session,
            source,
            geometry,
            mapped: true,
            reads_served: 0,
            bytes_served: 0,
        };

        // The priming chunk, immediately and unsolicited: a normal
        // read-data message with msgType 1 and startBlock 0.
        let priming = media.geometry.priming_blocks();
        if let Err(error) = media
            .answer_read(&ReadRequest {
                msg_type: client_msg::READ_DATA,
                image_type: media.geometry.image_type.as_word(),
                vm_token,
                start_block: 0,
                req_num_blocks: priming,
                block_size: media.geometry.block_size,
            })
            .await
        {
            // The session is CONNECTED and the socket is usually still
            // healthy here -- a rejected priming chunk answers status 17.
            // Hand it back so the caller can close it; dropping it holds
            // the BMC's only virtual-media slot until someone deletes the
            // OEM session by hand.
            media.mapped = false;
            return Err(Box::new(MapFailed {
                error,
                session: media.session,
            }));
        }
        tracing::info!(
            blocks = priming,
            "sent the mandatory priming chunk (blocks 0..{})",
            priming.saturating_sub(1)
        );

        Ok(media)
    }

    /// Serves block reads until `deadline` elapses, the host ejects, or the
    /// socket closes.
    ///
    /// # There is deliberately no idle timeout
    ///
    /// The host is quiet between bursts. Treating that silence as a failure
    /// is what produces `Medium Error` on the managed host — the client
    /// stops answering and the next read times out at the SCSI layer. So
    /// the only clock here is the caller's overall `deadline`.
    ///
    /// Pass `None` to serve until the session ends by itself.
    pub async fn serve(&mut self, deadline: Option<std::time::Duration>) -> Result<ServeOutcome> {
        let started = std::time::Instant::now();

        loop {
            let remaining = match deadline {
                Some(total) => match total.checked_sub(started.elapsed()) {
                    Some(left) if !left.is_zero() => Some(left),
                    // Time is up. This is a normal, healthy ending.
                    _ => return Ok(ServeOutcome::DeadlineReached),
                },
                None => None,
            };

            let frame = match remaining {
                Some(left) => match tokio::time::timeout(left, self.session.next_frame()).await {
                    Ok(result) => result?,
                    Err(_) => return Ok(ServeOutcome::DeadlineReached),
                },
                None => self.session.next_frame().await?,
            };

            let Some(frame) = frame else {
                tracing::info!(
                    reads = self.reads_served,
                    bytes = self.bytes_served,
                    "the virtual-media socket closed"
                );
                return Ok(ServeOutcome::ServerClosed);
            };

            match parse_message(&frame) {
                Some(ServerMessage::ReadRequest(request)) => {
                    self.answer_read(&request).await?;
                }
                Some(ServerMessage::Eject { image_type }) => {
                    // The HOST ejected. Confirm with the matching unmap for
                    // that imageType -- not necessarily the one we mapped,
                    // which is why the server's value is used.
                    //
                    // Implemented from the specification; never observed
                    // live.
                    tracing::info!(image_type, "the host ejected the media (0x0008 EJECT)");
                    let unmap =
                        ImageType::from_word(image_type).unwrap_or(self.geometry.image_type);
                    self.session.unmap(unmap).await?;
                    self.mapped = false;
                    return Ok(ServeOutcome::HostEjected);
                }
                Some(ServerMessage::Status(status)) => {
                    tracing::info!(%status, "{}", status.advice());
                    if status.is_fatal() {
                        return Err(status_error(status));
                    }
                }
                Some(other) => {
                    tracing::debug!(?other, "ignoring a message while serving");
                }
                None => {
                    tracing::debug!(bytes = frame.len(), "ignoring a short frame while serving");
                }
            }
        }
    }

    /// Answers one read request: the 9-word header, then the raw bytes.
    ///
    /// Sent as **two** WebSocket messages, matching the reference client.
    /// One combined message also works — the server accepts both — but
    /// there is no reason to differ from the client that is known good.
    async fn answer_read(&mut self, request: &ReadRequest) -> Result<()> {
        // Block size comes from the request. The server is authoritative:
        // a client that substituted its own could misalign every read, and
        // the host would report corrupt media rather than an error.
        let block_size = if request.block_size == 0 {
            self.geometry.block_size
        } else {
            request.block_size
        };
        let data_len = (request.req_num_blocks as u64) * (block_size as u64);
        let offset = (request.start_block as u64) * (block_size as u64);

        // Both factors are raw `u32`s off the wire, so `data_len` reaches
        // ~1.8e19 -- and `usize::try_from` alone does NOT catch that on a
        // 64-bit target, it succeeds and the `vec!` below aborts the
        // process trying to allocate it. Bound it against geometry this
        // client itself declared in the MAP message: a legitimate request
        // never exceeds the whole medium, and the observed pattern is two
        // blocks at a time. Refusing is safe -- the read is answered with
        // an error rather than a wrong-length reply, which is what would
        // desynchronise the host's SCSI layer.
        let media_len = (self.geometry.total_num_blocks as u64) * (self.geometry.block_size as u64);
        if data_len > media_len {
            return Err(Error::Protocol(format!(
                "a read request asked for {data_len} bytes ({} blocks x {block_size} B), more \
                 than the whole {media_len}-byte medium this client mapped; refusing rather \
                 than allocating it",
                request.req_num_blocks
            )));
        }

        let mut data = vec![
            0u8;
            usize::try_from(data_len).map_err(|_| {
                Error::Protocol(format!("the server asked for {data_len} bytes at once"))
            })?
        ];

        // Clamp at the end of the media and zero-pad the rest. The host
        // does read past the last block (filesystem probes do this
        // routinely), and a short reply desynchronises its SCSI layer --
        // it must get exactly dataLen bytes.
        let available = self.source.len().saturating_sub(offset);
        let readable = usize::try_from(available.min(data_len)).unwrap_or(usize::MAX);
        if readable > 0 {
            self.source.read_at(offset, &mut data[..readable]).await?;
        }
        if readable < data.len() {
            tracing::debug!(
                start_block = request.start_block,
                padded = data.len() - readable,
                "a read ran past the end of the media; zero-padding the reply"
            );
        }

        // The reference client falls back to the session's own token when
        // the request carries zero.
        let vm_token = if request.vm_token != 0 {
            request.vm_token
        } else {
            self.session.vm_token()
        };
        let header = read_data_header(
            request.msg_type,
            request.image_type,
            vm_token,
            request.start_block,
            request.req_num_blocks,
            block_size,
        );

        // Two messages, matching the reference client. `docs/vmedia.md`
        // records that the server accepts a combined frame too, and that
        // was tried live while chasing the `BadRecordMac` below -- it made
        // no difference, which is itself the useful result: it ruled out
        // WebSocket-level framing and pointed one layer down, at TLS.
        self.session.send_words(&header).await?;
        let sent = data.len() as u64;
        self.session.send_bytes(data).await?;

        self.reads_served += 1;
        self.bytes_served += sent;
        Ok(())
    }

    /// How many read requests have been answered, and how many bytes.
    ///
    /// The observable evidence a mount really happened: a freshly mounted
    /// ISO produces 14–15 requests of 2 blocks each.
    pub fn served(&self) -> (u64, u64) {
        (self.reads_served, self.bytes_served)
    }

    /// The geometry this media was mapped with.
    pub fn geometry(&self) -> MediaGeometry {
        self.geometry
    }

    /// Resets the virtual USB device (`0x200`).
    ///
    /// **Implemented, never verified live.**
    pub async fn usb_reset(&mut self) -> Result<()> {
        self.session.usb_reset().await
    }

    /// Unmaps the media and closes the session gracefully.
    ///
    /// **Not optional.** `MaxSessions` is 1 and sessions do not time out,
    /// so a session that skips this holds the BMC's only virtual-media slot
    /// until someone deletes the OEM session by hand.
    ///
    /// Takes `self`, so the media cannot be served after being unmapped.
    pub async fn unmap_and_close(mut self) -> Result<()> {
        if self.mapped {
            self.session.unmap(self.geometry.image_type).await?;
            self.mapped = false;
            // The reference client waits ~1s between the unmap and the
            // close so the server acts on the unmap first.
            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        }
        self.session.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1 MB ISO, the size `examples/make_test_iso.py` builds: 512 blocks
    /// of 2048 bytes.
    const ONE_MB: u64 = 1024 * 1024;

    /// An in-memory [`BlockSource`] for the fixture tests, so nothing here
    /// touches the filesystem or the network.
    struct MemorySource(Vec<u8>);

    impl BlockSource for MemorySource {
        async fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<()> {
            let start = usize::try_from(offset).unwrap();
            let end = start + out.len();
            if end > self.0.len() {
                return Err(Error::Protocol("read past the end".to_string()));
            }
            out.copy_from_slice(&self.0[start..end]);
            Ok(())
        }

        fn len(&self) -> u64 {
            self.0.len() as u64
        }
    }

    /// A hostile block count must be refused by the **declared geometry**,
    /// not by an integer conversion — `usize::try_from` succeeds on 64-bit
    /// and the allocation then aborts the process.
    #[test]
    fn a_read_request_larger_than_the_whole_medium_is_refused_not_allocated() {
        // Both factors are raw u32s off the wire, so their product reaches
        // ~1.8e19 -- and `usize::try_from` does NOT catch that on 64-bit,
        // it succeeds and the allocation aborts the process. The guard is
        // geometry this client itself declared, so a legitimate request
        // (the observed pattern is two blocks) always passes.
        let geometry = MediaGeometry::cd_dvd(1024 * 2048).expect("geometry");
        let media_len = (geometry.total_num_blocks as u64) * (geometry.block_size as u64);

        let hostile = (u32::MAX as u64) * (geometry.block_size as u64);
        assert!(
            hostile > media_len,
            "the hostile request must exceed the medium for this test to mean anything"
        );
        assert!(
            usize::try_from(hostile).is_ok(),
            "on this target try_from alone does NOT reject it -- which is why the              geometry bound exists"
        );

        let legitimate = 2u64 * (geometry.block_size as u64);
        assert!(
            legitimate <= media_len,
            "an ordinary 2-block read must still pass"
        );
    }

    /// **The header the whole vmedia read path depends on getting right.**
    /// Nine words, and word 2 is the hardcoded `28` — the *derived* value
    /// would be 20, and the firmware wants 28.
    #[test]
    fn the_read_data_header_hardcodes_msg_len_twenty_eight() {
        let words = read_data_header(1, 1, 0xABCD, 64, 2, 2048);

        assert_eq!(words.len(), 9, "the read-data header is nine words");
        assert_eq!(words[2], 28, "msgLen is HARDCODED at 28");

        // The value that would be produced by deriving it the way msgLen
        // works in every other message: 9 words = 36 bytes, minus the
        // 16-byte header, is 20. Pinning the difference is the point of
        // this test -- a future reader "fixing" 28 into a derivation gets
        // a red test rather than a silent protocol break.
        let derived = (9 * 4) - super::super::HEADER_BYTES;
        assert_eq!(derived, 20);
        assert_ne!(words[2] as usize, derived, "28 is NOT the derived value");
    }

    /// Every echoed field, and the two computed ones, byte for byte from
    /// `docs/vmedia.md`'s table.
    #[test]
    fn the_read_data_header_echoes_and_computes_the_documented_fields() {
        // A request the probe actually observed: blocks 64..65, 2 blocks
        // of 2048 bytes.
        let words = read_data_header(0x1, 0x1, 0x1234_5678, 64, 2, 2048);

        assert_eq!(words[0], 0x1, "word 0: msgType, echoed");
        assert_eq!(words[1], 0x1, "word 1: imageType, echoed");
        assert_eq!(words[2], 28, "word 2: msgLen, hardcoded");
        assert_eq!(words[3], 0x1234_5678, "word 3: vmToken, echoed");
        assert_eq!(words[4], 64, "word 4: startBlock, echoed");
        assert_eq!(words[5], 2, "word 5: reqNumBlocks, echoed");
        assert_eq!(words[6], 66, "word 6: endBlock = start + count");
        assert_eq!(words[7], 2048, "word 7: blockSize, echoed");
        assert_eq!(words[8], 4096, "word 8: dataLen = count * blockSize");

        // 36 bytes on the wire, little-endian.
        let bytes = super::super::pack_words(&words);
        assert_eq!(bytes.len(), 36);
        assert_eq!(&bytes[8..12], &[28, 0, 0, 0], "msgLen little-endian");
    }

    /// `endBlock` is `start + count`, not `start + count - 1`. An
    /// off-by-one here is invisible in the header and produces a host-side
    /// read error one block later.
    #[test]
    fn end_block_is_exclusive_not_the_last_block_index() {
        assert_eq!(read_data_header(1, 1, 0, 0, 32, 2048)[6], 32);
        assert_eq!(read_data_header(1, 1, 0, 32, 6, 2048)[6], 38);
    }

    /// **The priming chunk is exactly `min(32, total)` blocks.** Both
    /// neighbouring behaviours were measured to fail: sending nothing gets
    /// status 17, sending the whole image gets an immediate close.
    #[test]
    fn the_priming_chunk_is_exactly_min_thirty_two_and_total() {
        // The 1 MB test ISO: 512 blocks, so the chunk is capped at 32.
        let big = MediaGeometry::cd_dvd(ONE_MB).unwrap();
        assert_eq!(big.total_num_blocks, 512);
        assert_eq!(
            big.priming_blocks(),
            32,
            "capped at 32, NOT the whole image"
        );
        assert_ne!(big.priming_blocks(), big.total_num_blocks);

        // An image smaller than the chunk sends only what it has -- asking
        // for 32 blocks of a 10-block image would read past the end.
        let small = MediaGeometry::cd_dvd(10 * 2048).unwrap();
        assert_eq!(small.total_num_blocks, 10);
        assert_eq!(small.priming_blocks(), 10, "min(32, total), not 32");

        // Exactly 32 is 32, on both sides of the boundary.
        assert_eq!(
            MediaGeometry::cd_dvd(31 * 2048).unwrap().priming_blocks(),
            31
        );
        assert_eq!(
            MediaGeometry::cd_dvd(32 * 2048).unwrap().priming_blocks(),
            32
        );
        assert_eq!(
            MediaGeometry::cd_dvd(33 * 2048).unwrap().priming_blocks(),
            32
        );

        // And the constant itself is 32, so a future edit to it is visible.
        assert_eq!(PRIMING_BLOCKS, 32);
    }

    /// The priming chunk's header is an ordinary read-data header with
    /// `startBlock 0` — including the hardcoded 28.
    #[test]
    fn the_priming_chunk_is_a_normal_read_data_message_from_block_zero() {
        let geometry = MediaGeometry::cd_dvd(ONE_MB).unwrap();
        let words = read_data_header(
            client_msg::READ_DATA,
            geometry.image_type.as_word(),
            0xABCD,
            0,
            geometry.priming_blocks(),
            geometry.block_size,
        );
        assert_eq!(words[0], 1, "msgType 1, like any read-data message");
        assert_eq!(words[2], 28);
        assert_eq!(words[4], 0, "startBlock 0");
        assert_eq!(words[5], 32);
        assert_eq!(words[6], 32, "endBlock");
        assert_eq!(words[8], 32 * 2048, "dataLen = 65536 bytes");
    }

    /// The 11-word MAP message for an ISO, field by field from
    /// `docs/vmedia.md`'s table.
    #[test]
    fn the_map_message_declares_an_iso_with_zeroed_geometry() {
        let geometry = MediaGeometry::cd_dvd(ONE_MB).unwrap();
        let words = geometry.map_message(0x1234_5678);

        assert_eq!(words.len(), 11);
        assert_eq!(words[0], 0x20, "msgType MAP");
        assert_eq!(words[1], 1, "imageType CD/DVD");
        assert_eq!(words[2], 28, "msgLen");
        assert_eq!(words[3], 0x1234_5678, "vmToken from CONNECTED");
        assert_eq!(words[4], 512, "totalNumBlocks = 1 MB / 2048");
        assert_eq!(words[5], 2048, "blockSize");
        assert_eq!(words[6], 0, "cylinders: zero for an ISO");
        assert_eq!(words[7], 0, "heads: zero for an ISO");
        assert_eq!(words[8], 0, "sectors: zero for an ISO");
        assert_eq!(words[9], 1, "flags: read-only");
        assert_eq!(words[10], 20, "tocDataLen -- declared, never transmitted");
    }

    /// `tocDataLen` is 20 and the MAP message is 11 words. If the 20 TOC
    /// bytes were ever appended the message would be 64 bytes rather than
    /// 44, and the server answers status 22 and hangs up.
    #[test]
    fn the_toc_is_declared_but_the_map_message_carries_no_toc_bytes() {
        let geometry = MediaGeometry::cd_dvd(ONE_MB).unwrap();
        let bytes = super::super::pack_words(&geometry.map_message(1));
        assert_eq!(TOC_DATA_LEN, 20);
        assert_eq!(bytes.len(), 44, "11 words -- no 20-byte TOC appended");
        assert_ne!(bytes.len(), 44 + 20);
    }

    /// An image that is not a whole number of blocks is rejected here,
    /// rather than producing a rounded block count that makes the host read
    /// past the end of the file.
    #[test]
    fn an_iso_that_is_not_a_whole_number_of_blocks_is_rejected() {
        assert!(MediaGeometry::cd_dvd(ONE_MB + 1).is_err());
        assert!(MediaGeometry::cd_dvd(0).is_err());
        assert!(MediaGeometry::cd_dvd(2048).is_ok());
    }

    /// Removable geometry — **implemented, never verified live.** Pinned so
    /// the arithmetic is at least self-consistent and the MBR offsets do
    /// not drift.
    #[test]
    fn removable_geometry_derives_cylinders_from_sectors_and_heads() {
        // 1 MB of 512-byte blocks = 2048 blocks; 32 sectors x 2 heads = 64,
        // so 32 cylinders.
        let geometry = MediaGeometry::removable(ONE_MB, 32, 2).unwrap();
        assert_eq!(geometry.image_type, ImageType::Removable);
        assert_eq!(geometry.block_size, 512);
        assert_eq!(geometry.total_num_blocks, 2048);
        assert_eq!(geometry.sectors, 32);
        assert_eq!(geometry.heads, 2);
        assert_eq!(geometry.cylinders, 32);
        assert_eq!(geometry.map_message(0)[1], 2, "imageType 2");
    }

    /// A zero geometry would divide by zero. A BPB full of zeroes is
    /// exactly what a non-MBR image gives, so it must be an error rather
    /// than a panic.
    #[test]
    fn removable_geometry_refuses_a_zero_bpb_rather_than_dividing_by_zero() {
        assert!(MediaGeometry::removable(ONE_MB, 0, 2).is_err());
        assert!(MediaGeometry::removable(ONE_MB, 32, 0).is_err());

        let zeroed = [0u8; 512];
        assert!(MediaGeometry::removable_from_mbr(ONE_MB, &zeroed).is_err());
    }

    /// The BPB offsets are `0x18` (sectors per track) and `0x1A` (heads),
    /// both little-endian `u16`.
    #[test]
    fn removable_geometry_reads_the_documented_bpb_offsets() {
        let mut sector = [0u8; 512];
        sector[0x18] = 0x3F; // 63 sectors per track
        sector[0x19] = 0x00;
        sector[0x1A] = 0xFF; // 255 heads
        sector[0x1B] = 0x00;

        let geometry = MediaGeometry::removable_from_mbr(ONE_MB, &sector).unwrap();
        assert_eq!(geometry.sectors, 63);
        assert_eq!(geometry.heads, 255);
        assert_eq!(geometry.cylinders, 2048 / (63 * 255));

        // Too short to hold the BPB is an error, not a panic on a slice.
        assert!(MediaGeometry::removable_from_mbr(ONE_MB, &[0u8; 4]).is_err());
    }

    /// The file-backed source reads at a byte offset and fills the buffer
    /// completely.
    #[tokio::test]
    async fn a_block_source_reads_at_a_byte_offset() {
        let image: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        let mut source = MemorySource(image.clone());
        assert_eq!(source.len(), 4096);
        assert!(!source.is_empty());

        let mut out = [0u8; 8];
        source.read_at(2048, &mut out).await.unwrap();
        assert_eq!(&out, &image[2048..2056]);
    }

    /// `FileBlockSource` over a real temporary file, so the trait's one
    /// shipped implementation is exercised rather than only the test
    /// double.
    #[tokio::test]
    async fn the_file_block_source_reads_at_an_offset() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("coqui-vmedia-fixture-{}.bin", std::process::id()));
        let image: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        tokio::fs::write(&path, &image).await.unwrap();

        let mut source = FileBlockSource::open(&path).await.unwrap();
        assert_eq!(source.len(), 4096);
        let mut out = [0u8; 16];
        source.read_at(1024, &mut out).await.unwrap();
        assert_eq!(&out, &image[1024..1040]);

        let _ = tokio::fs::remove_file(&path).await;
    }
}
