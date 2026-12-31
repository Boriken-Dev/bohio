//! RFB inside the messages of a WebSocket, as web servers and gateways carry it for viewers that run in a browser.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bohio_api::guatiao::library::ProviderError;
use bohio_api::unavailable;
use coqui_syshttp::tls::{ClientCertificates, Tls, Trust};
use futures_util::{Sink, Stream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::SEC_WEBSOCKET_PROTOCOL;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Error, Message};

use crate::asking::Asking;
use crate::refuse;

/// The most one message holds.
const MESSAGE: usize = 16 * 1024 * 1024;

/// What asks `machine` for the WebSocket at `path`. No error tells the path, which may hold a ticket.
pub(crate) fn request(machine: &str, path: &str) -> Result<Request, ProviderError> {
    let wrong = || refuse("web_path is the path of a WebSocket, such as /websockify");
    if !path.starts_with('/') {
        return Err(wrong());
    }
    let mut request = format!("ws://{machine}{path}")
        .into_client_request()
        .map_err(|_| wrong())?;
    // Some servers take no WebSocket that names none, and this is the one for RFB.
    request
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static("binary"));
    Ok(request)
}

/// Encrypts `stream` to `host`, once the server showed a certificate that the authorities or a person trust. `None` where the
/// person was asked: the server may have given up on this connection meanwhile.
pub(crate) async fn secured(
    asking: &Asking,
    machine: &str,
    host: &str,
    trust: &Trust,
    stream: TcpStream,
) -> Result<Option<TlsStream<TcpStream>>, ProviderError> {
    let gone = |why: &str| unavailable(&format!("{machine}: {why}"));
    let (config, look) = Tls::builder()
        .trust(trust.clone())
        .client_certificates(ClientCertificates::None)
        .build()
        .and_then(|tls| tls.look())
        .map_err(|why| gone(&why.to_string()))?;
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| gone("its name is none a certificate can have"))?;
    let stream = TlsConnector::from(config)
        .connect(name, stream)
        .await
        .map_err(|why| gone(&why.to_string()))?;
    let shown = look
        .shown()
        .ok_or_else(|| gone("it showed no certificate"))?;
    let problem = shown.problem.map(|problem| problem.to_string());
    let stood = asking.stood();
    if !asking.trusts_certificate(&shown.certificate, problem.as_deref()) {
        return Err(gone("its certificate is not trusted"));
    }
    Ok((asking.stood() == stood).then_some(stream))
}

/// Opens the WebSocket that `request` asks for on `stream`.
pub(crate) async fn open<S: AsyncRead + AsyncWrite + Unpin>(
    machine: &str,
    request: Request,
    stream: S,
) -> Result<Bytestream<S>, ProviderError> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MESSAGE))
        .max_frame_size(Some(MESSAGE));
    match tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await {
        Ok((socket, _)) => Ok(Bytestream::new(socket)),
        Err(Error::Http(answer)) => Err(unavailable(&format!(
            "{machine} opened no WebSocket at web_path: HTTP {}",
            answer.status().as_u16()
        ))),
        Err(_) => Err(unavailable(&format!(
            "{machine} opened no WebSocket at web_path"
        ))),
    }
}

/// What a WebSocket carries, as bytes: where a message ends means nothing.
#[derive(Debug)]
pub struct Bytestream<S> {
    socket: WebSocketStream<S>,
    /// Of the last message, what was not taken yet.
    left: Bytes,
}

impl<S> Bytestream<S> {
    /// The bytes that cross `socket`.
    #[must_use]
    pub fn new(socket: WebSocketStream<S>) -> Self {
        Self {
            socket,
            left: Bytes::new(),
        }
    }
}

fn broke(why: Error) -> io::Error {
    match why {
        Error::Io(why) => why,
        other => io::Error::other(other.to_string()),
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Bytestream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        while self.left.is_empty() {
            match ready!(Pin::new(&mut self.socket).poll_next(context)) {
                Some(Ok(Message::Close(_))) | None => return Poll::Ready(Ok(())),
                Some(Ok(message @ (Message::Binary(_) | Message::Text(_)))) => {
                    self.left = message.into_data();
                }
                Some(Ok(_)) => {}
                Some(Err(why)) => return Poll::Ready(Err(broke(why))),
            }
        }
        let count = buffer.remaining().min(self.left.len());
        buffer.put_slice(&self.left.split_to(count));
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Bytestream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut socket = Pin::new(&mut self.socket);
        ready!(socket.as_mut().poll_ready(context)).map_err(broke)?;
        socket
            .start_send(Message::binary(data.to_vec()))
            .map_err(broke)?;
        Poll::Ready(Ok(data.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket)
            .poll_flush(context)
            .map_err(broke)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket)
            .poll_close(context)
            .map_err(broke)
    }
}
