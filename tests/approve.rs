//! Runs `yk-nudge approve` with a fake key helper and a fake overlay. Valid
//! signatures are covered by the unit tests; these check that nothing else
//! approves.
#![cfg(target_os = "macos")]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

/// A public key whose private key nobody has.
const SK_KEY: &str = "sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29tAAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fAAAABHNzaDo= test\n";
const PLAIN_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f test\n";

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fresh directory with `keygen` as the `ssh-keygen` on PATH.
fn sandbox(name: &str, keygen: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("approve-{name}-{}", std::process::id()));
    fs::create_dir_all(dir.join("bin")).unwrap();
    fs::create_dir_all(dir.join("config/yk-nudge")).unwrap();
    script(&dir.join("bin/ssh-keygen"), keygen);
    script(&dir.join("helper"), "sleep \"${HELPER_SECS:-1}\"\nexit 7\n");
    script(
        &dir.join("overlay"),
        "printf '%s\\n' \"$@\" >\"$SHOWN\"\nexec sleep 30\n",
    );
    fs::write(dir.join("key.pub"), SK_KEY).unwrap();
    let key = dir.join("key.pub");
    fs::write(
        dir.join("config/yk-nudge/config.toml"),
        format!("approval_key = {key:?}\n"),
    )
    .unwrap();
    dir
}

fn approve(dir: &Path, command: &str) -> Output {
    let path = format!(
        "{}:{}",
        dir.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    Command::new(env!("CARGO_BIN_EXE_yk-nudge"))
        .args(["approve", command])
        .env("PATH", path)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("YK_NUDGE_REAL_HELPER", dir.join("helper"))
        .env("YK_NUDGE_OVERLAY", dir.join("overlay"))
        .env("SHOWN", dir.join("shown"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn assert_refused(out: &Output, reason: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(reason), "{stderr}");
}

#[test]
fn a_signature_that_does_not_verify_is_refused() {
    let dir = sandbox("forged", "cat >/dev/null\necho forged\n");
    assert_refused(&approve(&dir, "git push"), "invalid signature");
}

#[test]
fn the_notice_names_the_command_and_a_failed_request_is_refused() {
    let dir = sandbox("notice", "cat >/dev/null\n\"$SSH_SK_HELPER\"\n");
    assert_refused(&approve(&dir, "gh pr merge 1"), "the key did not sign");
    let shown = fs::read_to_string(dir.join("shown")).unwrap();
    let here = std::env::current_dir().unwrap();
    assert_eq!(
        shown,
        format!(
            "gh pr merge 1\nin {}\nTouch your security key to approve\n",
            here.display()
        )
    );
}

#[test]
fn a_mute_rule_does_not_hide_an_approval() {
    let dir = sandbox("mute", "cat >/dev/null\n\"$SSH_SK_HELPER\"\n");
    let config = dir.join("config/yk-nudge/config.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("mute = [\"gh\", \"sh\", \"ssh-keygen\"]\n{text}"),
    )
    .unwrap();
    assert_refused(&approve(&dir, "gh pr merge 1"), "the key did not sign");
    assert!(dir.join("shown").exists());
}

#[test]
fn an_approval_that_cannot_be_shown_is_refused_at_once() {
    let dir = sandbox("hidden", "cat >/dev/null\n\"$SSH_SK_HELPER\"\n");
    fs::remove_file(dir.join("overlay")).unwrap();
    script(&dir.join("helper"), "exec sleep 20\n");
    let started = std::time::Instant::now();
    assert_refused(&approve(&dir, "git push"), "cannot show the notice");
    assert!(started.elapsed().as_secs() < 10);
}

#[test]
fn missing_or_unsuitable_settings_are_refused() {
    let dir = sandbox("settings", "exit 0\n");
    let config = dir.join("config/yk-nudge/config.toml");
    assert_refused(&approve(&dir, " "), "no command");
    assert_refused(&approve(&dir, &"x".repeat(500)), "too long");
    fs::write(dir.join("key.pub"), PLAIN_KEY).unwrap();
    assert_refused(&approve(&dir, "git push"), "not a security key");
    fs::write(&config, "approval_key = [").unwrap();
    assert_refused(&approve(&dir, "git push"), "not approved");
    fs::write(&config, "").unwrap();
    assert_refused(&approve(&dir, "git push"), "set `approval_key`");
}
