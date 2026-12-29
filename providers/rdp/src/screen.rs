//! The far desktop as it is known here, but for its picture: its size, its pointer, and what was not told yet.

use bohio_api::model::{
    ChangedArea, DesktopNews, Ending, KeyLocks, Notice, PointerModel, RectModel,
};

/// The one display this provider shows.
pub(crate) const DISPLAY: &str = "main";

/// How many places are told apart. More are told as the one around them all.
const PLACES: usize = 16;

/// A part of the desktop: from its first column and row up to and without its last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl Place {
    fn holds(&self, other: &Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }

    fn around(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

fn add(places: &mut Vec<Place>, place: Place) {
    if places.iter().any(|each| each.holds(&place)) {
        return;
    }
    places.retain(|each| !place.holds(each));
    places.push(place);
    if places.len() > PLACES
        && let Some(whole) = places.drain(..).reduce(Place::around)
    {
        places.push(whole);
    }
}

/// What the far side's clipboard holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum Clip {
    /// No text.
    #[default]
    Empty,
    /// Text that was not asked for yet.
    There,
    /// Text that was asked for and has not come.
    Awaited,
    /// The text, whether it came from the far side or was put there from here.
    Held(String),
}

#[derive(Default)]
pub(crate) struct Screen {
    width: usize,
    height: usize,
    changed: Vec<Place>,
    pub(crate) locks: Option<KeyLocks>,
    /// Absent while the pointer is the system's own, whose picture nobody sends.
    pub(crate) pointer: Option<(PointerModel, Vec<u8>)>,
    pub(crate) clipboard: Clip,
    /// What is not told yet, but for the places.
    pub(crate) news: DesktopNews,
    pub(crate) ended: Option<Ending>,
    /// A picture of a desktop of this size is here.
    pub(crate) ready: bool,
    /// The server opened the channel a new size is asked over.
    pub(crate) resizable: bool,
    /// The next picture is to be told as if all of it had changed.
    all: bool,
}

impl Screen {
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// The desktop has this size now, and there is no picture of it yet unless it had the size before.
    pub(crate) fn resize(&mut self, width: u16, height: u16) {
        let size = (usize::from(width), usize::from(height));
        self.news.state = true;
        if size != self.size() {
            (self.width, self.height) = size;
            self.changed.clear();
            self.ready = false;
        }
        self.all = true;
    }

    /// This part of the picture is new: the columns `left` to `right` and the rows `top` to `bottom`, all of them counted.
    pub(crate) fn updated(&mut self, left: u16, top: u16, right: u16, bottom: u16) {
        let place = Place {
            left: left.into(),
            top: top.into(),
            right: (usize::from(right) + 1).min(self.width),
            bottom: (usize::from(bottom) + 1).min(self.height),
        };
        if place.left >= place.right || place.top >= place.bottom {
            return;
        }
        if self.ready && !self.all {
            add(&mut self.changed, place);
            return;
        }
        (self.ready, self.all) = (true, false);
        self.tell_all();
    }

    /// The whole picture is new to whoever looks.
    pub(crate) fn tell_all(&mut self) {
        if self.ready {
            self.changed = vec![Place {
                left: 0,
                top: 0,
                right: self.width,
                bottom: self.height,
            }];
        }
    }

    /// Tells the person `text`; one of a kind is enough until it is told.
    pub(crate) fn notice(&mut self, severity: &str, code: &str, text: &str) {
        if self.news.notices.iter().any(|each| each.code == code) {
            return;
        }
        self.news.notices.push(Notice {
            severity: severity.to_owned(),
            code: code.to_owned(),
            text: text.to_owned(),
        });
    }

    /// Takes what was not told yet. A session that is over says so each time.
    pub(crate) fn take_news(&mut self) -> DesktopNews {
        let mut news = std::mem::take(&mut self.news);
        if self.ready {
            let told = |place: Place| ChangedArea {
                display: DISPLAY.to_owned(),
                area: RectModel {
                    x: place.left as u64,
                    y: place.top as u64,
                    width: (place.right - place.left) as u64,
                    height: (place.bottom - place.top) as u64,
                },
            };
            news.changed = self.changed.drain(..).map(told).collect();
        }
        news.ended.clone_from(&self.ended);
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn areas(news: &DesktopNews) -> Vec<(u64, u64, u64, u64)> {
        let area = |each: &ChangedArea| {
            let area = &each.area;
            (area.x, area.y, area.width, area.height)
        };
        news.changed.iter().map(area).collect()
    }

    fn shown(width: u16, height: u16) -> Screen {
        let mut screen = Screen::default();
        screen.resize(width, height);
        screen.updated(0, 0, 0, 0);
        let all = (0, 0, width.into(), height.into());
        assert_eq!(areas(&screen.take_news()), [all]);
        screen
    }

    #[test]
    fn a_change_is_told_once_and_only_where_the_desktop_is() {
        let mut screen = shown(4, 3);
        screen.updated(1, 1, 2, 1);
        screen.updated(3, 2, 9, 9);
        screen.updated(4, 0, 4, 0);
        assert_eq!(areas(&screen.take_news()), [(1, 1, 2, 1), (3, 2, 1, 1)]);
        assert!(screen.take_news().is_empty());
        screen.tell_all();
        assert_eq!(areas(&screen.take_news()), [(0, 0, 4, 3)]);
    }

    #[test]
    fn a_new_size_has_no_picture_until_one_comes() {
        let mut screen = shown(4, 3);
        screen.resize(5, 3);
        assert!(!screen.ready && screen.take_news().changed.is_empty());
        screen.updated(0, 0, 0, 0);
        assert_eq!(areas(&screen.take_news()), [(0, 0, 5, 3)]);
    }

    #[test]
    fn many_places_are_told_as_one() {
        let mut screen = shown(100, 100);
        for at in 0..40 {
            screen.updated(at * 2, at, at * 2, at);
        }
        let told = areas(&screen.take_news());
        assert!(told.len() <= PLACES, "{told:?}");
        assert!(told.contains(&(0, 0, 65, 33)), "{told:?}");
    }

    #[test]
    fn an_end_is_told_each_time() {
        let mut screen = shown(4, 3);
        screen.ended = Some(Ending {
            why: "lost".to_owned(),
            text: None,
        });
        assert!(screen.take_news().ended.is_some());
        assert!(screen.take_news().ended.is_some());
    }
}
