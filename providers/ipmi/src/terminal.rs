//! The serial console as a Bohío terminal.

use core::time::Duration;

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{Ending, Notice, SourceInfo, TerminalExit, TerminalOpen};
use bohio_api::{Asker, Terminal, unavailable, vocab};

use crate::asking::signed_in;
use crate::protocol::{BreakFailed, Console, Over, Read, Trouble};
use crate::{Controller, refuse};

pub(crate) fn describe() -> SourceInfo {
    SourceInfo::new(
        "ipmi",
        &[
            vocab::terminal::READ,
            vocab::terminal::WRITE,
            vocab::terminal::BREAK,
            vocab::terminal::ASKS,
        ],
        &[
            vocab::terminal::RESIZE,
            vocab::terminal::SIGNALS,
            vocab::terminal::EXIT_STATUS,
            vocab::terminal::PROGRAMS,
            vocab::terminal::LINE,
        ],
    )
}

/// An open console, and whose it is.
struct Serial {
    console: Console,
    name: String,
}

pub(crate) fn open(
    controller: &Controller,
    request: &TerminalOpen,
    asker: &Object<dyn Asker>,
) -> Result<Object<dyn Terminal>, ProviderError> {
    if request.program.is_some() {
        return Err(refuse(
            "a controller's console starts no program: the server decides",
        ));
    }
    let console = signed_in(controller, asker, |access| {
        Console::open(
            &controller.host,
            controller.port,
            access,
            controller.timing,
            controller.keepalive,
        )
    })?;
    let serial = Serial {
        console,
        name: controller.name(),
    };
    Ok(serial.into_object())
}

impl Serial {
    /// Why the console is over, for a person.
    fn words(&self, over: Over) -> String {
        let name = &self.name;
        match over {
            Over::Closed => "the console is closed".to_owned(),
            Over::Taken => format!(
                "{name} closed the console: somebody else took it, or serial over LAN was switched off"
            ),
            Over::Lost => format!("{name} stopped answering"),
            Over::Network(kind) => format!("{name}: the network: {kind}"),
        }
    }
}

impl Terminal for Serial {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        if dst.is_empty() {
            return Ok(0);
        }
        match self.console.read(dst, Duration::from_millis(wait_ms)) {
            Read::Printed(count) => Ok(i64::try_from(count).unwrap_or(i64::MAX)),
            Read::Idle => Ok(0),
            Read::End => Ok(-1),
            Read::Over(over) => Err(unavailable(&self.words(over))),
        }
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        match self.console.write(data) {
            Ok(taken) => Ok(taken as u64),
            Err(over) => Err(unavailable(&self.words(over))),
        }
    }

    fn send_break(&self, _millis: u64) -> Result<(), ProviderError> {
        self.console.send_break().map_err(|why| match why {
            BreakFailed::Over(over) => unavailable(&self.words(over)),
            BreakFailed::NotTaken => unavailable(&format!("{} did not take the Break", self.name)),
        })
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        self.console.close();
        Ok(TerminalExit::default())
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(None)
    }

    fn notices(&self) -> Result<Vec<Notice>, ProviderError> {
        let notice = |trouble| {
            let (code, text) = match trouble {
                Trouble::Overrun => (
                    "output_lost",
                    format!("{} lost some of what the console printed", self.name),
                ),
                Trouble::NotTyped => (
                    "input_lost",
                    format!("{} did not take what was typed", self.name),
                ),
            };
            Notice {
                severity: vocab::severity::WARNING.to_owned(),
                code: code.to_owned(),
                text,
            }
        };
        Ok(self.console.troubles().into_iter().map(notice).collect())
    }

    fn ending(&self) -> Result<Option<Ending>, ProviderError> {
        Ok(self.console.over().map(|over| {
            let why = if over == Over::Taken {
                vocab::ending::CLOSED
            } else {
                vocab::ending::LOST
            };
            Ending {
                why: why.to_owned(),
                text: Some(self.words(over)),
            }
        }))
    }
}
