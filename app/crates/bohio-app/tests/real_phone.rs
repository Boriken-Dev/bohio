//! A real phone's screen, shown as the app shows it. It presses and types nothing, and copies nothing.
//!
//! `PHONE_SERIAL` and `SCRCPY_SERVER` (the file) say which. What moves on the phone meanwhile is for whoever runs this.

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bohio_api::video::VideoFormat;
use bohio_app_video::{Decoders, Decodes, Own};

use bohio_app::model::{Open, Surface};

use common::*;

const WATCHED: Duration = Duration::from_secs(10);

/// This computer's decoders, and the videos they were opened for.
#[derive(Default)]
struct Watched {
    own: Own,
    opened: Arc<Mutex<Vec<String>>>,
}

impl Decoders for Watched {
    fn codecs(&self) -> Vec<String> {
        self.own.codecs()
    }

    fn open(&self, format: &VideoFormat) -> Result<Box<dyn Decodes>, String> {
        let decoder = self.own.open(format)?;
        let said = format!("{} {}x{}", format.codec, format.width, format.height);
        self.opened.lock().unwrap().push(said);
        Ok(decoder)
    }
}

#[test]
#[ignore = "it needs a phone"]
fn its_screen_is_shown_by_its_video() {
    let said = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not said"));
    let address = format!("adb://{}", said("PHONE_SERIAL"));
    let mut request = Open::new(address, Surface::Desktop { display: None });
    let server = said("SCRCPY_SERVER");
    request
        .settings
        .insert("server_file".to_owned(), server.as_str().into());

    let videos = Watched::default();
    let decoded = Arc::clone(&videos.opened);
    let app = App::decoding(videos);
    let begun = Instant::now();
    let mut opened = app.begin(request);
    opened.until("it opens", |heard| heard.opened);
    println!("open after {:?}", begun.elapsed());
    opened.until("a picture", |heard| !heard.changed.is_empty());
    println!("its first picture came after {:?}", begun.elapsed());
    let watched = Instant::now();
    let before = opened.heard.changed.len();
    while watched.elapsed() < WATCHED {
        opened.listen(Duration::from_millis(5));
    }
    let shown = opened.heard.changed.len() - before;
    let (width, height) = opened.heard.size;
    println!("{shown} pictures of {width} by {height} in {WATCHED:?}");
    let decoded = decoded.lock().unwrap().clone();
    println!("videos: {decoded:?}");
    assert!(!decoded.is_empty(), "it was shown without a video");
    let picture = opened.picture(width, height);
    assert!(picture.iter().any(|byte| *byte != picture[0]));
    // Why there is no video would be told.
    assert!(
        opened.heard.notices.is_empty(),
        "{:?}",
        opened.heard.notices
    );
}
