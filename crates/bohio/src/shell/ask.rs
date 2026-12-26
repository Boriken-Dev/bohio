//! Questions a terminal source asks while it opens, passed to the peer that opened it.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Map, Status, ToValue, Value};
use bohio_api::vocab::ask as word;
use bohio_api::{Asked, Asker};
use bohio_proto::shell::{Answer, Asks, Output, Question, Withdrawn};
use bohio_proto::{Document, ErrorBody, ErrorCode};
use guatiao_serde::SerdeValue;

use super::{Shared, encode, refuse};

/// The most characters of the name a peer gives the one who answers.
const MAX_NAME: usize = 256;

/// The questions of one opening, and what became of them.
pub(super) struct Desk {
    shared: Arc<Shared>,
    /// How long a question may stand; a provider may only shorten it.
    limit: Duration,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// How many were put.
    put: u64,
    standing: HashMap<u64, Option<Ended>>,
    /// The opening is given up: every question ends, and none is put any more.
    over: bool,
}

struct Ended {
    outcome: &'static str,
    values: Map,
}

impl Ended {
    fn without(outcome: &'static str) -> Self {
        Self {
            outcome,
            values: Map::new(),
        }
    }
}

impl Desk {
    pub(super) fn new(shared: Arc<Shared>, limit: Duration) -> Arc<Self> {
        Arc::new(Self {
            shared,
            limit,
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether anything was asked yet.
    pub(super) fn has_asked(&self) -> bool {
        self.state().put > 0
    }

    /// Takes the peer's answer. One to a question that does not stand is dropped.
    pub(super) fn answer(&self, answer: Answer) {
        let mut state = self.state();
        let Some(slot @ None) = state.standing.get_mut(&answer.id) else {
            return;
        };
        let outcome = match answer.outcome.as_str() {
            word::ANSWERED => word::ANSWERED,
            word::CANCELLED => word::CANCELLED,
            word::TIMED_OUT => word::TIMED_OUT,
            word::NOBODY => word::NOBODY,
            _ => word::DECLINED,
        };
        let values = answer
            .values
            .filter(|_| outcome == word::ANSWERED)
            .and_then(|values| values.read::<SerdeValue>().ok())
            .and_then(|values| Map::from_value(&values).ok());
        *slot = Some(Ended {
            outcome,
            values: values.unwrap_or_default(),
        });
        drop(state);
        self.changed.notify_all();
    }

    /// Gives the opening up: what stands is `cancelled`, and so is all that is asked from now on.
    pub(super) fn close(&self) {
        let mut state = self.state();
        state.over = true;
        for slot in state.standing.values_mut() {
            slot.get_or_insert_with(|| Ended::without(word::CANCELLED));
        }
        drop(state);
        self.changed.notify_all();
    }

    fn withdraw(&self, id: u64) {
        let _ = self
            .shared
            .send(&encode(&Output::Withdrawn(Withdrawn { id })));
    }
}

/// The peer that opened a terminal, as the source sees it.
pub(super) struct PeerAsker {
    desk: Arc<Desk>,
    who: String,
    answered_by: &'static str,
}

impl PeerAsker {
    /// The one `peer` speaks for, by what `asks` says. Their name is the node's: it begins with the peer that proved
    /// itself, so no peer can speak for another's.
    pub(super) fn new(desk: Arc<Desk>, peer: &str, asks: &Asks) -> Result<Self, ErrorBody> {
        static UNNAMED: AtomicU64 = AtomicU64::new(0);
        let who = match asks.who.as_deref() {
            Some(name) if name.chars().count() > MAX_NAME => {
                return Err(refuse(
                    ErrorCode::BadRequest,
                    "the name of the one who answers is too long",
                ));
            }
            Some(name) if !name.is_empty() => format!("{peer}/{name}"),
            // Without a name each opening is somebody else's.
            _ => format!("{peer}#{}", UNNAMED.fetch_add(1, Ordering::Relaxed)),
        };
        let answered_by = if asks.answered_by == word::PERSON {
            word::PERSON
        } else {
            word::PROGRAM
        };
        Ok(Self {
            desk,
            who,
            answered_by,
        })
    }
}

impl Asker for PeerAsker {
    fn who(&self) -> Result<String, ProviderError> {
        Ok(self.who.clone())
    }

    fn answered_by(&self) -> Result<String, ProviderError> {
        Ok(self.answered_by.to_owned())
    }

    fn ask(&self, question: bohio_api::Question) -> Result<Object<dyn Asked>, ProviderError> {
        let question = question.plain();
        let limit = question.time_ms.map_or(self.desk.limit, |asked| {
            self.desk.limit.min(Duration::from_millis(asked))
        });
        let unfit = || {
            ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "the question cannot be written",
            )
        };
        let value: Value = question.to_value().map_err(|_| unfit())?;
        let document = Document::of(&SerdeValue::new(value)).map_err(|_| unfit())?;
        let id = {
            let mut state = self.desk.state();
            state.put += 1;
            let id = state.put;
            let ended = state.over.then(|| Ended::without(word::CANCELLED));
            state.standing.insert(id, ended);
            id
        };
        tracing::debug!(kind = %question.kind, "a source asks the peer that opens it");
        let asked = PeerAsked {
            desk: Arc::clone(&self.desk),
            id,
            until: Instant::now() + limit,
        };
        let frame = Output::Question(Question {
            id,
            question: document,
        });
        if !self.desk.shared.send(&encode(&frame)) {
            self.desk.close();
        }
        Ok(asked.into_object())
    }
}

/// One question the peer was sent.
struct PeerAsked {
    desk: Arc<Desk>,
    id: u64,
    until: Instant,
}

impl Asked for PeerAsked {
    fn outcome(&self, wait_ms: u64) -> Result<Option<String>, ProviderError> {
        let wait = Instant::now() + Duration::from_millis(wait_ms);
        let mut state = self.desk.state();
        loop {
            let Some(slot) = state.standing.get_mut(&self.id) else {
                return Ok(Some(word::CANCELLED.to_owned()));
            };
            if let Some(ended) = slot {
                return Ok(Some(ended.outcome.to_owned()));
            }
            let now = Instant::now();
            if now >= self.until {
                *slot = Some(Ended::without(word::TIMED_OUT));
                drop(state);
                self.desk.withdraw(self.id);
                return Ok(Some(word::TIMED_OUT.to_owned()));
            }
            if now >= wait {
                return Ok(None);
            }
            let left = wait.min(self.until) - now;
            state = self
                .desk
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn values(&self) -> Result<Map, ProviderError> {
        let mut state = self.desk.state();
        let ended = state.standing.get_mut(&self.id).and_then(Option::as_mut);
        Ok(ended.map_or_else(Map::new, |ended| std::mem::take(&mut ended.values)))
    }
}

impl Drop for PeerAsked {
    fn drop(&mut self) {
        let stood = matches!(self.desk.state().standing.remove(&self.id), Some(None));
        if stood {
            self.desk.withdraw(self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(peer: &str, who: Option<&str>) -> Result<String, ErrorBody> {
        let (one, _other) = coqui_transport::memory::pipe(1024);
        let channel = bohio_client::link::stream(one, &bohio_client::link::Settings::default())
            .expect("a channel");
        let shared = Arc::new(Shared::new(Arc::new(channel), Duration::from_millis(5)));
        let asks = Asks {
            answered_by: word::PERSON.to_owned(),
            who: who.map(str::to_owned),
        };
        let desk = Desk::new(shared, Duration::from_secs(1));
        PeerAsker::new(desk, peer, &asks).map(|asker| asker.who().expect("a name"))
    }

    #[test]
    fn a_peer_speaks_for_its_own_only_and_the_unnamed_for_nobody_else() {
        let name = |peer, who| named(peer, who).expect("a name");
        assert_eq!(name("one", Some("ana")), name("one", Some("ana")));
        assert_ne!(name("one", Some("ana")), name("two", Some("ana")));
        assert_ne!(name("one", Some("ana")), name("one", Some("eva")));
        assert_ne!(name("one", None), name("one", None));
        // A name cannot be made to look like an unnamed one's.
        assert_ne!(name("one", Some("#0")), "one#0");
        assert_ne!(name("one", Some("")), name("one", Some("")));
        let long = "a".repeat(MAX_NAME + 1);
        assert_eq!(
            named("one", Some(&long)).map_err(|error| error.code),
            Err(ErrorCode::BadRequest)
        );
    }
}
