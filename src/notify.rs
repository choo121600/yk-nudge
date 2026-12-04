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

#[cfg(target_os = "macos")]
pub fn backend_description() -> String {
    match overlay_path() {
        Ok(p) if p.is_file() => format!("overlay {}", p.display()),
        Ok(p) => format!("overlay {} (MISSING)", p.display()),
        Err(e) => format!("overlay unavailable: {e}"),
    }
}

/// `YK_NUDGE_OVERLAY`, else `yk-nudge-overlay` next to the real binary.
#[cfg(target_os = "macos")]
fn overlay_path() -> io::Result<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("YK_NUDGE_OVERLAY") {
        return Ok(p.into());
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    Ok(exe.with_file_name("yk-nudge-overlay"))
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
        .args(["--app-name=yk-nudge", "--urgency=critical", "--expire-time=15000"])
        .args(["--hint=int:transient:1", "--icon=dialog-password"])
        .arg("Touch your security key")
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

#[cfg(target_os = "linux")]
pub fn backend_description() -> String {
    "notify-send (libnotify)".into()
}
