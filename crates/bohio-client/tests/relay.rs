//! A relay at rest asks nothing of its stream.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::Duration;

use bohio_client::link::Settings;
use bohio_client::relay::{Plain, relay};
use coqui_transport::{Capabilities, Channel, Failure};

#[derive(Default)]
struct State {
    arrived: VecDeque<Vec<u8>>,
    sent: Vec<Vec<u8>>,
    woken: bool,
    /// How often it was asked for a message.
    asked: u32,
}

/// A channel that can be woken, and is asked for messages with no limit.
#[derive(Default)]
struct Watched {
    state: Mutex<State>,
    changed: Condvar,
}

impl Channel for Watched {
    fn send(&self, message: &[u8]) -> Result<(), Failure> {
        self.state.lock().unwrap().sent.push(message.to_vec());
        Ok(())
    }

    fn receive(&self, timeout: Option<Duration>) -> Result<Option<Vec<u8>>, Failure> {
        assert_eq!(timeout, None, "it can be woken");
        let mut state = self.state.lock().unwrap();
        state.asked += 1;
        loop {
            if let Some(message) = state.arrived.pop_front() {
                return Ok(Some(message));
            }
            if std::mem::take(&mut state.woken) {
                return Err(Failure::Timeout);
            }
            state = self.changed.wait(state).unwrap();
        }
    }

    fn close(&self) {}

    fn wake(&self) {
        self.state.lock().unwrap().woken = true;
        self.changed.notify_all();
    }

    fn can_wake(&self) -> bool {
        true
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::new()
    }
}

#[test]
fn it_waits_without_looking_up_and_ends_when_it_is_closed() {
    let stream = Plain(Watched::default());
    let settings = Settings::default();
    // The scope ends once both threads of the relay have.
    thread::scope(|scope| {
        let relayed = relay(scope, &stream, &settings);
        stream
            .0
            .state
            .lock()
            .unwrap()
            .arrived
            .push_back(b"in".to_vec());
        stream.0.changed.notify_all();
        assert_eq!(relayed.receive(None).unwrap().unwrap(), b"in");
        thread::sleep(settings.poll_interval * 8);
        assert!(stream.0.state.lock().unwrap().asked <= 2);
        relayed.send(b"out").unwrap();
        relayed.close();
    });
    assert_eq!(stream.0.state.lock().unwrap().sent, [b"out".to_vec()]);
}
