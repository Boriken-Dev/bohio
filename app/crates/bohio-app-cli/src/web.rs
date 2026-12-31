//! The app's page and its link, served on one port to a browser of this computer. Each link has a core of its own, which ends
//! with it and its sessions.

use std::ffi::c_void;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use bohio_app::kinds::{Core, KINDS};
use bohio_app::model::Settings;
use bohio_app::{BohioApp, CoreProvider};
use coqui_transport_web::websocket::{Answer, Frames, Taken};
use guatiao::library::kind::{LibraryParts, ProviderParts, kind_document};
use guatiao::library::{Kind, KindTable, Registry};
use guatiao_source_remote::transport::ws;
use guatiao_source_remote::{Kinds, Link, LinkError, LinkOptions, PerLinkServer, Server, Trust};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use hyper_util::server::conn::auto::upgrade::downcast;
use tokio::net::TcpStream;
use tower_http::services::ServeDir;
use uuid::Uuid;

use crate::{Failure, Places, World};

/// The name of the library and of its one provider.
const LIBRARY: &str = "bohio-app";
const PROVIDER: &str = "bohio_app_core";

/// The longest the stop signal waits to be seen.
const PAUSE: Duration = Duration::from_millis(200);
/// The longest the end waits for the sessions of the links to be ended.
const LEAVING: Duration = Duration::from_secs(5);

/// What a browser is told with every answer: keep nothing, guess no type, name no referrer, show it in no frame and load
/// nothing from elsewhere. Flutter compiles wasm, styles its elements and makes workers and pictures of its own.
const HEADERS: [(HeaderName, &str); 4] = [
    (header::CACHE_CONTROL, "no-store"),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "no-referrer"),
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob:; font-src 'self' data:; worker-src 'self' blob:; frame-ancestors 'none'; \
         base-uri 'self'; form-action 'none'",
    ),
];

type Table = <dyn Core as Kind>::Vtable;
static TABLE: Table = Table::of::<CoreProvider>();

pub(crate) fn web(places: &Places, port: u16, world: &mut World<'_>) -> Result<u8, Failure> {
    let folder = places.web.as_deref();
    let Some(folder) = folder.filter(|folder| folder.join("index.html").is_file()) else {
        let folder = folder.map_or_else(
            || "the folder web beside this program".to_owned(),
            |folder| folder.display().to_string(),
        );
        return Err(Failure::failed(format!(
            "there is no page to serve in {folder}: put there the build/web that \
             `flutter build web --no-web-resources-cdn --csp` makes in app/ui"
        )));
    };
    places.prepare()?;
    let web = Web::bind(places.settings(), folder, port).map_err(|error| {
        if error.kind() == io::ErrorKind::AddrInUse {
            Failure::failed(format!(
                "port {port} is in use: give another with --port, or 0 for a free one"
            ))
        } else {
            error.into()
        }
    })?;
    writeln!(world.out, "http://{}/#{}", web.address()?, web.key())?;
    world.out.flush()?;
    web.run(Arc::clone(&world.stop))?;
    Ok(0)
}

/// Where a browser gets the page, and the page its core.
pub struct Web {
    listener: TcpListener,
    folder: PathBuf,
    settings: Settings,
    key: String,
}

impl Web {
    /// Listens at `port` of 127.0.0.1, or at a free one for 0, for the files of `folder` and for cores made from `settings`.
    ///
    /// # Errors
    ///
    /// When the port cannot be listened at.
    pub fn bind(settings: Settings, folder: &Path, port: u16) -> io::Result<Self> {
        // The address bound is what keeps other computers out.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            folder: folder.to_owned(),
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

    /// What a page must hold to be served a core. Both sides prove it; it is never sent.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Serves until `stop` is set, then ends every link and its sessions.
    ///
    /// # Errors
    ///
    /// When it cannot begin to serve.
    pub fn run(self, stop: Arc<AtomicBool>) -> io::Result<()> {
        // Every core holds a sender, and nothing is ever sent: the receiver is told when the last core is gone.
        let (held, gone) = mpsc::channel();
        let links = Arc::new(Links {
            port: self.address()?.port(),
            server: server(self.settings, &self.key, held),
        });
        let pages = Router::new()
            .route("/link", get(link))
            .with_state(Arc::clone(&links))
            .fallback_service(ServeDir::new(self.folder))
            .layer(axum::middleware::map_response(guarded));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(self.listener)?;
            tokio::spawn(axum::serve(listener, pages).into_future());
            while !stop.load(Ordering::SeqCst) {
                tokio::time::sleep(PAUSE).await;
            }
            io::Result::Ok(())
        })?;
        // Ends the listener and every connection still asking for a file, whatever it is in the middle of.
        drop(runtime);
        links.server.end_links();
        // It holds the first sender.
        drop(links);
        // A call that waits longer than this goes with the process.
        let _ = gone.recv_timeout(LEAVING);
        Ok(())
    }
}

async fn guarded(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in HEADERS {
        headers.insert(name, HeaderValue::from_static(value));
    }
    // An OpenType font is served under the type it had before there were font types.
    if headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind == "application/font-sfnt")
    {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("font/otf"));
    }
    response
}

/// What the links of one run share.
struct Links {
    port: u16,
    server: PerLinkServer,
}

/// Answers a WebSocket of this server's own page, and gives the connection to a thread of its own.
async fn link(State(links): State<Arc<Links>>, mut request: Request) -> Response {
    let headers = request.headers();
    if !own(headers, links.port) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let websocket = headers
        .get(header::UPGRADE)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && headers
            .get(header::SEC_WEBSOCKET_VERSION)
            .is_some_and(|value| value == "13");
    let Some(key) = headers.get(header::SEC_WEBSOCKET_KEY).filter(|_| websocket) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let protocols = headers.get_all(header::SEC_WEBSOCKET_PROTOCOL).iter();
    let answer = Answer::to(
        key.as_bytes(),
        protocols.filter_map(|value| value.to_str().ok()),
    );
    let response = (
        StatusCode::SWITCHING_PROTOCOLS,
        [
            (header::CONNECTION, "upgrade"),
            (header::UPGRADE, "websocket"),
        ],
        [(header::SEC_WEBSOCKET_ACCEPT, answer.accept().to_owned())],
        answer
            .protocol()
            .map(|protocol| [(header::SEC_WEBSOCKET_PROTOCOL, protocol)]),
        (),
    )
        .into_response();
    let upgrading = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        if let Some(taken) = upgrading.await.ok().and_then(taken) {
            thread::spawn(move || links.serve(&answer, taken));
        }
    });
    response
}

/// Whether the request names this server as this computer does, and comes from no page but its own. A browser always says
/// which page a WebSocket is of; a program that says none could as well say the right one.
fn own(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    // A browser leaves out the port that `http` stands for.
    let port = if port == 80 {
        String::new()
    } else {
        format!(":{port}")
    };
    ["127.0.0.1", "localhost"]
        .iter()
        .any(|name| host == format!("{name}{port}"))
        && headers
            .get(header::ORIGIN)
            .is_none_or(|origin| origin.as_bytes() == format!("http://{host}").as_bytes())
}

/// The connection hyper gives up once it has answered 101: the socket out of the runtime, and what was read past the request.
fn taken(upgraded: Upgraded) -> Option<Taken> {
    let parts = downcast::<TokioIo<TcpStream>>(upgraded).ok()?;
    Some(Taken {
        tcp: parts.io.into_inner().into_std().ok()?,
        tls: None,
        read: parts.read_buf.to_vec(),
    })
}

impl Links {
    /// Makes a link of the connection, which the server then keeps until either side ends it.
    fn serve(&self, answer: &Answer, taken: Taken) {
        // A link that does not come up has nobody to be told.
        let Ok(channel) = answer.channel(taken, ws::limits(), Frames::Binary) else {
            return;
        };
        let connection = ws::from_channel(channel, "a page", false);
        if let Err(LinkError::Registry(why)) = self.server.serve(connection) {
            tracing::error!("a page got no core: {why}");
        }
    }
}

/// Gives each link a new core, once its page has proved `key`. The core ends with the link, and its sessions with it, once no
/// call of the page is still waiting.
fn server(settings: Settings, key: &str, held: Sender<()>) -> PerLinkServer {
    let core = move |_: &Link| -> Result<Registry, String> {
        let core = BohioApp::new(&settings)
            .map_err(|error| error.to_string())?
            // A page plays no sound, and this computer is not to play it in its place.
            .speakers(|_, _| Err("a page plays no sound".to_owned()));
        // Dropped after the core, whose sessions are ended by then.
        let library = library(CoreProvider::from(core), held.clone());
        let mut registry = Registry::new(LIBRARY, env!("CARGO_PKG_VERSION"));
        registry
            .register_local(LIBRARY, |_| Some(library))
            .map_err(|error| error.to_string())?;
        Ok(registry)
    };
    let options = LinkOptions::new(Trust::Trusted).key(key.as_bytes());
    Server::for_each_link(core, Kinds::new(), options)
}

/// `core` as the one instance of a provider: the other end of a link is handed a core and builds none. `held` is let go
/// when the core has been.
fn library(core: CoreProvider, held: Sender<()>) -> LibraryParts {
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
        // The fields of a tuple are dropped in their order.
        .keep((core, held))
        .build();
    LibraryParts::new(LIBRARY, env!("CARGO_PKG_VERSION"), vec![provider])
}
