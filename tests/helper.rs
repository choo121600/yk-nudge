//! Runs the wrapper against a fake ssh-sk-helper and a fake overlay.
#![cfg(target_os = "macos")]

use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_yk-nudge");

/// A fresh directory with the fakes in it.
fn sandbox(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    script(&dir.join("helper"), "sleep \"$HELPER_SECS\"\ncat\nexit 7\n");
    script(
        &dir.join("overlay"),
        "echo \"$1\" >>\"$SHOWN\"\nexec sleep 30\n",
    );
    dir
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn command(dir: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("YK_NUDGE_REAL_HELPER", dir.join("helper"))
        .env("YK_NUDGE_OVERLAY", dir.join("overlay"))
        .env("SHOWN", dir.join("shown"));
    c
}

/// Runs the wrapper as ssh would; returns its output and whether a notice showed.
fn sign(dir: &Path, helper_secs: &str) -> (Output, bool) {
    let shown = dir.join("shown");
    fs::write(&shown, "").unwrap();
    let request = dir.join("request");
    fs::write(&request, "request").unwrap();
    let out = command(dir)
        .arg0("yk-nudge-sk-helper")
        .env("HELPER_SECS", helper_secs)
        .env("YK_NUDGE_DELAY_MS", "300")
        .stdin(fs::File::open(request).unwrap())
        .output()
        .unwrap();
    let visible = !fs::read_to_string(shown).unwrap().is_empty();
    (out, visible)
}

fn assert_passthrough(out: &Output) {
    assert_eq!(out.status.code(), Some(7));
    assert_eq!(out.stdout, b"request");
}

#[test]
fn notice_shows_only_for_slow_requests() {
    let dir = sandbox("slow");
    let (out, visible) = sign(&dir, "3");
    assert_passthrough(&out);
    assert!(visible);

    let (out, visible) = sign(&dir, "0");
    assert_passthrough(&out);
    assert!(!visible);
}

#[test]
fn muted_command_signs_without_a_notice() {
    let dir = sandbox("mute");
    // The requesting command is whichever ancestor the wrapper names.
    let (_, visible) = sign(&dir, "3");
    assert!(visible);
    let headline = fs::read_to_string(dir.join("shown")).unwrap();
    let program = headline.split_whitespace().next().unwrap();
    let program = program.rsplit('/').next().unwrap();

    assert!(
        command(&dir)
            .args(["mute", program])
            .status()
            .unwrap()
            .success()
    );
    let (out, visible) = sign(&dir, "3");
    assert_passthrough(&out);
    assert!(!visible);

    assert!(
        command(&dir)
            .args(["unmute", program])
            .status()
            .unwrap()
            .success()
    );
    assert!(sign(&dir, "3").1);
}

#[test]
fn folder_rule_mutes_only_requests_from_that_folder() {
    let dir = sandbox("folder");
    assert!(sign(&dir, "3").1);
    let headline = fs::read_to_string(dir.join("shown")).unwrap();
    let program = headline.split_whitespace().next().unwrap();
    let program = program.rsplit('/').next().unwrap();
    let mute = |folder: &Path| {
        let mut c = command(&dir);
        c.args(["mute", "--in"]).arg(folder).arg(program);
        assert!(c.status().unwrap().success());
    };

    mute(&dir);
    assert!(sign(&dir, "3").1, "muted outside the folder");
    // The requesting process is this test, which runs in the package folder.
    mute(Path::new(env!("CARGO_MANIFEST_DIR")));
    let (out, visible) = sign(&dir, "3");
    assert_passthrough(&out);
    assert!(!visible);
}

#[test]
fn a_request_that_outlasts_the_key_is_explained() {
    let dir = sandbox("timeout");
    let run = |timeout_ms: &str| {
        fs::write(dir.join("shown"), "").unwrap();
        let status = command(&dir)
            .arg0("yk-nudge-sk-helper")
            .env("HELPER_SECS", "3")
            .env("YK_NUDGE_TOUCH_TIMEOUT_MS", timeout_ms)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(7));
        // The message is shown by a process that outlives the wrapper.
        thread::sleep(Duration::from_secs(1));
        fs::read_to_string(dir.join("shown")).unwrap()
    };
    assert!(run("2000").contains("run the command again"));
    assert!(!run("60000").contains("run the command again"));
}

#[test]
fn a_refusal_after_an_interrupted_request_is_explained() {
    let dir = sandbox("busy");
    let shown = dir.join("shown");
    let refused = || {
        let (out, _) = sign(&dir, "0");
        assert_passthrough(&out);
        // The message is shown by a process that outlives the wrapper.
        thread::sleep(Duration::from_secs(1));
        fs::read_to_string(&shown).unwrap()
    };
    assert_eq!(refused(), "");

    fs::write(&shown, "").unwrap();
    let mut wrapper = command(&dir)
        .arg0("yk-nudge-sk-helper")
        .env("HELPER_SECS", "30")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while fs::read_to_string(&shown).unwrap().is_empty() {
        assert!(Instant::now() < deadline, "no notice");
        thread::sleep(Duration::from_millis(20));
    }
    let pid = wrapper.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-INT", &pid])
            .status()
            .unwrap()
            .success()
    );
    wrapper.wait().unwrap();

    assert!(refused().contains("try again in"));
}

#[test]
fn terminating_the_wrapper_stops_the_real_helper() {
    let dir = sandbox("term");
    let pid_file = dir.join("pid");
    script(
        &dir.join("helper"),
        &format!("echo $$ >'{}'\nexec sleep 30\n", pid_file.display()),
    );
    let mut wrapper = command(&dir).arg0("yk-nudge-sk-helper").spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let helper = loop {
        let pid = fs::read_to_string(&pid_file).unwrap_or_default();
        if pid.ends_with('\n') {
            break pid.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "the helper did not start");
        thread::sleep(Duration::from_millis(20));
    };
    let kill = |args: &[&str]| Command::new("kill").args(args).status().unwrap().success();
    assert!(kill(&["-0", &helper]));
    assert!(kill(&["-TERM", &wrapper.id().to_string()]));
    wrapper.wait().unwrap();
    assert!(!kill(&["-0", &helper]), "the real helper is still running");
}

#[test]
fn broken_settings_do_not_break_signing_or_hide_the_notice() {
    let dir = sandbox("broken");
    let config = dir.join("config/yk-nudge");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.toml"), "mute = [").unwrap();
    let (out, visible) = sign(&dir, "3");
    assert_passthrough(&out);
    assert!(visible);
    assert!(String::from_utf8_lossy(&out.stderr).contains("ignoring settings"));
}
