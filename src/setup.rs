//! `yk-nudge setup`: point `SSH_SK_HELPER` at yk-nudge from the user's shell
//! startup file, inside a marked block that `setup --undo` removes again.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

pub const HELPER_NAME: &str = "yk-nudge-sk-helper";
const BEGIN: &str = "# >>> yk-nudge >>>";
const END: &str = "# <<< yk-nudge <<<";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
}

impl Shell {
    fn from_path(shell: &str) -> Option<Self> {
        match Path::new(shell).file_name()?.to_str()? {
            "zsh" => Some(Self::Zsh),
            "bash" => Some(Self::Bash),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::from_path(name)
    }

    /// The startup file every interactive shell of this kind reads.
    pub fn rc_file(self, home: &Path) -> PathBuf {
        match self {
            Self::Zsh => env::var_os("ZDOTDIR")
                .filter(|d| !d.is_empty())
                .map_or_else(|| home.to_path_buf(), PathBuf::from)
                .join(".zshrc"),
            // macOS terminals start login shells, which read only the first of
            // these that exists; creating an earlier one would hide the others.
            Self::Bash if cfg!(target_os = "macos") => [".bash_profile", ".bash_login", ".profile"]
                .iter()
                .map(|f| home.join(f))
                .find(|p| p.exists())
                .unwrap_or_else(|| home.join(".bash_profile")),
            Self::Bash => home.join(".bashrc"),
            Self::Fish => home.join(".config/fish/conf.d/yk-nudge.fish"),
        }
    }

    fn export_line(self, helper: &Path) -> String {
        let quoted = shell_quote(&helper.to_string_lossy());
        match self {
            Self::Fish => format!("set -gx SSH_SK_HELPER {quoted}"),
            _ => format!("export SSH_SK_HELPER={quoted}"),
        }
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+@%:,".contains(&b))
    {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Insert or replace the marked block. Returns `None` if nothing changes.
pub fn with_block(content: &str, line: &str) -> Option<String> {
    let block = format!("{BEGIN}\n{line}\n{END}\n");
    let updated = match find_block(content) {
        Some((start, end)) => format!("{}{block}{}", &content[..start], &content[end..]),
        None if content.is_empty() => block,
        None if content.ends_with('\n') => format!("{content}\n{block}"),
        None => format!("{content}\n\n{block}"),
    };
    (updated != content).then_some(updated)
}

/// Remove the marked block and the blank line before it. Returns `None` if absent.
pub fn without_block(content: &str) -> Option<String> {
    let (start, end) = find_block(content)?;
    let head = &content[..start];
    let head = head
        .strip_suffix("\n\n")
        .map_or(head, |h| &head[..h.len() + 1]);
    Some(format!("{head}{}", &content[end..]))
}

/// Byte range of the block, including the END line's newline.
fn find_block(content: &str) -> Option<(usize, usize)> {
    let start = line_start(content, BEGIN)?;
    let end_line = start + line_start(&content[start..], END)?;
    let end = content[end_line..]
        .find('\n')
        .map_or(content.len(), |i| end_line + i + 1);
    Some((start, end))
}

fn line_start(content: &str, line: &str) -> Option<usize> {
    let mut pos = 0;
    for l in content.split_inclusive('\n') {
        if l.trim_end() == line {
            return Some(pos);
        }
        pos += l.len();
    }
    None
}

/// Lines (1-based) that set SSH_SK_HELPER outside the yk-nudge block.
pub fn foreign_settings(content: &str) -> Vec<usize> {
    let block = find_block(content);
    let mut pos = 0;
    let mut found = Vec::new();
    for (i, l) in content.split_inclusive('\n').enumerate() {
        let inside = block.is_some_and(|(s, e)| pos >= s && pos < e);
        let t = l.trim_start();
        if !inside && !t.starts_with('#') && t.contains("SSH_SK_HELPER") {
            found.push(i + 1);
        }
        pos += l.len();
    }
    found
}

/// Install directories searched after PATH, which GUI apps get without the
/// user's shell additions.
const BIN_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/home/linuxbrew/.linuxbrew/bin",
];
const HOME_BIN_DIRS: &[&str] = &[".local/bin", ".cargo/bin"];

/// The helper path to put in SSH_SK_HELPER: the first `yk-nudge-sk-helper`
/// on PATH or in a usual install directory (stable across Homebrew upgrades),
/// else a symlink next to the `yk-nudge` binary, created if missing.
fn helper_path(messages: &mut Vec<String>) -> io::Result<PathBuf> {
    let home = home()?;
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = env::split_paths(&path)
        .chain(BIN_DIRS.iter().map(PathBuf::from))
        .chain(HOME_BIN_DIRS.iter().map(|d| home.join(d)))
        .collect();
    if let Some(p) = dirs
        .iter()
        .map(|d| d.join(HELPER_NAME))
        .find(|p| p.is_file())
    {
        return Ok(p);
    }
    // The settings app also gets here, and must not link the helper to itself.
    let exe = Some(env::current_exe()?)
        .filter(|p| p.file_name().is_some_and(|n| n == "yk-nudge"))
        .or_else(|| {
            dirs.iter()
                .map(|d| d.join("yk-nudge"))
                .find(|p| p.is_file())
        })
        .ok_or_else(|| io::Error::other("the yk-nudge command is not installed"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("cannot locate the yk-nudge binary"))?;
    let link = dir.join(HELPER_NAME);
    if !link.exists() {
        let target = exe.file_name().expect("executable has a file name");
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, &link)?;
        messages.push(format!(
            "created {} -> {}",
            link.display(),
            target.to_string_lossy()
        ));
    }
    Ok(link)
}

fn home() -> io::Result<PathBuf> {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

pub fn detect_shell(arg: Option<&str>) -> io::Result<Shell> {
    match arg {
        Some(name) => Shell::parse(name).ok_or_else(|| {
            io::Error::other(format!(
                "unsupported shell {name:?}; use zsh, bash, or fish"
            ))
        }),
        None => {
            let sh = env::var("SHELL").unwrap_or_default();
            Shell::from_path(&sh).ok_or_else(|| {
                io::Error::other(format!(
                    "cannot tell your shell from SHELL={sh:?}; pass --shell zsh|bash|fish"
                ))
            })
        }
    }
}

/// Returns what was done, one message per step.
pub fn install(shell: Shell) -> io::Result<Vec<String>> {
    let mut messages = Vec::new();
    let helper = helper_path(&mut messages)?;
    let rc = shell.rc_file(&home()?);
    let content = match fs::read_to_string(&rc) {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let foreign = foreign_settings(&content);
    if !foreign.is_empty() {
        let lines: Vec<String> = foreign.iter().map(usize::to_string).collect();
        return Err(io::Error::other(format!(
            "{} already sets SSH_SK_HELPER (line {}); remove that line and run setup again",
            rc.display(),
            lines.join(", ")
        )));
    }
    match with_block(&content, &shell.export_line(&helper)) {
        None => messages.push(format!("{} is already set up", rc.display())),
        Some(updated) => {
            if let Some(dir) = rc.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(&rc, updated)?;
            messages.push(format!(
                "added SSH_SK_HELPER={} to {}",
                helper.display(),
                rc.display()
            ));
        }
    }
    #[cfg(target_os = "macos")]
    messages.extend(crate::launchd::install(&home()?, &helper)?);
    messages.push(format!(
        "open a new terminal, or run: source {}",
        rc.display()
    ));
    Ok(messages)
}

/// Returns what was done, one message per step.
pub fn uninstall(shell: Shell) -> io::Result<Vec<String>> {
    let mut messages = Vec::new();
    let rc = shell.rc_file(&home()?);
    let content = match fs::read_to_string(&rc) {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    match without_block(&content) {
        None => messages.push(format!("{} has no yk-nudge block", rc.display())),
        Some(updated) if shell == Shell::Fish && updated.trim().is_empty() => {
            fs::remove_file(&rc)?;
            messages.push(format!("removed {}", rc.display()));
        }
        Some(updated) => {
            fs::write(&rc, updated)?;
            messages.push(format!("removed the yk-nudge block from {}", rc.display()));
        }
    }
    #[cfg(target_os = "macos")]
    messages.extend(crate::launchd::uninstall(&home()?)?);
    let unset = match shell {
        Shell::Fish => "set -e SSH_SK_HELPER",
        _ => "unset SSH_SK_HELPER",
    };
    messages.push(format!("open a new terminal, or run: {unset}"));
    Ok(messages)
}

/// Whether `shell`'s startup file contains the yk-nudge block.
pub fn is_installed(shell: Shell) -> bool {
    home()
        .and_then(|h| fs::read_to_string(shell.rc_file(&h)))
        .is_ok_and(|c| find_block(&c).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "export SSH_SK_HELPER=/opt/homebrew/bin/yk-nudge-sk-helper";

    #[test]
    fn adds_block_after_existing_content() {
        let out = with_block("alias l=ls\n", LINE).unwrap();
        assert_eq!(out, format!("alias l=ls\n\n{BEGIN}\n{LINE}\n{END}\n"));
        let out = with_block("alias l=ls", LINE).unwrap();
        assert_eq!(out, format!("alias l=ls\n\n{BEGIN}\n{LINE}\n{END}\n"));
        assert_eq!(
            with_block("", LINE).unwrap(),
            format!("{BEGIN}\n{LINE}\n{END}\n")
        );
    }

    #[test]
    fn setup_is_idempotent_and_replaces_stale_block() {
        let once = with_block("a\n", LINE).unwrap();
        assert_eq!(with_block(&once, LINE), None);
        let twice = with_block(&once, "export SSH_SK_HELPER=/new").unwrap();
        assert_eq!(
            twice,
            format!("a\n\n{BEGIN}\nexport SSH_SK_HELPER=/new\n{END}\n")
        );
    }

    #[test]
    fn undo_restores_original() {
        for orig in ["", "a\n", "a\n\nb\n"] {
            let added = with_block(orig, LINE).unwrap();
            assert_eq!(without_block(&added).unwrap(), orig, "orig={orig:?}");
        }
        let middle = format!("a\n\n{BEGIN}\n{LINE}\n{END}\nb\n");
        assert_eq!(without_block(&middle).unwrap(), "a\nb\n");
        assert_eq!(without_block("a\n"), None);
    }

    #[test]
    fn detects_settings_outside_block() {
        let rc =
            format!("# SSH_SK_HELPER comment\n{BEGIN}\n{LINE}\n{END}\nexport SSH_SK_HELPER=/x\n");
        assert_eq!(foreign_settings(&rc), vec![5]);
        assert!(foreign_settings(&with_block("", LINE).unwrap()).is_empty());
    }

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_quote("/opt/homebrew/bin/x"), "/opt/homebrew/bin/x");
        assert_eq!(shell_quote("/Users/a b/x"), "'/Users/a b/x'");
        assert_eq!(shell_quote("/it's"), r"'/it'\''s'");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bash_uses_the_startup_file_that_is_already_read() {
        let home = env::temp_dir().join(format!("yk-nudge-bash-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        assert_eq!(Shell::Bash.rc_file(&home), home.join(".bash_profile"));
        fs::write(home.join(".profile"), "").unwrap();
        assert_eq!(Shell::Bash.rc_file(&home), home.join(".profile"));
        fs::write(home.join(".bash_profile"), "").unwrap();
        assert_eq!(Shell::Bash.rc_file(&home), home.join(".bash_profile"));
        fs::remove_file(home.join(".profile")).unwrap();
        fs::remove_file(home.join(".bash_profile")).unwrap();
        fs::remove_dir(&home).unwrap();
    }

    #[test]
    fn shell_names() {
        assert_eq!(Shell::from_path("/bin/zsh"), Some(Shell::Zsh));
        assert_eq!(
            Shell::from_path("/opt/homebrew/bin/fish"),
            Some(Shell::Fish)
        );
        assert_eq!(Shell::from_path("/bin/tcsh"), None);
        assert_eq!(
            Shell::Fish.export_line(Path::new("/p")),
            "set -gx SSH_SK_HELPER /p"
        );
    }
}
