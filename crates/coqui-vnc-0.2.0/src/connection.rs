//! A session in the channel its login has opened.

use crate::login::{Channel, Login};
use crate::options::Options;
use crate::session::Session;
use crate::{Error, Event};

/// A [`Session`] together with its encryption, which goes on where a [`Login`] ended.
///
/// It does no input or output of its own either, so it fits any transport and any way to wait:
///
/// ```no_run
/// use std::io::{Read, Write};
/// use std::net::TcpStream;
///
/// use coqui_vnc::{Connection, Credentials, Event, Login, LoginOptions, Options, Question};
///
/// let mut stream = TcpStream::connect("desk.example:5900")?;
/// let mut bytes = [0; 65536];
/// let mut login = Login::new(LoginOptions::new("desk.example"));
/// while !login.is_done() {
///     match login.question() {
///         Some(Question::Credentials { .. }) => login.log_in(&Credentials::new("me", "secret"))?,
///         Some(Question::Certificate { problem: None, .. }) => login.trust()?,
///         Some(other) => return Err(format!("nobody is here to answer {other:?}").into()),
///         None => {
///             let size = stream.read(&mut bytes)?;
///             login.receive(&bytes[..size])?;
///         }
///     }
///     stream.write_all(&login.take_output())?;
/// }
/// let mut connection = Connection::new(login, Options::new())?;
/// loop {
///     stream.write_all(&connection.take_output()?)?;
///     let size = stream.read(&mut bytes)?;
///     connection.receive(&bytes[..size])?;
///     while let Some(event) = connection.next_event() {
///         println!("{event:?}");
///     }
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Connection {
    channel: Channel,
    session: Session,
    /// What the channel had to answer by itself.
    output: Vec<u8>,
    plain: Vec<u8>,
}

impl Connection {
    /// Starts the session that a login has led to.
    ///
    /// # Errors
    ///
    /// [`Error::NotLoggedIn`] where the login is not complete, and those of [`Session::new`].
    pub fn new(login: Login, options: Options) -> Result<Self, Error> {
        let (desktop, channel, arrived, output) = login.finish().ok_or(Error::NotLoggedIn)?;
        let mut session = Session::new(desktop, options)?;
        session.receive(&arrived)?;
        Ok(Self {
            channel,
            session,
            output,
            plain: Vec::new(),
        })
    }

    /// Takes in bytes from the server, however they are cut.
    ///
    /// # Errors
    ///
    /// What was wrong with them. The connection cannot go on after that.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if !self.is_encrypted() {
            return self.session.receive(bytes);
        }
        self.plain.clear();
        self.channel
            .open(bytes, &mut self.plain, &mut self.output)?;
        self.session.receive(&self.plain)
    }

    /// What is to be sent to the server, which is then forgotten here.
    ///
    /// # Errors
    ///
    /// Those of the encryption.
    pub fn take_output(&mut self) -> Result<Vec<u8>, Error> {
        let mut output = core::mem::take(&mut self.output);
        if self.session.has_output() {
            let plain = self.session.take_output();
            self.channel.seal(&plain, &mut output)?;
        }
        Ok(output)
    }

    /// Whether there is anything to be sent.
    #[must_use]
    pub fn has_output(&self) -> bool {
        !self.output.is_empty() || self.session.has_output()
    }

    /// Tells the server that nothing more follows. What that takes is in the next output.
    pub fn close(&mut self) {
        self.channel.close(&mut self.output);
    }

    /// The next thing the server told.
    pub fn next_event(&mut self) -> Option<Event> {
        self.session.next_event()
    }

    /// Whether it is encrypted.
    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        self.channel.is_encrypted()
    }

    /// The session, to look at.
    #[must_use]
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// The session, to act in. What it has to send is in the next output.
    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }
}
