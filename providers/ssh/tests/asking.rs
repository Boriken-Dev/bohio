// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the `ssh` provider asks whoever opens a terminal, against an in-process SSH server.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::ask::Nobody;
use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::schema::SchemaRef;
use bohio_api::model::{ExecStart, TerminalOpen};
use bohio_api::testing::{FakeAnswer, FakeAsker, Questions};
use bohio_api::vocab::ask as word;
use bohio_api::{
    Asker, ExecSource, FilesSource, Interval, Question, SourceInfo, Terminal, TerminalSource,
};
use bohio_ssh::{Ssh, SshSettings};
use russh::keys::PrivateKey;
use russh::keys::ssh_key::LineEnding;

mod support;
use support::{CODE, FakeSsh, Options, PASSWORD, USER, shell_available, shell_path};

/// Skips a test, with the reason on the record, when the fake server has no shell to run.
macro_rules! need_shell {
    () => {
        if !shell_available() {
            eprintln!("SKIPPED: no `sh` on PATH for the in-process SSH server to run commands");
            return;
        }
    };
}

fn ssh(settings: SshSettings) -> Ssh {
    Ssh::try_from(settings).expect("the settings are valid")
}

fn open(source: &Ssh, asker: Object<dyn Asker>) -> Result<Object<dyn Terminal>, ProviderError> {
    source.open_asking(TerminalOpen::default(), asker)
}

/// A server that takes a password and no key, and settings for it that hold neither a key nor a password. The settings name
/// an unusable key file, so no key of the machine the test runs on is tried.
fn by_password(options: Options) -> (FakeSsh, SshSettings) {
    let server = FakeSsh::start_with(Options {
        keys: false,
        ..options
    });
    let mut settings = server.settings();
    let none = server.dir.path().join("none");
    settings.identity = Some(none.to_string_lossy().into_owned());
    (server, settings)
}

fn password() -> Options {
    Options {
        password: true,
        ..Options::default()
    }
}

fn fills(name: &'static str, text: &str) -> FakeAnswer {
    FakeAnswer::Fills(vec![(name, text.to_owned())])
}

/// Somebody who gives the server's password.
fn knows(who: &str) -> (Object<dyn Asker>, Arc<Questions>) {
    FakeAsker::answering(who, |_| fills("password", PASSWORD))
}

fn refused(result: Result<Object<dyn Terminal>, ProviderError>) -> String {
    let Err(error) = result else {
        panic!("the opening succeeds");
    };
    assert_eq!(error.status, Status::GUATIAO_ERR_REFUSED, "{error}");
    error.message().to_string()
}

#[test]
fn an_unknown_host_is_asked_about_and_opens_once_it_is_trusted() {
    need_shell!();
    let server = FakeSsh::start();
    let source = ssh(server.unpinned_settings());
    let (asker, seen) = FakeAsker::answering("me", |_| FakeAnswer::Trusts);
    let terminal = open(&source, asker).unwrap();
    let asked = seen.asked();
    assert_eq!(seen.kinds(), [word::IDENTITY]);
    let identity = asked[0].identity.as_ref().unwrap();
    assert_eq!(identity.fingerprint, server.pin());
    assert_eq!(identity.machine, format!("127.0.0.1:{}", server.port));
    assert_eq!(identity.algorithm, "ssh-ed25519");
    assert!(identity.shown.as_ref().unwrap().starts_with("SHA256:"));
    let _ = terminal.kill();
}

#[test]
fn a_host_that_is_not_trusted_is_told_nothing_more() {
    let server = FakeSsh::start();
    for answer in [
        FakeAnswer::Ends(word::DECLINED),
        FakeAnswer::Fills(vec![(Question::TRUSTED, "sha256:00".to_owned())]),
    ] {
        let (asker, seen) = FakeAsker::answering("me", move |_| answer.clone());
        let source = ssh(server.unpinned_settings());
        let error = open(&source, asker).err().unwrap();
        assert!(error.message().contains(&server.pin()), "{error}");
        assert_eq!(seen.kinds(), [word::IDENTITY]);
    }
    assert!(server.seen.lock().unwrap().commands.is_empty());
}

#[test]
fn a_key_that_changed_is_refused_without_a_question() {
    let server = FakeSsh::start();
    let mut settings = server.unpinned_settings();
    settings.host_key = Some(format!("sha256:{}", "00".repeat(32)));
    let (asker, seen) = FakeAsker::answering("me", |_| FakeAnswer::Trusts);
    let error = open(&ssh(settings), asker).err().unwrap();
    assert!(error.message().contains("not the pinned"), "{error}");
    assert!(seen.asked().is_empty());
}

#[test]
fn a_password_is_asked_for_until_it_is_right() {
    need_shell!();
    let (_server, settings) = by_password(Options {
        banner: Some("Keep out."),
        ..password()
    });
    let tries = std::sync::atomic::AtomicU32::new(0);
    let (asker, seen) = FakeAsker::answering("me", move |_| {
        let first = tries.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 0;
        fills("password", if first { "wrong" } else { PASSWORD })
    });
    let terminal = open(&ssh(settings), asker).unwrap();
    assert_eq!(seen.kinds(), [word::PASSWORD, word::PASSWORD]);
    let asked = seen.asked();
    assert!(asked[0].title.contains(USER), "{asked:?}");
    assert_eq!(asked[0].said.as_deref(), Some("Keep out."));
    assert_eq!(asked[1].said, None, "the banner is said once");
    assert_eq!((asked[0].again, asked[1].again), (false, true));
    for question in &asked {
        assert!(
            question
                .machine
                .as_deref()
                .unwrap()
                .starts_with("127.0.0.1:")
        );
        assert_eq!(question.account.as_deref(), Some(USER));
    }
    let detail = asked[1].detail.as_deref().unwrap();
    assert!(detail.contains("refused"), "{detail}");
    let _ = terminal.kill();
}

#[test]
fn wrong_passwords_come_to_an_end_and_are_in_no_message() {
    let (_server, settings) = by_password(password());
    let (asker, seen) = FakeAsker::answering("me", |_| fills("password", "hunter2"));
    let message = refused(open(&ssh(settings), asker));
    assert_eq!(seen.asked().len(), 3);
    assert!(!message.contains("hunter2"), "{message}");
    assert!(message.contains("refused 3 answers"), "{message}");
}

#[test]
fn the_hosts_own_questions_are_handed_on_in_its_words() {
    need_shell!();
    let (_server, settings) = by_password(Options {
        interactive: true,
        ..Options::default()
    });
    let (asker, seen) = FakeAsker::answering("me", |question| {
        let code = question
            .said
            .as_deref()
            .is_some_and(|said| said.contains("code"));
        if code {
            fills("0", CODE)
        } else {
            fills("password", PASSWORD)
        }
    });
    let terminal = open(&ssh(settings), asker).unwrap();
    // What it begins with is the password, which a store may hold.
    assert_eq!(seen.kinds(), [word::PASSWORD, word::PROMPTS]);
    let fields: Vec<(String, bool)> = seen
        .asked()
        .iter()
        .zip(["password", "0"])
        .map(|(question, name)| {
            assert_eq!(question.account.as_deref(), Some(USER));
            let schema = SchemaRef::new(question.schema.as_ref().unwrap()).unwrap();
            let field = schema.find(name).unwrap();
            (field.title().to_owned(), field.is_sensitive())
        })
        .collect();
    assert_eq!(
        fields,
        [("Password".to_owned(), true), ("Code".to_owned(), false)]
    );
    let _ = terminal.kill();
}

#[test]
fn the_passphrase_of_a_key_is_asked_for() {
    need_shell!();
    let server = FakeSsh::start();
    let plain = PrivateKey::read_openssh_file(server.identity()).unwrap();
    let locked = plain.encrypt(&mut rand::rng(), "swordfish").unwrap();
    let path = server.dir.path().join("locked");
    locked.write_openssh_file(&path, LineEnding::LF).unwrap();
    let mut settings = server.settings();
    settings.identity = Some(path.to_string_lossy().into_owned());

    let tries = std::sync::atomic::AtomicU32::new(0);
    let (asker, seen) = FakeAsker::answering("me", move |_| {
        let first = tries.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 0;
        fills("passphrase", if first { "wrong" } else { "swordfish" })
    });
    let terminal = open(&ssh(settings.clone()), asker).unwrap();
    assert_eq!(seen.kinds(), [word::PASSPHRASE, word::PASSPHRASE]);
    let asked = seen.asked();
    assert_eq!((asked[0].again, asked[1].again), (false, true));
    assert_eq!(asked[0].key.as_deref(), path.to_str());
    let _ = terminal.kill();

    // A key nobody opens leaves the other ways.
    let (asker, seen) = FakeAsker::answering("me", |_| FakeAnswer::Ends(word::DECLINED));
    let message = refused(open(&ssh(settings), asker));
    assert!(message.contains("was not opened"), "{message}");
    assert_eq!(seen.kinds()[0], word::PASSPHRASE);
}

#[test]
fn each_way_a_question_ends_without_an_answer_ends_the_opening() {
    let (_server, settings) = by_password(password());
    for (outcome, words) in [
        (word::DECLINED, "no password was given"),
        (word::NOBODY, "no password was given"),
        (word::CANCELLED, "given up"),
        (word::TIMED_OUT, "in time"),
        ("a_word_of_later", "no password was given"),
    ] {
        let (asker, seen) = FakeAsker::answering("me", move |_| FakeAnswer::Ends(outcome));
        let message = refused(open(&ssh(settings.clone()), asker));
        assert!(message.contains(words), "{outcome}: {message}");
        assert_eq!(seen.asked().len(), 1);
    }
    let start = Instant::now();
    refused(open(&ssh(settings), Asker::into_object(Nobody)));
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "nobody is not waited for"
    );
}

#[test]
fn without_an_asker_the_same_source_fails_as_before() {
    let (server, settings) = by_password(password());
    let source = ssh(settings);
    let error = source.open(TerminalOpen::default()).err().unwrap();
    assert_eq!(error.status, Status::GUATIAO_ERR_GONE);
    let info = TerminalSource::describe(&source).unwrap();
    assert!(!info.available);
    assert!(info.offers.iter().any(|offer| offer == "asks"));
    // The failure is kept for `reconnect_after`, and does not stand in the way of somebody who can answer.
    need_shell!();
    let mut settings = server.settings();
    settings.identity = Some("none".to_owned());
    settings.reconnect_after = Interval::from_secs(60);
    let source = ssh(settings);
    assert!(source.open(TerminalOpen::default()).is_err());
    let (asker, _) = knows("me");
    let terminal = open(&source, asker).unwrap();
    let _ = terminal.kill();
}

#[test]
fn the_time_somebody_takes_to_answer_is_not_the_hosts() {
    need_shell!();
    let (_server, mut settings) = by_password(password());
    settings.connect_timeout = Interval::from_secs(2);
    let (asker, _) = FakeAsker::answering("me", |_| {
        std::thread::sleep(Duration::from_secs(3));
        fills("password", PASSWORD)
    });
    let terminal = open(&ssh(settings), asker).unwrap();
    let _ = terminal.kill();
}

#[test]
fn a_question_is_withdrawn_when_the_host_hangs_up() {
    let (server, settings) = by_password(password());
    let (asker, seen) = FakeAsker::answering("me", |_| FakeAnswer::Stands);
    let source = ssh(settings);
    let opening = std::thread::spawn(move || open(&source, asker).map(drop));
    let deadline = Instant::now() + Duration::from_secs(20);
    while seen.asked().is_empty() {
        assert!(Instant::now() < deadline, "no question was put");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(server);
    let error = opening.join().unwrap().err().unwrap();
    assert_eq!(error.status, Status::GUATIAO_ERR_REFUSED, "{error}");
    assert_eq!(seen.withdrawn(), 1);
}

#[test]
fn a_connection_made_with_ones_answers_serves_nobody_else() {
    need_shell!();
    let (server, settings) = by_password(password());
    let source = ssh(settings);
    let connections = || server.seen.lock().unwrap().connections;

    let (mine, seen) = knows("me");
    let first = open(&source, mine).unwrap();
    assert_eq!((seen.asked().len(), connections()), (1, 1));

    // A second terminal of the same person needs no question and no connection.
    let (again, seen) = knows("me");
    let second = open(&source, again).unwrap();
    assert_eq!((seen.asked().len(), connections()), (0, 1));

    // Somebody else is asked, and one who opens without being asked does not get in on another's password.
    let (other, seen) = FakeAsker::answering("other", |_| FakeAnswer::Ends(word::DECLINED));
    refused(open(&source, other));
    assert_eq!((seen.asked().len(), connections()), (1, 2));
    assert!(source.open(TerminalOpen::default()).is_err());

    // The connection goes with the last terminal on it.
    let ended = || server.seen.lock().unwrap().ended;
    let before = ended();
    let _ = first.kill();
    drop(first);
    let (again, seen) = knows("me");
    let third = open(&source, again).unwrap();
    assert!(seen.asked().is_empty(), "the other terminal holds it");
    for terminal in [second, third] {
        let _ = terminal.kill();
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while ended() == before {
        assert!(Instant::now() < deadline, "the connection stayed open");
        std::thread::sleep(Duration::from_millis(10));
    }
    let (again, seen) = knows("me");
    let fourth = open(&source, again).unwrap();
    assert_eq!(seen.asked().len(), 1, "its answers went with it");
    let _ = fourth.kill();
}

#[test]
fn those_without_a_name_share_nothing() {
    need_shell!();
    let (server, settings) = by_password(password());
    let source = ssh(settings);
    let (nameless, _) = knows("");
    let first = open(&source, nameless).unwrap();
    let (other, seen) = knows("");
    let second = open(&source, other).unwrap();
    assert_eq!(seen.asked().len(), 1);
    assert_eq!(server.seen.lock().unwrap().connections, 2);
    refused(open(&source, Asker::into_object(Nobody)));
    for terminal in [first, second] {
        let _ = terminal.kill();
    }
}

fn run(source: &Ssh) -> Result<i64, ProviderError> {
    let process = source.start(ExecStart {
        argv: vec!["true".to_owned()],
        ..ExecStart::default()
    })?;
    let exit = process.wait(20_000)?.expect("it ends");
    Ok(exit.code.expect("a code"))
}

#[test]
fn a_source_of_ones_own_asks_its_owner_once_for_commands_files_and_terminals() {
    need_shell!();
    let (server, settings) = by_password(password());
    let mut unknown = server.unpinned_settings();
    unknown.identity = settings.identity;
    // The answer takes longer than anything the host may.
    unknown.connect_timeout = Interval::from_secs(5);
    unknown.operation_timeout = Interval::from_secs(5);
    let (owner, seen) = FakeAsker::answering("owner", |question| {
        if question.kind == word::IDENTITY {
            std::thread::sleep(Duration::from_secs(6));
            return FakeAnswer::Trusts;
        }
        fills("password", PASSWORD)
    });
    let source = Ssh::attended(unknown, owner).unwrap();
    // A look at it is no reason to ask.
    assert!(TerminalSource::describe(&source).unwrap().available);
    assert!(FilesSource::describe(&source).unwrap().available);
    assert!(seen.asked().is_empty());

    let folder = shell_path(server.dir.path());
    source.open_dir(&folder).expect("the folder opens");
    assert_eq!(run(&source).unwrap(), 0);
    let (other, not_asked) = knows("somebody else");
    let terminal = open(&source, other).unwrap();
    let _ = terminal.kill();

    assert_eq!(seen.kinds(), [word::IDENTITY, word::PASSWORD]);
    assert!(not_asked.asked().is_empty());
    assert_eq!(server.seen.lock().unwrap().connections, 1);
    let info: SourceInfo = TerminalSource::describe(&source).unwrap();
    assert!(info.available, "{info:?}");
    assert!(!info.offers.iter().any(|offer| offer == "asks"), "{info:?}");
}

#[test]
fn an_owner_who_declines_is_not_asked_again_at_once() {
    let (_server, mut settings) = by_password(password());
    settings.reconnect_after = Interval::from_secs(60);
    let (owner, seen) = FakeAsker::answering("owner", |_| FakeAnswer::Ends(word::DECLINED));
    let source = Ssh::attended(settings, owner).unwrap();
    let first = run(&source).unwrap_err();
    assert_eq!(first.status, Status::GUATIAO_ERR_REFUSED, "{first}");
    let again = run(&source).unwrap_err();
    // Whoever uses it is told nothing of where it leads, and the owner all of it, once.
    let trouble = source.trouble().expect("why not");
    assert!(trouble.contains("127.0.0.1"), "{trouble}");
    assert_eq!(source.trouble(), None);
    for said in [first, again] {
        let said = said.message().to_string();
        assert!(
            !said.contains("127.0.0.1") && !said.contains("log"),
            "{said}"
        );
    }
    assert!(!TerminalSource::describe(&source).unwrap().available);
    assert_eq!(seen.asked().len(), 1);
}

#[test]
fn a_key_that_works_needs_no_question() {
    need_shell!();
    let server = FakeSsh::start();
    let source = ssh(server.settings());
    let (asker, seen) = FakeAsker::answering("me", |_| FakeAnswer::Ends(word::DECLINED));
    let terminal = open(&source, asker).unwrap();
    assert!(seen.asked().is_empty());
    let _ = terminal.kill();
}
