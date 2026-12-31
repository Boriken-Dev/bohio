//! A real node on loopback, in the test's own process.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use bohio::config::{ListenConfig, NodeConfig};
use bohio::listen;
use bohio::node::{MemoryGrants, MemoryKeys, Node};
use bohio::policy::{Grant, Permission};
use bohio_app::BohioApp;
use cabuya::auth::{Identity, Method};
use coqui_peer::PeerId;

use super::Home;

pub struct TestNode {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub address: String,
    pub id: String,
    node: Arc<Node>,
    keys: Arc<MemoryKeys>,
    grants: Arc<MemoryGrants>,
}

impl TestNode {
    pub fn start() -> Self {
        let config = NodeConfig::default();
        let identity = Identity::generate(Method::DEFAULT).expect("an identity");
        let id = identity.peer_id().to_string();
        let (keys, grants) = (Arc::new(MemoryKeys::new()), Arc::new(MemoryGrants::new()));
        let node = Node::new(config.clone(), identity, keys.clone(), grants.clone())
            .expect("the node is built")
            .with_path(std::env::var_os("PATH").unwrap_or_default());
        let node = Arc::new(node);
        let entry = ListenConfig {
            endpoint: "tcp://127.0.0.1:0".to_owned(),
            ..ListenConfig::default()
        };
        let listening =
            listen::bind(&entry, &config.link.settings(), None).expect("the listener binds");
        let bound = listening.address().clone();
        let bound = bound.to_string();
        let port: u16 = bound
            .trim_end_matches('/')
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse().ok())
            .expect("a port");
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::spawn({
            let (node, stop) = (Arc::clone(&node), Arc::clone(&stop));
            move || {
                let _ = node.serve_listening(&listening, &stop);
            }
        });
        Self {
            stop,
            thread: Some(thread),
            address: format!("127.0.0.1:{port}"),
            id,
            node,
            keys,
            grants,
        }
    }

    /// How many links the node serves now.
    pub fn links(&self) -> usize {
        self.node.links().len()
    }

    /// Lets the command line over `home` open a shell, its key made as the command line makes it.
    pub fn admit(&self, home: &Home) {
        let places = home.places();
        places.prepare().expect("the folder");
        let app = BohioApp::new(&places.settings())
            .expect("a core")
            .client_id();
        self.admit_peer(app);
    }

    pub fn admit_peer(&self, peer: PeerId) {
        self.keys.accept(peer);
        let allowed = [Permission::Shell, Permission::Info, Permission::Exec];
        self.grants.set(peer, Grant::allowing(allowed));
    }
}

impl Drop for TestNode {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            // A node that is slow to stop does not keep the test.
            thread::sleep(Duration::from_millis(10));
            drop(thread);
        }
    }
}
