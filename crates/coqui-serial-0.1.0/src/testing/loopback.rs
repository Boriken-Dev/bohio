use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};

/// Binds `port` on all interfaces and serves [`serve_loopback`] on it.
///
/// Blocks for as long as the listener lives.
pub fn run_loopback(port: u16) -> io::Result<()> {
    serve_loopback(TcpListener::bind(("0.0.0.0", port))?)
}

/// Echoes every byte back to whichever client sent it, on each connection
/// `listener` accepts.
///
/// Each connection runs on its own thread, so a silent client cannot block
/// a later one. Returns only when `listener` stops accepting.
pub fn serve_loopback(listener: TcpListener) -> io::Result<()> {
    for stream in listener.incoming().flatten() {
        // `flatten` skips a failed accept: that is one connection's problem.
        std::thread::spawn(move || {
            let _ = echo(stream);
        });
    }
    Ok(())
}

fn echo(mut stream: TcpStream) -> io::Result<()> {
    // Nagle off: an echo of one keystroke is the small write Nagle delays,
    // and the delay would sit in every latency measured through this.
    // Best-effort; a socket that refuses the option still echoes.
    let _ = stream.set_nodelay(true);
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        stream.write_all(&buf[..n])?;
    }
}
