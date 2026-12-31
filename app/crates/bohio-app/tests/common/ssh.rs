//! A machine reached with ssh, in the test's own process: it takes one password, and its shell says back what it is told.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use russh::keys::{Algorithm, HashAlg, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Handler, Msg, Session};
use russh::{Channel, ChannelId, ChannelOpenFailure, MethodKind};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use super::sftp::{Files, Sftp};

pub const USER: &str = "ana";
pub const PASSWORD: &str = "open-sesame";
/// What makes its shell end, with code 3.
pub const LEAVE: &str = "leave\r";

pub struct FakeSsh {
    pub address: SocketAddr,
    /// `sha256:HEX` of its key.
    pub fingerprint: String,
    /// The passwords it was given.
    pub tried: Arc<Mutex<Vec<String>>>,
    pub files: Files,
    /// What was typed to its shells.
    pub typed: Arc<Mutex<Vec<u8>>>,
    /// The shells that were begun, and those of them that ended.
    pub shells: Arc<(AtomicUsize, AtomicUsize)>,
    /// Where it was asked to carry a connection to, as `HOST:PORT`.
    pub carried: Arc<Mutex<Vec<String>>>,
    /// Set for it to carry none.
    pub forbids: Arc<AtomicBool>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl FakeSsh {
    pub fn start() -> Self {
        Self::on(0)
    }

    /// One on `port`, with a key of its own.
    pub fn on(port: u16) -> Self {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("a key");
        let digest = key.public_key().fingerprint(HashAlg::Sha256);
        let hex: String = digest
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let config = Arc::new(russh::server::Config {
            keys: vec![key],
            auth_rejection_time: std::time::Duration::from_millis(10),
            ..Default::default()
        });
        let tried: Arc<Mutex<Vec<String>>> = Arc::default();
        let files = Files::default();
        let shells: Arc<(AtomicUsize, AtomicUsize)> = Arc::default();
        let typed: Arc<Mutex<Vec<u8>>> = Arc::default();
        let carried: Arc<Mutex<Vec<String>>> = Arc::default();
        let forbids: Arc<AtomicBool> = Arc::default();
        let (stop, stopped) = oneshot::channel::<()>();
        let (ready, address) = std::sync::mpsc::channel();
        let thread = std::thread::spawn({
            let (tried, files) = (Arc::clone(&tried), Arc::clone(&files));
            let counted = Arc::clone(&shells);
            let typed = Arc::clone(&typed);
            let (carried, forbids) = (Arc::clone(&carried), Arc::clone(&forbids));
            move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("a runtime");
                runtime.block_on(async move {
                    let listener = TcpListener::bind(("127.0.0.1", port)).await.expect("bound");
                    ready
                        .send(listener.local_addr().expect("bound"))
                        .expect("told");
                    let serve = async {
                        while let Ok((socket, _)) = listener.accept().await {
                            let (config, tried) = (Arc::clone(&config), Arc::clone(&tried));
                            let files = Arc::clone(&files);
                            let counted = Arc::clone(&counted);
                            let typed = Arc::clone(&typed);
                            let carried = Arc::clone(&carried);
                            let forbids = Arc::clone(&forbids);
                            tokio::spawn(async move {
                                let served = Served {
                                    carried,
                                    forbids,
                                    tried,
                                    files,
                                    shells: Vec::new(),
                                    counted,
                                    typed,
                                    channel: None,
                                };
                                if let Ok(session) =
                                    russh::server::run_stream(config, socket, served).await
                                {
                                    let _ = session.await;
                                }
                            });
                        }
                    };
                    tokio::select! {
                        _ = stopped => {}
                        () = serve => {}
                    }
                });
                runtime.shutdown_background();
            }
        });
        Self {
            address: address.recv().expect("it listens"),
            fingerprint: format!("sha256:{hex}"),
            tried,
            files,
            typed,
            shells,
            carried,
            forbids,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    pub fn end(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for FakeSsh {
    fn drop(&mut self) {
        self.end();
    }
}

struct Served {
    tried: Arc<Mutex<Vec<String>>>,
    files: Files,
    /// The channels with a shell; what comes on others is not for it.
    shells: Vec<ChannelId>,
    counted: Arc<(AtomicUsize, AtomicUsize)>,
    channel: Option<Channel<Msg>>,
    typed: Arc<Mutex<Vec<u8>>>,
    carried: Arc<Mutex<Vec<String>>>,
    forbids: Arc<AtomicBool>,
}

impl Handler for Served {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.tried.lock().unwrap().push(password.to_owned());
        Ok(if user == USER && password == PASSWORD {
            Auth::Accept
        } else {
            Auth::Reject {
                proceed_with_methods: Some([MethodKind::Password].as_slice().into()),
                partial_success: false,
            }
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.carried.lock().unwrap().push(format!("{host}:{port}"));
        let there = match u16::try_from(port) {
            Ok(port) if !self.forbids.load(Ordering::SeqCst) => {
                TcpStream::connect((host, port)).await.ok()
            }
            _ => None,
        };
        let Some(mut there) = there else {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut there).await;
        });
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        columns: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, format!("{term} {columns}x{rows}\r\n").into_bytes())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shells.push(channel);
        self.counted.0.fetch_add(1, Ordering::SeqCst);
        session.channel_success(channel)
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.shells.contains(&channel) {
            self.counted.1.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(stream) = self.channel.take_if(|_| name == "sftp") else {
            return session.channel_failure(channel);
        };
        session.channel_success(channel)?;
        let files = Sftp::new(Arc::clone(&self.files));
        tokio::spawn(russh_sftp::server::run(stream.into_stream(), files));
        Ok(())
    }

    /// A command says itself back, but for the one that asks how its shell reads words.
    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        let said = if command.starts_with(b"exec printf '%s|'") {
            b"a\\|b c|".to_vec()
        } else {
            command.to_vec()
        };
        session.data(channel, said)?;
        session.exit_status_request(channel, 0)?;
        session.eof(channel)?;
        session.close(channel)
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        columns: u32,
        rows: u32,
        _: u32,
        _: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, format!("now {columns}x{rows}\r\n").into_bytes())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.shells.contains(&channel) {
            return Ok(());
        }
        self.typed.lock().unwrap().extend_from_slice(data);
        if data == LEAVE.as_bytes() {
            session.exit_status_request(channel, 3)?;
            return session.close(channel);
        }
        let mut said = b"said ".to_vec();
        said.extend_from_slice(data);
        session.data(channel, said)
    }
}
