// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `bohio_files` kind over a share.
//!
//! The server resolves a name by path, so a directory handle here is the path it was opened with and a junction in a root
//! can lead out of it, which the source says by lacking `confined`. A link is removed and renamed as itself, and a
//! recursive removal holds each folder it is in without letting it be renamed or deleted, so a folder cannot be swapped
//! for a link while its contents go.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bohio_api::files::{failure, word};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{DirEntryModel, FileStat, OpenModel, SourceInfo, TimeModel, VfsStat};
use bohio_api::{DirReader, Directory, File, FilesSource, vocab};
use smb2::msg::create::{CreateDisposition, CreateResponse, ShareAccess};
use smb2::msg::directory_info::DirectoryInfoEntry;
use smb2::pack::FileTime;
use smb2::types::FileId;
use smb2::types::flags::{FileAccessMask, FileAttributes};
use smb2::types::reparse::ReparseTag;

use crate::errors::{Fail, of_smb};
use crate::link::{Link, Live};
use crate::paths::{below, child, usable};
use crate::wire::{
    ATTRIBUTE_TAG_INFORMATION, BASIC_INFORMATION, DIRECTORY_FILE, DISPOSITION_INFORMATION,
    END_OF_FILE_INFORMATION, NON_DIRECTORY_FILE, OPEN_REPARSE_POINT, Open, RENAME_INFORMATION,
    SHARE_ALL, STANDARD_INFORMATION,
};

/// 100-nanosecond ticks from 1601, where a FILETIME starts, to 1970.
const EPOCH_TICKS: i128 = 116_444_736_000_000_000;
const TICKS_A_SECOND: i128 = 10_000_000;

/// The size of `FILE_BASIC_INFORMATION` (MS-FSCC 2.4.7): four times, the attributes and a reserved word.
const BASIC_BYTES: usize = 40;

/// A time as the kind tells it; the server's zero is none.
fn time_of(time: FileTime) -> Option<TimeModel> {
    if time.0 == 0 {
        return None;
    }
    let ticks = i128::from(time.0) - EPOCH_TICKS;
    Some(TimeModel {
        secs: i64::try_from(ticks.div_euclid(TICKS_A_SECOND)).unwrap_or(i64::MAX),
        nanos: u32::try_from(ticks.rem_euclid(TICKS_A_SECOND) * 100).unwrap_or(0),
    })
}

/// A time as the wire takes it. Zero and -1 mean something else there, so the range stays between them.
fn ticks_of(time: TimeModel) -> u64 {
    let ticks = i128::from(time.secs) * TICKS_A_SECOND + i128::from(time.nanos / 100) + EPOCH_TICKS;
    u64::try_from(ticks.clamp(1, i128::from(i64::MAX))).unwrap_or(1)
}

/// `FILE_BASIC_INFORMATION` that changes what is given; a zero leaves the rest as it is.
fn basic(accessed: Option<TimeModel>, modified: Option<TimeModel>, attributes: u32) -> Vec<u8> {
    let mut buffer = Vec::with_capacity(BASIC_BYTES);
    for time in [None, accessed, modified, None] {
        buffer.extend_from_slice(&time.map_or(0, ticks_of).to_le_bytes());
    }
    buffer.extend_from_slice(&attributes.to_le_bytes());
    buffer.resize(BASIC_BYTES, 0);
    buffer
}

/// `FILE_RENAME_INFORMATION` (MS-FSCC 2.4.37.2) to `to`, a path from the share's top.
fn rename_to(to: &str, overwrite: bool) -> Vec<u8> {
    let name: Vec<u8> = smb2::name::to_utf16(&smb2::encode_path(to))
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut buffer = vec![0; 16];
    buffer[0] = u8::from(overwrite);
    buffer.extend_from_slice(&u32::try_from(name.len()).unwrap_or(u32::MAX).to_le_bytes());
    buffer.extend_from_slice(&name);
    if buffer.len() < 24 {
        buffer.resize(24, 0);
    }
    buffer
}

fn has(attributes: u32, bit: u32) -> bool {
    attributes & bit != 0
}

/// Whether a reparse point with `tag` stands for another name (a symbolic link, a junction), not for itself (a
/// placeholder, a deduplicated file).
fn names_another(attributes: u32, tag: u32) -> bool {
    has(attributes, FileAttributes::REPARSE_POINT) && ReparseTag(tag).is_name_surrogate()
}

/// What the server told of a file.
struct Found {
    attributes: u32,
    size: u64,
    created: FileTime,
    accessed: FileTime,
    modified: FileTime,
}

impl Found {
    fn opened(response: &CreateResponse) -> Self {
        Self {
            attributes: response.file_attributes,
            size: response.end_of_file,
            created: response.creation_time,
            accessed: response.last_access_time,
            modified: response.last_write_time,
        }
    }

    fn stat(&self, link: bool) -> FileStat {
        let kind = if link {
            vocab::file_kind::SYMLINK
        } else if has(self.attributes, FileAttributes::DIRECTORY) {
            vocab::file_kind::DIR
        } else {
            vocab::file_kind::FILE
        };
        FileStat {
            kind: kind.to_owned(),
            size: self.size,
            modified: time_of(self.modified),
            accessed: time_of(self.accessed),
            created: time_of(self.created),
            mode: None,
            readonly: has(self.attributes, FileAttributes::READONLY),
            attributes: Some(self.attributes),
            device: None,
            inode: None,
            links: None,
            owner: None,
        }
    }
}

/// The entry of a listing, or none for the directory itself and its parent.
fn entry_of(entry: &DirectoryInfoEntry) -> Option<DirEntryModel> {
    let name = smb2::decode_name(&entry.file_name).into_owned();
    if name == "." || name == ".." {
        return None;
    }
    let found = Found {
        attributes: entry.file_attributes,
        size: entry.end_of_file,
        created: entry.creation_time,
        accessed: entry.last_access_time,
        modified: entry.last_write_time,
    };
    // With the reparse bit set, the listing puts the tag where the size of the extended attributes is.
    let link = names_another(entry.file_attributes, entry.ea_size);
    Some(DirEntryModel {
        unnamed: !usable(&name),
        stat: Some(found.stat(link)),
        name,
    })
}

/// Whether the file open as `handle` is a link.
async fn is_link(live: &Live, handle: &CreateResponse) -> Result<bool, Fail> {
    if !has(handle.file_attributes, FileAttributes::REPARSE_POINT) {
        return Ok(false);
    }
    let answer = live
        .query(handle.file_id, ATTRIBUTE_TAG_INFORMATION, 8, "stat")
        .await?;
    let tag = answer
        .get(4..8)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| Fail::from(failure(word::IO, "stat: a short answer")))?;
    Ok(names_another(handle.file_attributes, tag))
}

async fn stat(live: &Live, path: &str, follow: bool) -> Result<FileStat, Fail> {
    let options = if follow { 0 } else { OPEN_REPARSE_POINT };
    let open = Open::existing(0, options);
    let found = live.look(path, open, "stat").await?;
    if follow || !has(found.file_attributes, FileAttributes::REPARSE_POINT) {
        return Ok(Found::opened(&found).stat(false));
    }
    let handle = live.create(path, open, "stat").await?;
    let link = is_link(live, &handle).await;
    live.close(handle.file_id).await;
    Ok(Found::opened(&handle).stat(link?))
}

/// Refuses what is not a directory, following links.
async fn require_dir(live: &Live, path: &str) -> Result<(), Fail> {
    let open = Open::existing(0, DIRECTORY_FILE);
    live.look(path, open, "open directory").await.map(drop)
}

/// Removes the name `path` itself: an empty directory when `directory`, else a file or a link.
async fn remove(live: &Live, path: &str, directory: bool) -> Result<(), Fail> {
    let open = Open::existing(FileAccessMask::DELETE, OPEN_REPARSE_POINT);
    let handle = live.create(path, open, "remove").await?;
    let done = async {
        let link = is_link(live, &handle).await?;
        let is_directory = has(handle.file_attributes, FileAttributes::DIRECTORY) && !link;
        if directory && !is_directory {
            return Err(failure(word::NOT_A_DIRECTORY, "not a directory").into());
        }
        if !directory && is_directory {
            return Err(failure(word::IS_A_DIRECTORY, "a directory").into());
        }
        live.set(handle.file_id, DISPOSITION_INFORMATION, vec![1], "remove")
            .await
    }
    .await;
    live.close(handle.file_id).await;
    done
}

/// A directory a recursive removal is in.
struct Level {
    handle: FileId,
    path: String,
    /// What is left in it: the name, and whether it is a directory to go into (a link never is).
    left: Vec<(String, bool)>,
}

/// Opens the directory `path` itself so that nobody can rename or delete it meanwhile, and lists it.
async fn enter(live: &Live, path: String) -> Result<Level, Fail> {
    let open = Open {
        share: ShareAccess::FILE_SHARE_READ | ShareAccess::FILE_SHARE_WRITE,
        ..Open::existing(
            FileAccessMask::DELETE | FileAccessMask::FILE_READ_DATA,
            OPEN_REPARSE_POINT,
        )
    };
    let handle = live.create(&path, open, "remove").await?;
    let listed = async {
        if !has(handle.file_attributes, FileAttributes::DIRECTORY) || is_link(live, &handle).await?
        {
            return Err(failure(word::NOT_A_DIRECTORY, "not a directory").into());
        }
        let mut left = Vec::new();
        let mut restart = true;
        loop {
            let batch = live.list(handle.file_id, restart).await?;
            if batch.is_empty() {
                return Ok::<_, Fail>(left);
            }
            restart = false;
            for entry in batch.iter().filter_map(entry_of) {
                if entry.unnamed {
                    return Err(failure(
                        word::IO,
                        "remove: the server lists a name that cannot be asked for",
                    )
                    .into());
                }
                let into = entry
                    .stat
                    .is_some_and(|stat| stat.kind == vocab::file_kind::DIR);
                left.push((entry.name, into));
            }
        }
    }
    .await;
    match listed {
        Ok(left) => Ok(Level {
            handle: handle.file_id,
            path,
            left,
        }),
        Err(fail) => {
            live.close(handle.file_id).await;
            Err(fail)
        }
    }
}

/// Whether a failure says the name is gone, which a removal does not mind of what it listed.
fn gone(fail: &Fail) -> bool {
    bohio_api::files::failure_kind(&fail.error) == Some(word::NOT_FOUND)
}

/// Removes the directory `path` and what is below it, never going through a link.
async fn remove_tree(live: &Live, path: String) -> Result<(), Fail> {
    let mut levels = vec![enter(live, path).await?];
    let done = async {
        while let Some(level) = levels.last_mut() {
            let Some((name, into)) = level.left.pop() else {
                let handle = level.handle;
                live.set(handle, DISPOSITION_INFORMATION, vec![1], "remove")
                    .await?;
                live.close(handle).await;
                levels.pop();
                continue;
            };
            let path = child(&level.path, &name);
            let step = if into {
                enter(live, path).await.map(|next| levels.push(next))
            } else {
                remove(live, &path, false).await
            };
            match step {
                Err(fail) if !gone(&fail) => return Err(fail),
                _ => {}
            }
        }
        Ok(())
    }
    .await;
    for level in levels {
        live.close(level.handle).await;
    }
    done
}

async fn rename(live: &Live, from: &str, to: &str, overwrite: bool) -> Result<(), Fail> {
    let open = Open::existing(FileAccessMask::DELETE, OPEN_REPARSE_POINT);
    let handle = live.create(from, open, "rename").await?;
    let done = live
        .set(
            handle.file_id,
            RENAME_INFORMATION,
            rename_to(to, overwrite),
            "rename",
        )
        .await;
    live.close(handle.file_id).await;
    done
}

/// Makes the directory `path`; with `parents`, each missing one on the way below `base`, and one that is there will do.
async fn create_dir(live: &Live, base: &str, path: &str, parents: bool) -> Result<(), Fail> {
    let make = |disposition| Open {
        disposition,
        ..Open::existing(0, DIRECTORY_FILE)
    };
    if !parents {
        return live
            .look(
                path,
                make(CreateDisposition::FileCreate),
                "create directory",
            )
            .await
            .map(drop);
    }
    let below_base = path.strip_prefix(base).unwrap_or(path);
    let mut made = base.to_owned();
    for part in below_base.split('/').filter(|part| !part.is_empty()) {
        made = child(&made, part);
        let open = make(CreateDisposition::FileOpenIf);
        if let Err(fail) = live.look(&made, open, "create directory").await {
            // A file in the way is told as a name that exists by some servers.
            return Err(match bohio_api::files::failure_kind(&fail.error) {
                Some(word::EXISTS) => {
                    failure(word::NOT_A_DIRECTORY, "a name on the path is a file").into()
                }
                _ => fail,
            });
        }
    }
    Ok(())
}

/// How `options` open a file: the access asked for and what to do about a name that is or is not there.
fn open_as(options: &OpenModel) -> Result<Open, ProviderError> {
    let writes = options.write || options.append;
    if options.truncate && !writes {
        return Err(failure(
            word::INVALID,
            "a file is truncated only when it is opened to be written",
        ));
    }
    let mut access = 0;
    if options.read {
        access |= FileAccessMask::FILE_READ_DATA;
    }
    if writes {
        access |= FileAccessMask::FILE_APPEND_DATA | FileAccessMask::FILE_WRITE_ATTRIBUTES;
        // Without the right to write anywhere, a server that knows the difference only lets an append add at the end.
        if !options.append || options.truncate {
            access |= FileAccessMask::FILE_WRITE_DATA;
        }
    }
    let disposition = if options.create_new {
        CreateDisposition::FileCreate
    } else if options.create {
        CreateDisposition::FileOpenIf
    } else {
        CreateDisposition::FileOpen
    };
    Ok(Open {
        disposition,
        share: SHARE_ALL,
        ..Open::existing(access, NON_DIRECTORY_FILE)
    })
}

fn unsupported(what: &str) -> ProviderError {
    failure(word::UNSUPPORTED, what)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Closes a handle before it is let go of, so a name removed next is not still held.
fn release(link: &Link, live: &Arc<Live>, handle: FileId) {
    let live = Arc::clone(live);
    match tokio::runtime::Handle::try_current() {
        // A thread of a runtime cannot wait.
        Ok(runtime) => drop(runtime.spawn(async move { live.close(handle).await })),
        Err(_) => link.block_on(live.close(handle)),
    }
}

/// The share, as the kind.
pub(crate) struct Share(pub(crate) Arc<Link>);

impl Share {
    /// Runs `body` on the connection.
    fn call<T>(
        &self,
        body: impl AsyncFnOnce(&Live) -> Result<T, Fail>,
    ) -> Result<T, ProviderError> {
        self.0.block_on(async {
            let live = self.0.live().await?;
            self.0.on(&live, body(&live)).await
        })
    }

    pub(crate) fn describe(&self) -> SourceInfo {
        use vocab::files as w;
        let info = SourceInfo::new(
            crate::ID,
            &[
                w::READ,
                w::WRITE,
                w::SET_TIMES,
                w::SET_READONLY,
                w::STATVFS,
                w::ATOMIC_REPLACE,
                w::SYNC,
                w::LIST_STATS,
                w::POSIX_PATHS,
            ],
            &[w::CONFINED, w::SYMLINK, w::HARD_LINK, w::SET_MODE],
        );
        // A check with no password would be kept as a refusal of the sign-in.
        if self.0.settings.password.get().is_none() {
            return info.unavailable("no password was given yet");
        }
        match self.0.block_on(self.0.live()) {
            Ok(_) => info,
            Err(error) => info.unavailable(error.message()),
        }
    }

    fn directory(&self, path: String) -> Result<Object<dyn Directory>, ProviderError> {
        self.call(async |live| require_dir(live, &path).await)?;
        Ok(Dir {
            share: Share(Arc::clone(&self.0)),
            path,
        }
        .into_object())
    }

    /// A path of the source, whose `/` is the configured folder.
    fn path(&self, path: &str) -> Result<String, ProviderError> {
        if !path.starts_with('/') {
            return Err(failure(
                word::INVALID,
                "a directory of an smb source starts with `/`",
            ));
        }
        below(&self.0.settings.root, path.trim_start_matches('/'))
    }
}

impl FilesSource for Share {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(Share::describe(self))
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.directory(self.path(path)?)
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        let from = below(&self.path(from_root)?, from)?;
        let to = below(&self.path(to_root)?, to)?;
        self.call(async |live| rename(live, &from, &to, overwrite).await)
    }
}

/// A directory handle: the path it names, from the share's top.
struct Dir {
    share: Share,
    path: String,
}

impl Dir {
    fn at(&self, relative: &str) -> Result<String, ProviderError> {
        below(&self.path, relative)
    }
}

impl Directory for Dir {
    fn open_dir(&self, relative: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.share.directory(self.at(relative)?)
    }

    fn stat(&self, relative: &str, follow: bool) -> Result<FileStat, ProviderError> {
        let path = self.at(relative)?;
        self.share
            .call(async |live| stat(live, &path, follow).await)
    }

    fn read_dir(&self, relative: &str) -> Result<Object<dyn DirReader>, ProviderError> {
        let path = self.at(relative)?;
        let link = &self.share.0;
        let (live, handle) = link.block_on(async {
            let live = link.live().await?;
            let open = Open::existing(FileAccessMask::FILE_READ_DATA, DIRECTORY_FILE);
            let handle = link.on(&live, live.create(&path, open, "list")).await?;
            Ok::<_, ProviderError>((live, handle.file_id))
        })?;
        Ok(Reader {
            link: Arc::clone(link),
            live,
            handle,
            listing: Mutex::new(Listing {
                restart: true,
                ..Listing::default()
            }),
        }
        .into_object())
    }

    fn open_file(
        &self,
        relative: &str,
        options: OpenModel,
    ) -> Result<Object<dyn File>, ProviderError> {
        let path = self.at(relative)?;
        let open = open_as(&options)?;
        let link = &self.share.0;
        let (live, handle) = link.block_on(async {
            let live = link.live().await?;
            let handle = link
                .on(&live, live.create(&path, open, "open"))
                .await?
                .file_id;
            if options.truncate && !options.create_new {
                let emptied = live.set(
                    handle,
                    END_OF_FILE_INFORMATION,
                    0_u64.to_le_bytes().to_vec(),
                    "truncate",
                );
                if let Err(error) = link.on(&live, emptied).await {
                    live.close(handle).await;
                    return Err(error);
                }
            }
            Ok::<_, ProviderError>((live, handle))
        })?;
        Ok(OpenFile {
            link: Arc::clone(link),
            live,
            handle,
            append: options.append,
            appending: Mutex::new(()),
        }
        .into_object())
    }

    fn create_dir(
        &self,
        relative: &str,
        _mode: Option<u32>,
        parents: bool,
    ) -> Result<(), ProviderError> {
        let path = self.at(relative)?;
        self.share
            .call(async |live| create_dir(live, &self.path, &path, parents).await)
    }

    fn remove_dir(&self, relative: &str) -> Result<(), ProviderError> {
        let path = self.at(relative)?;
        self.share
            .call(async |live| remove(live, &path, true).await)
    }

    fn remove_dir_all(&self, relative: &str) -> Result<(), ProviderError> {
        let path = self.at(relative)?;
        self.share.call(async |live| remove_tree(live, path).await)
    }

    fn remove_file(&self, relative: &str) -> Result<(), ProviderError> {
        let path = self.at(relative)?;
        self.share
            .call(async |live| remove(live, &path, false).await)
    }

    fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), ProviderError> {
        let (from, to) = (self.at(from)?, self.at(to)?);
        self.share
            .call(async |live| rename(live, &from, &to, overwrite).await)
    }

    fn symlink(
        &self,
        _target: &str,
        _link: &str,
        _to_directory: bool,
    ) -> Result<(), ProviderError> {
        Err(unsupported("an smb source makes no symbolic links"))
    }

    fn read_link(&self, _relative: &str) -> Result<String, ProviderError> {
        Err(unsupported(
            "an smb source does not read where a link points",
        ))
    }

    fn set_times(
        &self,
        relative: &str,
        accessed: Option<TimeModel>,
        modified: Option<TimeModel>,
    ) -> Result<(), ProviderError> {
        let path = self.at(relative)?;
        self.share.call(async |live| {
            let open = Open::existing(FileAccessMask::FILE_WRITE_ATTRIBUTES, 0);
            let handle = live.create(&path, open, "set times").await?.file_id;
            let done = live
                .set(
                    handle,
                    BASIC_INFORMATION,
                    basic(accessed, modified, 0),
                    "set times",
                )
                .await;
            live.close(handle).await;
            done
        })
    }

    fn set_mode(&self, _relative: &str, _mode: u32) -> Result<(), ProviderError> {
        Err(unsupported("SMB has no permission bits"))
    }

    fn set_readonly(&self, relative: &str, readonly: bool) -> Result<(), ProviderError> {
        let path = self.at(relative)?;
        self.share.call(async |live| {
            let open = Open::existing(FileAccessMask::FILE_WRITE_ATTRIBUTES, 0);
            let found = live.create(&path, open, "set read-only").await?;
            let mut attributes = found.file_attributes & FileAttributes::SETTABLE;
            if readonly {
                attributes |= FileAttributes::READONLY;
            } else {
                attributes &= !FileAttributes::READONLY;
            }
            // Zero means "leave them"; this is how to say "none".
            if attributes == 0 {
                attributes = FileAttributes::NORMAL;
            }
            let done = live
                .set(
                    found.file_id,
                    BASIC_INFORMATION,
                    basic(None, None, attributes),
                    "set read-only",
                )
                .await;
            live.close(found.file_id).await;
            done
        })
    }

    fn statvfs(&self, relative: &str) -> Result<VfsStat, ProviderError> {
        let path = self.at(relative)?;
        self.share.call(async |live| {
            live.look(&path, Open::existing(0, 0), "statvfs").await?;
            let mut conn = live.conn.clone();
            let space = live
                .tree
                .fs_info(&mut conn)
                .await
                .map_err(|error| of_smb(&error, "statvfs"))?;
            let block =
                (u64::from(space.bytes_per_sector) * u64::from(space.sectors_per_unit)).max(1);
            Ok(VfsStat {
                block_size: block,
                blocks: space.total_bytes / block,
                blocks_free: space.total_free_bytes / block,
                blocks_avail: space.free_bytes / block,
                files: None,
                files_free: None,
                name_max: None,
            })
        })
    }
}

/// A listing in progress.
#[derive(Default)]
struct Listing {
    pending: VecDeque<DirEntryModel>,
    restart: bool,
    ended: bool,
}

struct Reader {
    link: Arc<Link>,
    live: Arc<Live>,
    handle: FileId,
    listing: Mutex<Listing>,
}

impl DirReader for Reader {
    fn next(&self, max: u64) -> Result<Vec<DirEntryModel>, ProviderError> {
        let max = usize::try_from(max).unwrap_or(usize::MAX).max(1);
        let mut listing = lock(&self.listing);
        while listing.pending.is_empty() && !listing.ended {
            let batch = self.link.block_on(
                self.link
                    .on(&self.live, self.live.list(self.handle, listing.restart)),
            )?;
            listing.restart = false;
            listing.ended = batch.is_empty();
            listing.pending.extend(batch.iter().filter_map(entry_of));
        }
        let count = max.min(listing.pending.len());
        Ok(listing.pending.drain(..count).collect())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        release(&self.link, &self.live, self.handle);
    }
}

/// One handle on the server, read and written at offsets.
struct OpenFile {
    link: Arc<Link>,
    live: Arc<Live>,
    handle: FileId,
    append: bool,
    /// Held from finding the end to writing at it.
    appending: Mutex<()>,
}

impl OpenFile {
    fn call<T>(&self, request: impl Future<Output = Result<T, Fail>>) -> Result<T, ProviderError> {
        self.link.block_on(self.link.on(&self.live, request))
    }

    async fn standard_size(&self) -> Result<u64, Fail> {
        // FILE_STANDARD_INFORMATION (MS-FSCC 2.4.41): the end of the file is its second number.
        let answer = self
            .live
            .query(self.handle, STANDARD_INFORMATION, 24, "stat")
            .await?;
        answer
            .get(8..16)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u64::from_le_bytes)
            .ok_or_else(|| failure(word::IO, "stat: a short answer").into())
    }
}

impl File for OpenFile {
    fn read_at(&self, offset: u64, dst: &mut [u8]) -> Result<u64, ProviderError> {
        self.call(async {
            let mut filled = 0;
            while filled < dst.len() {
                let want = u32::try_from(dst.len() - filled)
                    .unwrap_or(u32::MAX)
                    .min(self.live.read_bytes);
                let at = offset.saturating_add(filled as u64);
                let data = self.live.read(self.handle, at, want).await?;
                // A short answer need not be the end: only an empty one is.
                if data.is_empty() {
                    break;
                }
                let count = data.len().min(dst.len() - filled);
                dst[filled..filled + count].copy_from_slice(&data[..count]);
                filled += count;
            }
            Ok(filled as u64)
        })
    }

    fn write_at(&self, offset: u64, data: &[u8]) -> Result<u64, ProviderError> {
        let _appending = self.append.then(|| lock(&self.appending));
        self.call(async {
            let offset = if self.append {
                self.standard_size().await?
            } else {
                offset
            };
            let mut done = 0;
            while done < data.len() {
                let end = data
                    .len()
                    .min(done.saturating_add(self.live.write_bytes as usize));
                let at = offset.saturating_add(done as u64);
                let taken = self.live.write(self.handle, at, &data[done..end]).await?;
                if taken == 0 {
                    return Err(failure(word::IO, "write: the server took nothing").into());
                }
                done += (taken as usize).min(end - done);
            }
            Ok(done as u64)
        })
    }

    fn set_len(&self, len: u64) -> Result<(), ProviderError> {
        self.call(self.live.set(
            self.handle,
            END_OF_FILE_INFORMATION,
            len.to_le_bytes().to_vec(),
            "set length",
        ))
    }

    fn sync(&self) -> Result<(), ProviderError> {
        self.call(self.live.flush(self.handle))
    }

    fn stat(&self) -> Result<FileStat, ProviderError> {
        self.call(async {
            let answer = self
                .live
                .query(self.handle, BASIC_INFORMATION, BASIC_BYTES as u32, "stat")
                .await?;
            if answer.len() < 36 {
                return Err(failure(word::IO, "stat: a short answer").into());
            }
            let number = |at: usize| {
                let mut bytes = [0; 8];
                bytes.copy_from_slice(&answer[at..at + 8]);
                FileTime(u64::from_le_bytes(bytes))
            };
            let mut attributes = [0; 4];
            attributes.copy_from_slice(&answer[32..36]);
            Ok(Found {
                attributes: u32::from_le_bytes(attributes),
                size: self.standard_size().await?,
                created: number(0),
                accessed: number(8),
                modified: number(16),
            }
            .stat(false))
        })
    }

    fn set_modified(&self, time: TimeModel) -> Result<(), ProviderError> {
        self.call(self.live.set(
            self.handle,
            BASIC_INFORMATION,
            basic(None, Some(time), 0),
            "set time",
        ))
    }

    fn set_mode(&self, _mode: u32) -> Result<(), ProviderError> {
        Err(unsupported("SMB has no permission bits"))
    }
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        release(&self.link, &self.live, self.handle);
    }
}

#[cfg(test)]
mod tests {
    use bohio_api::files::{failure_kind, word};
    use bohio_api::model::{OpenModel, TimeModel};
    use smb2::msg::create::CreateDisposition;
    use smb2::pack::FileTime;
    use smb2::types::flags::{FileAccessMask, FileAttributes};

    use super::{basic, names_another, open_as, rename_to, ticks_of, time_of};

    #[test]
    fn a_time_goes_to_the_wire_and_back() {
        for time in [
            TimeModel {
                secs: 1_000_000_000,
                nanos: 500,
            },
            TimeModel {
                secs: -1,
                nanos: 999_999_900,
            },
        ] {
            assert_eq!(time_of(FileTime(ticks_of(time))), Some(time));
        }
        assert_eq!(time_of(FileTime(0)), None);
        // Before 1601 has no FILETIME, and zero would mean "leave it".
        let early = TimeModel {
            secs: i64::MIN,
            nanos: 0,
        };
        assert_eq!(ticks_of(early), 1);
    }

    #[test]
    fn basic_information_changes_only_what_is_given() {
        let time = TimeModel { secs: 0, nanos: 0 };
        let buffer = basic(None, Some(time), 0x80);
        assert_eq!(buffer.len(), 40);
        assert_eq!(&buffer[..16], &[0; 16]);
        assert_eq!(&buffer[16..24], &ticks_of(time).to_le_bytes());
        assert_eq!(&buffer[32..36], &0x80_u32.to_le_bytes());
    }

    #[test]
    fn a_rename_names_the_new_path_on_the_wire() {
        let buffer = rename_to(r"a/b\c", true);
        assert_eq!(buffer[0], 1);
        let length = u32::from_le_bytes(buffer[16..20].try_into().unwrap()) as usize;
        let (pairs, _) = buffer[20..20 + length].as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), "a\\b\u{F026}c");
        assert!(rename_to("x", false).len() >= 24);
        assert_eq!(rename_to("x", false)[0], 0);
    }

    #[test]
    fn a_link_is_told_from_a_file_with_a_reparse_point_of_its_own() {
        let reparse = FileAttributes::REPARSE_POINT;
        // IO_REPARSE_TAG_SYMLINK and IO_REPARSE_TAG_MOUNT_POINT, then IO_REPARSE_TAG_DEDUP (MS-FSCC 2.1.2.1).
        assert!(names_another(reparse, 0xA000_000C));
        assert!(names_another(reparse, 0xA000_0003));
        assert!(!names_another(reparse, 0x8000_0013));
        assert!(!names_another(0, 0xA000_000C));
    }

    #[test]
    fn open_options_become_access_and_disposition() {
        let of = |options: OpenModel| open_as(&options).unwrap();
        let read = of(OpenModel {
            read: true,
            ..OpenModel::default()
        });
        assert_eq!(read.access & FileAccessMask::FILE_WRITE_DATA, 0);
        assert!(matches!(read.disposition, CreateDisposition::FileOpen));

        let new = of(OpenModel {
            write: true,
            create_new: true,
            create: true,
            ..OpenModel::default()
        });
        assert_ne!(new.access & FileAccessMask::FILE_WRITE_DATA, 0);
        assert!(matches!(new.disposition, CreateDisposition::FileCreate));

        let append = of(OpenModel {
            append: true,
            create: true,
            ..OpenModel::default()
        });
        assert_eq!(append.access & FileAccessMask::FILE_WRITE_DATA, 0);
        assert_ne!(append.access & FileAccessMask::FILE_APPEND_DATA, 0);
        assert!(matches!(append.disposition, CreateDisposition::FileOpenIf));

        let error = open_as(&OpenModel {
            read: true,
            truncate: true,
            ..OpenModel::default()
        })
        .err()
        .unwrap();
        assert_eq!(failure_kind(&error), Some(word::INVALID));
    }
}
