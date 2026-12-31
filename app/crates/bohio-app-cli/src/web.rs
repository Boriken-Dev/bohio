//! The core served to a page over guatiao's link: a WebSocket on this computer, opened with a key made at the start.

use std::ffi::c_void;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::thread;

use bohio_app::kinds::{Core, KINDS};
use bohio_app::model::Settings;
use bohio_app::{BohioApp, CoreProvider};
use guatiao::library::kind::{LibraryParts, ProviderParts, kind_document};
use guatiao::library::{Kind, KindTable, Registry};
use guatiao_source_remote::acl::{Acl, Action};
use guatiao_source_remote::transport::tcp::Accepted;
use guatiao_source_remote::transport::ws::WsListen;
use guatiao_source_remote::{Kinds, LinkOptions, Server, Trust};
use uuid::Uuid;

/// The name of the library and of its one provider.
const LIBRARY: &str = "bohio-app";
const PROVIDER: &str = "bohio_app_core";

type Table = <dyn Core as Kind>::Vtable;
static TABLE: Table = Table::of::<CoreProvider>();

/// Where pages connect. Each link has a core of its own, which ends with it and its sessions.
pub struct Web {
    listener: WsListen,
    settings: Settings,
    key: String,
}

impl Web {
    /// Listens at `port` of 127.0.0.1, or at a free one for 0, for cores made from `settings`.
    ///
    /// # Errors
    ///
    /// When the port cannot be listened at.
    pub fn bind(settings: Settings, port: u16) -> io::Result<Self> {
        // The address bound is what keeps other computers out.
        let everyone = Acl {
            default: Action::Permit,
            ..Acl::default()
        };
        Ok(Self {
            listener: WsListen::bind(&format!("127.0.0.1:{port}"), everyone)?,
            settings,
            key: Uuid::new_v4().simple().to_string(),
        })
    }

    /// Where it listens.
    ///
    /// # Errors
    ///
    /// When the system does not say.
    pub fn address(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// What a page must hold to be served. Both sides prove it; it is never sent.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Serves who connects until the listener fails, and answers why it did.
    pub fn run(&self) -> io::Error {
        loop {
            match self.listener.accept() {
                Ok(Accepted::Connection(connection)) => {
                    let (settings, key) = (self.settings.clone(), self.key.clone());
                    thread::spawn(move || {
                        // A link that does not come up has nobody to be told.
                        if let Some(server) = server(&settings, &key) {
                            // The running link alone holds the server from here: with its end go the core and its sessions,
                            // once no call of it is still waiting.
                            let _ = server.serve(connection);
                        }
                    });
                }
                Ok(_) => {}
                Err(error) => return error,
            }
        }
    }
}

/// A server of one new core; none where no core can be made.
fn server(settings: &Settings, key: &str) -> Option<Server> {
    // A page plays no sound, and this computer is not to play it in its place.
    let app = BohioApp::new(settings)
        .ok()?
        .speakers(|_, _| Err("a page plays no sound".to_owned()));
    let core = CoreProvider::from(app);
    let mut registry = Registry::new(LIBRARY, env!("CARGO_PKG_VERSION"));
    registry
        .register_local(LIBRARY, |_| Some(library(core)))
        .ok()?;
    let options = LinkOptions::new(Trust::Trusted).key(key.as_bytes());
    Some(Server::new(registry, Kinds::new(), options))
}

/// `core` as the one instance of a provider: the other end of a link is handed a core and builds none.
fn library(core: CoreProvider) -> LibraryParts {
    let core = Arc::new(core);
    let provider = ProviderParts::builder(PROVIDER)
        .name("Bohío")
        .kinds(&[<dyn Core as Kind>::NAME])
        .table(KindTable::new(
            <dyn Core as Kind>::NAME,
            (&raw const TABLE).cast::<c_void>(),
            size_of::<Table>(),
        ))
        .kind_descriptions(kind_document(KINDS))
        // The table is of this type, and what it points at is dropped with the descriptor.
        .ctx(Arc::as_ptr(&core).cast_mut().cast::<c_void>())
        .keep(core)
        .build();
    LibraryParts::new(LIBRARY, env!("CARGO_PKG_VERSION"), vec![provider])
}
