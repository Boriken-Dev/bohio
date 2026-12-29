//! scrcpy's server on the phone: a program of the scrcpy project that is put there, started, and gone again when nobody
//! listens to it any more. What it sends and takes is the same from its version 4.0 on.

use std::io::{ErrorKind, Read};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::ProviderError;
use bohio_api::unavailable;

use crate::adb::{Fault, Phone, tools};

/// The version that is tried first when neither the settings nor the file's name say one. The server tells its own.
const FIRST_TRIED: &str = "4.0";

/// The name the scrcpy project gives the file.
const FILE: &str = "scrcpy-server";

/// The largest file that is taken for it.
const LARGEST: u64 = 16 * 1024 * 1024;

/// How much of what the server prints is kept.
const PRINTED: usize = 8 * 1024;

/// Where the server is on this machine.
#[derive(Debug, Clone, Default)]
pub(crate) struct Place {
    pub(crate) file: Option<String>,
    pub(crate) version: Option<String>,
}

/// What the server prints.
#[derive(Default)]
pub(crate) struct Printed {
    text: Mutex<(String, bool)>,
}

impl Printed {
    fn add(&self, more: &[u8]) {
        let mut text = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        if text.0.len() < PRINTED {
            text.0.push_str(&String::from_utf8_lossy(more));
        }
    }

    fn finish(&self) {
        self.text.lock().unwrap_or_else(PoisonError::into_inner).1 = true;
    }

    /// What the server complained about last, when it did.
    pub(crate) fn complaint(&self) -> Option<String> {
        complaint(&self.get().0)
    }

    /// What was printed, and whether the server ended.
    fn get(&self) -> (String, bool) {
        self.text
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A server that runs. It ends when this is let go of.
pub(crate) struct Server {
    process: TcpStream,
    /// The streams that were given out: whoever reads one of them stops then.
    streams: Vec<TcpStream>,
    pub(crate) printed: Arc<Printed>,
}

impl Server {
    /// Starts the server with `options` and opens `count` streams to it, in the order it gives them out.
    pub(crate) fn start(
        phone: &Phone,
        place: &Place,
        options: &str,
        count: usize,
    ) -> Result<(Self, Vec<TcpStream>), ProviderError> {
        let file = place.find()?;
        let data = file.read()?;
        let mut version = file.version(place.version.as_deref());
        let mut tries = 0;
        loop {
            tries += 1;
            let id = id();
            let there = format!("/data/local/tmp/bohio-scrcpy-{id:08x}.jar");
            phone.push(&data, &there)?;
            let command = format!(
                "exec:CLASSPATH={there} app_process / com.genymobile.scrcpy.Server {version} scid={id:08x} log_level=info tunnel_forward=true send_dummy_byte=false {options}"
            );
            let started = Self::run(phone, &command, id, count);
            let failure = match started {
                Ok(started) => return Ok(started),
                Err(failure) => failure,
            };
            // One that starts removes its file itself.
            let _ = phone.run(&format!("rm -f {there}"), 1024);
            match failure {
                Failure::Version(own) if tries == 1 && own != version => version = own,
                Failure::Version(own) => {
                    return Err(unavailable(&format!(
                        "scrcpy's server is version {own} and was called {version}"
                    )));
                }
                Failure::Other(error) => return Err(error),
            }
        }
    }

    fn run(
        phone: &Phone,
        command: &str,
        id: u32,
        count: usize,
    ) -> Result<(Self, Vec<TcpStream>), Failure> {
        let gone = |why: std::io::Error| unavailable(&format!("{}: {why}", phone.name()));
        let process = phone.open(command).map_err(ProviderError::from)?;
        let mut reader = process.try_clone().map_err(gone)?;
        let printed = Arc::new(Printed::default());
        let mut server = Self {
            process,
            streams: Vec::with_capacity(count),
            printed: Arc::clone(&printed),
        };
        std::thread::Builder::new()
            .name("scrcpy says".to_owned())
            .spawn(move || {
                let mut piece = [0; 1024];
                loop {
                    match reader.read(&mut piece) {
                        Ok(0) => break,
                        Ok(count) => printed.add(&piece[..count]),
                        Err(why) if why.kind() == ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                printed.finish();
            })
            .map_err(gone)?;
        let end = Instant::now() + phone.limit;
        let mut streams = Vec::with_capacity(count);
        while streams.len() < count {
            // Nothing listens there until the server is up.
            match phone.open(&format!("localabstract:scrcpy_{id:08x}")) {
                Ok(stream) => {
                    server.streams.push(stream.try_clone().map_err(gone)?);
                    streams.push(stream);
                }
                Err(Fault::Phone(error)) => return Err(Failure::Other(error)),
                Err(Fault::Service(_)) => {
                    let (said, ended) = server.printed.get();
                    if ended {
                        return Err(Failure::said(&said));
                    }
                    if Instant::now() >= end {
                        return Err(Failure::Other(unavailable(&format!(
                            "{}: scrcpy's server does not answer",
                            phone.name()
                        ))));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        Ok((server, streams))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        for stream in self.streams.iter().chain([&self.process]) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

enum Failure {
    /// The server is of this version.
    Version(String),
    Other(ProviderError),
}

impl From<ProviderError> for Failure {
    fn from(error: ProviderError) -> Self {
        Self::Other(error)
    }
}

impl Failure {
    fn said(said: &str) -> Self {
        if let Some(version) = own_version(said) {
            return Self::Version(version);
        }
        let last = || said.lines().rfind(|line| !line.trim().is_empty()).map(told);
        let words = complaint(said)
            .or_else(last)
            .unwrap_or_else(|| "it said nothing".to_owned());
        Self::Other(unavailable(&format!(
            "scrcpy's server ended at once: {words}"
        )))
    }
}

/// The version in the server's words for one that does not match.
fn own_version(said: &str) -> Option<String> {
    let (_, rest) = said.split_once("server version (")?;
    let (version, _) = rest.split_once(')')?;
    is_version(version).then(|| version.to_owned())
}

/// It stands in a command.
fn is_version(text: &str) -> bool {
    (1..=32).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+_".contains(&byte))
}

fn complaint(said: &str) -> Option<String> {
    said.lines()
        .rfind(|line| line.contains("ERROR") || line.contains("Exception"))
        .map(told)
}

/// A line of the server's as it is told to a person.
fn told(line: &str) -> String {
    let words = line.trim().trim_start_matches("[server] ERROR: ");
    words
        .replace(char::is_control, " ")
        .chars()
        .take(300)
        .collect()
}

/// A number that no other session of the phone has.
fn id() -> u32 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let random = RandomState::new().build_hasher().finish();
    // The server reads it as a number with a sign.
    (random as u32) & 0x7fff_ffff
}

struct File(PathBuf);

impl Place {
    /// Checks what stands in a command.
    pub(crate) fn check(&self) -> Result<(), ProviderError> {
        match &self.version {
            Some(version) if !is_version(version) => {
                Err(crate::refuse("server_version is a version, such as 4.0"))
            }
            _ => Ok(()),
        }
    }

    fn find(&self) -> Result<File, ProviderError> {
        if let Some(named) = &self.file {
            return Ok(File(PathBuf::from(named)));
        }
        let mut folders = tools();
        if let Some(path) = std::env::var_os("PATH") {
            folders.extend(std::env::split_paths(&path));
        }
        // Where packages put it.
        folders.extend(
            [
                "/usr/share/scrcpy",
                "/usr/local/share/scrcpy",
                "/opt/homebrew/share/scrcpy",
            ]
            .map(PathBuf::from),
        );
        folders
            .into_iter()
            .map(|folder| folder.join(FILE))
            .find(|file| file.is_file())
            .map(File)
            .ok_or_else(|| {
                unavailable(
                    "scrcpy's server is not on this machine: it comes with scrcpy, as the file scrcpy-server. Name it with `server_file`",
                )
            })
    }
}

impl File {
    fn read(&self) -> Result<Vec<u8>, ProviderError> {
        let wrong = |why: &dyn std::fmt::Display| {
            unavailable(&format!("scrcpy's server, {}: {why}", self.0.display()))
        };
        let file = std::fs::File::open(&self.0).map_err(|why| wrong(&why))?;
        let mut data = Vec::new();
        file.take(LARGEST + 1)
            .read_to_end(&mut data)
            .map_err(|why| wrong(&why))?;
        // It is an archive, as every Android program is.
        if data.len() as u64 > LARGEST || !data.starts_with(b"PK") {
            return Err(wrong(&"this is not scrcpy's server"));
        }
        Ok(data)
    }

    /// The version to call it by: `named`, or the one in the file's name (`scrcpy-server-v4.0`).
    fn version(&self, named: Option<&str>) -> String {
        let inside = self.0.file_name().and_then(|name| name.to_str());
        let inside = inside
            .and_then(|name| name.split_once("-v"))
            .map(|(_, version)| version.trim_end_matches(".jar"));
        named
            .or(inside.filter(|version| is_version(version)))
            .unwrap_or(FIRST_TRIED)
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_tells_its_version() {
        let said = "[server] ERROR: Exception on thread Thread[main,5,main]\njava.lang.IllegalArgumentException: The server version (5.2) does not match the client (4.0)\n\tat com.genymobile";
        assert_eq!(own_version(said).as_deref(), Some("5.2"));
        assert_eq!(own_version("server version (5; rm -rf /)"), None);
        assert_eq!(own_version("Killed"), None);
    }

    #[test]
    fn the_version_is_in_the_name_of_a_downloaded_file() {
        let version = |name: &str, named| File(PathBuf::from(name)).version(named);
        assert_eq!(version("/x/scrcpy-server-v5.2", None), "5.2");
        assert_eq!(version("/x/scrcpy-server-v3.1.jar", None), "3.1");
        assert_eq!(version("/x/scrcpy-server", None), FIRST_TRIED);
        assert_eq!(version("/x/scrcpy-server-v5.2", Some("6.0")), "6.0");
    }

    #[test]
    fn the_line_that_matters_is_told() {
        let said = "[server] INFO: Device: x\n[server] ERROR: Could not find any encoder\n";
        assert_eq!(complaint(said).unwrap(), "Could not find any encoder");
        assert_eq!(complaint("[server] INFO: Device: x\n"), None);
    }
}
