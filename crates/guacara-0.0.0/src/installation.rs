//! The id this installation gives the servers its providers ask for one ([`SettingUse::InstallationId`]): one UUID in a file.

use core::time::Duration;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread::sleep;

use guacara_api::SettingUse;
use guacara_api::guatiao::{Map, TryAsMut, Value};

/// How often a file that another program is still writing is read again, and how long after.
const READS: usize = 10;
const BETWEEN: Duration = Duration::from_millis(20);

/// The file with the id, and the id once it was read or made.
pub(crate) struct Installation {
    file: PathBuf,
    id: Mutex<Option<String>>,
}

impl Installation {
    pub(crate) fn new(file: PathBuf) -> Self {
        Self {
            file,
            id: Mutex::new(None),
        }
    }

    /// Gives `settings` the id where `schema` has a setting for it and they leave it out. A file that cannot be read or made is
    /// said in the log, and the provider does as it does without.
    pub(crate) fn fill(&self, schema: &Value, settings: &mut Value) {
        let Some(key) = SettingUse::InstallationId.find(schema) else {
            return;
        };
        let Some(settings) = TryAsMut::<Map>::try_as_mut(settings) else {
            return;
        };
        if settings
            .get(&key)
            .is_some_and(|value| *value != Value::null())
        {
            return;
        }
        match self.id() {
            Ok(id) => settings.set(&key, id.as_str()),
            Err(why) => tracing::warn!(
                file = %self.file.display(),
                "the id of this installation is not kept, so a server may see a new device: {why}"
            ),
        }
    }

    fn id(&self) -> Result<String, String> {
        let mut kept = self.id.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(id) = kept.as_ref() {
            return Ok(id.clone());
        }
        let id = open_or_make(&self.file)?;
        *kept = Some(id.clone());
        Ok(id)
    }
}

/// The id `file` holds, made there when there is no such file. One that holds something else is left as it is.
fn open_or_make(file: &Path) -> Result<String, String> {
    let said = |error: std::io::Error| error.kind().to_string();
    if let Some(folder) = file
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        fs::create_dir_all(folder).map_err(said)?;
    }
    match OpenOptions::new().write(true).create_new(true).open(file) {
        Ok(mut made) => {
            let id = uuid().ok_or("the system gave no randomness")?;
            writeln!(made, "{id}").map_err(said)?;
            return Ok(id);
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(said(error)),
    }
    for _ in 0..READS {
        let text = fs::read_to_string(file).map_err(said)?;
        let id = text.trim();
        if is_uuid(id) {
            return Ok(id.to_ascii_lowercase());
        }
        if text.ends_with('\n') {
            break;
        }
        sleep(BETWEEN);
    }
    Err("the file holds something else than an id".to_owned())
}

/// A random (version 4) UUID.
fn uuid() -> Option<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(36);
    for (at, byte) in bytes.iter().enumerate() {
        if matches!(at, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        id.push(char::from_digit(u32::from(byte >> 4), 16)?);
        id.push(char::from_digit(u32::from(byte & 0x0f), 16)?);
    }
    Some(id)
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("guacara-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn one_id_is_made_and_kept_however_many_ask_at_once() {
        let dir = Dir::new("installation");
        let file = dir.0.join("made for it").join("id");
        let ids: Vec<String> = std::thread::scope(|scope| {
            let asked: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| open_or_make(&file).unwrap()))
                .collect();
            asked.into_iter().map(|one| one.join().unwrap()).collect()
        });
        assert!(is_uuid(&ids[0]) && ids[0].as_bytes()[14] == b'4', "{ids:?}");
        assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
        assert_ne!(uuid(), uuid());
    }

    #[test]
    fn a_file_that_holds_something_else_is_left_alone() {
        let dir = Dir::new("installation-other");
        let file = dir.0.join("id");
        for held in ["notes\n", ""] {
            fs::write(&file, held).unwrap();
            assert!(open_or_make(&file).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), held);
        }
    }
}
