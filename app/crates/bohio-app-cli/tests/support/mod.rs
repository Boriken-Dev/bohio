//! A `BOHIO_APP_HOME` of the test's own, the command line run over it, and a person who answers as told.

#![allow(dead_code)]

pub mod node;
#[path = "../../../bohio-app/tests/common/sftp.rs"]
pub mod sftp;
#[path = "../../../bohio-app/tests/common/ssh.rs"]
pub mod ssh;

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use bohio_app_cli::{Ask, Cli, Input, Places, Start, World};
use bohio_app_collection::{Collection, Connection, Folder, Host, Record, Setup};
use clap::Parser;
use guatiao::Value;

pub const WAIT: Duration = Duration::from_secs(30);

/// A folder that is `BOHIO_APP_HOME`, gone with the test.
pub struct Home {
    pub folder: tempfile::TempDir,
}

impl Home {
    pub fn new() -> Self {
        Self {
            folder: tempfile::tempdir().expect("a folder"),
        }
    }

    pub fn path(&self) -> &Path {
        self.folder.path()
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.path().join(name)
    }

    pub fn places(&self) -> Places {
        let home = self.path().as_os_str().to_owned();
        Places::find(None, |name| {
            (name == "BOHIO_APP_HOME").then(|| home.clone())
        })
        .expect("places")
    }

    /// The collection in it, made when there is none.
    pub fn collection(&self) -> Collection {
        let location = Setup::default()
            .collection(&self.places().collection_file())
            .expect("a location");
        Collection::open(location).expect("it opens")
    }

    pub fn keep(&self, record: Record) {
        self.collection().save(&record, None).expect("it is kept");
    }

    /// Nothing is in it.
    pub fn is_empty(&self) -> bool {
        std::fs::read_dir(self.path())
            .expect("the folder")
            .next()
            .is_none()
    }

    /// The binary over this folder, with no environment of whoever runs the test that changes what it does, and no
    /// console of theirs.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bohio-app-cli"));
        command
            .args(args)
            .env("BOHIO_APP_HOME", self.path())
            .env_remove("BOHIO_APP_CONFIG")
            .env_remove("BOHIO_APP_LOG")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            // DETACHED_PROCESS: it has no console to ask at, and opens no window.
            std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0000_0008);
        }
        command
    }

    /// Runs the binary to its end.
    pub fn binary(&self, args: &[&str]) -> Said {
        Said::from(self.command(args).output().expect("it runs"))
    }
}

/// What a run said.
#[derive(Debug)]
pub struct Said {
    pub status: i32,
    pub out: String,
    pub err: String,
    /// What the app was started with, each time.
    pub started: Vec<Vec<String>>,
}

impl From<Output> for Said {
    fn from(output: Output) -> Self {
        Self {
            status: output.status.code().expect("a status"),
            out: String::from_utf8(output.stdout).expect("text"),
            err: String::from_utf8(output.stderr).expect("text"),
            started: Vec::new(),
        }
    }
}

/// A person who answers each question with the next of their answers, and gives up when there are none.
#[derive(Default)]
pub struct Person {
    pub answers: VecDeque<&'static str>,
    /// All they were told and asked.
    pub heard: String,
    /// The prompts whose answers were not to be shown.
    pub hidden: Vec<String>,
}

impl Person {
    pub fn answering(answers: impl IntoIterator<Item = &'static str>) -> Self {
        Self {
            answers: answers.into_iter().collect(),
            ..Self::default()
        }
    }
}

impl Ask for Person {
    fn tell(&mut self, words: &str) {
        self.heard.push_str(words);
        self.heard.push('\n');
    }

    fn line(&mut self, prompt: &str, secret: bool) -> Option<String> {
        self.tell(prompt);
        if secret {
            self.hidden.push(prompt.to_owned());
        }
        self.answers.pop_front().map(str::to_owned)
    }
}

/// Stands for the app, which no test starts: what it would be started with is kept.
#[derive(Default)]
pub struct NoApp(pub Vec<Vec<String>>);

impl Start for NoApp {
    fn start(&mut self, arguments: &[std::ffi::OsString]) -> Result<(), String> {
        let text = arguments
            .iter()
            .map(|each| each.to_string_lossy().into_owned());
        self.0.push(text.collect());
        Ok(())
    }
}

/// What the library says as it runs, to be read while it goes on.
#[derive(Clone, Default)]
pub struct Shared(pub Arc<Mutex<Vec<u8>>>);

impl Shared {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("whole")).into_owned()
    }

    /// Waits for `words` to have been said.
    pub fn until(&self, words: &str) {
        until(&format!("{words:?} was not said: {}", self.text()), || {
            self.text().contains(words)
        });
    }
}

impl Write for Shared {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("whole").extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn until(failure: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < end, "{failure}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A pipe that gives `text` and then ends.
pub fn typed(text: &str) -> Input {
    Input::Pipe(Box::new(io::Cursor::new(text.as_bytes().to_vec())))
}

/// A pipe that stays open, with nothing in it, until the sender is dropped.
pub fn open_pipe() -> (mpsc::Sender<()>, Input) {
    struct Held(mpsc::Receiver<()>);
    impl Read for Held {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }
    let (keep, held) = mpsc::channel();
    (keep, Input::Pipe(Box::new(Held(held))))
}

/// Runs the library over `home`, ended by force if it takes too long.
pub fn run(home: &Home, args: &[&str], person: Option<&mut Person>, input: Input) -> Said {
    let stop = Arc::new(AtomicBool::new(false));
    run_until(home, args, person, input, &stop)
}

pub fn run_until(
    home: &Home,
    args: &[&str],
    person: Option<&mut Person>,
    input: Input,
    stop: &Arc<AtomicBool>,
) -> Said {
    let cli =
        Cli::try_parse_from(std::iter::once(&"bohio-app-cli").chain(args)).expect("it parses");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut app = NoApp::default();
    let (over, ended) = mpsc::channel::<()>();
    let late = Arc::clone(stop);
    let watch = thread::spawn(move || {
        if ended.recv_timeout(WAIT) == Err(mpsc::RecvTimeoutError::Timeout) {
            late.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    });
    let status = bohio_app_cli::run(
        &cli,
        &home.places(),
        World {
            out: &mut out,
            err: &mut err,
            ask: person.map(|person| person as &mut dyn Ask),
            app: &mut app,
            input,
            stop: Arc::clone(stop),
        },
    );
    drop(over);
    let late = watch.join().expect("the watch");
    let said = Said {
        status: i32::from(status),
        out: String::from_utf8_lossy(&out).into_owned(),
        err: String::from_utf8_lossy(&err).into_owned(),
        started: app.0,
    };
    assert!(!late, "it did not end: {said:?}");
    said
}

pub fn folder(id: &str, name: &str, parent: Option<&str>) -> Record {
    let mut row = Folder::default();
    row.id = id.to_owned();
    row.name = name.to_owned();
    row.parent = parent.map(str::to_owned);
    Record::Folder(row)
}

pub fn host(id: &str, name: &str, address: &str, parent: Option<&str>) -> Host {
    let mut row = Host::default();
    row.id = id.to_owned();
    row.name = name.to_owned();
    row.address = Some(address.to_owned());
    row.parent = parent.map(str::to_owned);
    row
}

pub fn connection(id: &str, name: &str, scheme: &str, parent: Option<&str>) -> Connection {
    let mut row = Connection::default();
    row.id = id.to_owned();
    row.name = name.to_owned();
    row.scheme = scheme.to_owned();
    row.parent = parent.map(str::to_owned);
    row
}

/// A connection to `server` that takes nothing of whoever runs the test: no agent, key or known hosts of theirs.
pub fn ssh_connection(home: &Home, id: &str, name: &str, server: &ssh::FakeSsh) -> Connection {
    let mut row = connection(id, name, "ssh", None);
    row.address = Some(server.address.ip().to_string());
    row.port = Some(server.address.port());
    row.username = Some(ssh::USER.to_owned());
    let nothing = |file: &str| Value::from(home.file(file).to_str().expect("a path"));
    let options = [
        ("agent", Value::from(false)),
        ("known_hosts", nothing("known_hosts")),
        ("identity", nothing("no_key")),
    ];
    for (option, value) in options {
        row.options.insert(option.to_owned(), value);
    }
    row
}
