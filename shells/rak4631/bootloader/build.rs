// SPDX-License-Identifier: MIT OR Apache-2.0
//! Emit `memory.x` for the nRF52840 bootloader linker.
use std::env;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::exit;

fn main() {
    let Some(out) = env::var_os("OUT_DIR") else {
        exit(1);
    };
    let out = PathBuf::from(out);
    let Ok(mut file) = File::create(out.join("memory.x")) else {
        exit(1);
    };
    if file.write_all(include_bytes!("ld/boot.x")).is_err() {
        exit(1);
    }
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rustc-link-arg=-L{}", out.display());
    println!("cargo:rerun-if-changed=ld/boot.x");
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
}
