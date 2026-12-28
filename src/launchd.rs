//! Sets `SSH_SK_HELPER` for apps started outside a shell (Dock, Spotlight)
//! with a LaunchAgent that runs `launchctl setenv` at login.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

const LABEL: &str = "io.github.choo121600.yk-nudge";
const LAUNCHCTL: &str = "/bin/launchctl";
const VARIABLE: &str = "SSH_SK_HELPER";

fn plist_path(home: &Path) -> PathBuf {
    home.join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

fn plist(helper: &Path) -> String {
    let helper = helper
        .to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{LAUNCHCTL}</string>
		<string>setenv</string>
		<string>{VARIABLE}</string>
		<string>{helper}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
"#
    )
}

/// The value apps started by launchd get now, if any.
pub fn current() -> Option<PathBuf> {
    let out = Command::new(LAUNCHCTL)
        .args(["getenv", VARIABLE])
        .output()
        .ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!value.is_empty()).then(|| value.into())
}

/// Returns what was done, one message per step.
pub fn install(home: &Path, helper: &Path) -> io::Result<Vec<String>> {
    if let Some(other) = current().filter(|p| !is_ours(p)) {
        return Ok(vec![format!(
            "GUI apps already use SSH_SK_HELPER={}; left unchanged",
            other.display()
        )]);
    }
    let path = plist_path(home);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&path, plist(helper))?;
    let wrote = format!("wrote {}", path.display());

    // The agent covers later logins; this covers the current one.
    let set = Command::new(LAUNCHCTL)
        .arg("setenv")
        .arg(VARIABLE)
        .arg(helper)
        .status();
    let next = if set.is_ok_and(|s| s.success()) {
        "restart open GUI apps (IDEs, git clients) to pick it up"
    } else {
        "log out and in again for GUI apps to pick it up"
    };
    Ok(vec![wrote, next.into()])
}

/// Returns what was done, one message per step.
pub fn uninstall(home: &Path) -> io::Result<Vec<String>> {
    let path = plist_path(home);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    }
    if current().is_some_and(|p| is_ours(&p)) {
        let unset = Command::new(LAUNCHCTL)
            .args(["unsetenv", VARIABLE])
            .status()?;
        if !unset.success() {
            return Err(io::Error::other("launchctl unsetenv SSH_SK_HELPER failed"));
        }
    }
    Ok(vec![format!("removed {}", path.display())])
}

pub fn is_ours(helper: &Path) -> bool {
    helper
        .file_name()
        .is_some_and(|n| n == crate::setup::HELPER_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_escapes_the_helper_path() {
        let text = plist(Path::new("/a&b/<c>"));
        assert!(text.contains("<string>/a&amp;b/&lt;c&gt;</string>"));
    }
}
