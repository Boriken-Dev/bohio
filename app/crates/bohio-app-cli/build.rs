//! Puts the app's licence notices in the program, when the app's file is there.

use std::path::Path;
use std::{env, fs};

fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("cargo names the package");
    let assets = Path::new(&manifest).join("../../ui/assets");
    let out = env::var("OUT_DIR").expect("cargo names a folder");
    let notices = fs::read(assets.join("native_notices.txt")).unwrap_or_default();
    fs::write(Path::new(&out).join("native_notices.txt"), notices)
        .expect("the folder takes a file");
    let target = env::var("TARGET").expect("cargo names the target");
    println!("cargo::rustc-env=BOHIO_APP_TARGET={target}");
    // A folder that is watched is seen when the file appears in it.
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={}", assets.display());
}
