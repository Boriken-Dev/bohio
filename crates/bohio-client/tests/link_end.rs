//! What a stream still holds when it or its link ends: the rest of what it received and why it ended.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use bohio_client::connect::Opener;
use bohio_client::link::{self, Settings};
use cabuya::mux::{CloseReason, LinkStream, Mux, Side, StreamEnd, StreamLife};
use coqui_transport::{Channel, Failure, memory};

const WAIT: Option<Duration> = Some(Duration::from_secs(10));

/// A reader that has not taken what a stream delivered is still given all of it, and the stream's own end, after the link has
/// ended: a revoke is a revoke, not an orderly end part way through a transfer.
#[test]
fn a_stream_ended_by_a_revoke_delivers_what_it_held_and_says_revoked_after_its_link_ended() {
    let mut settings = Settings::default();
    // A relay holds one message at a time, so the reader below is behind when the link ends.
    settings.queue_bytes = 1;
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
                // The link's own document stream comes first, then the two this test opened.
                let mut kept = Vec::new();
                for _ in 0..3 {
                    kept.push(mux.accept(WAIT).unwrap().unwrap());
                }
                let mut take = |protocol: &str| {
                    let at = kept.iter().position(|open| open.protocol == protocol);
                    kept.remove(at.expect("it was opened")).stream
                };
                let (bulk, marker) = (take("bulk"), take("marker"));
                for number in 0..3_u8 {
                    bulk.send(&[number; 16]).unwrap();
                }
                bulk.close_with(CloseReason::Revoked, "this peer may no longer use that");
                // The link keeps frames in order, so the marker arrives after the revoke, and the answer says it was read.
                marker.send(b"revoked").unwrap();
                assert_eq!(marker.receive(WAIT).unwrap().unwrap(), b"read");
            });
            // The link ends with the first stream's reader still behind.
            far.close();
        });
        let bulk = opener.open_stream("bulk", &[]).expect("the stream opens");
        let marker = opener.open_stream("marker", &[]).expect("the stream opens");
        assert_eq!(marker.receive(WAIT).unwrap().unwrap(), b"revoked");
        marker.send(b"read").unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while opener.is_up() {
            assert!(Instant::now() < until, "the link ended");
            thread::sleep(Duration::from_millis(10));
        }
        for number in 0..3_u8 {
            assert_eq!(bulk.receive(WAIT), Ok(Some(vec![number; 16])));
        }
        assert_eq!(bulk.receive(WAIT), Err(Failure::Permission));
        assert!(matches!(bulk.end(), Some(StreamEnd::Revoked(_))));
    });
}

/// A stream its peer closed in order can still be read, and says so for as long as it is held: a forward that is still writing
/// what it took from it to a slow socket would otherwise cut that short.
#[test]
fn a_stream_closed_in_order_stays_readable_and_is_never_gone() {
    let settings = Settings::default();
    let (one, two) = memory::pipe(1024 * 1024);
    let near = link::stream(one, &settings).expect("a channel");
    let far = link::stream(two, &settings).expect("a channel");
    let (opener, opens) = Opener::pair(&settings);
    let (done, finished) = mpsc::channel::<()>();
    thread::scope(|scope| {
        scope.spawn(|| {
            Mux::run(&near, Side::Dialed, settings.limits(), None, |mux| {
                opens.run(mux, &settings);
            });
        });
        let (far, limits) = (&far, settings.limits());
        scope.spawn(move || {
            Mux::run(far, Side::Answered, limits, None, |mux| {
                let mut kept = Vec::new();
                // The link's own document stream comes first.
                for _ in 0..4 {
                    let open = mux.accept(WAIT).unwrap().unwrap();
                    if open.protocol == "both-finish" {
                        assert_eq!(open.stream.receive(WAIT), Ok(None));
                    }
                    if open.protocol.ends_with("finish") {
                        open.stream.send(b"all").unwrap();
                        open.stream.finish().unwrap();
                        open.stream.close();
                    } else if open.protocol == "close" {
                        open.stream.send(b"all").unwrap();
                        open.stream.close();
                    }
                    kept.push(open);
                }
                let _ = finished.recv();
            });
            far.close();
        });
        for protocol in ["both-finish", "peer-finish", "close"] {
            let stream = opener.open_stream(protocol, &[]).expect("it opens");
            if protocol == "both-finish" {
                stream.finish().unwrap();
            }
            let until = Instant::now() + Duration::from_secs(10);
            while stream.life() == StreamLife::Open {
                assert!(Instant::now() < until, "{protocol}: it never ended");
                thread::sleep(Duration::from_millis(1));
            }
            // Longer than the stream's own threads take to notice the end.
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                assert_eq!(stream.life(), StreamLife::Draining, "{protocol}");
                thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(stream.receive(WAIT), Ok(Some(b"all".to_vec())));
            assert_eq!(stream.receive(WAIT), Ok(None));
            assert_eq!(stream.life(), StreamLife::Draining, "{protocol}");
            stream.close();
            assert_eq!(stream.life(), StreamLife::Gone, "{protocol}");
        }
        drop(done);
    });
}
