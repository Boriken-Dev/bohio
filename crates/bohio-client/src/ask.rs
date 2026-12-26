//! Answering what the source of a terminal asks before it opens.

use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Map, Value};
use bohio_api::vocab::ask as word;
use bohio_api::{Asked, Asker, Question};
use bohio_proto::Document;
use bohio_proto::shell::{Answer, Asks, Input, Output};
use coqui_transport::{Channel, Failure};
use guatiao_serde::SerdeValue;

use crate::Error;
use crate::shell::Shell;

/// How often a standing question is looked at.
const SLICE: Duration = Duration::from_millis(50);

/// What the request says of `asker`; `None` when nobody would answer.
pub(crate) fn asks(asker: &dyn Asker) -> Option<Asks> {
    let answered_by = asker.answered_by().ok()?;
    if answered_by == word::NOBODY {
        return None;
    }
    Some(Asks {
        answered_by,
        who: asker.who().ok().filter(|who| !who.is_empty()),
    })
}

/// Waits for `started` on `channel`, putting to `asker` what the host asks until then. Only the time in which no question
/// stands counts against `timeout`.
pub(crate) fn answering(
    channel: Box<dyn Channel>,
    asker: &dyn Asker,
    timeout: Option<Duration>,
) -> Result<Shell, Error> {
    let mut standing: Vec<(u64, Object<dyn Asked>)> = Vec::new();
    let mut spent = Duration::ZERO;
    loop {
        let mut at = 0;
        while let Some((id, asked)) = standing.get(at) {
            match ended(*id, asked.outcome(0), asked) {
                Some(answer) => {
                    send(&*channel, answer)?;
                    standing.remove(at);
                }
                None => at += 1,
            }
        }
        let from = Instant::now();
        let received = if standing.is_empty() {
            let left = timeout.map(|limit| limit.saturating_sub(spent));
            let received = channel.receive(left);
            spent += from.elapsed();
            received
        } else {
            match channel.receive(Some(SLICE)) {
                Err(Failure::Timeout) => continue,
                received => received,
            }
        };
        let Some(frame) = received? else {
            return Err(Error::Closed);
        };
        match Output::decode(&frame) {
            Ok(Output::Started(started)) => return Ok(Shell::on(channel, started)),
            Ok(Output::Error(body)) => return Err(Error::Remote(body)),
            Ok(Output::Question(question)) => {
                match read(&question.question).and_then(|asked| asker.ask(asked).ok()) {
                    Some(asked) => standing.push((question.id, asked)),
                    None => send(&*channel, without(question.id, word::DECLINED))?,
                }
            }
            Ok(Output::Withdrawn(withdrawn)) => standing.retain(|(id, _)| *id != withdrawn.id),
            Ok(_) | Err(bohio_proto::Error::Tag(_)) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// The question a host sent. Its words are a stranger's here, whatever the host did about them.
fn read(document: &Document) -> Option<Question> {
    let value = document.read::<SerdeValue>().ok()?;
    Question::from_value(&value).ok().map(Question::plain)
}

fn without(id: u64, outcome: &str) -> Answer {
    Answer {
        id,
        outcome: outcome.to_owned(),
        values: None,
    }
}

/// The answer to the question `id`, once it ended.
fn ended(
    id: u64,
    outcome: Result<Option<String>, ProviderError>,
    asked: &Object<dyn Asked>,
) -> Option<Answer> {
    let outcome = outcome.unwrap_or_else(|_| Some(word::DECLINED.to_owned()))?;
    if outcome != word::ANSWERED {
        return Some(without(id, &outcome));
    }
    let values = asked
        .values()
        .ok()
        .and_then(|values: Map| Document::of(&SerdeValue::new(Value::from(values))).ok());
    Some(match values {
        Some(values) => Answer {
            values: Some(values),
            ..without(id, word::ANSWERED)
        },
        None => without(id, word::DECLINED),
    })
}

fn send(channel: &dyn Channel, answer: Answer) -> Result<(), Error> {
    channel.send_timeout(&Input::Answer(answer).encode()?, None)?;
    Ok(())
}
