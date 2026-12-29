//! The Kerberos key distribution center, as the sign-in reaches it (RFC 4120 7.2: over TCP each message has its length
//! in four bytes before it, over UDP it goes without).

use std::io::{Error, ErrorKind};
use std::time::Duration;

use bohio_api::guatiao::library::ProviderError;
use ironrdp_connector::ConnectorResult;
use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::sspi::network_client::NetworkProtocol;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpStream, UdpSocket, lookup_host};

use crate::refuse;

/// How long one exchange may take.
const LIMIT: Duration = Duration::from_secs(5);

/// The longest reply that is taken: a ticket with its account's groups is a few kilobytes.
const LONGEST: usize = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Center {
    host: String,
    port: u16,
    udp: bool,
}

impl Center {
    pub(crate) fn read(text: &str) -> Result<Self, ProviderError> {
        let wrong = || refuse("kdc is a name or an address, with an optional port");
        let (udp, rest) = match text.split_once("://") {
            Some(("tcp", rest)) => (false, rest),
            Some(("udp", rest)) => (true, rest),
            Some(_) => return Err(wrong()),
            None => (false, text),
        };
        let (host, port) = if let Some(inside) = rest.strip_prefix('[') {
            let (host, after) = inside.split_once(']').ok_or_else(wrong)?;
            match after.strip_prefix(':') {
                Some(port) => (host, port.parse().map_err(|_| wrong())?),
                None if after.is_empty() => (host, 88),
                None => return Err(wrong()),
            }
        } else {
            match rest.split_once(':') {
                Some((host, port)) if !port.contains(':') => {
                    (host, port.parse().map_err(|_| wrong())?)
                }
                _ => (rest, 88),
            }
        };
        let odd = |c: char| c.is_whitespace() || c.is_control() || "/\\?#@%[]".contains(c);
        if host.is_empty() || host.chars().any(odd) || port == 0 {
            return Err(wrong());
        }
        Ok(Self {
            host: host.to_owned(),
            port,
            udp,
        })
    }

    pub(crate) fn url(&self) -> String {
        let scheme = if self.udp { "udp" } else { "tcp" };
        let (host, port) = (&self.host, self.port);
        if host.contains(':') {
            format!("{scheme}://[{host}]:{port}")
        } else {
            format!("{scheme}://{host}:{port}")
        }
    }

    async fn over_tcp(&self, message: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port)).await?;
        stream.write_all(message).await?;
        let mut prefix = [0; 4];
        stream.read_exact(&mut prefix).await?;
        let length = usize::try_from(u32::from_be_bytes(prefix)).unwrap_or(usize::MAX);
        if length > LONGEST {
            return Err(Error::new(ErrorKind::InvalidData, "its reply is too long"));
        }
        let mut reply = vec![0; 4 + length];
        reply[..4].copy_from_slice(&prefix);
        stream.read_exact(&mut reply[4..]).await?;
        Ok(reply)
    }

    async fn over_udp(&self, message: &[u8]) -> std::io::Result<Vec<u8>> {
        let to = lookup_host((self.host.as_str(), self.port))
            .await?
            .next()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "its name has no address"))?;
        let from = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let socket = UdpSocket::bind(from).await?;
        socket.connect(to).await?;
        socket.send(message.get(4..).unwrap_or_default()).await?;
        let mut datagram = vec![0; usize::from(u16::MAX)];
        let length = socket.recv(&mut datagram).await?;
        let prefix = u32::try_from(length).unwrap_or(u32::MAX).to_be_bytes();
        Ok([&prefix[..], &datagram[..length]].concat())
    }
}

/// Carries the sign-in's messages to the center of the settings, whatever address a message names.
pub(crate) struct Carrier<'a>(pub(crate) Option<&'a Center>);

impl ironrdp_tokio::NetworkClient for Carrier<'_> {
    async fn send(&mut self, request: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        let exchange = async {
            let center = self
                .0
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "none is configured"))?;
            match request.protocol {
                NetworkProtocol::Tcp => center.over_tcp(&request.data).await,
                NetworkProtocol::Udp => center.over_udp(&request.data).await,
                _ => Err(Error::new(ErrorKind::Unsupported, "no proxy is supported")),
            }
        };
        tokio::time::timeout(LIMIT, exchange)
            .await
            .unwrap_or_else(|_| Err(Error::new(ErrorKind::TimedOut, "it did not answer")))
            .map_err(|why| ironrdp_connector::custom_err!("reach the Kerberos server", why))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_a_port_and_a_way_of_its_own() {
        for (text, url) in [
            ("dc.lan", "tcp://dc.lan:88"),
            ("udp://dc.lan:8888", "udp://dc.lan:8888"),
            ("fe80::1", "tcp://[fe80::1]:88"),
            ("tcp://[fe80::1]:89", "tcp://[fe80::1]:89"),
        ] {
            assert_eq!(Center::read(text).unwrap().url(), url);
        }
        for wrong in [
            "",
            "http://dc",
            "dc:0",
            "dc:port",
            "a b",
            "[fe80::1",
            "u@dc",
        ] {
            assert!(Center::read(wrong).is_err(), "{wrong}");
        }
    }

    #[tokio::test]
    async fn a_reply_that_is_too_long_is_not_taken() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut asked = [0; 5];
            stream.read_exact(&mut asked).await.unwrap();
            stream.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
            asked
        });
        let center = Center::read(&format!("127.0.0.1:{port}")).unwrap();
        let why = center.over_tcp(&[0, 0, 0, 1, 7]).await.unwrap_err();
        assert!(why.to_string().contains("too long"), "{why}");
        assert_eq!(server.await.unwrap(), [0, 0, 0, 1, 7]);
    }
}
