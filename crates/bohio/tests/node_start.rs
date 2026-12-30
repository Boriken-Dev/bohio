//! What a node does once, when it begins to serve, and what ends it.

#[path = "support/logged.rs"]
mod logged;

use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bohio::config::{FilesystemConfig, LinkConfig, ListenConfig, NodeConfig, Span};
use bohio::listen;
use bohio::node::{MemoryGrants, MemoryKeys, Node};
use cabuya::auth::{Identity, Method};

fn node(config: NodeConfig) -> Node {
    logged::keep_on();
    Node::new(
        config,
        Identity::generate(Method::DEFAULT).expect("an identity"),
        Arc::new(MemoryKeys::new()),
        Arc::new(MemoryGrants::new()),
    )
    .expect("the node is built")
}

#[test]
fn the_settings_a_node_logs_are_logged_once_however_often_it_is_rebuilt() {
    let ((), text) = logged::logged(|| {
        let config = NodeConfig {
            filesystem: FilesystemConfig {
                allow_id_bits: true,
                ..FilesystemConfig::default()
            },
            ..NodeConfig::default()
        };
        let node = node(config.clone())
            .with_path(std::ffi::OsString::new())
            .with_sources(bohio::access::Sources::default());
        drop(node);
    });
    let lines = text.matches("[filesystem] allow_id_bits is true").count();
    assert_eq!(lines, 1, "{text}");
}

#[test]
fn a_node_told_to_stop_does_not_wait_for_a_connection_that_has_not_proven_itself() {
    let config = NodeConfig {
        link: LinkConfig {
            proof_timeout: Span(Duration::from_secs(120)),
            ..LinkConfig::default()
        },
        ..NodeConfig::default()
    };
    let node = Arc::new(node(config.clone()));
    let entry = ListenConfig {
        endpoint: "tcp://127.0.0.1:0".to_owned(),
        ..ListenConfig::default()
    };
    let listening = listen::bind(&entry, &config.link.settings(), None).unwrap();
    let bound = listening.address().clone();
    let address = bound.to_string().strip_prefix("tcp://").unwrap().to_owned();
    let stop = Arc::new(AtomicBool::new(false));
    let serving = thread::spawn({
        let (node, stop) = (Arc::clone(&node), Arc::clone(&stop));
        move || node.serve_listening(&listening, &stop)
    });
    // Connects and says nothing: the node holds it while it waits for a proof.
    let silent = TcpStream::connect(&address).unwrap();
    thread::sleep(Duration::from_millis(500));
    let began = Instant::now();
    stop.store(true, Ordering::SeqCst);
    serving.join().unwrap().unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(10),
        "stopping waited {:?} for a connection",
        began.elapsed()
    );
    drop(silent);
}

/// A node whose source `far` has its password kept elsewhere, with `[access] terminal` listing `names`.
#[cfg(feature = "ssh")]
fn listing(reference: &str, names: &[&str]) -> Result<Node, bohio::node::NodeError> {
    let config: NodeConfig = toml::from_str(&format!(
        "[source.far]\nprovider = \"ssh\"\nhost = \"192.0.2.1\"\nuser = \"ci\"\npassword = \"{reference}\"\n\
         [access]\nterminal = {names:?}\n"
    ))
    .expect("the settings are read");
    Node::new(
        config,
        Identity::generate(Method::DEFAULT).expect("an identity"),
        Arc::new(MemoryKeys::new()),
        Arc::new(MemoryGrants::new()),
    )
}

/// Holds `credential:far` and nothing else.
#[cfg(feature = "ssh")]
struct Store;

#[cfg(feature = "ssh")]
impl bohio::secret::SecretResolver for Store {
    fn resolve(
        &self,
        reference: &str,
        _max_bytes: usize,
    ) -> Result<bohio::secret::Secret, bohio::secret::SecretError> {
        if reference == "credential:far" {
            Ok(bohio::secret::Secret::new("not-a-password"))
        } else {
            Err(bohio::secret::SecretError::new("no such secret"))
        }
    }
}

#[cfg(feature = "ssh")]
#[test]
fn a_node_starts_with_a_source_of_a_kept_secret_in_its_access_list() {
    let node = listing("credential:far", &["far", "native"])
        .expect("the node is built")
        .with_secrets(Arc::new(Store))
        .expect("the source is built once its secret can be read");
    let sources = node.sources();
    assert_eq!(
        sources.names(bohio::access::Capability::Terminal),
        ["far", "native"]
    );
    assert_eq!(sources.terminal(None).expect("the default").name(), "far");
}

#[cfg(feature = "ssh")]
#[test]
fn a_name_that_is_no_source_still_stops_the_node_before_it_serves() {
    let Err(bohio::node::NodeError::Config(bohio::config::ConfigError::Invalid {
        key,
        message,
        ..
    })) = listing("credential:far", &["far", "nothing"])
    else {
        panic!("the node is refused");
    };
    assert_eq!(key, "access.terminal");
    assert!(message.contains("`nothing`"), "{message}");
}

#[cfg(feature = "ssh")]
#[test]
fn a_secret_that_cannot_be_read_names_its_setting() {
    let Err(bohio::node::NodeError::Config(bohio::config::ConfigError::Invalid {
        key,
        message,
        ..
    })) = listing("credential:other", &["far"])
        .expect("the node is built")
        .with_secrets(Arc::new(Store))
    else {
        panic!("the reference is refused");
    };
    assert_eq!(key, "source.far.password");
    assert_eq!(message, "no such secret");
}
