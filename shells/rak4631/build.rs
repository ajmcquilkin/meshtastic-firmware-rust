// SPDX-License-Identifier: MIT OR Apache-2.0
//! Emit `memory.x` for the nRF52840 linker.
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
    if file.write_all(include_bytes!("ld/app.x")).is_err() {
        exit(1);
    }
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rustc-link-arg=-L{}", out.display());
    println!("cargo:rerun-if-changed=ld/app.x");
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");

    println!("cargo:rerun-if-env-changed=OTA_VERIFY_PUBKEY");
    let pubkey_path = env::var_os("OTA_VERIFY_PUBKEY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("keys/dev.pub"));
    println!("cargo:rerun-if-changed={}", pubkey_path.display());
    let Ok(bytes) = std::fs::read(&pubkey_path) else {
        eprintln!("OTA verify pubkey missing: {}", pubkey_path.display());
        exit(1);
    };
    if bytes.len() != 32 {
        eprintln!(
            "OTA verify pubkey must be 32 bytes, got {} from {}",
            bytes.len(),
            pubkey_path.display()
        );
        exit(1);
    }
    let Ok(mut pubfile) = File::create(out.join("ota.pub")) else {
        exit(1);
    };
    if pubfile.write_all(&bytes).is_err() {
        exit(1);
    }
}
