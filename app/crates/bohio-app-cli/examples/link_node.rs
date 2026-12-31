//! For the Dart tests of the link: `link_node HOME` starts a node and beside it a served core that keeps what is its
//! own in the folder HOME, both on loopback. Says where both are on one line, and ends when its input does.

#[allow(dead_code)]
#[path = "../tests/support/node.rs"]
mod node;

use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use bohio_app_cli::{Places, Web};

/// What the node asks of a test's home.
struct Home(PathBuf);

impl Home {
    fn places(&self) -> Places {
        let folder = self.0.as_os_str().to_owned();
        Places::find(None, |name| {
            (name == "BOHIO_APP_HOME").then(|| folder.clone())
        })
        .expect("places")
    }
}

fn main() -> io::Result<()> {
    let home = Home(std::env::args_os().nth(1).expect("a folder").into());
    let node = node::TestNode::start();
    node.admit(&home);
    // Only the link is called, so the folder of the page has nothing in it.
    let web = Web::bind(home.places().settings(), &home.0.join("web"), 0)?;
    println!(
        "ws://{}/link {} {} {}",
        web.address()?,
        web.key(),
        node.address,
        node.id
    );
    thread::spawn(move || web.run(Arc::default()));
    io::stdin().read_to_end(&mut Vec::new())?;
    Ok(())
}
