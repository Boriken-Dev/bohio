//! Which build this is, and the licences of what it is made of. Nothing here names the computer.

use std::env::consts::{ARCH, OS};

use crate::{Failure, World};

/// The app's `assets/native_notices.txt` as it was when this was built; empty when it was not there.
const NOTICES: &str = include_str!(concat!(env!("OUT_DIR"), "/native_notices.txt"));

pub(crate) fn about(world: &mut World<'_>) -> Result<u8, Failure> {
    let build = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    writeln!(world.out, "bohio-app-cli {}", env!("CARGO_PKG_VERSION"))?;
    writeln!(world.out, "system:    {OS}")?;
    writeln!(world.out, "processor: {ARCH}")?;
    writeln!(
        world.out,
        "build:     {build}, {}",
        env!("BOHIO_APP_TARGET")
    )?;
    Ok(0)
}

pub(crate) fn licences(world: &mut World<'_>) -> Result<u8, Failure> {
    if NOTICES.is_empty() {
        writeln!(world.err, "this build was made without the licence notices")?;
    } else {
        write!(world.out, "{NOTICES}")?;
    }
    Ok(0)
}
