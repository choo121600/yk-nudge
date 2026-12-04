//! Works out which user command caused the security key request by walking
//! up from the ssh / ssh-keygen process that spawned the helper.

use std::{path::PathBuf, process::Command};

const MAX_DEPTH: usize = 8;
const SSH_TOOLS: &[&str] = &["ssh", "ssh-keygen", "ssh-add"];
const SHELLS: &[&str] = &["sh", "dash", "bash", "zsh", "fish", "ksh"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// What the user ran, e.g. `git push origin main`.
    pub headline: String,
    /// The ssh-level command when it differs from the headline.
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Proc {
    pub name: String,
    pub command: String,
}

pub fn describe(client_pid: u32) -> Prompt {
    let mut chain = Vec::new();
    let mut pid = client_pid;
    while pid > 1 && chain.len() < MAX_DEPTH {
        let Some((ppid, proc_)) = inspect(pid) else {
            break;
        };
        chain.push(proc_);
        pid = ppid;
    }
    pick(&chain)
}

/// `chain[0]` is the ssh tool; later entries are its ancestors.
fn pick(chain: &[Proc]) -> Prompt {
    let Some(client) = chain.first() else {
        return Prompt {
            headline: "ssh".into(),
            detail: None,
        };
    };
    for p in &chain[1..] {
        if SSH_TOOLS.contains(&p.name.as_str()) {
            continue;
        }
        if SHELLS.contains(&p.name.as_str()) {
            if p.command.split_whitespace().any(|a| a == "-c") {
                continue;
            }
            break; // interactive shell: the ssh tool itself is what the user typed
        }
        return Prompt {
            headline: p.command.clone(),
            detail: Some(client.command.clone()),
        };
    }
    Prompt {
        headline: client.command.clone(),
        detail: None,
    }
}

fn inspect(pid: u32) -> Option<(u32, Proc)> {
    let pid_s = pid.to_string();
    let ps = |field: &str| -> Option<String> {
        let out = Command::new("ps")
            .args(["-o", field, "-p", &pid_s])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let ppid = ps("ppid=")?.parse().ok()?;
    let comm = ps("comm=")?;
    let command = ps("command=")?;
    let name = comm
        .rsplit('/')
        .next()
        .unwrap_or(&comm)
        .trim_start_matches('-')
        .to_string();
    Some((ppid, Proc { name, command }))
}

#[cfg(target_os = "macos")]
pub fn executable_of(pid: u32) -> Option<PathBuf> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let mut buf = vec![0u8; 4096];
    let n = unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    buf.truncate(n as usize);
    Some(PathBuf::from(OsString::from_vec(buf)))
}

#[cfg(target_os = "linux")]
pub fn executable_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, command: &str) -> Proc {
        Proc {
            name: name.into(),
            command: command.into(),
        }
    }

    #[test]
    fn git_push_is_headline_and_ssh_is_detail() {
        let chain = [
            p("ssh", "ssh git@github.com git-receive-pack 'a/b.git'"),
            p("git", "git push origin main"),
            p("zsh", "-zsh"),
        ];
        assert_eq!(
            pick(&chain),
            Prompt {
                headline: "git push origin main".into(),
                detail: Some("ssh git@github.com git-receive-pack 'a/b.git'".into()),
            }
        );
    }

    #[test]
    fn ssh_typed_in_interactive_shell_is_the_headline() {
        let chain = [
            p("ssh", "ssh crow"),
            p("zsh", "-zsh"),
            p("login", "login -pf me"),
        ];
        assert_eq!(
            pick(&chain),
            Prompt {
                headline: "ssh crow".into(),
                detail: None
            }
        );
    }

    #[test]
    fn shell_dash_c_wrappers_are_skipped() {
        let chain = [
            p("ssh-keygen", "ssh-keygen -Y sign -n git -f k"),
            p("sh", "sh -c ssh-keygen -Y sign"),
            p("git", "git commit -m wip"),
        ];
        assert_eq!(pick(&chain).headline, "git commit -m wip");
    }

    #[test]
    fn empty_chain_has_generic_headline() {
        assert_eq!(pick(&[]).headline, "ssh");
    }
}
