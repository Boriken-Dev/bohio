//! A console's WebSocket, and the same as a stream of bytes.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use coqui_syshttp::stream::TlsStream;
use futures_util::{Sink, Stream};
use reqwest::Url;
use reqwest::header::{AUTHORIZATION, HeaderValue, SEC_WEBSOCKET_PROTOCOL};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Error, Message};

use crate::api::{Access, Failure};
use crate::trust::connect;

pub(crate) type Socket = WebSocketStream<TlsStream>;

/// Opens the WebSocket at `url`, which takes no message above `largest` bytes.
pub(crate) async fn open(access: &Access, url: Url, largest: usize) -> Result<Socket, Failure> {
    let machine = access.reach.machine();
    let gone = |why: &str| Failure::Gone(format!("{machine}: {why}"));
    // The URL holds the ticket, so no error here may tell it.
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| gone("no address for the console"))?;
    request
        .headers_mut()
        .insert(AUTHORIZATION, access.authorization()?);
    // pveproxy takes no WebSocket that names none.
    request
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static("binary"));
    let config = WebSocketConfig::default()
        .max_message_size(Some(largest))
        .max_frame_size(Some(largest));
    let limit = access.reach.limit;
    let opening = async {
        let stream = connect(&access.reach, &access.tls).await?;
        match tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await {
            Ok((socket, _)) => Ok(socket),
            Err(Error::Http(answer)) => Err(gone(&format!(
                "the console did not open: HTTP {}",
                answer.status().as_u16()
            ))),
            Err(_) => Err(gone("the console did not open")),
        }
    };
    tokio::time::timeout(limit, opening)
        .await
        .map_err(|_| gone("the console did not open in time"))?
}

/// What a WebSocket carries, as bytes: where a message ends means nothing.
pub(crate) struct Bytestream {
    socket: Socket,
    /// Of the last message, what was not taken yet.
    left: Bytes,
}

impl Bytestream {
    pub(crate) fn new(socket: Socket) -> Self {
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

impl AsyncRead for Bytestream {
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

impl AsyncWrite for Bytestream {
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
