//! Closing an opener ends its link's thread at once, not at the link's next poll.

use std::thread;
use std::time::{Duration, Instant};

use bohio_client::connect::Opener;
use bohio_client::link::{self, Settings};
use cabuya::mux::{Mux, Side};
use coqui_transport::{Channel, memory};

#[test]
fn closing_the_opener_does_not_wait_for_the_poll_interval() {
    let mut settings = Settings::default();
    settings.poll_interval = Duration::from_secs(5);
    settings.heartbeat = Duration::ZERO;
    let (one, two) = memory::pipe(1024 * 1024);
    let near = link::stream(one, &settings).expect("a channel");
    let far = link::stream(two, &settings).expect("a channel");
    let (opener, opens) = Opener::pair(&settings);
    thread::scope(|scope| {
        let near_end = scope.spawn(|| {
            let began = Instant::now();
            Mux::run(&near, Side::Dialed, settings.limits(), None, |mux| {
                opens.run(mux, &settings);
            });
            began.elapsed()
        });
        scope.spawn(|| {
            Mux::run(&far, Side::Answered, settings.limits(), None, |mux| {
                let _ = mux.accept(Some(Duration::from_secs(10)));
            });
            far.close();
        });
        // Let the loop reach its wait.
        thread::sleep(Duration::from_millis(300));
        opener.close();
        let took = near_end.join().expect("the link thread ends");
        assert!(
            took < Duration::from_secs(3),
            "the link's thread waited out a poll: {took:?}"
        );
    });
}
