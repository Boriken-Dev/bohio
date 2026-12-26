//! A serial line's Break and settings, asked for over `bohio-shell/1`.

use bohio_api::model::LineModel;
use bohio_api::{SourceInfo, Terminal, vocab};
use bohio_proto::line::{self, Break, Done, LineSettings, MAX_BREAK_MS, SetLine};
use bohio_proto::{ErrorBody, ErrorCode};

use crate::access::code_of;

/// What a stream on a terminal of the source `described` serves beyond the first version of the protocol.
pub(super) fn serves(described: &SourceInfo) -> Vec<String> {
    [
        (vocab::terminal::BREAK, line::BREAK),
        (vocab::terminal::LINE, line::LINE),
    ]
    .into_iter()
    .filter(|(offer, _)| described.offers.iter().any(|word| word == offer))
    .map(|(_, word)| word.to_owned())
    .collect()
}

pub(super) fn send_break(terminal: &dyn Terminal, asked: Break) -> Done {
    let error = if (1..=MAX_BREAK_MS).contains(&asked.millis) {
        terminal
            .send_break(asked.millis)
            .err()
            .map(|error| ErrorBody::new(code_of(error.status), error.message().to_string()))
    } else {
        Some(bad(&format!("a Break is 1 to {MAX_BREAK_MS} milliseconds")))
    };
    Done {
        id: asked.id,
        error,
        line: None,
    }
}

pub(super) fn set(terminal: &dyn Terminal, asked: SetLine) -> Done {
    let answer = if asked.line == LineSettings::default() {
        terminal.line()
    } else {
        terminal.set_line(model_of(asked.line))
    };
    let (error, line) = match answer {
        Ok(line) => (None, Some(settings_of(line))),
        Err(error) => (
            Some(ErrorBody::new(
                code_of(error.status),
                error.message().to_string(),
            )),
            None,
        ),
    };
    Done {
        id: asked.id,
        error,
        line,
    }
}

fn bad(message: &str) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message.to_owned())
}

fn model_of(line: LineSettings) -> LineModel {
    LineModel {
        baud_rate: line.baud_rate.map(u64::from),
        data_bits: line.data_bits.map(u64::from),
        parity: line.parity,
        stop_bits: line.stop_bits.map(u64::from),
        flow_control: line.flow_control,
        dtr: line.dtr,
        rts: line.rts,
    }
}

fn settings_of(line: LineModel) -> LineSettings {
    let bits = |count: Option<u64>| count.and_then(|count| u8::try_from(count).ok());
    LineSettings {
        baud_rate: line.baud_rate.and_then(|rate| u32::try_from(rate).ok()),
        data_bits: bits(line.data_bits),
        parity: line.parity,
        stop_bits: bits(line.stop_bits),
        flow_control: line.flow_control,
        dtr: line.dtr,
        rts: line.rts,
    }
}
