//! The command line's arguments.

use std::ffi::OsString;
use std::str::FromStr;

use clap::{Args, Parser, Subcommand, ValueEnum};

const AFTER: &str = "\
Files: the app's own. BOHIO_APP_HOME names their folder; BOHIO_APP_CONFIG is --config.
BOHIO_APP_LOG is how much is logged on standard error: off, error, warn, info, debug or trace.
Exit status: 0 done, 1 failed, 2 wrong use or an unknown name, 130 interrupted; `connect` gives the far program's own.";

/// Opens terminals on other machines, and lets other apps in, over what the Bohío app keeps.
#[derive(Debug, Parser)]
#[command(name = "bohio-app-cli", version, after_help = AFTER)]
pub struct Cli {
    /// The `bohio-app.cfg` to read, in place of the system's and the user's
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        env = "BOHIO_APP_CONFIG",
        hide_env_values = true
    )]
    pub config: Option<OsString>,
    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// What to do.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// What is kept
    List(ListArgs),
    /// A terminal on a machine in this console, or its screen in the app
    Connect(ConnectArgs),
    /// Keep a connection to an address
    Add {
        /// As the app takes it, with no password
        address: String,
        /// What to call it; the host's name without one
        #[arg(long)]
        name: Option<String>,
        /// The folder or the host to put it in
        #[arg(long = "in", value_name = "FOLDER-OR-HOST")]
        inside: Option<String>,
    },
    /// Give what is kept another name
    Rename {
        /// Its name or id
        name: String,
        /// The new name
        new: String,
    },
    /// Put what is kept in a folder or a host; without one, at the top
    Move {
        /// Its name or id
        name: String,
        /// The folder or the host
        #[arg(long = "in", value_name = "FOLDER-OR-HOST")]
        inside: Option<String>,
    },
    /// Remove what is kept; what is in a folder moves out of it, a host's connections go with it
    Remove {
        /// Its name or id
        name: String,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// Look once for machines: what announces itself, or what a kept source finds
    Find {
        /// A kept source's name or id
        source: Option<String>,
        /// How it is written
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
    /// The kept profiles, the highest priority first
    Profiles {
        /// Only those that give something to this connection, and what
        #[arg(long = "for", value_name = "NAME-OR-ID")]
        connection: Option<String>,
        /// How it is written
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
    /// What this program opens by itself
    Protocols {
        /// How it is written
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
    /// The settings of a protocol, as a JSON Schema
    Schema {
        /// The protocol, as `protocols` names it
        scheme: String,
    },
    /// Let other apps in, with no window, until Ctrl-C or SIGTERM
    Serve(ServeArgs),
    /// Show the app in a browser of this computer, until Ctrl-C or SIGTERM
    ///
    /// Prints one address. It holds the key of this start: whoever opens it uses the app as you do.
    Web {
        /// The port of 127.0.0.1 to serve at; 0 for a free one
        #[arg(long, value_name = "N", default_value_t = 8390)]
        port: u16,
    },
    /// The apps that may come, and what they are given
    Guests {
        /// What to do; lists them when absent.
        #[command(subcommand)]
        command: Option<GuestsCommand>,
    },
    /// The machines that are trusted
    Trusted {
        /// What to do; lists them when absent.
        #[command(subcommand)]
        command: Option<TrustedCommand>,
    },
    /// Which build this is
    About,
    /// The licences of what it is made of
    Licences,
}

/// What `list` shows.
#[derive(Debug, Args)]
pub struct ListArgs {
    /// Only what has this tag, its own or its host's; every one given
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// Only what is in this folder, or in one inside it
    #[arg(long, value_name = "NAME-OR-ID")]
    pub folder: Option<String>,
    /// Also what each will really use, and which record says so
    #[arg(long)]
    pub resolve: bool,
    /// How it is written
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

/// How a list is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// For a person.
    Text,
    /// For a program.
    Json,
}

/// What `connect` opens.
#[derive(Debug, Args)]
pub struct ConnectArgs {
    /// A kept connection's name, else an address as the app takes it
    #[arg(value_name = "NAME-OR-ADDRESS", required_unless_present = "id")]
    pub target: Option<String>,
    /// The kept connection with this id
    #[arg(long, value_name = "ID")]
    pub id: Option<String>,
    /// The key that begins an escape, `ctrl-X`, or `none`; without it `escape` of `bohio-app.cfg`, else `ctrl-]`
    #[arg(long, value_name = "KEY")]
    pub escape: Option<Escape>,
    /// A terminal here, also of a machine set to show its screen; bytes pass through where input or output is no terminal
    #[arg(long)]
    pub terminal: bool,
    /// Open it in the app, also where it would be a terminal
    #[arg(long, conflicts_with = "terminal")]
    pub gui: bool,
}

/// The key that begins an escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Escape(pub Option<u8>);

impl FromStr for Escape {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text.eq_ignore_ascii_case("none") {
            return Ok(Self(None));
        }
        let key = text
            .get(..5)
            .filter(|start| start.eq_ignore_ascii_case("ctrl-"))
            .map(|_| &text.as_bytes()[5..]);
        match key {
            // The control characters are the sixty-fourth below `@` to `_`.
            Some(&[key]) if (b'@'..=b'_').contains(&key.to_ascii_uppercase()) => {
                Ok(Self(Some(key.to_ascii_uppercase() - b'@')))
            }
            _ => Err("a key is `ctrl-X`, with a letter or one of @[\\]^_, or `none`".to_owned()),
        }
    }
}

/// Where `serve` listens.
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Where to listen, as `tcp://127.0.0.1:7630` or `pipe://bohio-app`; without one, where the app was told to
    #[arg(long = "at", value_name = "ENDPOINT")]
    pub at: Vec<String>,
    /// Do not announce it on the local network, whatever the app was told to
    #[arg(long)]
    pub unannounced: bool,
}

/// What to do with the apps that may come.
#[derive(Debug, Subcommand)]
pub enum GuestsCommand {
    /// The apps that may come
    List,
    /// Let an app in, and share folders with it
    Allow {
        /// The id the app shows of itself
        id: String,
        /// What to call it
        #[arg(long)]
        name: String,
        /// A folder it may open what is in
        #[arg(long = "folder", value_name = "NAME-OR-ID")]
        folders: Vec<String>,
    },
    /// No longer let an app in
    Remove {
        /// Its id
        id: String,
    },
}

/// What to do with the trusted machines.
#[derive(Debug, Subcommand)]
pub enum TrustedCommand {
    /// The machines that are trusted
    List,
    /// Trust a machine no more, so that it is asked about again
    Forget {
        /// The machine as the list names it
        machine: String,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_well_made() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_key_of_an_escape_is_a_control_character() {
        assert_eq!("ctrl-]".parse(), Ok(Escape(Some(0x1d))));
        assert_eq!("Ctrl-a".parse(), Ok(Escape(Some(1))));
        assert_eq!("none".parse(), Ok(Escape(None)));
        for wrong in ["", "ctrl-", "ctrl-1", "a", "ctrl-ab", "ctr\u{e9}-a"] {
            assert!(wrong.parse::<Escape>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn connect_needs_a_name_or_an_id() {
        assert!(Cli::try_parse_from(["bohio-app-cli", "connect"]).is_err());
        assert!(Cli::try_parse_from(["bohio-app-cli", "connect", "--id", "x"]).is_ok());
        let both = ["bohio-app-cli", "connect", "--gui", "--terminal", "x"];
        assert!(Cli::try_parse_from(both).is_err());
    }
}
