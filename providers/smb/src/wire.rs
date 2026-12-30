// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The requests of a file, on a handle that is the caller's: smb2's messages, for what its path-based calls do not give
//! (one handle that reads and writes at offsets, an open that does or does not follow a link, and a change made on the
//! very handle that was looked at).

use smb2::client::connection::{CompoundOp, Frame};
use smb2::msg::close::CloseRequest;
use smb2::msg::create::{
    CreateDisposition, CreateRequest, CreateResponse, ImpersonationLevel, ShareAccess,
};
use smb2::msg::directory_info::{self, DirectoryInfoEntry};
use smb2::msg::flush::FlushRequest;
use smb2::msg::query_directory::{
    FileInformationClass, QueryDirectoryFlags, QueryDirectoryRequest, QueryDirectoryResponse,
};
use smb2::msg::query_info::{InfoType, QueryInfoRequest, QueryInfoResponse};
use smb2::msg::read::{ReadRequest, ReadResponse};
use smb2::msg::set_info::SetInfoRequest;
use smb2::msg::write::{WriteRequest, WriteResponse};
use smb2::pack::{Pack, ReadCursor, Unpack};
use smb2::types::flags::FileAccessMask;
use smb2::types::status::NtStatus;
use smb2::types::{Command, CreditCharge, FileId, OplockLevel};

use crate::errors::{Fail, of_smb, of_status};
use crate::link::Live;
use crate::settings::CREDIT_BYTES;

/// Create options (MS-SMB2 2.2.13).
pub(crate) const DIRECTORY_FILE: u32 = 0x0000_0001;
pub(crate) const NON_DIRECTORY_FILE: u32 = 0x0000_0040;
/// Open a link itself, not what it points at.
pub(crate) const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// File information classes (MS-FSCC 2.4).
pub(crate) const BASIC_INFORMATION: u8 = 4;
pub(crate) const STANDARD_INFORMATION: u8 = 5;
pub(crate) const RENAME_INFORMATION: u8 = 10;
pub(crate) const DISPOSITION_INFORMATION: u8 = 13;
pub(crate) const END_OF_FILE_INFORMATION: u8 = 20;
pub(crate) const ATTRIBUTE_TAG_INFORMATION: u8 = 35;

/// Other opens may read, write, rename and delete while this one is held.
pub(crate) const SHARE_ALL: u32 =
    ShareAccess::FILE_SHARE_READ | ShareAccess::FILE_SHARE_WRITE | ShareAccess::FILE_SHARE_DELETE;

/// How a name is opened.
#[derive(Clone, Copy)]
pub(crate) struct Open {
    pub(crate) access: u32,
    pub(crate) disposition: CreateDisposition,
    pub(crate) options: u32,
    pub(crate) share: u32,
}

impl Open {
    /// What exists, with `access` to it and its attributes, shared with everyone.
    pub(crate) fn existing(access: u32, options: u32) -> Self {
        Self {
            access: access | FileAccessMask::FILE_READ_ATTRIBUTES,
            disposition: CreateDisposition::FileOpen,
            options,
            share: SHARE_ALL,
        }
    }
}

fn charge(bytes: u32) -> CreditCharge {
    let credits = u64::from(bytes).div_ceil(CREDIT_BYTES).max(1);
    CreditCharge(u16::try_from(credits).unwrap_or(u16::MAX))
}

/// The answer's body, when the server did what was asked.
fn parsed<T: Unpack>(frame: &Frame, what: &str) -> Result<T, Fail> {
    if frame.header.status != NtStatus::SUCCESS {
        return Err(of_status(frame.header.status, what));
    }
    T::unpack(&mut ReadCursor::new(&frame.body)).map_err(|error| of_smb(&error, what))
}

impl Live {
    /// `path` of the share as a CREATE names it. A DFS share takes the server's and the share's name first
    /// (MS-SMB2 3.2.4.3).
    fn wire_name(&self, path: &str) -> String {
        let path = smb2::encode_path(path);
        if !self.tree.is_dfs {
            return path;
        }
        let server = self
            .tree
            .server
            .trim_start_matches('[')
            .trim_end_matches(']');
        if path.is_empty() {
            format!("{server}\\{}", self.tree.share_name)
        } else {
            format!("{server}\\{}\\{path}", self.tree.share_name)
        }
    }

    async fn request(
        &self,
        command: Command,
        body: &dyn Pack,
        bytes: u32,
        what: &str,
    ) -> Result<Frame, Fail> {
        self.conn
            .execute_with_credits(command, body, Some(self.tree.tree_id), charge(bytes))
            .await
            .map_err(|error| of_smb(&error, what))
    }

    fn create_request(&self, path: &str, open: Open) -> CreateRequest {
        CreateRequest {
            requested_oplock_level: OplockLevel::None,
            impersonation_level: ImpersonationLevel::Impersonation,
            desired_access: FileAccessMask::new(open.access | FileAccessMask::SYNCHRONIZE),
            file_attributes: 0,
            share_access: ShareAccess(open.share),
            create_disposition: open.disposition,
            create_options: open.options,
            name: self.wire_name(path),
            create_contexts: vec![],
        }
    }

    pub(crate) async fn create(
        &self,
        path: &str,
        open: Open,
        what: &str,
    ) -> Result<CreateResponse, Fail> {
        let request = self.create_request(path, open);
        let frame = self.request(Command::Create, &request, 0, what).await?;
        parsed(&frame, what)
    }

    /// What is at `path`, with the handle closed in the same round trip.
    pub(crate) async fn look(
        &self,
        path: &str,
        open: Open,
        what: &str,
    ) -> Result<CreateResponse, Fail> {
        let create = self.create_request(path, open);
        let close = CloseRequest {
            flags: 0,
            file_id: FileId::SENTINEL,
        };
        let op = |command, body| CompoundOp {
            command,
            body,
            tree_id: Some(self.tree.tree_id),
            credit_charge: CreditCharge(1),
        };
        let ops = [op(Command::Create, &create), op(Command::Close, &close)];
        let first = self
            .conn
            .execute_compound(&ops)
            .await
            .map_err(|error| of_smb(&error, what))?
            .into_iter()
            .next();
        match first {
            Some(Ok(frame)) => parsed(&frame, what),
            Some(Err(error)) => Err(of_smb(&error, what)),
            None => Err(of_smb(&smb2::Error::Disconnected, what)),
        }
    }

    /// Closes a handle. A failure is not told: there is nothing a caller could do about it.
    pub(crate) async fn close(&self, file_id: FileId) {
        let request = CloseRequest { flags: 0, file_id };
        let _ = self.request(Command::Close, &request, 0, "close").await;
    }

    pub(crate) async fn query(
        &self,
        file_id: FileId,
        class: u8,
        length: u32,
        what: &str,
    ) -> Result<Vec<u8>, Fail> {
        let request = QueryInfoRequest {
            info_type: InfoType::File,
            file_info_class: class,
            output_buffer_length: length,
            additional_information: 0,
            flags: 0,
            file_id,
            input_buffer: vec![],
        };
        let frame = self.request(Command::QueryInfo, &request, 0, what).await?;
        let response: QueryInfoResponse = parsed(&frame, what)?;
        Ok(response.output_buffer)
    }

    pub(crate) async fn set(
        &self,
        file_id: FileId,
        class: u8,
        buffer: Vec<u8>,
        what: &str,
    ) -> Result<(), Fail> {
        let request = SetInfoRequest {
            info_type: InfoType::File,
            file_info_class: class,
            additional_information: 0,
            file_id,
            buffer,
        };
        let frame = self.request(Command::SetInfo, &request, 0, what).await?;
        match frame.header.status {
            NtStatus::SUCCESS => Ok(()),
            status => Err(of_status(status, what)),
        }
    }

    /// One read of at most `length` bytes; empty at the end of the file.
    pub(crate) async fn read(
        &self,
        file_id: FileId,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>, Fail> {
        let request = ReadRequest {
            padding: 0x50,
            flags: 0,
            length,
            offset,
            file_id,
            minimum_count: 0,
            channel: 0,
            remaining_bytes: 0,
            read_channel_info: vec![],
        };
        let frame = self
            .request(Command::Read, &request, length, "read")
            .await?;
        if frame.header.status == NtStatus::END_OF_FILE {
            return Ok(Vec::new());
        }
        let response: ReadResponse = parsed(&frame, "read")?;
        Ok(response.data)
    }

    /// One write; answers the bytes the server took.
    pub(crate) async fn write(
        &self,
        file_id: FileId,
        offset: u64,
        data: &[u8],
    ) -> Result<u32, Fail> {
        let request = WriteRequest {
            data_offset: 0x70,
            offset,
            file_id,
            channel: 0,
            remaining_bytes: 0,
            write_channel_info_offset: 0,
            write_channel_info_length: 0,
            flags: 0,
            data: data.to_vec(),
        };
        let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let frame = self
            .request(Command::Write, &request, length, "write")
            .await?;
        let response: WriteResponse = parsed(&frame, "write")?;
        Ok(response.count)
    }

    pub(crate) async fn flush(&self, file_id: FileId) -> Result<(), Fail> {
        let request = FlushRequest { file_id };
        let frame = self.request(Command::Flush, &request, 0, "sync").await?;
        match frame.header.status {
            NtStatus::SUCCESS => Ok(()),
            status => Err(of_status(status, "sync")),
        }
    }

    /// The next entries of the directory open as `file_id`; empty at the end.
    pub(crate) async fn list(
        &self,
        file_id: FileId,
        restart: bool,
    ) -> Result<Vec<DirectoryInfoEntry>, Fail> {
        let class = FileInformationClass::FileBothDirectoryInformation;
        let request = QueryDirectoryRequest {
            file_information_class: class,
            flags: QueryDirectoryFlags(if restart {
                QueryDirectoryFlags::RESTART_SCANS
            } else {
                0
            }),
            file_index: 0,
            file_id,
            output_buffer_length: self.list_bytes,
            file_name: "*".to_owned(),
        };
        let frame = self
            .request(Command::QueryDirectory, &request, self.list_bytes, "list")
            .await?;
        if frame.header.status == NtStatus::NO_MORE_FILES {
            return Ok(Vec::new());
        }
        let response: QueryDirectoryResponse = parsed(&frame, "list")?;
        directory_info::parse_entries(class, &response.output_buffer)
            .map_err(|error| of_smb(&error, "list"))
    }
}
