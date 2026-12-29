use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::thread;

/// Binds `port_a` and `port_b` on all interfaces and serves
/// [`serve_pair`] on them.
///
/// Blocks until both connections have closed.
pub fn run_pair(port_a: u16, port_b: u16) -> io::Result<()> {
    // Without this the second bind fails with the OS's "address already in
    // use", which names neither port and sends the caller looking for a
    // process that does not exist.
    if port_a == port_b {
        return Err(io::Error::other(format!(
            "both ports are {port_a}, but a pair needs two distinct ports: \
             they are the two ends of one cable, and one socket cannot be both"
        )));
    }
    serve_pair(
        TcpListener::bind(("0.0.0.0", port_a))?,
        TcpListener::bind(("0.0.0.0", port_b))?,
    )
}

/// A virtual null-modem cable: accepts one connection on each listener,
/// then copies bytes between them in both directions until both close.
///
/// Each side accepts once and stops, since a cable has two ends and a third
/// connection would have no side to send its bytes to.
pub fn serve_pair(listener_a: TcpListener, listener_b: TcpListener) -> io::Result<()> {
    // Both sides are accepted concurrently so neither client has to wait
    // for the other to dial first.
    let accept_a = thread::spawn(move || listener_a.accept());
    let (stream_b, _) = listener_b.accept()?;
    let (stream_a, _) = accept_a
        .join()
        .map_err(|_| io::Error::other("accept thread for side A panicked"))??;

    // Nagle off on both ends, so the rig adds no delay of its own to what
    // is measured through it. Best-effort.
    let _ = stream_a.set_nodelay(true);
    let _ = stream_b.set_nodelay(true);

    let a_to_b = stream_a.try_clone()?;
    let b_from_a = stream_b.try_clone()?;
    let forward_a_to_b = thread::spawn(move || copy_until_closed(stream_a, b_from_a));
    let forward_b_to_a = thread::spawn(move || copy_until_closed(stream_b, a_to_b));
    let _ = forward_a_to_b.join();
    let _ = forward_b_to_a.join();
    Ok(())
}

/// Copies `src` to `dst` until either end closes or errors, then shuts
/// down `dst`'s write half so the far client sees the close.
fn copy_until_closed(mut src: TcpStream, mut dst: TcpStream) {
    let mut buf = [0u8; 4096];
    loop {
        match src.read(&mut buf) {
            Ok(n) if n > 0 => {
                if dst.write_all(&buf[..n]).is_err() {
                    return;
                }
            }
            _ => {
                let _ = dst.shutdown(Shutdown::Write);
                return;
            }
        }
    }
}
