//! Platform notifiers. The returned notice is closed when the touch wait ends.
//! Notifier stdio is always detached so it never holds the ssh <-> helper pipe.

use std::io;
#[cfg(target_os = "macos")]
use std::process::{Child, Command, Stdio};

use crate::ancestry::Prompt;

/// Title of the notice for ordinary requests.
pub const TOUCH: &str = "Touch your security key";

/// A notice on screen.
#[cfg(target_os = "macos")]
pub struct Notice(Child);

#[cfg(target_os = "macos")]
impl Notice {
    pub fn close(mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "macos")]
pub fn show(title: &str, prompt: &Prompt) -> io::Result<Notice> {
    Command::new(overlay_path()?)
        .arg(&prompt.headline)
        .arg(prompt.detail.as_deref().unwrap_or(""))
        .arg(title)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Notice)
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

/// A notification on screen, and the connection that can close it.
#[cfg(target_os = "linux")]
pub struct Notice {
    bus: zbus::blocking::Connection,
    id: u32,
}

#[cfg(target_os = "linux")]
impl Notice {
    pub fn close(self) {
        // Fails if the user already dismissed it.
        let _ = call(&self.bus, "CloseNotification", &(self.id,));
    }
}

#[cfg(target_os = "linux")]
fn call<B>(bus: &zbus::blocking::Connection, method: &str, body: &B) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    const NAME: &str = "org.freedesktop.Notifications";
    bus.call_method(
        Some(NAME),
        "/org/freedesktop/Notifications",
        Some(NAME),
        method,
        body,
    )
}

#[cfg(target_os = "linux")]
fn notify(title: &str, text: &str, urgency: u8, expire_ms: i32) -> zbus::Result<Notice> {
    use std::{collections::HashMap, time::Duration};
    use zbus::zvariant::Value;

    // The wrapper waits for these calls, so a stuck desktop must not hold up
    // signing for long.
    let bus = zbus::blocking::connection::Builder::session()?
        .method_timeout(Duration::from_secs(1))
        .build()?;
    let hints = HashMap::from([
        ("urgency", Value::from(urgency)),
        ("transient", Value::from(true)),
    ]);
    let actions: &[&str] = &[];
    let body = (
        "yk-nudge",
        0u32,
        "dialog-password",
        title,
        text,
        actions,
        hints,
        expire_ms,
    );
    let id = call(&bus, "Notify", &body)?.body().deserialize()?;
    Ok(Notice { bus, id })
}

/// Desktop notification. It expires after the key's own timeout in case the
/// wrapper is killed before it can close it.
#[cfg(target_os = "linux")]
pub fn show(title: &str, prompt: &Prompt) -> io::Result<Notice> {
    let mut body = prompt.headline.clone();
    if let Some(d) = &prompt.detail {
        body.push('\n');
        body.push_str(d);
    }
    notify(title, &body, 2, 30_000).map_err(io::Error::other)
}

/// Shows a message that closes by itself and outlives this process.
#[cfg(target_os = "linux")]
pub fn announce(title: &str, text: &str) -> io::Result<()> {
    notify(title, text, 1, 5_000)
        .map(drop)
        .map_err(io::Error::other)
}

#[cfg(target_os = "linux")]
pub fn backend_description() -> String {
    "desktop notifications (D-Bus)".into()
}
