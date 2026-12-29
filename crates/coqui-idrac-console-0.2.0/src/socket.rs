//! The WebSockets of a controller, one for the console and one for virtual media.

use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::{self, http};

use crate::error::{Error, Result};

/// Where a WebSocket is opened, and with what.
pub(crate) struct Place<'a> {
    pub(crate) host: &'a str,
    pub(crate) port: u16,
    pub(crate) path: &'a str,
    /// The name the token has in the address.
    pub(crate) parameter: &'a str,
    pub(crate) token: &'a str,
    /// The web session's.
    pub(crate) cookie: &'a str,
}

/// Opens a WebSocket on a stream that is already encrypted.
pub(crate) async fn upgrade<S>(stream: S, place: Place<'_>) -> Result<WebSocketStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Place { host, port, .. } = place;
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    // A token is all digits, so nothing in it has to be escaped.
    let address = format!(
        "wss://{authority}{}?{}={}",
        place.path, place.parameter, place.token
    );
    let mut request = http::Request::builder()
        .uri(address)
        .header("Host", authority)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", generate_key())
        .header("Sec-WebSocket-Protocol", "binary");
    if !place.cookie.is_empty() {
        request = request.header("Cookie", place.cookie);
    }
    let refused = |why: &dyn std::fmt::Display| {
        Error::Protocol(format!("no WebSocket at {}: {why}", place.path))
    };
    let request = request.body(()).map_err(|why| refused(&why))?;
    match tokio_tungstenite::client_async(request, stream).await {
        Ok((socket, _)) => Ok(socket),
        // Its answer may repeat the address, and with it the token.
        Err(tungstenite::Error::Http(answer)) => Err(refused(&answer.status())),
        Err(tungstenite::Error::Io(why)) => Err(why.into()),
        Err(_) => Err(refused(&"the controller did not agree to one")),
    }
}
