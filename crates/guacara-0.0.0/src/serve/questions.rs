//! The questions of programs and machines that wait for the person: any number wait, each on the thread that asks, and
//! one at a time is put to the person.

use alloc::vec::Vec;
use core::fmt;
use core::time::Duration;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use guacara_link::PeerId;

use super::{Given, Question, Verdict, Wants};

/// How long a question waits. The other machine gives up later than this (`guacara_link::ANSWER_WITHIN`), so a yes is
/// never given to nobody.
const WAIT: Duration = Duration::from_secs(120);
/// How often a waiting question looks whether what it was asked under still stands.
const LOOK: Duration = Duration::from_millis(250);
/// The most questions of one program or machine that wait; one more is refused.
const MOST: usize = 16;

struct Waiting {
    question: Question,
    verdict: Option<Verdict>,
}

/// Who asks: a question's machine or program.
fn source(question: &Question) -> (Option<PeerId>, Option<&str>) {
    let id = question.machine_id.or(question.program_id);
    (id, question.program.as_deref())
}

#[derive(Default)]
struct Inner {
    last: u32,
    waiting: Vec<Waiting>,
    /// The one put to the person.
    shown: Option<u32>,
    /// Whose question was put to the person last.
    turn: Option<(Option<PeerId>, Option<String>)>,
}

impl Inner {
    /// The question to show: the one that is shown while it waits, else the oldest, of another source than the last when
    /// one waits, so that no machine keeps the others from being seen.
    fn show(&mut self) -> Option<&Question> {
        let open = |each: &&Waiting| each.verdict.is_none();
        let still = self
            .waiting
            .iter()
            .filter(open)
            .any(|each| Some(each.question.id) == self.shown);
        if !still {
            let last = self
                .turn
                .as_ref()
                .map(|(id, program)| (*id, program.as_deref()));
            let next = self
                .waiting
                .iter()
                .filter(open)
                .find(|each| Some(source(&each.question)) != last)
                .or_else(|| self.waiting.iter().find(open))
                .map(|each| &each.question);
            self.shown = next.map(|question| question.id);
            if let Some(question) = next {
                let (id, program) = source(question);
                self.turn = Some((id, program.map(String::from)));
            }
        }
        self.waiting
            .iter()
            .map(|each| &each.question)
            .find(|question| Some(question.id) == self.shown)
    }
}

/// The question put to the person, and how many wait behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Shown {
    /// The question.
    pub question: Question,
    /// How many more wait.
    pub behind: u32,
    /// How many of those are of the same machine or program.
    pub same: u32,
}

/// The questions that wait, for a [`Keeper`](super::Keeper) whose person is at a window: it asks with [`ask`](Self::ask)
/// from any thread, and the window draws [`shown`](Self::shown) and gives the answer.
#[derive(Default)]
pub struct Questions {
    inner: Mutex<Inner>,
    changed: Condvar,
}

impl fmt::Debug for Questions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Questions").finish_non_exhaustive()
    }
}

impl Questions {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The question to put to the person. It stays the same until it ends.
    pub fn shown(&self) -> Option<Shown> {
        let mut inner = self.inner();
        let question = inner.show()?.clone();
        let others = || {
            inner
                .waiting
                .iter()
                .filter(|each| each.verdict.is_none() && each.question.id != question.id)
        };
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let behind = count(others().count());
        let same = count(
            others()
                .filter(|each| source(&each.question) == source(&question))
                .count(),
        );
        Some(Shown {
            question,
            behind,
            same,
        })
    }

    /// Gives the person's answer. It counts only for the question that is shown: no other can have been read. A program is
    /// not allowed by it: that says what it may use ([`Questions::allow`]).
    pub fn answer(&self, id: u32, yes: bool) {
        let verdict = if yes { Verdict::Yes } else { Verdict::No };
        self.say(id, verdict, |wants| !yes || wants != Wants::Allow);
    }

    /// Allows the program whose question is shown.
    pub fn allow(&self, id: u32, given: Given) {
        self.say(id, Verdict::Allowed(given), |wants| wants == Wants::Allow);
    }

    fn say(&self, id: u32, verdict: Verdict, answers: impl Fn(Wants) -> bool) {
        let mut inner = self.inner();
        if inner.shown != Some(id) {
            return;
        }
        for each in &mut inner.waiting {
            if each.question.id == id && each.verdict.is_none() && answers(each.question.wants) {
                each.verdict = Some(verdict);
            }
        }
        self.changed.notify_all();
    }

    /// Refuses the shown question and every other that waits of its machine or program.
    pub fn refuse_all(&self, id: u32) {
        let mut inner = self.inner();
        let Some(of) = inner
            .waiting
            .iter()
            .find(|each| each.question.id == id)
            .map(|each| each.question.clone())
        else {
            return;
        };
        for each in &mut inner.waiting {
            if each.verdict.is_none() && source(&each.question) == source(&of) {
                each.verdict = Some(Verdict::No);
            }
        }
        self.changed.notify_all();
    }

    /// Wakes every question that waits, to look whether it still stands.
    pub fn look_again(&self) {
        self.changed.notify_all();
    }

    /// Puts `question` to the person and waits two minutes at most, while `stands` says it still may be answered. One more
    /// than sixteen of one machine or program is withdrawn at once.
    pub fn ask(&self, question: Question, stands: &dyn Fn() -> bool) -> Verdict {
        self.ask_within(question, WAIT, stands)
    }

    fn ask_within(
        &self,
        mut question: Question,
        wait: Duration,
        stands: &dyn Fn() -> bool,
    ) -> Verdict {
        let id = {
            let mut inner = self.inner();
            let held = inner
                .waiting
                .iter()
                .filter(|each| source(&each.question) == source(&question))
                .count();
            if held >= MOST {
                return Verdict::Withdrawn;
            }
            inner.last = inner.last.wrapping_add(1);
            question.id = inner.last;
            let id = question.id;
            inner.waiting.push(Waiting {
                question,
                verdict: None,
            });
            id
        };
        let started = Instant::now();
        let verdict = loop {
            // Asked without the lock: it reads the settings.
            let stands = stands();
            let inner = self.inner();
            let said = inner
                .waiting
                .iter()
                .find(|each| each.question.id == id)
                .and_then(|each| each.verdict);
            match said {
                _ if !stands => break Verdict::Withdrawn,
                Some(verdict) => break verdict,
                None => {}
            }
            let Some(left) = wait.checked_sub(started.elapsed()) else {
                break Verdict::TimedOut;
            };
            drop(
                self.changed
                    .wait_timeout(inner, left.min(LOOK))
                    .unwrap_or_else(PoisonError::into_inner),
            );
        };
        self.inner().waiting.retain(|each| each.question.id != id);
        verdict
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use core::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use crate::Access;

    use super::*;

    fn from(machine: &str) -> Question {
        // An id is 32 bytes in hexadecimal.
        let id: String = machine.bytes().map(|byte| format!("{byte:02x}")).collect();
        Question {
            machine: Some(machine.to_owned()),
            machine_id: format!("sha256:{id:0<64}").parse().ok(),
            instance: "vault".to_owned(),
            item: "key".to_owned(),
            ..Question::of(Wants::Sign)
        }
    }

    fn until<T>(mut look: impl FnMut() -> Option<T>) -> T {
        let started = Instant::now();
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "it never came");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn waiting(questions: &Questions, many: usize) {
        until(|| (questions.inner().waiting.len() == many).then_some(()));
    }

    fn machine(questions: &Questions) -> String {
        questions
            .shown()
            .and_then(|shown| shown.question.machine)
            .expect("one is shown")
    }

    #[test]
    fn one_is_shown_at_a_time_and_only_it_is_answered() {
        let questions = Questions::default();
        thread::scope(|scope| {
            let first = scope.spawn(|| questions.ask(from("laptop"), &|| true));
            waiting(&questions, 1);
            let second = scope.spawn(|| questions.ask(from("laptop"), &|| true));
            waiting(&questions, 2);
            let shown = questions.shown().unwrap();
            assert_eq!((shown.question.id, shown.behind, shown.same), (1, 1, 1));
            questions.answer(2, true);
            assert_eq!(
                questions.shown().unwrap().question.id,
                1,
                "it was not on screen"
            );
            questions.answer(1, true);
            assert_eq!(first.join().unwrap(), Verdict::Yes);
            assert_eq!(questions.shown().unwrap().question.id, 2);
            questions.answer(1, true);
            questions.answer(2, false);
            assert_eq!(second.join().unwrap(), Verdict::No);
            assert!(questions.shown().is_none());
        });
    }

    #[test]
    fn a_machine_that_asks_a_lot_does_not_hide_another_and_is_refused_at_once() {
        let questions = Questions::default();
        thread::scope(|scope| {
            let many: Vec<_> = (1..=MOST)
                .map(|at| {
                    let asked = scope.spawn(|| questions.ask(from("laptop"), &|| true));
                    waiting(&questions, at);
                    asked
                })
                .collect();
            assert_eq!(
                questions.ask(from("laptop"), &|| true),
                Verdict::Withdrawn,
                "one more than it may"
            );
            let other = scope.spawn(|| questions.ask(from("tablet"), &|| true));
            waiting(&questions, MOST + 1);
            let first = questions.shown().unwrap();
            assert_eq!(first.question.machine.as_deref(), Some("laptop"));
            assert_eq!((first.behind, first.same), (16, 15));
            questions.answer(first.question.id, false);
            until(|| (machine(&questions) == "tablet").then_some(()));
            let shown = questions.shown().unwrap().question;
            questions.answer(shown.id, true);
            assert_eq!(other.join().unwrap(), Verdict::Yes);
            let shown = questions.shown().unwrap().question;
            questions.refuse_all(shown.id);
            for asked in many {
                assert_eq!(asked.join().unwrap(), Verdict::No);
            }
            assert!(questions.shown().is_none());
        });
    }

    #[test]
    fn a_program_is_allowed_only_with_what_it_may_use() {
        let questions = Questions::default();
        let asks = Question {
            wants: Wants::Allow,
            ..from("tool")
        };
        let given = Given {
            access: Access::Read,
            confirm: false,
        };
        thread::scope(|scope| {
            let program = scope.spawn(|| questions.ask(asks, &|| true));
            waiting(&questions, 1);
            assert_eq!(questions.shown().unwrap().question.id, 1);
            questions.answer(1, true);
            assert!(questions.shown().is_some(), "a yes alone allows nothing");
            questions.allow(1, given);
            assert_eq!(program.join().unwrap(), Verdict::Allowed(given));
            let read = scope.spawn(|| questions.ask(from("laptop"), &|| true));
            waiting(&questions, 1);
            assert_eq!(questions.shown().unwrap().question.id, 2);
            questions.allow(2, given);
            assert!(questions.shown().is_some(), "it did not ask to be allowed");
            questions.answer(2, false);
            assert_eq!(read.join().unwrap(), Verdict::No);
        });
    }

    #[test]
    fn a_request_ends_by_time_and_when_what_it_stood_on_is_gone() {
        let questions = Questions::default();
        let short = Duration::from_millis(20);
        assert_eq!(
            questions.ask_within(from("laptop"), short, &|| true),
            Verdict::TimedOut
        );
        let stands = AtomicBool::new(true);
        thread::scope(|scope| {
            let asked =
                scope.spawn(|| questions.ask(from("laptop"), &|| stands.load(Ordering::SeqCst)));
            waiting(&questions, 1);
            // A yes given to what no longer stands is none.
            stands.store(false, Ordering::SeqCst);
            let id = questions.shown().map(|shown| shown.question.id);
            questions.answer(id.unwrap_or_default(), true);
            assert_eq!(asked.join().unwrap(), Verdict::Withdrawn);
        });
    }
}
