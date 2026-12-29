//! The far desktop as it is known here, but for its picture: its size, its pointer, and what was not told yet.

use bohio_api::model::{
    ChangedArea, DesktopNews, Ending, KeyLocks, Notice, PointerModel, RectModel,
};
use coqui_vnc::Rect;

/// The one display VNC has.
pub(crate) const DISPLAY: &str = "main";

/// How many places are told apart. More are told as the one around them all.
const PLACES: usize = 16;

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

#[derive(Default)]
pub(crate) struct Screen {
    width: usize,
    height: usize,
    changed: Vec<Place>,
    pub(crate) name: Option<String>,
    pub(crate) locks: Option<KeyLocks>,
    pub(crate) pointer: Option<(PointerModel, Vec<u8>)>,
    pub(crate) clipboard: Option<String>,
    /// What is not told yet, but for the places.
    pub(crate) news: DesktopNews,
    pub(crate) ended: Option<Ending>,
    /// The picture of a desktop of this size is here.
    pub(crate) ready: bool,
    /// The next picture is to be told as if all of it had changed.
    all: bool,
}

impl Screen {
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// The part of `rect` that is on the desktop.
    fn place(&self, rect: Rect) -> Option<Place> {
        let (left, top) = (usize::from(rect.x), usize::from(rect.y));
        let place = Place {
            left,
            top,
            right: (left + usize::from(rect.width)).min(self.width),
            bottom: (top + usize::from(rect.height)).min(self.height),
        };
        (place.left < place.right && place.top < place.bottom).then_some(place)
    }

    /// The desktop has this size now. Answers whether it is another one, of which there is no picture yet.
    pub(crate) fn resize(&mut self, width: u16, height: u16) -> bool {
        let size = (usize::from(width), usize::from(height));
        if size == self.size() {
            return false;
        }
        (self.width, self.height) = size;
        self.changed.clear();
        self.ready = false;
        self.news.state = true;
        true
    }

    /// The picture is complete, and these parts of it are new.
    pub(crate) fn updated(&mut self, parts: &[Rect]) {
        if parts.is_empty() {
            return;
        }
        if self.ready && !self.all {
            for part in parts {
                if let Some(place) = self.place(*part) {
                    add(&mut self.changed, place);
                }
            }
            return;
        }
        (self.ready, self.all) = (true, false);
        self.changed = vec![Place {
            left: 0,
            top: 0,
            right: self.width,
            bottom: self.height,
        }];
    }

    /// The whole picture is to be told with the next one that is complete.
    pub(crate) fn tell_all(&mut self) {
        self.all = true;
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
        assert!(screen.resize(width, height));
        screen.updated(&[Rect::new(0, 0, 1, 1)]);
        let all = (0, 0, width.into(), height.into());
        assert_eq!(areas(&screen.take_news()), [all]);
        screen
    }

    #[test]
    fn a_change_is_told_once_and_only_where_the_desktop_is() {
        let mut screen = shown(4, 3);
        let parts = [
            Rect::new(1, 1, 2, 1),
            Rect::new(3, 2, 9, 9),
            Rect::new(4, 0, 1, 1),
        ];
        screen.updated(&parts);
        assert_eq!(areas(&screen.take_news()), [(1, 1, 2, 1), (3, 2, 1, 1)]);
        assert!(screen.take_news().is_empty());
        screen.tell_all();
        assert!(screen.take_news().is_empty());
        screen.updated(&parts);
        assert_eq!(areas(&screen.take_news()), [(0, 0, 4, 3)]);
    }

    #[test]
    fn a_size_alone_is_no_picture() {
        let mut screen = shown(4, 3);
        assert!(!screen.resize(4, 3));
        assert!(screen.ready);
        assert!(screen.resize(5, 3));
        screen.updated(&[]);
        assert!(!screen.ready && screen.take_news().changed.is_empty());
        screen.updated(&[Rect::new(0, 0, 1, 1)]);
        assert_eq!(areas(&screen.take_news()), [(0, 0, 5, 3)]);
    }

    #[test]
    fn many_places_are_told_as_one() {
        let mut screen = shown(100, 100);
        for at in 0..40 {
            screen.updated(&[Rect::new(at * 2, at, 1, 1)]);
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
