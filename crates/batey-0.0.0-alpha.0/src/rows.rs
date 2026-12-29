//! A list that is told once and then change by change, bounded on both sides.
//!
//! The rows are the application's ([`Row`]), and so are the messages they cross in: [`Told`] says what to send after each look at the
//! rows, and [`Heard`] keeps what came. A row is compared, so an application that knows no changes looks again now and then.

use core::fmt;
use std::collections::{BTreeMap, BTreeSet};

/// One row of a list.
pub trait Row: Clone + PartialEq {
    /// What it is known by; two rows of a list never share one.
    fn id(&self) -> &str;

    /// The most bytes it takes in a message, or near it: what the limits count.
    fn size(&self) -> usize;
}

/// How large a list and its messages may be. Whoever tells one keeps to limits no larger than whoever hears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ListLimits {
    /// Rows in a list. Default 65 536.
    pub rows: usize,
    /// Bytes of rows in a list. Default 16 MiB.
    pub bytes: usize,
    /// Rows in one message. Default 64.
    pub message_rows: usize,
    /// Bytes of rows in one message. Default 256 KiB. A row larger than that goes alone.
    pub message_bytes: usize,
}

impl Default for ListLimits {
    fn default() -> Self {
        Self {
            rows: 65_536,
            bytes: 16 * 1024 * 1024,
            message_rows: 64,
            message_bytes: 256 * 1024,
        }
    }
}

/// What one side told the other so far.
#[derive(Debug, Clone)]
pub struct Told<R> {
    limits: ListLimits,
    rows: BTreeMap<String, R>,
    untold: Option<u64>,
}

/// What there is to tell after a look, in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Step<R> {
    /// The rows that are told no more.
    pub left: Vec<Left>,
    /// The rows that are new or changed, a message each. One replaces the row with its id.
    pub changed: Vec<Vec<R>>,
    /// The list is whole now, and this many rows more there are that were left out for want of room. `None` when that was told
    /// before and is so still.
    pub complete: Option<u64>,
}

impl<R> Step<R> {
    /// Whether there is nothing to tell.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.left.is_empty() && self.changed.is_empty() && self.complete.is_none()
    }
}

/// A row that is told no more.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Left {
    /// Its id.
    pub id: String,
    /// It is there still, and the limits have no room for it now.
    pub for_room: bool,
}

impl<R: Row> Told<R> {
    /// Nothing told yet.
    #[must_use]
    pub const fn new(limits: ListLimits) -> Self {
        Self {
            limits,
            rows: BTreeMap::new(),
            untold: None,
        }
    }

    /// The rows as they are `now`, compared with what was told. Of two with one id the first counts, and one without an id is
    /// passed over.
    ///
    /// Past the limits, rows told before keep their place before new ones, so none seems withdrawn for want of room while another
    /// can wait.
    pub fn look(&mut self, now: impl IntoIterator<Item = R>) -> Step<R> {
        let mut all: BTreeMap<String, R> = BTreeMap::new();
        for row in now {
            if !row.id().is_empty() {
                all.entry(row.id().to_owned()).or_insert(row);
            }
        }
        let (mut rows, mut bytes) = (0, 0_usize);
        let mut fits = |row: &R| {
            let size = bytes.saturating_add(row.size());
            let fits = rows < self.limits.rows && size <= self.limits.bytes;
            if fits {
                (rows, bytes) = (rows + 1, size);
            }
            fits
        };
        let mut kept = BTreeSet::new();
        for told in [true, false] {
            for (id, row) in &all {
                if self.rows.contains_key(id) == told && fits(row) {
                    kept.insert(id.clone());
                }
            }
        }
        let untold = u64::try_from(all.len() - kept.len()).unwrap_or(u64::MAX);
        let left = self
            .rows
            .keys()
            .filter(|id| !kept.contains(*id))
            .map(|id| Left {
                id: id.clone(),
                for_room: all.contains_key(id),
            })
            .collect();
        all.retain(|id, _| kept.contains(id));
        let (mut shrank, mut grew) = (Vec::new(), Vec::new());
        for (id, row) in &all {
            match self.rows.get(id) {
                Some(old) if old == row => {}
                Some(old) if old.size() >= row.size() => shrank.push(row.clone()),
                _ => grew.push(row.clone()),
            }
        }
        // What makes room goes first, so that the other side is within the limits after every message.
        let changed = messages(shrank.into_iter().chain(grew), &self.limits);
        self.rows = all;
        let complete = (self.untold != Some(untold)).then_some(untold);
        self.untold = Some(untold);
        Step {
            left,
            changed,
            complete,
        }
    }
}

fn messages<R: Row>(rows: impl Iterator<Item = R>, limits: &ListLimits) -> Vec<Vec<R>> {
    let mut messages: Vec<Vec<R>> = Vec::new();
    let mut bytes = 0_usize;
    for row in rows {
        let size = row.size();
        bytes = bytes.saturating_add(size);
        match messages.last_mut() {
            Some(last) if last.len() < limits.message_rows && bytes <= limits.message_bytes => {
                last.push(row);
            }
            _ => {
                bytes = size;
                messages.push(vec![row]);
            }
        }
    }
    messages
}

/// The rows of the other side as it told them.
#[derive(Debug, Clone)]
pub struct Heard<R> {
    limits: ListLimits,
    rows: BTreeMap<String, R>,
    bytes: usize,
    untold: Option<u64>,
}

/// The other side told more than the limits take. Nothing of that message was kept: end the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooMuch;

impl fmt::Display for TooMuch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the list is longer than this side takes")
    }
}

impl core::error::Error for TooMuch {}

impl<R: Row> Heard<R> {
    /// Nothing heard yet.
    #[must_use]
    pub const fn new(limits: ListLimits) -> Self {
        Self {
            limits,
            rows: BTreeMap::new(),
            bytes: 0,
            untold: None,
        }
    }

    /// New or changed rows came. One without an id is passed over.
    ///
    /// # Errors
    ///
    /// [`TooMuch`].
    pub fn changed(&mut self, rows: Vec<R>) -> Result<(), TooMuch> {
        let mut rows: BTreeMap<String, R> = rows
            .into_iter()
            .filter(|row| !row.id().is_empty())
            .map(|row| (row.id().to_owned(), row))
            .collect();
        let (mut count, mut bytes) = (self.rows.len(), self.bytes);
        for (id, row) in &rows {
            match self.rows.get(id) {
                Some(old) => bytes -= old.size(),
                None => count += 1,
            }
            bytes = bytes.saturating_add(row.size());
        }
        if count > self.limits.rows || bytes > self.limits.bytes {
            return Err(TooMuch);
        }
        self.bytes = bytes;
        self.rows.append(&mut rows);
        Ok(())
    }

    /// The row `id` is told no more.
    pub fn left(&mut self, id: &str) -> Option<R> {
        let gone = self.rows.remove(id)?;
        self.bytes -= gone.size();
        Some(gone)
    }

    /// The list is whole, and `untold` rows more were left out.
    pub const fn complete(&mut self, untold: u64) {
        self.untold = Some(untold);
    }

    /// The rows, by id.
    pub fn rows(&self) -> impl Iterator<Item = &R> {
        self.rows.values()
    }

    /// The row `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&R> {
        self.rows.get(id)
    }

    /// How many rows were left out; `None` until the list was whole once.
    #[must_use]
    pub const fn untold(&self) -> Option<u64> {
        self.untold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Book {
        id: String,
        title: String,
    }

    impl Row for Book {
        fn id(&self) -> &str {
            &self.id
        }

        fn size(&self) -> usize {
            self.title.len()
        }
    }

    fn book(id: &str, title: &str) -> Book {
        Book {
            id: id.to_owned(),
            title: title.to_owned(),
        }
    }

    fn limits(rows: usize, bytes: usize, message_rows: usize, message_bytes: usize) -> ListLimits {
        ListLimits {
            rows,
            bytes,
            message_rows,
            message_bytes,
        }
    }

    fn ids(rows: &[Book]) -> Vec<&str> {
        rows.iter().map(|row| row.id.as_str()).collect()
    }

    #[test]
    fn a_list_is_told_once_and_then_what_changed() {
        let mut told = Told::new(ListLimits::default());
        let step = told.look([
            book("a", "x"),
            book("b", "y"),
            book("a", "again"),
            book("", "z"),
        ]);
        assert_eq!(step.changed, [[book("a", "x"), book("b", "y")]]);
        assert_eq!(step.complete, Some(0));
        assert!(told.look([book("b", "y"), book("a", "x")]).is_empty());
        let step = told.look([book("b", "new")]);
        assert_eq!(step.changed, [[book("b", "new")]]);
        assert_eq!(
            (step.left[0].id.as_str(), step.left[0].for_room),
            ("a", false)
        );
        assert_eq!(step.complete, None);
    }

    #[test]
    fn a_row_told_before_keeps_its_place_and_what_does_not_fit_is_counted() {
        let mut told = Told::new(limits(2, 100, 64, 100));
        told.look([book("m", "1"), book("n", "1")]);
        let step = told.look([book("a", "1"), book("m", "1"), book("n", "1")]);
        assert!(step.left.is_empty() && step.changed.is_empty());
        assert_eq!(step.complete, Some(1));
        let step = told.look([book("a", "1"), book("n", "1")]);
        assert_eq!(ids(&step.changed[0]), ["a"]);
        assert_eq!(step.complete, Some(0));
        // One that grew past what there is room for leaves, and is said to be there still.
        let step = told.look([book("a", "1"), book("n", &"1".repeat(100))]);
        assert!(step.left[0].for_room && step.left[0].id == "n");
        assert_eq!(step.complete, Some(1));
    }

    #[test]
    fn messages_hold_as_much_as_they_may_and_a_large_row_goes_alone() {
        let mut told = Told::new(limits(100, 1000, 3, 10));
        let rows = [
            ("a", 4),
            ("b", 4),
            ("c", 4),
            ("d", 40),
            ("e", 1),
            ("f", 1),
            ("g", 1),
            ("h", 1),
        ];
        let step = told.look(rows.map(|(id, size)| book(id, &"x".repeat(size))));
        let sent: Vec<_> = step.changed.iter().map(|rows| ids(rows).concat()).collect();
        assert_eq!(sent, ["ab", "c", "d", "efg", "h"]);
    }

    #[test]
    fn one_that_tells_too_much_is_not_believed() {
        let mut heard = Heard::new(limits(2, 10, 64, 10));
        heard
            .changed(vec![book("a", "12345"), book("b", "1")])
            .unwrap();
        assert_eq!(heard.changed(vec![book("c", "1")]), Err(TooMuch));
        assert_eq!(heard.changed(vec![book("b", "123456")]), Err(TooMuch));
        heard
            .changed(vec![book("a", "1"), book("b", "123456")])
            .unwrap();
        assert_eq!(heard.left("a"), Some(book("a", "1")));
        assert_eq!(heard.left("a"), None);
        heard.changed(vec![book("c", "1234")]).unwrap();
        assert_eq!(heard.untold(), None);
    }

    /// Whatever the rows do, the other side ends with what fits of them, and never has to refuse.
    #[test]
    fn both_sides_agree_after_every_change() {
        let limits = limits(12, 60, 4, 20);
        let (mut told, mut heard) = (Told::new(limits), Heard::new(limits));
        let mut random = 7_u32;
        let mut next = |below: u32| {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (random >> 16) % below
        };
        for _ in 0..2_000 {
            let mut now = Vec::new();
            for id in 0..20 {
                if next(3) > 0 {
                    now.push(book(&format!("{id}"), &"x".repeat(next(12) as usize)));
                }
            }
            let step = told.look(now.clone());
            for left in &step.left {
                assert!(heard.left(&left.id).is_some());
                assert_eq!(left.for_room, now.iter().any(|row| row.id == left.id));
            }
            for rows in step.changed {
                heard.changed(rows).unwrap();
            }
            if let Some(untold) = step.complete {
                heard.complete(untold);
            }
            assert!(heard.rows().all(|row| now.contains(row)));
            assert_eq!(
                heard.rows().count() + heard.untold().unwrap() as usize,
                now.len()
            );
        }
    }
}
