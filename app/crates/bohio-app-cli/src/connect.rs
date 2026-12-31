//! A terminal on a machine, in this console or through pipes; a screen is the app's.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{io, thread};

use bohio_app::model::{Ending, Event, Open, Question, Reply, Surface};
use bohio_app::{BohioApp, Error, Session};
use bohio_app_collection::{Connection, Shelf, Typed};

use crate::console::{self, Keyboard, Output, Raw};
use crate::editor::{Asked, Editor, Escapes, Line};
use crate::questions::{self, Answer};
use crate::{
    Ask, ConnectArgs, Escape, Failure, INTERRUPTED, Input, Places, World, kept, list, text,
};

/// The longest the run waits for an event before it looks at the size, the escape and the signal.
const PAUSE: Duration = Duration::from_millis(50);
/// The longest an end that was asked for is waited for.
const TO_END: Duration = Duration::from_secs(5);
/// `ctrl-]`.
const USUAL_ESCAPE: u8 = 0x1d;

/// Where what the person named is opened.
enum Target {
    Here(Here),
    /// In the app, which is told this.
    App(Vec<OsString>),
}

/// What is opened in this console.
enum Here {
    Saved { id: String, surface: Surface },
    Address(String),
}

pub(crate) fn connect(
    places: &Places,
    args: &ConnectArgs,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let target = match find(places, args, world)? {
        Target::App(told) => return show(places, told, world),
        Target::Here(target) => target,
    };
    let console = matches!(world.input, Input::Console);
    if !console && !args.terminal {
        return Err(Failure::usage(
            "connect opens a terminal in a console, and input or output is not one; \
             --terminal passes the bytes through as they are",
        ));
    }
    // Only keys that a person types have an escape.
    let escape = match console {
        true => escape_of(places, args.escape)?,
        false => None,
    };
    places.prepare()?;
    let core = BohioApp::new(&places.settings()).map_err(Failure::failed)?;
    let size = console.then(console::size).flatten();
    let (id, address) = match target {
        Here::Saved { id, surface } => {
            let id = core
                .open_saved_showing(&id, sized(surface, size))
                .map_err(Failure::failed)?;
            (id, None)
        }
        Here::Address(address) => {
            let surface = sized(terminal(), size);
            let id = core
                .open(Open::new(&address, surface))
                .map_err(|error| match error {
                    Error::BadRequest(why) => Failure::usage(format!(
                        "no connection is named {}, and as an address it does not open: {why}",
                        quoted(&address)
                    )),
                    error => Failure::failed(error),
                })?;
            (id, Some(address))
        }
    };
    Run {
        core: &core,
        id,
        escape,
        console,
        size,
    }
    .follow(address.as_deref(), world)
}

/// The key `flag` names, else the one `bohio-app.cfg` does, else `ctrl-]`.
fn escape_of(places: &Places, flag: Option<Escape>) -> Result<Option<u8>, Failure> {
    if let Some(Escape(key)) = flag {
        return Ok(key);
    }
    // A file that does not read was told of when what is kept was looked for.
    let Some(text) = places.setup().ok().and_then(|setup| setup.escape) else {
        return Ok(Some(USUAL_ESCAPE));
    };
    let Escape(key) = text
        .parse()
        .map_err(|why| Failure::usage(format!("escape in bohio-app.cfg: {why}")))?;
    Ok(key)
}

/// Has the app open what `what` says.
fn show(places: &Places, what: Vec<OsString>, world: &mut World<'_>) -> Result<u8, Failure> {
    let mut told = Vec::new();
    if let Some(config) = &places.config {
        told.extend(["--config".into(), config.clone().into_os_string()]);
    }
    told.extend(what);
    world.app.start(&told).map_err(Failure::failed)?;
    Ok(0)
}

/// The kept connection or the address `args` name.
fn find(places: &Places, args: &ConnectArgs, world: &mut World<'_>) -> Result<Target, Failure> {
    let shelf = match kept::existing(places).and_then(|kept| match kept {
        Some(collection) => kept::shelf(&collection),
        None => Ok(Shelf::default()),
    }) {
        Ok(shelf) => shelf,
        // An address opens without what is kept.
        Err(failure) if args.id.is_none() => {
            let why = text::clean(&failure.words);
            writeln!(
                world.err,
                "bohio-app-cli: what is kept cannot be read: {why}"
            )?;
            Shelf::default()
        }
        Err(failure) => return Err(failure),
    };
    let named = |connection: &&Connection| Some(&connection.name) == args.target.as_ref();
    if let Some(id) = &args.id {
        let Some(connection) = shelf.connections.get(id) else {
            let words = format!("no connection has the id {}", text::clean(id));
            return Err(Failure::usage(words));
        };
        if args.target.is_some() && !named(&connection) {
            return Err(Failure::usage(format!(
                "the connection with that id is named {}",
                text::clean(&connection.name)
            )));
        }
        return saved(&shelf, connection, args);
    }
    let found: Vec<&Connection> = shelf.connections.values().filter(named).collect();
    let address = args.target.clone().unwrap_or_default();
    match found.as_slice() {
        [] => {}
        [connection] => return saved(&shelf, connection, args),
        several => {
            let rows: Vec<Vec<String>> = several
                .iter()
                .map(|connection| {
                    let resolved = shelf.resolve(connection);
                    let folder = kept::path(&shelf, connection.parent.as_deref());
                    [&connection.id, &folder, &list::address(&resolved)]
                        .map(|cell| text::clean(cell))
                        .to_vec()
                })
                .collect();
            return Err(Failure::usage(format!(
                "several connections are named {}; say which with --id:\n{}",
                text::clean(&address),
                text::table(&rows).trim_end()
            )));
        }
    }
    match Typed::read(&address) {
        Ok(typed) if !typed.left_out.is_empty() => {
            return Err(Failure::usage(
                "an address with a secret in it is not taken here; leave it out and it is asked for",
            ));
        }
        // What may hold a password, before an `@` or among its options, is not said back.
        Err(_) if address.contains(['@', '?', '=']) => {
            return Err(Failure::usage(
                "no connection has that name, and as an address it does not read",
            ));
        }
        _ => {}
    }
    // No host has a space in it, so this was meant as a name.
    if !address.contains("://") && address.contains(char::is_whitespace) {
        let words = format!("no connection is named {}", quoted(&address));
        return Err(Failure::usage(words));
    }
    let screen = matches!(
        bohio_app::usual_surface(&address),
        Surface::Desktop { .. }
    );
    if args.gui || (screen && !args.terminal) {
        // What does not read may hold a secret, which goes on no command line.
        if let Err(why) = Typed::read(&address) {
            return Err(Failure::usage(format!(
                "no connection is named {}, and as an address it does not open: {why}",
                quoted(&address)
            )));
        }
        let mut told: Vec<OsString> = Vec::new();
        if screen {
            told.push("--screen".into());
        }
        told.push(address.into());
        return Ok(Target::App(told));
    }
    if screen && !bohio_app::has_a_terminal(&address) {
        return Err(no_terminal(&quoted(&address)));
    }
    Ok(Target::Here(Here::Address(address)))
}

fn saved(shelf: &Shelf, connection: &Connection, args: &ConnectArgs) -> Result<Target, Failure> {
    let resolved = shelf.resolve(connection);
    let request = bohio_app::request_of(&resolved).map_err(Failure::failed)?;
    let screen = matches!(request.surface, Surface::Desktop { .. });
    if args.gui || (screen && !args.terminal) {
        // By its id alone: the app reads what is kept for itself.
        return Ok(Target::App(vec![
            "--id".into(),
            connection.id.clone().into(),
        ]));
    }
    let surface = match request.surface {
        // A machine that has both has a terminal whatever its connection is set to show.
        Surface::Desktop { .. } if bohio_app::has_a_terminal(&request.address) => terminal(),
        Surface::Desktop { .. } => return Err(no_terminal(&text::clean(&connection.name))),
        surface => surface,
    };
    Ok(Target::Here(Here::Saved {
        id: connection.id.clone(),
        surface,
    }))
}

fn no_terminal(what: &str) -> Failure {
    Failure::failed(format!(
        "{what} shows a screen and has no terminal; without --terminal the Bohío app opens it"
    ))
}

/// `address` for a message, unless it may hold a password.
fn quoted(address: &str) -> String {
    if address.contains('@') {
        "that".to_owned()
    } else {
        text::clean(address)
    }
}

fn terminal() -> Surface {
    Surface::Terminal {
        shell: None,
        folder: None,
        term: None,
        columns: None,
        rows: None,
    }
}

/// `surface`, starting as large as the console.
fn sized(mut surface: Surface, size: Option<(u16, u16)>) -> Surface {
    if let (Surface::Terminal { columns, rows, .. }, Some((wide, high))) = (&mut surface, size) {
        *columns = Some(wide);
        *rows = Some(high);
    }
    surface
}

/// Where the keys go while the person is asked something in the middle of a session.
type Aside = Arc<Mutex<Option<Sender<Vec<u8>>>>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes what is typed, or what comes through the pipe, to the machine until there is no more of it.
fn pass(
    session: &Session,
    mut read: impl FnMut() -> Option<Vec<u8>>,
    escape: Option<u8>,
    aside: &Aside,
    asked: &Sender<Asked>,
    escaped: &AtomicBool,
    sent: &AtomicU64,
) {
    let mut escapes = Escapes::new(escape);
    while let Some(typed) = read() {
        if let Some(asking) = &*lock(aside) {
            // The question may be over already, and then the keys have nowhere to go.
            let _ = asking.send(typed);
            continue;
        }
        let (send, asks) = escapes.feed(&typed);
        if !write(session, &send) {
            return;
        }
        sent.fetch_add(send.len() as u64, Ordering::SeqCst);
        for each in asks {
            if each == Asked::End {
                escaped.store(true, Ordering::SeqCst);
                session.end();
                return;
            }
            // The run has ended when nobody takes it.
            let _ = asked.send(each);
        }
    }
}

/// Writes `data` to the machine, waiting while it has much to take; `false` once it takes nothing more.
fn write(session: &Session, data: &[u8]) -> bool {
    loop {
        match session.write(data) {
            Ok(()) => return true,
            Err(Error::Busy) => thread::sleep(Duration::from_millis(5)),
            Err(_) => return false,
        }
    }
}

/// Asks in the middle of a session, whose console is raw and whose keys another thread reads.
struct Midway<'a> {
    err: &'a mut dyn Write,
    aside: &'a Aside,
    stop: &'a AtomicBool,
}

impl Ask for Midway<'_> {
    fn tell(&mut self, words: &str) {
        for line in words.lines() {
            // A console that takes nothing has nobody at it.
            let _ = write!(self.err, "\r\n{line}");
        }
        let _ = self.err.flush();
    }

    fn line(&mut self, prompt: &str, secret: bool) -> Option<String> {
        let (send, typed): (_, Receiver<Vec<u8>>) = mpsc::channel();
        *lock(self.aside) = Some(send);
        let _ = write!(self.err, "\r\n{prompt}");
        let _ = self.err.flush();
        let mut editor = Editor::new(secret);
        let line = loop {
            match typed.recv_timeout(PAUSE) {
                Ok(keys) => {
                    let (echo, _, line) = editor.feed(&keys);
                    let _ = self.err.write_all(&echo);
                    let _ = self.err.flush();
                    match line {
                        Some(Line::Typed(line)) => break Some(line),
                        Some(Line::GivenUp) => break None,
                        None => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) if !self.stop.load(Ordering::SeqCst) => {}
                Err(_) => break None,
            }
        };
        *lock(self.aside) = None;
        let _ = write!(self.err, "\r\n");
        line
    }
}

/// One session, followed to its end.
struct Run<'a> {
    core: &'a BohioApp,
    id: u64,
    escape: Option<u8>,
    console: bool,
    size: Option<(u16, u16)>,
}

/// How a session went.
struct Ended {
    ending: Ending,
    code: Option<i32>,
    words: String,
}

#[derive(Default)]
struct Went {
    opened: bool,
    /// The person gave up at a question.
    gave_up: bool,
    /// What was asked with nobody to ask.
    unasked: Vec<String>,
}

impl Run<'_> {
    /// `address` is what was typed, when it named no kept connection.
    fn follow(mut self, address: Option<&str>, world: &mut World<'_>) -> Result<u8, Failure> {
        // It may have ended already, and then only its end is left to hear.
        let session = self.core.session(self.id).ok();
        let aside = Aside::default();
        let escaped = Arc::new(AtomicBool::new(false));
        let (asks, asked) = mpsc::channel();
        let mut pipe = match std::mem::replace(&mut world.input, Input::Console) {
            Input::Pipe(pipe) => Some(pipe),
            Input::Console => None,
        };
        let mut raw = None;
        let mut went = Went::default();
        let mut ending: Option<Instant> = None;
        let mut interrupted = false;
        let mut output = Output::new(self.console);
        let sent = Arc::new(AtomicU64::new(0));
        let mut received = 0_u64;
        let mut opened = Instant::now();
        let ended = loop {
            if !interrupted && world.stop.load(Ordering::SeqCst) {
                interrupted = true;
                ending = Some(Instant::now());
                if let Some(session) = &session {
                    session.end();
                }
            }
            if ending.is_some_and(|since| since.elapsed() > TO_END) {
                break None;
            }
            for each in asked.try_iter() {
                match each {
                    Asked::Help => help(&mut *world.err, self.escape)?,
                    Asked::Counts => {
                        let sent = sent.load(Ordering::SeqCst);
                        let words = counts(sent, received, opened.elapsed());
                        write!(world.err, "\r\n{words}\r\n")?;
                        world.err.flush()?;
                    }
                    Asked::Suspend => suspend(&mut raw)?,
                    // The input thread has ended the session already.
                    Asked::End => {}
                }
            }
            if went.opened && self.console {
                let now = console::size();
                if let (Some((columns, rows)), Some(session)) = (now, &session)
                    && now != self.size
                {
                    self.size = now;
                    // A session that is ending takes no size.
                    let _ = session.resize(columns, rows);
                }
            }
            let mut end = None;
            for event in self.core.events(PAUSE) {
                if event.session() != self.id {
                    continue;
                }
                match event {
                    Event::Asked {
                        number,
                        question,
                        keepable,
                        vaults,
                        ..
                    } => {
                        let midway = raw.is_some().then_some(&aside);
                        let reply = answer(world, midway, &question, keepable, &vaults, &mut went);
                        if let Some(session) = &session {
                            match reply {
                                // A question nobody waits on any more takes no answer.
                                Some(reply) => drop(session.answer(number, reply)),
                                None => session.end(),
                            }
                        }
                    }
                    Event::Opened { .. } => {
                        went.opened = true;
                        opened = Instant::now();
                        let Some(session) = session.clone() else {
                            continue;
                        };
                        if self.console {
                            raw = Some(Raw::session()?);
                            if let Some(key) = self.escape {
                                let key = key_name(key);
                                write!(world.err, "Connected. {key} then . ends, ? helps.\r\n")?;
                                world.err.flush()?;
                            }
                        }
                        let source = match pipe.take() {
                            Some(pipe) => Source::Pipe(pipe),
                            None => Source::Console(Keyboard::input()?),
                        };
                        let escape = self.escape;
                        let (aside, asks) = (Arc::clone(&aside), asks.clone());
                        let escaped = Arc::clone(&escaped);
                        let sent = Arc::clone(&sent);
                        thread::Builder::new()
                            .name("app-input".to_owned())
                            .spawn(move || {
                                let read = source.reader();
                                pass(&session, read, escape, &aside, &asks, &escaped, &sent);
                            })?;
                    }
                    Event::Output { data, .. } => {
                        let data = data.as_ref();
                        output.print(&mut *world.out, data)?;
                        received += data.len() as u64;
                        if let Some(session) = &session {
                            session.output_read(data.len());
                        }
                    }
                    Event::Notice { words, .. } => {
                        let end = if raw.is_some() { "\r\n" } else { "\n" };
                        write!(world.err, "bohio-app-cli: {}{end}", text::clean(&words))?;
                        world.err.flush()?;
                    }
                    Event::Ended {
                        ending,
                        code,
                        words,
                        ..
                    } => {
                        end = Some(Ended {
                            ending,
                            code,
                            words,
                        });
                    }
                    _ => {}
                }
            }
            if let Some(end) = end {
                break Some(end);
            }
        };
        // The console is put back before anything is said of the end.
        drop(raw);
        if went.gave_up || interrupted {
            return Ok(INTERRUPTED);
        }
        if escaped.load(Ordering::SeqCst) {
            return Ok(0);
        }
        let Some(ended) = ended else {
            return Err(Failure::failed("the session did not end"));
        };
        conclude(&ended, &went, address, &mut *world.err)
    }
}

/// Puts `question` where there is somebody to put it to, and answers the reply; `None` when the person gave up.
fn answer(
    world: &mut World<'_>,
    midway: Option<&Aside>,
    question: &Question,
    keepable: bool,
    vaults: &[String],
    went: &mut Went,
) -> Option<Reply> {
    let answered = match (midway, &mut world.ask) {
        (Some(aside), _) => {
            let mut ask = Midway {
                err: &mut *world.err,
                aside,
                stop: &world.stop,
            };
            questions::put(&mut ask, question, keepable, vaults)
        }
        (None, Some(ask)) => questions::put(&mut **ask, question, keepable, vaults),
        (None, None) => {
            went.unasked.push(questions::said(question));
            return Some(Reply::declined());
        }
    };
    match answered {
        Answer::Reply(reply) => Some(*reply),
        Answer::GaveUp => {
            went.gave_up = true;
            None
        }
    }
}

/// How a session ended, for a person.
pub(crate) fn how(ending: &Ending) -> &'static str {
    match ending {
        Ending::Closed => "closed",
        Ending::Exited => "the program ended",
        Ending::ByNode => "the machine ended the session",
        Ending::Lost => "the link was lost",
        Ending::Unreachable => "the machine was not reached",
        Ending::NotTrusted => "the machine is not trusted",
        Ending::Refused => "it was not allowed",
        _ => "it failed",
    }
}

/// Says how the session ended, and answers the exit status.
fn conclude(
    ended: &Ended,
    went: &Went,
    address: Option<&str>,
    err: &mut dyn Write,
) -> Result<u8, Failure> {
    let words = text::clean(&ended.words);
    match ended.ending {
        Ending::Closed => return Ok(0),
        Ending::Exited => {
            if !words.is_empty() {
                writeln!(err, "bohio-app-cli: {words}")?;
            }
            return Ok(match ended.code {
                Some(code) => u8::try_from(code).unwrap_or(1),
                None => u8::from(!words.is_empty()),
            });
        }
        _ => {}
    }
    let failed = how(&ended.ending);
    let mut said = if words.is_empty() {
        failed.to_owned()
    } else {
        format!("{failed}: {words}")
    };
    if let Some(address) = address
        && ended.ending == Ending::Unreachable
        && !went.opened
    {
        let address = quoted(address);
        said = format!("{said}\nno connection is named {address}, so it was taken as an address");
    }
    for asked in &went.unasked {
        said = format!("{said}\nit asked this, and there is no terminal to ask at: {asked}");
    }
    Err(Failure::failed(said))
}

/// Where the input thread reads.
enum Source {
    Console(Keyboard),
    Pipe(Box<dyn Read + Send>),
}

impl Source {
    fn reader(mut self) -> impl FnMut() -> Option<Vec<u8>> {
        move || {
            let typed = match &mut self {
                Self::Console(keyboard) => keyboard.read(),
                Self::Pipe(pipe) => {
                    let mut data = vec![0; 4096];
                    loop {
                        match pipe.read(&mut data) {
                            Ok(read) => {
                                data.truncate(read);
                                break Ok(data);
                            }
                            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                            Err(error) => break Err(error),
                        }
                    }
                }
            };
            typed.ok().filter(|typed| !typed.is_empty())
        }
    }
}

fn key_name(key: u8) -> String {
    format!("Ctrl-{}", char::from(key + b'@').to_ascii_lowercase())
}

/// How much went each way in the `open` time of a session.
fn counts(sent: u64, received: u64, open: Duration) -> String {
    let seconds = open.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{sent} bytes sent, {received} bytes received, in {hours}:{minutes:02}:{seconds:02}")
}

/// Gives the terminal back to the shell, stops, and takes it again once the shell goes on with this program.
#[cfg(unix)]
fn suspend(raw: &mut Option<Raw>) -> io::Result<()> {
    drop(raw.take());
    signal_hook::low_level::raise(signal_hook::consts::SIGTSTP)?;
    *raw = Some(Raw::session()?);
    Ok(())
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "it fails where there is one")]
fn suspend(_: &mut Option<Raw>) -> io::Result<()> {
    Ok(())
}

fn help(err: &mut dyn Write, escape: Option<u8>) -> io::Result<()> {
    let Some(key) = escape else {
        return Ok(());
    };
    let key = key_name(key);
    write!(err, "\r\n{key} then .    ends the session\r\n")?;
    if cfg!(unix) {
        write!(err, "{key} then z    suspends this program\r\n")?;
    }
    write!(
        err,
        "{key} then s    counts the bytes each way and the time\r\n\
         {key} then q    sends {key}, as {key} twice does\r\n\
         {key} then ?    shows this\r\n"
    )?;
    err.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_escape_of_the_flag_goes_before_that_of_bohio_app_cfg() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("bohio-app.cfg");
        let places = Places {
            folder: folder.path().to_owned(),
            config: Some(file.clone()),
            home: false,
        };
        let of = |set: &str, flag| {
            std::fs::write(&file, set).unwrap();
            escape_of(&places, flag).map_err(|failure| failure.words)
        };
        assert_eq!(of("", None), Ok(Some(0x1d)));
        assert_eq!(of("escape = 'ctrl-a'", None), Ok(Some(1)));
        assert_eq!(of("escape = 'none'", None), Ok(None));
        assert_eq!(of("escape = 'ctrl-a'", Some(Escape(Some(2)))), Ok(Some(2)));
        let why = of("escape = 'f1'", None).unwrap_err();
        assert!(why.contains("bohio-app.cfg"), "{why}");
    }

    #[test]
    fn the_counts_are_told_with_the_time() {
        assert_eq!(
            counts(3, 4096, Duration::from_secs(3 * 3600 + 5 * 60 + 9)),
            "3 bytes sent, 4096 bytes received, in 3:05:09"
        );
    }
}
