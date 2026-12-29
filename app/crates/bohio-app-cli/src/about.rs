//! Which build this is, and the licences of what it is made of. Nothing here names the computer.

use std::env::consts::{ARCH, OS};

use guatiao::{Alloc, FromValue};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

use crate::{Failure, World};

/// The app's `assets/notices.json` as it was when this was built; empty when it was not there.
const NOTICES: &str = include_str!(concat!(env!("OUT_DIR"), "/notices.json"));

/// One licence text and the packages it is of.
#[derive(FromValue)]
struct Notice {
    packages: Vec<String>,
    text: String,
}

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
        let notices =
            json::from_str(NOTICES, Alloc::rust(), Presentation::new()).map_err(Failure::failed)?;
        for notice in Vec::<Notice>::from_value(&notices).map_err(Failure::failed)? {
            let packages = notice.packages.join(", ");
            writeln!(
                world.out,
                "{packages}\n\n{}\n\n{}\n",
                notice.text,
                "-".repeat(72)
            )?;
        }
    }
    Ok(0)
}
