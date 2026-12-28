//! Platform notifiers. The returned child is killed when the touch wait ends.
//! Notifier stdio is always detached so it never holds the ssh <-> helper pipe.

use std::{
    io,
    process::{Child, Command, Stdio},
};

use crate::ancestry::Prompt;

#[cfg(target_os = "macos")]
pub fn show(prompt: &Prompt) -> io::Result<Child> {
    Command::new(overlay_path()?)
        .arg(&prompt.headline)
        .arg(prompt.detail.as_deref().unwrap_or(""))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Shows a message that closes by itself and outlives this process.
#[cfg(target_os = "macos")]
pub fn announce(title: &str, text: &str) -> io::Result<()> {
    Command::new(overlay_path()?)
        .args([text, "", title, "5"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(target_os = "macos")]
pub fn backend_description() -> String {
    match overlay_path() {
        Ok(p) if p.is_file() => format!("overlay {}", p.display()),
        Ok(p) => format!("overlay {} (MISSING)", p.display()),
        Err(e) => format!("overlay unavailable: {e}"),
    }
}

/// The overlay app, compiled by build.rs and embedded in this binary.
#[cfg(target_os = "macos")]
const OVERLAY: &[u8] = include_bytes!(env!("YK_NUDGE_OVERLAY_BIN"));

/// `YK_NUDGE_OVERLAY`, else the embedded overlay extracted to the user cache.
#[cfg(target_os = "macos")]
fn overlay_path() -> io::Result<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("YK_NUDGE_OVERLAY") {
        return Ok(p.into());
    }
    extract_overlay()
}

/// Write the embedded overlay to `~/Library/Caches/yk-nudge/` once per build.
/// The file name carries a content hash, and an existing file is reused only
/// if its bytes match, so a stale or tampered copy is replaced.
#[cfg(target_os = "macos")]
fn extract_overlay() -> io::Result<std::path::PathBuf> {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
        path::PathBuf,
    };

    let home = std::env::var_os("HOME")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    let dir = PathBuf::from(home).join("Library/Caches/yk-nudge");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;

    let path = dir.join(format!("yk-nudge-overlay-{:016x}", fnv1a(OVERLAY)));
    if fs::read(&path).is_ok_and(|b| b == OVERLAY) {
        return Ok(path);
    }
    let tmp = dir.join(format!(".overlay-{}.tmp", std::process::id()));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o755)
        .open(&tmp)?;
    io::Write::write_all(&mut f, OVERLAY)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, &path)?;
    Ok(path)
}

#[cfg(target_os = "macos")]
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Desktop notification via libnotify. It cannot be withdrawn when the touch
/// completes, so it is transient and expires on its own.
#[cfg(target_os = "linux")]
pub fn show(prompt: &Prompt) -> io::Result<Child> {
    let mut body = prompt.headline.clone();
    if let Some(d) = &prompt.detail {
        body.push('\n');
        body.push_str(d);
    }
    Command::new("notify-send")
        .args([
            "--app-name=yk-nudge",
            "--urgency=critical",
            "--expire-time=15000",
        ])
        .args(["--hint=int:transient:1", "--icon=dialog-password"])
        .arg("Touch your security key")
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Shows a message that closes by itself and outlives this process.
#[cfg(target_os = "linux")]
pub fn announce(title: &str, text: &str) -> io::Result<()> {
    Command::new("notify-send")
        .args(["--app-name=yk-nudge", "--expire-time=5000"])
        .args(["--hint=int:transient:1", "--icon=dialog-password"])
        .args([title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(target_os = "linux")]
pub fn backend_description() -> String {
    "notify-send (libnotify)".into()
}
