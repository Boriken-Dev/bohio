//! A stream a client opened can be told to stop waiting, so a link that runs over it does not have to poll.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use bohio_client::connect::Opener;
use bohio_client::link::{self, Settings};
use cabuya::mux::{Mux, Side};
use coqui_transport::{Channel, Failure, memory};

const WAIT: Duration = Duration::from_secs(10);

/// What a `receive` without limit answers after `act`, which another thread does once the reader has started.
fn after(
    channel: &dyn Channel,
    act: impl FnOnce(&dyn Channel),
) -> Result<Option<Vec<u8>>, Failure> {
    let (says, said) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(|| says.send(channel.receive(None)));
        // Long enough for the reader to be waiting; the answer is the same when it is not yet.
        thread::sleep(Duration::from_millis(50));
        act(channel);
        let answer = said.recv_timeout(WAIT);
        channel.close();
        answer.expect("the reader is told to stop")
    })
}

#[test]
fn a_wake_or_a_close_ends_a_receive_that_waits_without_limit() {
    let settings = Settings::default();
    let (one, two) = memory::pipe(1024 * 1024);
    let near = link::stream(one, &settings).expect("a channel");
    let far = link::stream(two, &settings).expect("a channel");
    let (opener, opens) = Opener::pair(&settings);
    thread::scope(|scope| {
        scope.spawn(|| {
            Mux::run(&near, Side::Dialed, settings.limits(), None, |mux| {
                opens.run(mux, &settings);
            });
        });
        scope.spawn(|| {
            Mux::run(&far, Side::Answered, settings.limits(), None, |mux| {
                let mut kept = Vec::new();
                while let Ok(Some(open)) = mux.accept(None) {
                    if open.protocol == "says" {
                        open.stream.send(b"first").unwrap();
                    }
                    kept.push(open);
                }
            });
        });
        let quiet = opener.open_stream("quiet", &[]).expect("the stream opens");
        assert!(quiet.can_wake());
        assert_eq!(after(&quiet, |stream| stream.wake()), Err(Failure::Timeout));

        let quiet = opener.open_stream("quiet", &[]).expect("the stream opens");
        assert_eq!(after(&quiet, |stream| stream.close()), Ok(None));

        let quiet = opener.open_stream("quiet", &[]).expect("the stream opens");
        quiet.wake();
        quiet.unwake();
        let short = Some(Duration::from_millis(20));
        let started = std::time::Instant::now();
        assert_eq!(quiet.receive(short), Err(Failure::Timeout));
        assert!(
            started.elapsed() >= Duration::from_millis(20),
            "a taken back wake ends nothing"
        );

        // What is held comes first, and takes the wake with it.
        let says = opener.open_stream("says", &[]).expect("the stream opens");
        let first = says.receive(Some(WAIT));
        assert_eq!(first, Ok(Some(b"first".to_vec())));
        drop((quiet, says));
        opener.close();
        far.close();
    });
}
