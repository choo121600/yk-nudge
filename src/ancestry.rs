//! Works out which user command caused the security key request by walking
//! up from the ssh / ssh-keygen process that spawned the helper.

use std::{ops::Range, path::PathBuf, process::Command};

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

/// A security key request, as mute rules see it.
#[derive(Debug)]
pub struct Request {
    pub prompt: Prompt,
    /// The commands behind it: `git pull` also runs `git fetch`.
    pub commands: Vec<String>,
    /// Where the ssh tool runs; git starts it at the top of the work tree.
    pub folder: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Proc {
    pub name: String,
    pub command: String,
}

pub fn describe(client_pid: u32) -> Request {
    let mut chain = Vec::new();
    let mut pid = client_pid;
    while pid > 1 && chain.len() < MAX_DEPTH {
        let Some((ppid, proc_)) = inspect(pid) else {
            break;
        };
        chain.push(proc_);
        pid = ppid;
    }
    Request {
        prompt: pick(&chain),
        commands: chain[requesters(&chain)]
            .iter()
            .map(|p| p.command.clone())
            .collect(),
        folder: folder_of(client_pid),
    }
}

/// `chain[0]` is the ssh tool; later entries are its ancestors.
fn pick(chain: &[Proc]) -> Prompt {
    let range = requesters(chain);
    let detail = (range.start > 0).then(|| chain[0].command.clone());
    Prompt {
        headline: chain[range]
            .last()
            .map_or_else(|| "ssh".into(), |p| p.command.clone()),
        detail,
    }
}

/// The part of `chain` that asked for the key, outermost command last.
fn requesters(chain: &[Proc]) -> Range<usize> {
    for (i, p) in chain.iter().enumerate().skip(1) {
        if SSH_TOOLS.contains(&p.name.as_str()) {
            continue;
        }
        if SHELLS.contains(&p.name.as_str()) {
            if p.command.split_whitespace().any(|a| a == "-c") {
                continue;
            }
            break; // interactive shell: the ssh tool itself is what the user typed
        }
        // git runs parts of a command as further git processes.
        let nested = chain[i..].iter().take_while(|p| p.name == "git").count();
        return i..i + nested.max(1);
    }
    0..chain.len().min(1)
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
    let command = without_directory(&comm, &command);
    Some((ppid, Proc { name, command }))
}

/// `command` with its program named without the directory. `comm` is the
/// program's path on macOS, where it may contain spaces, and its bare name on
/// Linux.
fn without_directory(comm: &str, command: &str) -> String {
    let program = if command
        .strip_prefix(comm)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    {
        comm
    } else {
        command.split(' ').next().unwrap_or(command)
    };
    let directory = program.rfind('/').map_or(0, |i| i + 1);
    command[directory..].to_owned()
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

#[cfg(target_os = "macos")]
fn folder_of(pid: u32) -> Option<PathBuf> {
    use std::{
        ffi::{CStr, OsStr},
        mem,
        os::unix::ffi::OsStrExt,
    };
    let size = mem::size_of::<libc::proc_vnodepathinfo>() as i32;
    // SAFETY: the struct is plain data, and the kernel writes at most `size`
    // bytes with a NUL-terminated path.
    unsafe {
        let mut info: libc::proc_vnodepathinfo = mem::zeroed();
        let n = libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        );
        if n != size {
            return None;
        }
        let path = CStr::from_ptr((&raw const info.pvi_cdir.vip_path).cast());
        (!path.is_empty()).then(|| OsStr::from_bytes(path.to_bytes()).into())
    }
}

#[cfg(target_os = "linux")]
fn folder_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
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
    fn nested_git_is_named_by_the_command_the_user_ran() {
        let chain = [
            p("ssh", "ssh git@github.com git-upload-pack 'a/b.git'"),
            p("git", "git fetch --update-head-ok"),
            p("git", "git pull origin main"),
            p("zsh", "-zsh"),
        ];
        assert_eq!(pick(&chain).headline, "git pull origin main");
        assert_eq!(requesters(&chain), 1..3);
    }

    #[test]
    fn programs_are_named_without_their_directory() {
        for (comm, command, expected) in [
            ("/usr/bin/git", "/usr/bin/git add /a/b", "git add /a/b"),
            ("/My Apps/git", "/My Apps/git push", "git push"),
            ("git", "/usr/bin/git push", "git push"),
            ("git", "git push /a/b", "git push /a/b"),
            ("-zsh", "-zsh", "-zsh"),
        ] {
            assert_eq!(without_directory(comm, command), expected);
        }
    }

    #[test]
    fn folder_of_this_process() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(folder_of(std::process::id()), Some(here));
    }

    #[test]
    fn empty_chain_has_generic_headline() {
        assert_eq!(pick(&[]).headline, "ssh");
    }
}
