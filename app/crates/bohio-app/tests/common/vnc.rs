//! A VNC server of one colour, written from the bytes RFC 6143 gives.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

pub const WIDTH: u16 = 6;
pub const HEIGHT: u16 = 5;
/// Blue, green and red.
pub const COLOUR: [u8; 3] = [10, 20, 30];

/// One that listens until the test ends. It asks for a password and takes any.
pub struct FakeVnc {
    pub address: String,
    /// What the clients do: a key as its keysym and whether it went down, the pointer as its mask and place, a text.
    pub done: Receiver<Done>,
    /// The connections that got in, to say something on.
    pub open: Receiver<TcpStream>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    Key(u32, bool),
    Pointer(u8, u16, u16),
    Text(Vec<u8>),
    Size(u16, u16),
    /// Its sound: 0 begins, 1 ends.
    Sound(u8),
}

fn read<const N: usize>(stream: &mut TcpStream) -> std::io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn skip(stream: &mut TcpStream, count: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![0; count];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn greet(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(b"RFB 003.008\n")?;
    read::<12>(stream)?;
    stream.write_all(&[1, 2])?;
    read::<1>(stream)?;
    stream.write_all(&[7; 16])?;
    read::<16>(stream)?;
    stream.write_all(&[0; 4])?;
    read::<1>(stream)?;
    let mut hello = [WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat();
    hello.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    hello.extend([0, 0, 0, 1, b'v']);
    stream.write_all(&hello)
}

fn serve(stream: &mut TcpStream, done: &Sender<Done>) -> std::io::Result<()> {
    loop {
        match read::<1>(stream)?[0] {
            0 => drop(read::<19>(stream)?),
            2 => {
                let [_, high, low] = read::<3>(stream)?;
                skip(stream, 4 * usize::from(u16::from_be_bytes([high, low])))?;
            }
            3 => {
                if read::<9>(stream)?[0] == 0 {
                    let size = [WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat();
                    // The one screen it has, which says that its size may be asked for.
                    let mut all = vec![0, 0, 0, 2, 0, 0, 0, 0];
                    all.extend(&size);
                    all.extend((-308_i32).to_be_bytes());
                    all.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
                    all.extend(&size);
                    all.extend([0; 4]);
                    // The picture, as it is.
                    all.extend([0; 4]);
                    all.extend(&size);
                    all.extend([0; 4]);
                    let [blue, green, red] = COLOUR;
                    all.extend([blue, green, red, 0].repeat(usize::from(WIDTH * HEIGHT)));
                    stream.write_all(&all)?;
                }
            }
            4 => {
                let [down, _, _, a, b, c, d] = read::<7>(stream)?;
                let _ = done.send(Done::Key(u32::from_be_bytes([a, b, c, d]), down != 0));
            }
            5 => {
                let [mask, a, b, c, d] = read::<5>(stream)?;
                let at = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
                let _ = done.send(Done::Pointer(mask, at.0, at.1));
            }
            6 => {
                let [_, _, _, a, b, c, d] = read::<7>(stream)?;
                let text = skip(stream, u32::from_be_bytes([a, b, c, d]) as usize)?;
                let _ = done.send(Done::Text(text));
            }
            251 => {
                let [_, a, b, c, d, screens, _] = read::<7>(stream)?;
                skip(stream, 16 * usize::from(screens))?;
                let size = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
                let _ = done.send(Done::Size(size.0, size.1));
            }
            255 => {
                let [_, _, what] = read::<3>(stream)?;
                match what {
                    2 => drop(read::<6>(stream)?),
                    what => drop(done.send(Done::Sound(what))),
                }
            }
            other => panic!("a client says no {other}"),
        }
    }
}

impl FakeVnc {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = listener.local_addr().expect("bound").to_string();
        let ((say, done), (hand, open)) = (channel(), channel());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                if greet(&mut stream).is_ok() {
                    let _ = hand.send(stream.try_clone().expect("a second handle"));
                    let _ = serve(&mut stream, &say);
                }
            }
        });
        Self {
            address,
            done,
            open,
        }
    }
}
