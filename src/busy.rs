//! Remembers an interrupted request. Killing the helper does not cancel the
//! request on the key, which refuses new ones until it gives up by itself, and
//! only the channel that made the request could cancel it.

use std::{
    env, fs, io,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How long a key holds an untouched request (about 29 s on a YubiKey).
const KEY_TIMEOUT: Duration = Duration::from_secs(30);

fn path() -> io::Result<PathBuf> {
    let set = |name| {
        env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let home_cache = if cfg!(target_os = "macos") {
        "Library/Caches"
    } else {
        ".cache"
    };
    set("XDG_CACHE_HOME")
        .or_else(|| set("HOME").map(|h| h.join(home_cache)))
        .map(|d| d.join("yk-nudge/busy-until"))
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Records that a request which ran for `elapsed` was interrupted.
pub fn record(elapsed: Duration) -> io::Result<()> {
    let path = path()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let until = now() + KEY_TIMEOUT.saturating_sub(elapsed);
    fs::write(path, until.as_millis().to_string())
}

/// How long the key probably stays busy, or `None` if it should be free.
pub fn remaining() -> Option<Duration> {
    let until = fs::read_to_string(path().ok()?).ok()?.parse().ok()?;
    left(Duration::from_millis(until), now())
}

/// Ignores times too far ahead, which a changed clock can leave behind.
fn left(until: Duration, now: Duration) -> Option<Duration> {
    until
        .checked_sub(now)
        .filter(|d| !d.is_zero() && *d <= KEY_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_recent_request_keeps_the_key_busy() {
        let s = Duration::from_secs;
        assert_eq!(left(s(110), s(100)), Some(s(10)));
        assert_eq!(left(s(100), s(100)), None);
        assert_eq!(left(s(90), s(100)), None);
        assert_eq!(left(s(1000), s(100)), None);
    }
}
