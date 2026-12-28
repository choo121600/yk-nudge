//! `SSH_SK_HELPER` replacement: runs the real ssh-sk-helper unchanged and shows
//! the notifier while it is still running after a short delay (a touch wait).
//!
//! The helper talks to ssh over stdin/stdout, so this mode must never write to
//! stdout and must keep working even when the notifier fails.

use std::{
    env,
    os::unix::process::{ExitStatusExt, parent_id},
    path::{Path, PathBuf},
    process::{Command, ExitCode, ExitStatus},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    flag,
};

use crate::{ancestry, config::Config, notify};

const DEFAULT_DELAY_MS: u64 = 400;

/// Helper locations relative to an OpenSSH install prefix (Homebrew/macOS,
/// Fedora, Debian/Ubuntu).
const PREFIX_RELATIVE: &[&str] = &[
    "libexec/ssh-sk-helper",
    "libexec/openssh/ssh-sk-helper",
    "lib/openssh/ssh-sk-helper",
];

const FALLBACKS: &[&str] = &[
    "/opt/homebrew/opt/openssh/libexec/ssh-sk-helper",
    "/usr/local/opt/openssh/libexec/ssh-sk-helper",
    "/usr/libexec/ssh-sk-helper",
    "/usr/libexec/openssh/ssh-sk-helper",
    "/usr/lib/openssh/ssh-sk-helper",
];

pub fn run() -> ExitCode {
    let client = parent_id();
    let Some(real) = resolve_real_helper(Some(client)) else {
        eprintln!("yk-nudge: cannot find the real ssh-sk-helper; set YK_NUDGE_REAL_HELPER");
        return ExitCode::FAILURE;
    };

    // Registered before the spawn, so a signal never orphans the real helper.
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        if let Err(e) = flag::register(signal, Arc::clone(&stop)) {
            eprintln!("yk-nudge: cannot handle signal {signal}: {e}");
        }
    }

    let mut child = match Command::new(&real).args(env::args_os().skip(1)).spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("yk-nudge: cannot run {}: {e}", real.display());
            return ExitCode::FAILURE;
        }
    };

    let shown_at = Instant::now() + delay();
    // Looked up during the delay, so it does not hold the notice back.
    let mut lookup = Some(thread::spawn(move || prompt_for(client)));
    let mut notifier = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break child.wait().ok(),
        }
        // The stock helper keeps the key blinking after ssh is gone (Ctrl-C);
        // stop it as soon as the client disappears or the wrapper is told to.
        if parent_id() != client || stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            break child.wait().ok();
        }
        if Instant::now() >= shown_at {
            let done = lookup.take_if(|l| l.is_finished());
            if let Some(prompt) = done.and_then(|l| l.join().ok()).flatten() {
                match notify::show(&prompt) {
                    Ok(n) => notifier = Some(n),
                    Err(e) => eprintln!("yk-nudge: cannot show the notice: {e}"),
                }
            }
        }
        thread::sleep(Duration::from_millis(20));
    };

    if let Some(mut n) = notifier {
        let _ = n.kill();
        let _ = n.wait();
    }
    status.map_or(ExitCode::FAILURE, exit_code)
}

/// The notice to show for `client`, or `None` if the user muted its command.
/// Broken settings mute nothing.
fn prompt_for(client: u32) -> Option<ancestry::Prompt> {
    let request = ancestry::describe(client);
    let config = Config::load().unwrap_or_else(|e| {
        eprintln!("yk-nudge: ignoring settings: {e}");
        Config::default()
    });
    let muted = config.is_muted(&request.commands, request.folder.as_deref());
    (!muted).then_some(request.prompt)
}

fn delay() -> Duration {
    let ms = env::var("YK_NUDGE_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_DELAY_MS);
    Duration::from_millis(ms)
}

fn exit_code(status: ExitStatus) -> ExitCode {
    match (status.code(), status.signal()) {
        (Some(c), _) => ExitCode::from(c as u8),
        (None, Some(sig)) => ExitCode::from(128u8.wrapping_add(sig as u8)),
        _ => ExitCode::FAILURE,
    }
}

/// Picks the helper that belongs to the calling OpenSSH install. The
/// ssh <-> helper protocol is versioned, so a Homebrew `ssh` must get the
/// Homebrew helper and `/usr/bin/ssh` the system one.
pub fn resolve_real_helper(client: Option<u32>) -> Option<PathBuf> {
    let me = env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let usable = |p: &Path| {
        p.is_file()
            && p.canonicalize()
                .ok()
                .is_some_and(|c| Some(&c) != me.as_ref())
    };

    if let Some(p) = env::var_os("YK_NUDGE_REAL_HELPER").map(PathBuf::from) {
        return usable(&p).then_some(p);
    }

    let from_client = client
        .and_then(ancestry::executable_of)
        .and_then(|exe| exe.canonicalize().ok())
        .and_then(|exe| Some(exe.parent()?.parent()?.to_path_buf()))
        .into_iter()
        .flat_map(|prefix| PREFIX_RELATIVE.iter().map(move |rel| prefix.join(rel)));

    from_client
        .chain(FALLBACKS.iter().map(PathBuf::from))
        .find(|p| usable(p))
}
