//! The files of the test's ssh machine: a few, by their whole paths, in one folder and in memory.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode, Version,
};
use russh_sftp::server::Handler;

/// The folder they are in.
pub const FOLDER: &str = "/home/ana";

pub type Files = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

pub struct Sftp {
    files: Files,
    /// What is open: a file by its path, or the names of a folder that are still to be told.
    open: HashMap<String, (String, Vec<File>)>,
    next: u64,
}

impl Sftp {
    pub fn new(files: Files) -> Self {
        Self {
            files,
            open: HashMap::new(),
            next: 0,
        }
    }

    fn look(&self, path: &str) -> Result<FileAttributes, StatusCode> {
        let is_folder = path == "/" || path == "/home" || path == FOLDER;
        let size = match self.files.lock().unwrap().get(path) {
            Some(bytes) => bytes.len() as u64,
            None if is_folder => 0,
            None => return Err(StatusCode::NoSuchFile),
        };
        Ok(FileAttributes {
            size: Some(size),
            permissions: Some(if is_folder { 0o040_755 } else { 0o100_644 }),
            mtime: Some(1),
            atime: Some(1),
            ..FileAttributes::default()
        })
    }

    fn opened(&mut self, id: u32, path: String, names: Vec<File>) -> Handle {
        self.next += 1;
        let handle = self.next.to_string();
        self.open.insert(handle.clone(), (path, names));
        Handle {
            id,
            handle: SftpHandle::from(handle),
        }
    }

    fn path(&self, handle: &SftpHandle) -> Result<String, StatusCode> {
        let open = self.open.get(&key(handle));
        open.map(|open| open.0.clone()).ok_or(StatusCode::Failure)
    }
}

fn key(handle: &SftpHandle) -> String {
    String::from_utf8_lossy(handle.as_bytes()).into_owned()
}

fn done(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: "en-US".to_owned(),
    }
}

impl Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let attrs = self.look(&path.to_string())?;
        Ok(Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.stat(id, path).await
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        let attrs = self.look(&self.path(&handle)?)?;
        Ok(Attrs { id, attrs })
    }

    async fn setstat(
        &mut self,
        id: u32,
        _: SftpString,
        _: FileAttributes,
    ) -> Result<Status, StatusCode> {
        Ok(done(id))
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        _: SftpHandle,
        _: FileAttributes,
    ) -> Result<Status, StatusCode> {
        Ok(done(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        let path = path.to_string();
        let paths: Vec<String> = self.files.lock().unwrap().keys().cloned().collect();
        let mut names = Vec::new();
        for file in paths {
            if let Some((folder, name)) = file.rsplit_once('/')
                && folder == path
            {
                names.push(File::new(name.to_owned(), self.look(&file)?));
            }
        }
        self.look(&path)?;
        Ok(self.opened(id, path, names))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        let open = self.open.get_mut(&key(&handle));
        let files = std::mem::take(&mut open.ok_or(StatusCode::Failure)?.1);
        if files.is_empty() {
            return Err(StatusCode::Eof);
        }
        Ok(Name { id, files })
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        how: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        let path = path.to_string();
        if how.contains(OpenFlags::CREATE) {
            let mut files = self.files.lock().unwrap();
            let there = files.contains_key(&path);
            if there && how.contains(OpenFlags::EXCLUDE) {
                return Err(StatusCode::Failure);
            }
            if !there || how.contains(OpenFlags::TRUNCATE) {
                files.insert(path.clone(), Vec::new());
            }
        }
        self.look(&path)?;
        Ok(self.opened(id, path, Vec::new()))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        let path = self.path(&handle)?;
        let files = self.files.lock().unwrap();
        let bytes = files.get(&path).ok_or(StatusCode::NoSuchFile)?;
        let rest = bytes.get(offset as usize..).unwrap_or_default();
        if rest.is_empty() {
            return Err(StatusCode::Eof);
        }
        let data = rest[..rest.len().min(len as usize)].to_vec();
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        let path = self.path(&handle)?;
        let mut files = self.files.lock().unwrap();
        let bytes = files.get_mut(&path).ok_or(StatusCode::NoSuchFile)?;
        let from = offset as usize;
        bytes.resize(bytes.len().max(from + data.len()), 0);
        bytes[from..from + data.len()].copy_from_slice(&data);
        Ok(done(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.open.remove(&key(&handle));
        Ok(done(id))
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        let gone = self.files.lock().unwrap().remove(&path.to_string());
        gone.map(|_| done(id)).ok_or(StatusCode::NoSuchFile)
    }

    async fn rename(
        &mut self,
        id: u32,
        from: SftpString,
        to: SftpString,
    ) -> Result<Status, StatusCode> {
        let mut files = self.files.lock().unwrap();
        let to = to.to_string();
        if files.contains_key(&to) {
            return Err(StatusCode::Failure);
        }
        let bytes = files.remove(&from.to_string());
        files.insert(to, bytes.ok_or(StatusCode::NoSuchFile)?);
        Ok(done(id))
    }
}
