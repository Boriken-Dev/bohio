//! `connect` in a console: the program runs in a pseudo-terminal that a node in the test's own process makes, so its
//! input and output are a terminal, raw mode is real, and it asks at the terminal's own device.

mod support;

use bohio_app_collection::Record;
use bohio_client::connect::Connection as Link;
use bohio_client::dial::Address;
use bohio_client::link::Settings;
use bohio_client::shell::{Event, Shell};
use bohio_proto::shell::{Program, Request};
use cabuya::auth::{Identity, Method, Proof, Trust};

use support::node::TestNode;
use support::ssh::{FakeSsh, PASSWORD};
use support::*;

/// A shell of the node, and what it has printed so far.
struct Console {
    shell: Shell,
    printed: Vec<u8>,
    /// How much of the text was waited for.
    seen: usize,
    /// The shell lasts as long as its link.
    _link: Link,
}

impl Console {
    /// Runs the program over `home` in a terminal of `node`.
    fn run(node: &TestNode, home: &Home, args: &[&str]) -> Self {
        let tester = Identity::generate(Method::DEFAULT).expect("a key");
        node.admit_peer(tester.peer_id());
        let proof = Proof::builder(tester)
            .responders(Trust::asked(|_, _, _| true))
            .build()
            .expect("a proof");
        let endpoint = Address::parse(&format!("tcp://{}", node.address)).expect("an endpoint");
        let settings = Settings::default();
        let link =
            Link::connect(&endpoint, &settings.opening(), &proof, &settings).expect("a link");
        let mut request = Request::console(None);
        let program = env!("CARGO_BIN_EXE_bohio-app-cli").to_owned();
        let argv = std::iter::once(program)
            .chain(args.iter().map(|arg| (*arg).to_owned()))
            .collect();
        request.program = Program::Argv { argv };
        let home = home.path().to_str().expect("a path").to_owned();
        request.env.set.insert("BOHIO_APP_HOME".to_owned(), home);
        request.env.remove = vec!["BOHIO_APP_CONFIG".to_owned(), "BOHIO_APP_LOG".to_owned()];
        (request.cols, request.rows) = (100, 30);
        let shell = Shell::start(&link, &request, Some(WAIT)).expect("a terminal");
        Self {
            shell,
            printed: Vec::new(),
            seen: 0,
            _link: link,
        }
    }

    /// Reads until `words` are printed after what was last waited for.
    fn shows(&mut self, words: &str) {
        while !self.text()[self.seen..].contains(words) {
            match self.shell.next(Some(WAIT)) {
                Ok(Some(Event::Data(data))) => self.printed.extend(data),
                Ok(Some(Event::Exit(exit))) => {
                    panic!("{words:?} was not shown before {exit:?}: {:?}", self.text())
                }
                Ok(Some(_)) => {}
                other => panic!("{words:?} was not shown: {other:?}: {:?}", self.text()),
            }
        }
        let from = self.seen;
        self.seen = from + self.text()[from..].find(words).expect("shown") + words.len();
    }

    fn types(&self, keys: &str) {
        self.shell.write(keys.as_bytes()).expect("typed");
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.printed).into_owned()
    }
}

#[test]
fn keys_go_as_they_are_the_size_follows_and_the_escape_ends() {
    let node = TestNode::start();
    let server = FakeSsh::start();
    let home = Home::new();
    home.keep(Record::Connection(ssh_connection(
        &home, "box", "box", &server,
    )));
    let mut console = Console::run(&node, &home, &["connect", "box"]);
    console.shows("once");
    console.types("once\r");
    console.shows("Password");
    console.types(&format!("{PASSWORD}\r"));
    // The size the console has, and the hint of the escape.
    console.shows("100x30");

    // An arrow, Ctrl+Z, Ctrl+C and Tab are the machine's, and nothing waits for a line.
    for key in ["\u{1b}[A", "\u{1a}", "\u{3}", "\t", "\u{e9}"] {
        console.types(key);
        let sent = || server.typed.lock().unwrap().ends_with(key.as_bytes());
        until(&format!("{key:?} did not arrive"), sent);
    }
    console.shell.resize(90, 20).expect("resized");
    console.shows("now 90x20");

    console.types("\u{1d}?");
    console.shows("twice");
    console.types("\u{1d}\u{1d}");
    until("the key itself did not arrive", || {
        server.typed.lock().unwrap().ends_with(b"\x1d")
    });
    console.types("\u{1d}.");
    let (rest, exit) = console.shell.wait(Some(WAIT)).expect("it ends");
    console.printed.extend(rest);
    assert_eq!(exit.code, Some(0), "{}", console.text());
    assert!(!console.text().contains(PASSWORD), "{}", console.text());
    assert_eq!(*server.tried.lock().unwrap(), [PASSWORD]);
}
