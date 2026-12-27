//! Tests that need the crate's private seams: a cheap Argon2id cost, a fixed random sequence, and the file's layout.

use core::cell::Cell;
use core::sync::atomic::{AtomicU64, Ordering};
use std::path::{Path, PathBuf};

use crate::crypto::system_fill;
use crate::error::Error;
use crate::format::Cost;
use crate::sealed::{
    CEILING, DEFAULT_LOCK_TIMEOUT, Env, Locked, NewSlot, Sealed, create_with, open_with,
};

mod held;
mod known;
mod limits;
mod slots;
mod tamper;
mod writers;

/// A cost Argon2id accepts that costs nearly nothing, for tests only.
const CHEAP: Cost = Cost {
    memory_kib: 32,
    iterations: 1,
    lanes: 1,
};

/// The system's random source at a cheap cost.
fn fast() -> Env {
    Env {
        floor: CHEAP,
        ceiling: CEILING,
        cost: CHEAP,
        fill: system_fill,
        lock_timeout: DEFAULT_LOCK_TIMEOUT,
    }
}

thread_local! {
    static STREAM: Cell<u64> = const { Cell::new(0) };
}

/// SplitMix64 over a per-thread counter: the same bytes every run once [`restart`] is called.
fn fixed_fill(out: &mut [u8]) -> Result<(), Error> {
    for chunk in out.chunks_mut(8) {
        let state = STREAM.with(|stream| {
            let next = stream.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
            stream.set(next);
            next
        });
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
    }
    Ok(())
}

fn restart() {
    STREAM.with(|stream| stream.set(0));
}

/// The fixed random sequence at a cheap cost.
fn fixed() -> Env {
    Env {
        fill: fixed_fill,
        ..fast()
    }
}

/// A directory of a test's own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "guacara-sealed-{}-{}-{name}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PASSWORD: &[u8] = b"correct horse battery staple";
const KEY: [u8; 32] = [0x42; 32];

/// A cheap file with a password slot and a key slot, holding `payload`.
fn two_slots(path: &Path, payload: &[u8]) -> Sealed {
    let mut sealed =
        create_with(path, NewSlot::password("passphrase", PASSWORD), fast()).expect("made");
    sealed.add_key("recovery", &KEY).expect("a key slot");
    sealed.write(payload).expect("written");
    sealed
}

fn open_cheap(path: &Path) -> Result<Locked, Error> {
    open_with(path, fast())
}

/// The payload's bytes on disk: everything from the end of the header.
fn payload_bytes(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path).expect("read");
    let header_len = u32::from_le_bytes(bytes[28..32].try_into().expect("four bytes"));
    bytes[usize::try_from(header_len).expect("fits")..].to_vec()
}
