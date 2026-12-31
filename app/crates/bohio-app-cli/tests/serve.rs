//! `serve`, with another app over loopback: not let in and then let in, what nobody can be asked, and what a vault
//! answers in a person's place.

mod support;

use std::io::{BufRead, BufReader, Read};
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use bohio_app_cli::{Cli, Input, World};
use bohio_app_collection::Record;
use bohio_client::Error as Refused;
use bohio_client::connect::Connection as Link;
use bohio_client::dial::Address;
use bohio_client::gateway::{self, Reached};
use bohio_client::link::Settings;
use bohio_client::shell::Shell;
use bohio_proto::shell::Request as Terminal;
use cabuya::auth::{Identity, Method, Proof, Trust};
use clap::Parser;
use guacara::guacara_api::{Field, Writing};
use guacara::{Guacara, InstanceSettings, Settings as Vaults};
use guacara_sealed::NewSlot;
use guatiao::Value;

use support::ssh::{FakeSsh, LEAVE, PASSWORD};
use support::*;

/// Puts a vault in `home` that holds the password as the item `box`, and that a key in a file opens, so that nobody has
/// to.
fn vault(home: &Home) {
    let sealed = home.file("vault.sealed");
    let key = [7; 32];
    guacara_sealed::create(&sealed, NewSlot::key("test", &key)).expect("a sealed file");
    // The same 32 bytes in base64.
    let base64 = format!("{}Bwc=", "BwcH".repeat(10));
    let key = home.file("vault.key");
    std::fs::write(&key, &base64).expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).expect("private");
    }
    let text = format!(
        "[vault.home]\nprovider = \"file\"\npath = '{}'\nkey = 'file:{}'\n",
        sealed.display(),
        key.display()
    );
    std::fs::write(home.file("bohio-app.cfg"), text).expect("written");
    let mut instance = InstanceSettings {
        provider: "file".to_owned(),
        ..InstanceSettings::default()
    };
    let path = sealed.to_str().expect("a path");
    instance.settings.set("path", Value::from(path));
    instance.settings.set("key", Value::from(base64));
    let mut settings = Vaults::default();
    settings.instances.insert("home".to_owned(), instance);
    let vaults = Guacara::builder()
        .libraries(guacara_providers::all())
        .settings(settings)
        .build()
        .expect("the library");
    let mut item = Writing::default();
    item.item = Some("box".to_owned());
    item.fields = vec![Field::new("password", PASSWORD)];
    let written = vaults.write("home", item).expect("answers");
    assert!(written.outcome.is_done(), "{:?}", written.why);
}

/// Another app, with a key of its own.
struct Other {
    identity: Identity,
}

impl Other {
    fn new() -> Self {
        Self {
            identity: Identity::generate(Method::DEFAULT).expect("a key"),
        }
    }

    fn id(&self) -> String {
        self.identity.peer_id().to_string()
    }

    fn link(&self, endpoint: &str) -> Result<Arc<Link>, Refused> {
        let endpoint = Address::parse(endpoint).expect("an endpoint");
        let proof = Proof::builder(self.identity.clone())
            .responders(Trust::asked(|_, _, _| true))
            .build()
            .expect("a proof");
        let settings = Settings::default();
        let link = Link::connect(&endpoint, &settings.opening(), &proof, &settings)?;
        link.opener().capabilities(WAIT)?;
        Ok(Arc::new(link))
    }

    fn names(&self, endpoint: &str) -> Vec<String> {
        let link = self.link(endpoint).expect("it is let in");
        let list = gateway::list(&*link, Some(WAIT)).expect("a list");
        list.machines.into_iter().map(|row| row.name).collect()
    }

    fn open(&self, endpoint: &str, id: &str) -> Result<Reached, Refused> {
        let link = self.link(endpoint).expect("it is let in");
        gateway::open(
            link,
            id,
            None,
            &self.identity,
            &Settings::default(),
            Some(WAIT),
        )
    }
}

/// The program, serving, ended with the test.
struct Serving {
    child: Child,
    out: Shared,
    err: Shared,
}

impl Serving {
    fn start(home: &Home) -> Self {
        let mut child = home
            .command(&["serve", "--at", "tcp://127.0.0.1:0"])
            .env("BOHIO_APP_LOG", "debug")
            .spawn()
            .expect("it starts");
        let (out, err) = (Shared::default(), Shared::default());
        let follow = |from: Box<dyn Read + Send>, to: &Shared| {
            let mut to = to.clone();
            thread::spawn(move || {
                for line in BufReader::new(from).lines().map_while(Result::ok) {
                    let _ = std::io::Write::write_all(&mut to, format!("{line}\n").as_bytes());
                }
            });
        };
        follow(Box::new(child.stdout.take().expect("piped")), &out);
        follow(Box::new(child.stderr.take().expect("piped")), &err);
        Self { child, out, err }
    }

    /// Where it listens.
    fn endpoint(&self) -> String {
        self.out.until("id: ");
        let out = self.out.text();
        let mut lines = out.lines();
        lines
            .find_map(|line| line.strip_prefix("listening at "))
            .expect("where")
            .to_owned()
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn another_app_is_let_in_and_what_nobody_can_be_asked_is_declined() {
    let trusted = FakeSsh::start();
    let unknown = FakeSsh::start();
    let home = Home::new();
    vault(&home);
    home.keep(folder("lab", "Lab", None));
    for (id, name, server) in [
        ("box", "The box", &trusted),
        ("new", "The new one", &unknown),
    ] {
        let mut row = ssh_connection(&home, id, name, server);
        row.parent = Some("lab".to_owned());
        row.secrets
            .insert("password".to_owned(), "secret:home/box#password".to_owned());
        home.keep(Record::Connection(row));
    }
    // A person trusts one of the two once, here, and the vault gives its password.
    let mut person = Person::answering(["yes"]);
    let said = run(
        &home,
        &["connect", "--terminal", "The box"],
        Some(&mut person),
        typed(LEAVE),
    );
    assert_eq!(said.status, 3, "{said:?}\n{}", person.heard);
    assert!(person.hidden.is_empty(), "{}", person.heard);

    let serving = Serving::start(&home);
    let endpoint = serving.endpoint();
    assert!(serving.out.text().contains("id: "));

    let other = Other::new();
    assert!(other.link(&endpoint).is_err(), "nobody let it in");
    serving.err.until("not let in");
    serving.err.until(&other.id());
    serving.err.until("guests allow");

    let allow = home.binary(&[
        "guests",
        "allow",
        &other.id(),
        "--name",
        "Laptop",
        "--folder",
        "Lab",
    ]);
    assert_eq!(allow.status, 0, "{allow:?}");
    assert_eq!(other.names(&endpoint), ["The box", "The new one"]);

    // Nobody is asked whether to trust the other. The machine is reached when it is first used.
    if let Ok(reached) = other.open(&endpoint, "new") {
        let shell = Shell::start(&reached.link, &Terminal::console(None), Some(WAIT));
        let used = shell.and_then(|shell| shell.read_until(b"xterm", Some(WAIT)));
        assert!(used.is_err(), "it opened");
    }
    serving.err.until("declined, as nobody is asked here");
    serving.err.until(&unknown.fingerprint);
    assert!(unknown.tried.lock().unwrap().is_empty());

    // What is trusted and kept goes on: the vault answers for the person.
    {
        let reached = other.open(&endpoint, "box").expect("it opens");
        let shell = Shell::start(&reached.link, &Terminal::console(None), Some(WAIT));
        let shell = shell.expect("a terminal");
        shell.write(b"there").expect("typed");
        shell
            .read_until(b"said there", Some(WAIT))
            .expect("its answer");
    }
    serving.err.until("Laptop opened The box");
    assert_eq!(*trusted.tried.lock().unwrap(), [PASSWORD, PASSWORD]);

    // It is turned away again.
    assert_eq!(home.binary(&["guests", "remove", &other.id()]).status, 0);
    until("it is still let in", || other.link(&endpoint).is_err());

    for text in [serving.out.text(), serving.err.text(), said.out, said.err] {
        assert!(!text.contains(PASSWORD), "{text}");
        assert!(!text.contains("BwcHBwcH"), "{text}");
    }
    stops(serving);
}

/// On a system with signals, SIGTERM ends it in order.
fn stops(mut serving: Serving) {
    if cfg!(windows) {
        return;
    }
    let pid = serving.child.id().to_string();
    let sent = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status();
    assert!(sent.expect("kill runs").success());
    serving.err.until("stopped");
    assert!(serving.child.wait().expect("it ends").success());
}

#[test]
fn serve_listens_where_the_app_was_told_and_ends_in_order_when_asked_to() {
    let home = Home::new();
    let nowhere = home.binary(&["serve"]);
    assert_eq!(nowhere.status, 2, "{nowhere:?}");
    assert!(nowhere.err.contains("--at"), "{nowhere:?}");
    assert!(home.is_empty(), "nothing was made");

    let collection = home.collection();
    let mut choices = collection.choices().expect("read");
    choices.share_at = Some(vec!["tcp://127.0.0.1:0".to_owned()]);
    collection.choose(&choices).expect("chosen");

    let cli = Cli::try_parse_from(["bohio-app-cli", "serve"]).expect("it parses");
    let (out, err) = (Shared::default(), Shared::default());
    let stop = Arc::new(AtomicBool::new(false));
    let places = home.places();
    let serving = thread::spawn({
        let (mut out, mut err, stop) = (out.clone(), err.clone(), Arc::clone(&stop));
        move || {
            let mut app = NoApp::default();
            let world = World {
                out: &mut out,
                err: &mut err,
                ask: None,
                app: &mut app,
                input: Input::Console,
                stop,
            };
            bohio_app_cli::run(&cli, &places, world)
        }
    });
    out.until("id: ");
    assert!(
        out.text().contains("listening at tcp://127.0.0.1:"),
        "{}",
        out.text()
    );
    stop.store(true, Ordering::SeqCst);
    until("it goes on", || serving.is_finished());
    assert_eq!(serving.join().expect("the run"), 0);
    assert!(err.text().contains("stopped"), "{}", err.text());
}
