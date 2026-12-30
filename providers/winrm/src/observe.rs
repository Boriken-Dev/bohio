// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What psrp-rs's host dispatch does not pass to a `PsHost` (the colours of a write, the kind of a prompt's field, the
//! code of `exit`), read from the same messages with its own decoder, in the order the host is called.

use std::collections::VecDeque;
use std::sync::Mutex;

use psrp_rs::fragment::Reassembler;
use psrp_rs::message::{MessageType, PsrpMessage};
use psrp_rs::{PsValue, parse_clixml};
use tokio_util::sync::CancellationToken;

use crate::client::lock;

/// Host methods by their number (MS-PSRP 2.2.3.17).
const SET_SHOULD_EXIT: i64 = 6;
/// `Write` and `WriteLine`: of nothing, of a text, and of a foreground, a background and a text.
const WRITES: std::ops::RangeInclusive<i64> = 13..=17;
const PROMPT: i64 = 23;

/// A foreground and a background, as `ConsoleColor` numbers them.
pub(crate) type Colours = (i32, i32);

struct State {
    reassembler: Reassembler,
    /// One entry for each write the host is to be told of.
    colours: VecDeque<Option<Colours>>,
    /// For each prompt, which of its fields is a secret.
    secrets: VecDeque<Vec<bool>>,
    exit: Option<i64>,
    /// Cancelled once the next message of the pipeline has been sent: the answer to a host call.
    cancel: Option<CancellationToken>,
}

pub(crate) struct Observer(Mutex<State>);

fn number(value: &PsValue) -> Option<i64> {
    match value {
        PsValue::Object(object) => object.get("_value").and_then(number),
        plain => plain.as_i64().or_else(|| plain.as_i32().map(i64::from)),
    }
}

fn list(value: &PsValue) -> &[PsValue] {
    match value {
        PsValue::List(items) => items,
        PsValue::Object(object) => object.get("_value").map_or(&[], list),
        _ => &[],
    }
}

/// Whether a field of a prompt asks for a `SecureString` or a credential.
fn secret(field: &PsValue) -> bool {
    field.properties().is_some_and(|properties| {
        properties
            .values()
            .filter_map(PsValue::as_str)
            .any(|text| text.contains("SecureString") || text.contains("PSCredential"))
    })
}

impl State {
    fn message(&mut self, bytes: &[u8]) {
        let Ok(message) = PsrpMessage::decode(bytes) else {
            return;
        };
        if !matches!(
            message.message_type,
            MessageType::PipelineHostCall | MessageType::RunspacePoolHostCall
        ) {
            return;
        }
        let Some(PsValue::Object(call)) = parse_clixml(&message.data)
            .ok()
            .and_then(|values| values.into_iter().next())
        else {
            return;
        };
        let Some(method) = call.get("mi").and_then(number) else {
            return;
        };
        let arguments = call.get("mp").map_or(&[][..], list);
        if WRITES.contains(&method) {
            let colours = (arguments.len() == 3).then(|| {
                let colour = |at: usize| {
                    arguments
                        .get(at)
                        .and_then(number)
                        .and_then(|value| i32::try_from(value).ok())
                };
                Some((colour(0)?, colour(1)?))
            });
            self.colours.push_back(colours.flatten());
        } else if method == PROMPT {
            let fields = arguments.get(2).map_or(&[][..], list);
            self.secrets.push_back(fields.iter().map(secret).collect());
        } else if method == SET_SHOULD_EXIT {
            self.exit = Some(arguments.first().and_then(number).unwrap_or(0));
        }
    }
}

impl Observer {
    /// `most` is the largest message looked at.
    pub(crate) fn new(most: usize) -> Self {
        Self(Mutex::new(State {
            reassembler: Reassembler::with_max_message_size(most),
            colours: VecDeque::new(),
            secrets: VecDeque::new(),
            exit: None,
            cancel: None,
        }))
    }

    /// Bytes of fragments that are about to be given to the pool.
    pub(crate) fn see(&self, bytes: &[u8]) {
        let mut state = lock(&self.0);
        // What does not reassemble fails in the pool too, which says so.
        for message in state.reassembler.feed(bytes).unwrap_or_default() {
            state.message(&message);
        }
    }

    pub(crate) fn sent(&self) {
        if let Some(cancel) = lock(&self.0).cancel.take() {
            cancel.cancel();
        }
    }

    /// Cancels `token` once the next bytes of the pipeline are sent.
    pub(crate) fn cancel_after_send(&self, token: CancellationToken) {
        lock(&self.0).cancel = Some(token);
    }

    /// The colours of the next write.
    pub(crate) fn colours(&self) -> Option<Colours> {
        lock(&self.0).colours.pop_front().flatten()
    }

    /// Which fields of the next prompt are secrets.
    pub(crate) fn secrets(&self) -> Vec<bool> {
        lock(&self.0).secrets.pop_front().unwrap_or_default()
    }

    /// The code the host was told to exit with.
    pub(crate) fn exit(&self) -> Option<i64> {
        lock(&self.0).exit
    }

    /// Forgets what a pipeline that is over left behind.
    pub(crate) fn clear(&self) {
        let mut state = lock(&self.0);
        state.colours.clear();
        state.secrets.clear();
        state.cancel = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use psrp_rs::fragment::encode_message;
    use psrp_rs::message::Destination;
    use uuid::Uuid;

    /// The fragments of a host call as a server sends it.
    fn call(method: i32, arguments: Vec<PsValue>) -> Vec<u8> {
        let body = psrp_rs::PsObject::new()
            .with("ci", PsValue::I64(1))
            .with("mi", PsValue::I32(method))
            .with("mp", PsValue::List(arguments));
        let message = PsrpMessage {
            destination: Destination::Client,
            message_type: MessageType::PipelineHostCall,
            rpid: Uuid::nil(),
            pid: Uuid::nil(),
            data: psrp_rs::to_clixml(&PsValue::Object(body)),
        };
        encode_message(1, &message.encode())
    }

    #[test]
    fn the_colours_of_a_write_are_kept_in_order() {
        let observer = Observer::new(1 << 20);
        observer.see(&call(15, Vec::new()));
        observer.see(&call(16, vec![PsValue::String("plain".to_owned())]));
        let coloured = call(
            17,
            vec![
                PsValue::I32(12),
                PsValue::I32(0),
                PsValue::String("red".to_owned()),
            ],
        );
        // In two pieces, as a server may send it.
        let (first, rest) = coloured.split_at(coloured.len() / 2);
        observer.see(first);
        observer.see(rest);
        assert_eq!(observer.colours(), None);
        assert_eq!(observer.colours(), None);
        assert_eq!(observer.colours(), Some((12, 0)));
        assert_eq!(observer.colours(), None);
    }

    #[test]
    fn a_secret_field_and_an_exit_code_are_seen() {
        let observer = Observer::new(1 << 20);
        let field = |kind: &str| {
            PsValue::Object(
                psrp_rs::PsObject::new()
                    .with("name", PsValue::String("x".to_owned()))
                    .with("parameterTypeName", PsValue::String(kind.to_owned())),
            )
        };
        observer.see(&call(
            23,
            vec![
                PsValue::String(String::new()),
                PsValue::String(String::new()),
                PsValue::List(vec![field("String"), field("SecureString")]),
            ],
        ));
        assert_eq!(observer.secrets(), [false, true]);
        assert_eq!(observer.exit(), None);
        observer.see(&call(6, vec![PsValue::I32(3)]));
        assert_eq!(observer.exit(), Some(3));
    }
}
