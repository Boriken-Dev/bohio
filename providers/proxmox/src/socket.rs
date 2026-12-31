//! A console's WebSocket.

use coqui_syshttp::stream::TlsStream;
use reqwest::Url;
use reqwest::header::{AUTHORIZATION, HeaderValue, SEC_WEBSOCKET_PROTOCOL};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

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
