//! On macOS targets, compile the AppKit overlay with `swiftc` and embed it in
//! the binary, so every install method (cargo, brew, tarball) ships one file.
//! Rust on macOS already needs the Command Line Tools, which include swiftc.

use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=macos/overlay.swift");
    println!("cargo::rerun-if-env-changed=SWIFTC");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        Ok(other) => panic!("unsupported macOS architecture: {other}"),
        Err(e) => panic!("CARGO_CFG_TARGET_ARCH: {e}"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("yk-nudge-overlay");
    let swiftc = env::var_os("SWIFTC").unwrap_or_else(|| "swiftc".into());
    let status = Command::new(&swiftc)
        .args(["-O", "-target", &format!("{arch}-apple-macos11"), "-o"])
        .arg(&out)
        .arg("macos/overlay.swift")
        .status()
        .unwrap_or_else(|e| {
            panic!("cannot run swiftc ({e}); install the Xcode Command Line Tools: xcode-select --install")
        });
    assert!(
        status.success(),
        "swiftc failed to build macos/overlay.swift"
    );
    println!("cargo::rustc-env=YK_NUDGE_OVERLAY_BIN={}", out.display());
}
