//! Byte-path fixtures for proving [`tcp`](crate::tcp) without hardware.
//!
//! A userspace program cannot create a Windows COM port, so a client of a
//! serial console cannot be pointed at anything made here as a device. What
//! can be made is a socket peer: an echo server, or two sockets joined as a
//! null-modem cable. A session opened against either is a real byte round
//! trip, through a socket rather than a UART.
//!
//! A TCP socket has no line discipline, so these exercise the byte path,
//! framing and session lifecycle, and nothing about baud rate, parity, stop
//! bits or flow control. A clean run is no evidence those settings work on
//! hardware.
//!
//! `run_*` bind all interfaces and block; `serve_*` take listeners the
//! caller already holds, so a test binds port 0 and reads the address back.
//!
//! ```
//! use std::io::{Read, Write};
//! use std::net::{TcpListener, TcpStream};
//!
//! let listener = TcpListener::bind("127.0.0.1:0").unwrap();
//! let addr = listener.local_addr().unwrap();
//! std::thread::spawn(move || coqui_serial::testing::serve_loopback(listener));
//!
//! let mut client = TcpStream::connect(addr).unwrap();
//! client.write_all(b"ping").unwrap();
//! let mut echoed = [0u8; 4];
//! client.read_exact(&mut echoed).unwrap();
//! assert_eq!(&echoed, b"ping");
//! ```

mod loopback;
mod pair;

pub use loopback::{run_loopback, serve_loopback};
pub use pair::{run_pair, serve_pair};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn local() -> (TcpListener, std::net::SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        (listener, addr)
    }

    #[test]
    fn loopback_echoes_each_connection_independently() {
        let (listener, addr) = local();
        thread::spawn(move || serve_loopback(listener));
        let mut first = TcpStream::connect(addr).unwrap();
        let mut second = TcpStream::connect(addr).unwrap();
        second.write_all(b"two").unwrap();
        first.write_all(b"one").unwrap();
        let mut buf = [0u8; 3];
        first.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"one");
        second.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"two");
    }

    #[test]
    fn pair_carries_bytes_both_ways_and_propagates_close() {
        let (la, addr_a) = local();
        let (lb, addr_b) = local();
        let server = thread::spawn(move || serve_pair(la, lb));
        let mut a = TcpStream::connect(addr_a).unwrap();
        let mut b = TcpStream::connect(addr_b).unwrap();
        a.write_all(b"to-b").unwrap();
        let mut buf = [0u8; 4];
        b.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"to-b");
        b.write_all(b"to-a").unwrap();
        a.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"to-a");
        a.shutdown(std::net::Shutdown::Write).unwrap();
        let mut rest = Vec::new();
        b.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());
        drop(b);
        drop(a);
        server.join().unwrap().unwrap();
    }

    #[test]
    fn pair_refuses_one_port_for_both_sides() {
        let err = run_pair(7001, 7001).unwrap_err();
        assert!(err.to_string().contains("two distinct ports"));
    }
}
