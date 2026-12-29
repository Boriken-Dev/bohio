//! What happened in every session, waiting for the app.

use std::collections::{HashMap, VecDeque};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use guatiao::Bytes;

use crate::model::{Area, Event, Machine};

/// Bytes of terminal output one session may have that nobody read yet. Its reader stops there, and with it the node.
const UNREAD: usize = 1 << 20;

/// The most bytes of output one event carries.
const PIECE: usize = 1 << 16;

/// The most apps that are not let in and are told of within [`AGAIN`].
const KNOCKS: usize = 16;

/// How long one of them is not told of again.
const AGAIN: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct Queue {
    events: Mutex<VecDeque<Event>>,
    came: Condvar,
    /// The apps that are not let in and were told of lately.
    knocked: Mutex<HashMap<String, Instant>>,
    /// The bytes of output each session told and the app has not read: an app may take events faster than it can show
    /// them.
    unread: Mutex<HashMap<u64, usize>>,
    read: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, VecDeque<Event>> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn push(&self, event: Event) {
        self.lock().push_back(event);
        self.came.notify_all();
    }

    /// Adds `event` in place of one of its kind that still waits: only the last of them matters.
    pub(crate) fn latest(&self, event: Event) {
        let mut events = self.lock();
        let kind = std::mem::discriminant(&event);
        let waiting = events.iter_mut().find(|each| {
            each.session() == event.session() && std::mem::discriminant(&**each) == kind
        });
        match waiting {
            Some(waiting) => *waiting = event,
            None => events.push_back(event),
        }
        drop(events);
        self.came.notify_all();
    }

    /// Adds that an app which is not let in came, unless that was told lately or many did: anybody may come, as often as they
    /// like.
    pub(crate) fn knocked(&self, app: String, from: Option<String>) {
        let mut knocked = self.knocked.lock().unwrap_or_else(PoisonError::into_inner);
        knocked.retain(|_, at| at.elapsed() < AGAIN);
        if knocked.contains_key(&app) || knocked.len() >= KNOCKS {
            return;
        }
        knocked.insert(app.clone(), Instant::now());
        drop(knocked);
        self.push(Event::Knocked { app, from });
    }

    fn unread(&self) -> MutexGuard<'_, HashMap<u64, usize>> {
        self.unread.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a machine a search found, in place of what still waits of the same one.
    pub(crate) fn found(&self, session: u64, machine: Machine) {
        self.instead(
            session,
            &machine.id.clone(),
            Event::Found { session, machine },
        );
    }

    /// Adds that a machine is not there any more, in place of what still waits of it.
    pub(crate) fn gone(&self, session: u64, id: String) {
        self.instead(session, &id.clone(), Event::Gone { session, id });
    }

    fn instead(&self, search: u64, of: &str, event: Event) {
        let mut events = self.lock();
        events.retain(|each| match each {
            Event::Found { session, machine } => *session != search || machine.id != of,
            Event::Gone { session, id } => *session != search || id != of,
            _ => true,
        });
        events.push_back(event);
        drop(events);
        self.came.notify_all();
    }

    /// Adds output once there is room for it, or at once when `over` says the session has ended.
    pub(crate) fn output(&self, session: u64, data: &[u8], over: impl Fn() -> bool) {
        let mut unread = self.unread();
        while unread.get(&session).is_some_and(|bytes| *bytes >= UNREAD) && !over() {
            // `over` changes without telling this queue.
            unread = self
                .read
                .wait_timeout(unread, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *unread.entry(session).or_default() += data.len();
        drop(unread);
        let mut events = self.lock();
        let last = events
            .iter_mut()
            .rev()
            .find(|event| event.session() == session);
        match last {
            Some(Event::Output { data: before, .. }) if before.0.len() + data.len() <= PIECE => {
                before.0.extend_from_slice(data);
            }
            _ => events.push_back(Event::Output {
                session,
                data: Bytes(data.to_vec()),
            }),
        }
        drop(events);
        self.came.notify_all();
    }

    /// The app has read `bytes` of the session's output, so there is room for as many.
    pub(crate) fn read(&self, session: u64, bytes: usize) {
        if let Some(unread) = self.unread().get_mut(&session) {
            *unread = unread.saturating_sub(bytes);
        }
        self.read.notify_all();
    }

    /// Adds the end of a session, whose output nobody waits for any more.
    pub(crate) fn ended(&self, event: Event) {
        self.unread().remove(&event.session());
        self.push(event);
    }

    /// Adds a change of the picture to the one still waiting, if any: the app reads the pixels as they are then.
    pub(crate) fn picture(&self, session: u64, size: (u32, u32), area: Area) {
        let mut events = self.lock();
        let waiting = events.iter_mut().find_map(|event| match event {
            Event::Picture {
                session: of,
                width,
                height,
                changed,
            } if *of == session => Some((width, height, changed)),
            _ => None,
        });
        if let Some((width, height, changed)) = waiting {
            *changed = if (*width, *height) == size {
                changed.with(area)
            } else {
                Area {
                    x: 0,
                    y: 0,
                    width: size.0,
                    height: size.1,
                }
            };
            (*width, *height) = size;
            return;
        }
        events.push_back(Event::Picture {
            session,
            width: size.0,
            height: size.1,
            changed: area,
        });
        drop(events);
        self.came.notify_all();
    }

    /// What happened since the last call; waits up to `wait` for something to.
    pub(crate) fn take(&self, wait: Duration) -> Vec<Event> {
        let until = Instant::now() + wait;
        let mut events = self.lock();
        while events.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Vec::new();
            }
            events = self
                .came
                .wait_timeout(events, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        events.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use super::*;

    const AREA: Area = Area {
        x: 2,
        y: 3,
        width: 4,
        height: 5,
    };

    fn printed(events: &[Event]) -> usize {
        events
            .iter()
            .map(|event| match event {
                Event::Output { data, .. } => data.0.len(),
                _ => 0,
            })
            .sum()
    }

    #[test]
    fn output_in_a_row_is_one_event_and_keeps_its_place() {
        let queue = Queue::default();
        queue.output(1, b"a", || false);
        queue.output(2, b"x", || false);
        queue.output(1, b"b", || false);
        queue.push(Event::Notice {
            session: 1,
            words: "said".to_owned(),
        });
        queue.output(1, b"c", || false);
        let output = |session, data: &[u8]| Event::Output {
            session,
            data: Bytes(data.to_vec()),
        };
        let events = queue.take(Duration::ZERO);
        assert_eq!(events[0], output(1, b"ab"));
        assert_eq!(events[1], output(2, b"x"));
        assert_eq!(events[3], output(1, b"c"));
        assert_eq!(events.len(), 4);
    }

    #[test]
    fn a_reader_waits_while_its_own_output_is_not_read() {
        let queue = Arc::new(Queue::default());
        queue.output(1, &vec![0; UNREAD], || false);
        // Another session is not held up by it.
        queue.output(2, b"x", || false);
        let done = Arc::new(AtomicBool::new(false));
        let reader = thread::spawn({
            let (queue, done) = (Arc::clone(&queue), Arc::clone(&done));
            move || {
                queue.output(1, b"more", || false);
                done.store(true, Ordering::SeqCst);
            }
        });
        // Taken is not read.
        assert_eq!(printed(&queue.take(Duration::ZERO)), UNREAD + 1);
        thread::sleep(Duration::from_millis(250));
        assert!(!done.load(Ordering::SeqCst));
        queue.read(1, 1);
        reader.join().unwrap();
        assert_eq!(printed(&queue.take(Duration::from_secs(5))), 4);
    }

    #[test]
    fn a_session_that_is_over_is_not_waited_for() {
        let queue = Queue::default();
        queue.output(1, &vec![0; UNREAD], || false);
        queue.output(1, b"last", || true);
        assert_eq!(printed(&queue.take(Duration::ZERO)), UNREAD + 4);
    }

    #[test]
    fn only_the_last_of_what_a_search_says_of_a_machine_waits() {
        let queue = Queue::default();
        let machine = |id: &str, name: &str| Machine {
            id: id.to_owned(),
            name: name.to_owned(),
            ..Machine::default()
        };
        queue.found(1, machine("a", "first"));
        queue.found(1, machine("b", "other"));
        queue.found(2, machine("a", "of another search"));
        queue.gone(1, "a".to_owned());
        queue.found(1, machine("a", "again"));
        queue.gone(1, "b".to_owned());
        let events = queue.take(Duration::ZERO);
        assert_eq!(
            events,
            [
                Event::Found {
                    session: 2,
                    machine: machine("a", "of another search")
                },
                Event::Found {
                    session: 1,
                    machine: machine("a", "again")
                },
                Event::Gone {
                    session: 1,
                    id: "b".to_owned()
                },
            ]
        );
    }

    #[test]
    fn changes_of_a_picture_that_wait_are_one() {
        let queue = Queue::default();
        queue.picture(1, (100, 100), AREA);
        queue.picture(2, (100, 100), AREA);
        queue.picture(
            1,
            (100, 100),
            Area {
                x: 10,
                y: 0,
                width: 1,
                height: 1,
            },
        );
        let events = queue.take(Duration::ZERO);
        assert_eq!(events.len(), 2);
        let Event::Picture { changed, .. } = &events[0] else {
            panic!("{events:?}");
        };
        let both = Area {
            x: 2,
            y: 0,
            width: 9,
            height: 8,
        };
        assert_eq!(*changed, both);
    }

    #[test]
    fn an_app_that_knocks_again_and_a_crowd_are_told_once() {
        let queue = Queue::default();
        queue.knocked("a".to_owned(), None);
        queue.knocked("a".to_owned(), Some("::1".to_owned()));
        for at in 0..2 * KNOCKS {
            queue.knocked(at.to_string(), None);
        }
        assert_eq!(queue.take(Duration::ZERO).len(), KNOCKS);
        queue.knocked("a".to_owned(), None);
        assert_eq!(queue.take(Duration::ZERO), []);
    }

    #[test]
    fn a_picture_of_another_size_is_all_new() {
        let queue = Queue::default();
        queue.picture(1, (100, 100), AREA);
        queue.picture(1, (50, 40), AREA);
        let whole = Area {
            x: 0,
            y: 0,
            width: 50,
            height: 40,
        };
        assert_eq!(
            queue.take(Duration::ZERO),
            [Event::Picture {
                session: 1,
                width: 50,
                height: 40,
                changed: whole,
            }]
        );
    }

    #[test]
    fn nothing_new_is_answered_when_the_wait_is_over() {
        assert_eq!(Queue::default().take(Duration::from_millis(20)), []);
    }
}
