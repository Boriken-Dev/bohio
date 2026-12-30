// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The exchange with a Kerberos domain controller that the sign-in asks for: over TCP or UDP, on the thread that
//! signs in.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use sspi::network_client::NetworkClient;
use sspi::{Error, ErrorKind, NetworkProtocol, NetworkRequest};

/// The largest datagram there is.
const DATAGRAM: usize = 65_535;

pub(crate) struct Kdc {
    /// How long connecting, and each wait for the controller, may take.
    pub limit: Duration,
    /// The most bytes taken as a reply.
    pub most: usize,
}

fn addresses(request: &NetworkRequest) -> io::Result<Vec<SocketAddr>> {
    let host = request.url.host_str().unwrap_or_default();
    let host = host.trim_matches(['[', ']']);
    let found: Vec<_> = (host, request.url.port().unwrap_or(88))
        .to_socket_addrs()?
        .collect();
    if found.is_empty() {
        return Err(io::Error::other("the domain controller has no address"));
    }
    Ok(found)
}

impl Kdc {
    /// A request and its reply as TCP carries them: each behind its length in four bytes.
    fn tcp(&self, request: &NetworkRequest) -> io::Result<Vec<u8>> {
        let mut failed = None;
        for address in addresses(request)? {
            match TcpStream::connect_timeout(&address, self.limit) {
                Ok(mut stream) => {
                    stream.set_read_timeout(Some(self.limit))?;
                    stream.set_write_timeout(Some(self.limit))?;
                    stream.write_all(&request.data)?;
                    let mut size = [0; 4];
                    stream.read_exact(&mut size)?;
                    let length = usize::try_from(u32::from_be_bytes(size))
                        .ok()
                        .filter(|length| *length <= self.most)
                        .ok_or_else(|| io::Error::other("its reply is longer than max_value"))?;
                    let mut reply = size.to_vec();
                    reply.resize(4 + length, 0);
                    stream.read_exact(&mut reply[4..])?;
                    return Ok(reply);
                }
                Err(error) => failed = Some(error),
            }
        }
        Err(failed.unwrap_or_else(|| io::Error::other("no address answered")))
    }

    fn udp(&self, request: &NetworkRequest) -> io::Result<Vec<u8>> {
        let address = addresses(request)?[0];
        let any: SocketAddr = if address.is_ipv4() {
            ([0, 0, 0, 0], 0).into()
        } else {
            ([0; 16], 0).into()
        };
        let socket = UdpSocket::bind(any)?;
        socket.connect(address)?;
        socket.set_read_timeout(Some(self.limit))?;
        socket.send(&request.data)?;
        let mut datagram = vec![0; DATAGRAM.min(self.most)];
        let length = socket.recv(&mut datagram)?;
        let size = u32::try_from(length).map_err(io::Error::other)?;
        let mut reply = size.to_be_bytes().to_vec();
        reply.extend_from_slice(&datagram[..length]);
        Ok(reply)
    }
}

impl NetworkClient for Kdc {
    fn send(&self, request: &NetworkRequest) -> sspi::Result<Vec<u8>> {
        let answered = match request.protocol {
            NetworkProtocol::Tcp => self.tcp(request),
            NetworkProtocol::Udp => self.udp(request),
            NetworkProtocol::Http | NetworkProtocol::Https => {
                Err(io::Error::other("a Kerberos proxy over HTTP is not spoken"))
            }
        };
        answered.map_err(|error| {
            Error::new(
                ErrorKind::NoAuthenticatingAuthority,
                format!("the domain controller: {error}"),
            )
        })
    }
}
