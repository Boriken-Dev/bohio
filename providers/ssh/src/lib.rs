// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bohio-ssh`: a machine reached over SSH as Bohío sources, with nothing of Bohío installed on it.
//!
//! One source is one connection to one host; channels are opened on it as peers ask. It serves the machine's terminal
//! (a pseudo-terminal that runs its login shell or a program) and its processes. A source that cannot connect is
//! reported unavailable with the reason and tried again after `reconnect_after`; building the source never touches the
//! network. Everything the account on the host can do, a peer holding the source can do.
//!
//! Besides the kinds, [`Connection`] is the same connection as a library: a command's output, the host's system, a
//! channel to a unix socket, and reverse forwards.

#![forbid(unsafe_code)]

mod agent;
mod asking;
mod command;
mod connection;
mod desktop;
mod files;
mod forward;
mod hosts;
mod known;
mod link;
mod openssh;
mod reverse;
mod session;
mod settings;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Provider, Status};
use bohio_api::model::{
    Delivery, Ending, EnvVar, ExecStart, SourceInfo, TerminalExit, TerminalOpen,
};
use bohio_api::{
    Asker, DesktopSession, DesktopSource, Directory, ExecSource, FilesSource, Process, Terminal,
    TerminalSource, vocab,
};
use bohio_x11::source::DesktopOf;
use russh::Sig;

use crate::asking::Asking;
pub use crate::connection::{Captured, Connection, Platform};
pub use crate::hosts::{HostsConfig, SshHosts};
use crate::link::{Link, Rt, lock, refuse};
pub use crate::reverse::ReverseForward;
use crate::session::{Open, Session};
pub use crate::settings::SshSettings;

/// The provider's id: `[source.<name>] provider = "ssh"`.
pub const ID: &str = "ssh";

/// A machine reached over SSH.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    ExecSource,
    FilesSource,
    DesktopSource,
    id = "ssh",
    name = "ssh",
    crate = ::bohio_api::guatiao,
    config = SshSettings
)]
pub struct Ssh {
    link: Option<Arc<Link>>,
    /// The connections made with somebody's answers, by who that is. Each lasts while something runs on it.
    asked: Mutex<HashMap<String, Weak<Link>>>,
    /// Whether the login shell read the probe line as POSIX does, once it was asked and the answer was the shell's own.
    posix: std::sync::OnceLock<bool>,
    files: Option<crate::files::SftpFiles>,
    desktop: Option<Arc<DesktopOf>>,
}

impl TryFrom<SshSettings> for Ssh {
    type Error = ProviderError;

    /// Checks the settings and starts the runtime; nothing touches the network.
    fn try_from(settings: SshSettings) -> Result<Self, Self::Error> {
        Self::made(settings, None)
    }
}

impl Ssh {
    fn made(
        settings: SshSettings,
        owner: Option<Arc<Object<dyn Asker>>>,
    ) -> Result<Self, ProviderError> {
        let read = settings.read()?;
        for line in settings.non_default() {
            tracing::warn!("non-default: ssh source {}: {line}", read.host);
        }
        let rt = Rt::new(read.worker_threads)?;
        let display = read.x11_display;
        let link = Link::owned(read, rt, owner);
        let desktop = display.map(|display| {
            Arc::new(DesktopOf::new(Arc::new(crate::desktop::desktop(
                &link, display,
            ))))
        });
        Ok(Self {
            asked: Mutex::default(),
            posix: std::sync::OnceLock::new(),
            desktop,
            files: Some(crate::files::SftpFiles(crate::files::Files::new(
                Arc::clone(&link),
            ))),
            link: Some(link),
        })
    }
}

impl core::fmt::Debug for Ssh {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Ssh")
            .field("target", &self.link.as_ref().map(|link| link.target()))
            .finish()
    }
}

impl Ssh {
    /// A source that is `asker`'s: whatever it needs to know to reach the host, for a command, a file, a terminal or the
    /// desktop, it asks them, and one connection serves every use. Whoever else opens something is asked nothing.
    ///
    /// For an application that made the source for one machine. A question may stand while other uses wait for its answer;
    /// an answer that is refused is not asked for again within `reconnect_after`. Describing the source connects to nothing
    /// and asks nothing.
    ///
    /// Its errors name no address, account, key or file, since whoever uses it need not be `asker`: what kept a connection
    /// from being made is told by [`Ssh::trouble`].
    ///
    /// # Errors
    ///
    /// As [`Ssh::try_from`].
    pub fn attended(
        settings: SshSettings,
        asker: Object<dyn Asker>,
    ) -> Result<Self, ProviderError> {
        Self::made(settings, Some(Arc::new(asker)))
    }

    /// Why the last connection of a source made with [`Ssh::attended`] could not be made, in full, for whom it asks. It is
    /// told once.
    pub fn trouble(&self) -> Option<String> {
        self.link().ok()?.trouble()
    }

    /// The source's connection as a library handle, sharing its login and its limits.
    ///
    /// # Errors
    /// `NULL` for a source built with no host.
    pub fn connection(&self) -> Result<Connection, ProviderError> {
        Ok(Connection::of(Arc::clone(self.link()?)))
    }

    fn link(&self) -> Result<&Arc<Link>, ProviderError> {
        self.link
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no host is configured"))
    }

    /// Refuses a command line that carries words until the account's login shell has been seen to read quotes as a POSIX
    /// shell does (`login_shell_check`); the probe runs once for the source.
    fn require_posix_shell(&self, link: &Arc<Link>) -> Result<(), ProviderError> {
        if !link.settings.login_shell_check {
            return Ok(());
        }
        let posix = match self.posix.get() {
            Some(posix) => *posix,
            None => {
                // A failure to log in or to open a channel is that failure, not an answer about the shell, and a probe
                // that did not end says nothing about it either: neither is kept, and the next start asks again.
                let posix = match self.probe_login_shell(link)? {
                    command::Probe::Posix => true,
                    command::Probe::Other => false,
                    command::Probe::Unknown => {
                        return Err(bohio_api::unavailable(
                            "the account's login shell did not answer the probe in time, so it is not known to read a command line as a POSIX shell does; try again (`login_shell_check = false` skips this check)",
                        ));
                    }
                };
                *self.posix.get_or_init(|| posix)
            }
        };
        if posix {
            Ok(())
        } else {
            Err(ProviderError::new(
                Status::GUATIAO_ERR_UNSUPPORTED,
                "the account's login shell does not read a command line as a POSIX shell does, so a program's words cannot be quoted for it; use an account whose login shell is sh, bash or zsh (`login_shell_check = false` skips this check)",
            ))
        }
    }

    /// Runs the probe line and reads what it prints.
    fn probe_login_shell(&self, link: &Arc<Link>) -> Result<command::Probe, ProviderError> {
        let session = link.rt.block_on(Session::start(
            link,
            Open {
                pty: None,
                command: Some(command::PROBE_LINE.to_owned()),
                stdin: false,
            },
        ))?;
        let deadline = Instant::now() + link.settings.operation_timeout;
        let left = || {
            u64::try_from(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
            )
            .unwrap_or(u64::MAX)
        };
        let (mut output, mut chunk) = (Vec::new(), [0_u8; 256]);
        // Read to the end of the output: an rc file may print before the line does. Only the tail is kept.
        loop {
            let wait = left();
            if wait == 0 {
                break;
            }
            match session.read(1, &mut chunk, wait) {
                Ok(count) if count > 0 => {
                    output.extend_from_slice(&chunk[..usize::try_from(count).unwrap_or(0)]);
                    if output.len() > command::PROBE_KEEP {
                        output.drain(..output.len() - command::PROBE_KEEP);
                    }
                }
                _ => break,
            }
        }
        // Let the channel end before the program's own starts, so the probe holds none of the server's sessions.
        let ended = session.wait(left()).is_some();
        let _ = session.kill();
        Ok(command::probe_verdict(&output, ended))
    }

    /// The link of `asking`'s own, connected: made with the source's settings and with what they answer.
    fn link_asking(&self, shared: &Arc<Link>, asking: Asking) -> Result<Arc<Link>, ProviderError> {
        let new = || Link::new((*shared.settings).clone(), Arc::clone(&shared.rt));
        let who = asking.who()?;
        // An empty name is nobody's: what it opens is shared with no one.
        let link = if who.is_empty() {
            new()
        } else {
            let mut asked = lock(&self.asked);
            asked.retain(|_, link| link.strong_count() > 0);
            asked.get(&who).and_then(Weak::upgrade).unwrap_or_else(|| {
                let link = new();
                asked.insert(who, Arc::downgrade(&link));
                link
            })
        };
        link.rt.block_on(link.conn_for(Some(&Arc::new(asking))))?;
        Ok(link)
    }

    fn sftp(&self) -> Result<&crate::files::SftpFiles, ProviderError> {
        self.files
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no host is configured"))
    }

    /// Whether the host can be reached now, and why not.
    fn reach(&self) -> Result<(), String> {
        let link = self.link().map_err(|error| error.message().to_string())?;
        let mut wait = link.settings.connect_timeout + link.settings.operation_timeout;
        if link.settings.agent {
            wait += link.settings.agent_timeout;
        }
        if link.settings.openssh.is_some() {
            return link.rt.block_on(crate::openssh::probe(link, wait));
        }
        match link
            .rt
            .block_on(async { tokio::time::timeout(wait, link.conn()).await })
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(error.message().to_string()),
            Err(_) => Err(format!("{}: no answer in time", link.target())),
        }
    }

    fn info(&self, offers: &[&str], lacks: &[&str]) -> SourceInfo {
        // A source that hands its programs the node's display says so, for the node to hold such a start to the GUI grants.
        let forwards = self.link().is_ok_and(|link| link.settings.x11_forward);
        let mut offers = offers.to_vec();
        if forwards {
            offers.push(vocab::exec::X11_FORWARD);
        }
        if self.link().is_ok_and(|link| link.is_attended()) {
            offers.retain(|word| *word != vocab::terminal::ASKS);
        }
        let info = SourceInfo::new(ID, &offers, lacks);
        if let Ok(link) = self.link()
            && link.is_attended()
        {
            return match link.known_away() {
                None => info,
                Some(reason) => info.unavailable(&reason),
            };
        }
        match self.reach() {
            Ok(()) => info,
            Err(reason) => info.unavailable(&reason),
        }
    }
}

impl DesktopSource for Ssh {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let Some(desktop) = &self.desktop else {
            return Ok(SourceInfo::new(
                ID,
                &[],
                &[
                    vocab::desktop::CAPTURE,
                    vocab::desktop::INPUT,
                    vocab::desktop::CLIPBOARD,
                    vocab::desktop::LOCK_DETECTION,
                    vocab::desktop::MULTI_DISPLAY,
                ],
            )
            .unavailable("this source has no x11_display, so it serves no desktop"));
        };
        let mut info = desktop.describe()?;
        ID.clone_into(&mut info.provider);
        // The host's login session is not asked: a locked screen is not told.
        if !info
            .lacks
            .iter()
            .any(|word| word == vocab::desktop::LOCK_DETECTION)
        {
            info.offers
                .retain(|word| word != vocab::desktop::LOCK_DETECTION);
            info.lacks.push(vocab::desktop::LOCK_DETECTION.to_owned());
        }
        Ok(info)
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        match &self.desktop {
            Some(desktop) => desktop.open(),
            None => Err(bohio_api::unavailable(
                "this source has no x11_display, so it serves no desktop",
            )),
        }
    }
}

impl TerminalSource for Ssh {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::terminal as word;
        // The system's ssh client cannot tell the host a new size and sends no signal request, so the one signal a
        // terminal takes there is `interrupt`, as the control byte; any other is `unsupported`.
        if self.link()?.settings.openssh.is_some() {
            return Ok(self.info(
                &[
                    word::READ,
                    word::WRITE,
                    word::PROGRAMS,
                    word::SIGNALS,
                    word::EXIT_STATUS,
                ],
                &[word::BREAK, word::RESIZE],
            ));
        }
        Ok(self.info(
            &[
                word::READ,
                word::WRITE,
                word::PROGRAMS,
                word::RESIZE,
                word::SIGNALS,
                word::EXIT_STATUS,
                word::ASKS,
            ],
            &[word::BREAK],
        ))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.terminal(self.link()?, request)
    }

    fn open_asking(
        &self,
        request: TerminalOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Terminal>, ProviderError> {
        let shared = self.link()?;
        // The system's ssh client asks nothing, an attended source asks its owner, and a connection that is there needs
        // nothing asked.
        if shared.settings.openssh.is_some()
            || shared.is_attended()
            || shared.rt.block_on(shared.current()).is_some()
        {
            return self.terminal(shared, request);
        }
        let link = self.link_asking(shared, Asking::new(asker))?;
        self.terminal(&link, request)
    }
}

impl Ssh {
    fn terminal(
        &self,
        link: &Arc<Link>,
        mut request: TerminalOpen,
    ) -> Result<Object<dyn Terminal>, ProviderError> {
        if request.program.is_some()
            || request.cwd.is_some()
            || request.clear_env
            || request.env.iter().any(|change| !names_the_terminal(change))
        {
            self.require_posix_shell(link)?;
        }
        let (term, command) = terminal_command(&mut request)?;
        let open = Open {
            pty: Some((term, u32::from(request.cols), u32::from(request.rows))),
            command,
            stdin: true,
        };
        let session = link.rt.block_on(Session::start(link, open))?;
        Ok(Term(session).into_object())
    }
}

fn names_the_terminal(change: &EnvVar) -> bool {
    change.name == "TERM" && change.value.is_some()
}

/// The type of the terminal `request` is for, and the line the host's shell is given: none starts the shell itself.
fn terminal_command(request: &mut TerminalOpen) -> Result<(String, Option<String>), ProviderError> {
    let bad = |why: String| refuse(Status::GUATIAO_ERR_BAD_VALUE, why);
    // The terminal's type goes with the request for the terminal, which a host without a POSIX shell takes too.
    let mut term = "xterm-256color".to_owned();
    request.env.retain_mut(|change| {
        let is_type = names_the_terminal(change);
        if let Some(value) = change.value.as_mut().filter(|_| is_type) {
            term = std::mem::take(value);
        }
        !is_type
    });
    let cwd = request.cwd.as_deref();
    let command = match request.program.as_ref().map(command::terminal_words) {
        Some(words) => {
            let words = words.map_err(bad)?.unwrap_or_default();
            command::line(&words, cwd, request.clear_env, &request.env).map_err(bad)?
        }
        None if cwd.is_some() || request.clear_env || !request.env.is_empty() => {
            command::login_shell_line(cwd, request.clear_env, &request.env).map_err(bad)?
        }
        None => String::new(),
    };
    Ok((term, (!command.is_empty()).then_some(command)))
}

/// The system's `ssh`, its program first, that opens the terminal `request` asks for in a terminal of the caller's, with the
/// variables it starts with. What it needs to know it asks there. `None` when `settings` name this provider's own client.
///
/// # Errors
///
/// The settings or the request make no sense, as when a source is made of them.
pub fn system_ssh(
    settings: &SshSettings,
    mut request: TerminalOpen,
) -> Result<Option<(Vec<String>, Vec<EnvVar>)>, ProviderError> {
    let settings = settings.read()?;
    let Some(ssh) = &settings.openssh else {
        return Ok(None);
    };
    let (term, command) = terminal_command(&mut request)?;
    let after: Vec<&str> = command.as_deref().into_iter().collect();
    let mut words = vec![openssh::program(ssh)];
    words.extend(openssh::argv(&settings, ssh, true, &["-t"], &after));
    let env = EnvVar {
        name: "TERM".to_owned(),
        value: Some(term),
    };
    Ok(Some((words, vec![env])))
}

impl FilesSource for Ssh {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(self.sftp()?.describe())
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        FilesSource::open_dir(self.sftp()?, path)
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        FilesSource::rename_across(self.sftp()?, from_root, from, to_root, to, overwrite)
    }
}

impl ExecSource for Ssh {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::exec as word;
        if self.link()?.settings.openssh.is_some() {
            return Ok(self.info(
                &[
                    word::START,
                    word::STDIN,
                    word::STDERR,
                    word::SHELL,
                    word::CWD,
                    word::ENV,
                    word::LISTED,
                    word::EXIT_STATUS,
                ],
                &[word::KILL_TREE, word::SIGNALS],
            ));
        }
        Ok(self.info(
            &[
                word::START,
                word::STDIN,
                word::STDERR,
                word::SIGNALS,
                word::SHELL,
                word::CWD,
                word::ENV,
                word::LISTED,
                word::EXIT_STATUS,
            ],
            &[word::KILL_TREE],
        ))
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        let link = self.link()?;
        let bad = |why: String| refuse(Status::GUATIAO_ERR_BAD_VALUE, why);
        let words = command::exec_words(&request).map_err(bad)?;
        self.require_posix_shell(self.link()?)?;
        let command = command::line(
            &words,
            request.cwd.as_deref(),
            request.clear_env,
            &request.env,
        )
        .map_err(bad)?;
        let session = link.rt.block_on(Session::start(
            link,
            Open {
                pty: None,
                command: Some(command),
                stdin: request.stdin,
            },
        ))?;
        Ok(Proc(session).into_object())
    }
}

/// A program running on the host, as a process.
struct Proc(Session);

/// A program running on the host, on a terminal.
struct Term(Session);

fn sig_of(name: &str) -> Option<(Sig, bool)> {
    Some(match name {
        vocab::signal::INTERRUPT => (Sig::INT, false),
        vocab::signal::TERMINATE => (Sig::TERM, false),
        vocab::signal::KILL => (Sig::KILL, true),
        vocab::signal::HANGUP => (Sig::HUP, false),
        vocab::signal::QUIT => (Sig::QUIT, false),
        vocab::signal::USER1 => (Sig::USR1, false),
        vocab::signal::USER2 => (Sig::Custom("USR2".to_owned()), false),
        _ => return None,
    })
}

impl Process for Proc {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        self.0.read(stream, dst, wait_ms)
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        self.0.write(data)
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        self.0.close_input()
    }

    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(self.0.wait(wait_ms))
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        Ok(self.0.kill())
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let (sig, ends) =
            sig_of(name).ok_or_else(|| refuse(Status::GUATIAO_ERR_BAD_VALUE, "not a signal"))?;
        self.0.signal(sig, ends)
    }
}

impl Terminal for Term {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        self.0.read(1, dst, wait_ms)
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        self.0.write(data).or_else(|error| {
            // A write to a program that has ended takes nothing; `exit` says why.
            if self.0.exit().is_some() {
                Ok(0)
            } else {
                Err(error)
            }
        })
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        Ok(self.0.kill())
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(self.0.exit())
    }

    fn ending(&self) -> Result<Option<Ending>, ProviderError> {
        Ok(self.0.is_lost().then(|| Ending {
            why: vocab::ending::LOST.to_owned(),
            text: Some("the connection to the SSH server ended".to_owned()),
        }))
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        self.0.resize(cols, rows)
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        if name == "interrupt" {
            // On a terminal the interrupt is what the line discipline makes of the control byte, for the program in
            // the foreground, whatever the host does with an SSH signal request.
            self.0.control(0x03)?;
            return Ok(Delivery {
                delivered: true,
                ended: false,
                message: None,
            });
        }
        let (sig, ends) =
            sig_of(name).ok_or_else(|| refuse(Status::GUATIAO_ERR_BAD_VALUE, "not a signal"))?;
        self.0.signal(sig, ends)
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-ssh",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Ssh, SshHosts]
);
