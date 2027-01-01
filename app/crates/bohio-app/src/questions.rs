//! What a session asks the person, and what they answer.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::ask::Question;
use bohio_api::vocab::ask as word;
use bohio_api::{Asked, Asker};
use guatiao::Map;
use guatiao::library::{Object, ProviderError};

use crate::app::Session;
use crate::model::Reply;
use crate::relay::Relayed;

/// The questions of one session.
#[derive(Default)]
pub(crate) struct Questions {
    last: u64,
    standing: BTreeMap<u64, Standing>,
}

struct Standing {
    question: Question,
    until: Option<Instant>,
    outcome: Option<&'static str>,
    values: Map,
    /// The relay that asks, when it is not the machine that is opened.
    from: Option<Arc<Relayed>>,
}

impl Questions {
    /// Puts `question`, of the relay `from` or of the machine that is opened, and answers its number.
    pub(crate) fn put(&mut self, question: Question, from: Option<Arc<Relayed>>) -> u64 {
        self.last += 1;
        let until = question
            .time_ms
            .and_then(|time| Instant::now().checked_add(Duration::from_millis(time)));
        let standing = Standing {
            question,
            until,
            outcome: None,
            values: Map::new(),
            from,
        };
        self.standing.insert(self.last, standing);
        self.last
    }

    /// Takes `reply`, and answers the question it is to and whose it is; `None` when that one is not waiting.
    pub(crate) fn answer(
        &mut self,
        id: u64,
        reply: Reply,
    ) -> Option<(Question, Option<Arc<Relayed>>)> {
        let asked = self.standing.get_mut(&id)?;
        if asked.outcome.is_some() || asked.until.is_some_and(|until| until <= Instant::now()) {
            return None;
        }
        asked.outcome = Some(match reply.values {
            Some(values) => {
                for (name, value) in values {
                    asked.values.set(&name, value);
                }
                word::ANSWERED
            }
            None => word::DECLINED,
        });
        Some((asked.question.clone(), asked.from.clone()))
    }

    /// The question `id`, while nobody has answered it.
    pub(crate) fn waiting(&self, id: u64) -> Option<&Question> {
        let asked = self.standing.get(&id)?;
        asked.outcome.is_none().then_some(&asked.question)
    }

    /// The relay that asks `id`, when it is not the machine that is opened.
    pub(crate) fn of(&self, id: u64) -> Option<Arc<Relayed>> {
        self.standing.get(&id)?.from.clone()
    }

    /// How `id` ended, or until when to wait for that.
    pub(crate) fn outcome(&mut self, id: u64) -> Result<&'static str, Option<Instant>> {
        let Some(asked) = self.standing.get_mut(&id) else {
            return Ok(word::CANCELLED);
        };
        if asked.outcome.is_none() && asked.until.is_some_and(|until| until <= Instant::now()) {
            asked.outcome = Some(word::TIMED_OUT);
        }
        asked.outcome.ok_or(asked.until)
    }

    /// What was filled in, once.
    pub(crate) fn take(&mut self, id: u64) -> Map {
        let asked = self.standing.get_mut(&id);
        asked.map_or_else(Map::new, |asked| std::mem::take(&mut asked.values))
    }

    /// Lets go of `id`; whether nobody had answered it.
    pub(crate) fn withdraw(&mut self, id: u64) -> bool {
        let asked = self.standing.remove(&id);
        asked.is_some_and(|asked| asked.outcome.is_none_or(|how| how == word::TIMED_OUT))
    }
}

/// The person who opened a session, as a provider asks them.
pub(crate) struct Person(pub(crate) Arc<Session>);

impl Asker for Person {
    fn who(&self) -> Result<String, ProviderError> {
        // What one session was told serves no other: each opens a connection of its own.
        Ok(format!("session {}", self.0.id()))
    }

    fn answered_by(&self) -> Result<String, ProviderError> {
        Ok(word::PERSON.to_owned())
    }

    fn ask(&self, question: Question) -> Result<Object<dyn Asked>, ProviderError> {
        Ok(self.put(question).into_object())
    }
}

impl Person {
    pub(crate) fn put(&self, question: Question) -> Put {
        Put::new(&self.0, self.0.put(question))
    }
}

/// A question that was put; withdrawn when it is let go.
pub(crate) struct Put {
    session: Arc<Session>,
    /// `None` when the session was over by then.
    id: Option<u64>,
}

impl Put {
    pub(crate) fn new(session: &Arc<Session>, id: Option<u64>) -> Self {
        Self {
            session: Arc::clone(session),
            id,
        }
    }
}

impl Asked for Put {
    fn outcome(&self, wait_ms: u64) -> Result<Option<String>, ProviderError> {
        let wait = Duration::from_millis(wait_ms);
        let outcome = match self.id {
            Some(id) => self.session.outcome(id, wait),
            None => Some(word::CANCELLED),
        };
        Ok(outcome.map(str::to_owned))
    }

    fn values(&self) -> Result<Map, ProviderError> {
        Ok(self
            .id
            .map_or_else(Map::new, |id| self.session.take_answer(id)))
    }
}

impl Drop for Put {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.session.withdraw(id);
        }
    }
}
