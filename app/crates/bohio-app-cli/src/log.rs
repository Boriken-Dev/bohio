//! What the core logs, one line each on standard error.

use std::fmt::{self, Write as _};
use std::io::Write as _;

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// Logs what the app's own code says at `said`, `BOHIO_APP_LOG`, or else at `usual`.
pub(crate) fn start(said: Option<&str>, usual: Level) {
    let most = match said {
        None | Some("") => usual,
        Some("off") => return,
        Some(said) => said.parse().unwrap_or(usual),
    };
    // There is one per process, and this is it.
    let _ = tracing::subscriber::set_global_default(Lines { most });
}

struct Lines {
    most: Level,
}

impl Subscriber for Lines {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        // What the libraries under it log is theirs, and may say more than belongs in a log.
        metadata.target().starts_with("bohio_app") && *metadata.level() <= self.most
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut line = Line::default();
        event.record(&mut line);
        let level = event.metadata().level().as_str().to_lowercase();
        let said = format!("{level}: {}{}", line.message, line.rest);
        let said: String = said.chars().filter(|c| !c.is_control()).collect();
        // A log nobody reads is no reason to end.
        let _ = writeln!(std::io::stderr(), "{said}");
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

#[derive(Default)]
struct Line {
    message: String,
    rest: String,
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_debug(field, &format_args!("{value}"));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        // Writing into a string does not fail.
        let _ = match field.name() {
            "message" => write!(self.message, "{value:?}"),
            name => write!(self.rest, " {name}={value:?}"),
        };
    }
}
