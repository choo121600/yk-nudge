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

use crate::{ancestry, approve, busy, config::Config, notify};

const DEFAULT_DELAY_MS: u64 = 400;

/// Requests this long most likely ended because the key gave up: a YubiKey
/// does so after about 29 seconds. The helper's exit status does not tell.
const DEFAULT_TOUCH_TIMEOUT_MS: u64 = 28_000;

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

    let started = Instant::now();
    let approval = approve::prompt().is_some();
    // An approval is shown at once, so no touch comes before the notice.
    let delay = if approval {
        Duration::ZERO
    } else {
        env_ms("YK_NUDGE_DELAY_MS", DEFAULT_DELAY_MS)
    };
    let shown_at = started + delay;
    // Looked up during the delay, so it does not hold the notice back.
    let mut lookup = Some(thread::spawn(move || prompt_for(client)));
    let mut notifier = None;
    let title = if approval {
        "Touch your security key to approve"
    } else {
        notify::TOUCH
    };
    let mut abandoned = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break child.wait().ok(),
        }
        // The stock helper keeps the key blinking after ssh is gone (Ctrl-C);
        // stop it as soon as the client disappears or the wrapper is told to.
        if parent_id() != client || stop.load(Ordering::Relaxed) {
            abandoned = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        if Instant::now() >= shown_at {
            let done = lookup.take_if(|l| l.is_finished());
            if let Some(prompt) = done.and_then(|l| l.join().ok()).flatten() {
                match notify::show(title, &prompt) {
                    Ok(n) => notifier = Some(n),
                    Err(e) => {
                        eprintln!("yk-nudge: cannot show the notice: {e}");
                        // Nobody can approve what they cannot see.
                        if approval {
                            let _ = child.kill();
                            break child.wait().ok();
                        }
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(20));
    };

    // Ctrl-C reaches the real helper too, which may then end before the client.
    let interrupted = abandoned || status.is_some_and(|s| s.signal().is_some());
    let refused = !interrupted && Instant::now() < shown_at;
    if interrupted && Instant::now() >= shown_at {
        if let Err(e) = busy::record(started.elapsed()) {
            eprintln!("yk-nudge: cannot record the interrupted request: {e}");
        }
    } else if let Some(left) = busy::remaining().filter(|_| refused) {
        // Muted commands show no message either.
        if lookup.and_then(|l| l.join().ok()).flatten().is_some() {
            announce(
                "The security key may still be busy",
                &format!(
                    "A request was interrupted. If this one failed, try again in {} s",
                    left.as_secs() + 1
                ),
            );
        }
    }

    if let Some(n) = notifier {
        n.close();
        let timeout = env_ms("YK_NUDGE_TOUCH_TIMEOUT_MS", DEFAULT_TOUCH_TIMEOUT_MS);
        if !interrupted && started.elapsed() >= timeout {
            announce(
                "The security key stopped waiting",
                "If you did not touch it, run the command again",
            );
        }
    }
    status.map_or(ExitCode::FAILURE, exit_code)
}

fn announce(title: &str, text: &str) {
    if let Err(e) = notify::announce(title, text) {
        eprintln!("yk-nudge: cannot show the notice: {e}");
    }
}

/// The notice to show for `client`, or `None` if the user muted its command.
/// Broken settings mute nothing.
/// Approvals cannot be muted.
fn prompt_for(client: u32) -> Option<ancestry::Prompt> {
    if let Some(prompt) = approve::prompt() {
        return Some(prompt);
    }
    let request = ancestry::describe(client);
    let config = Config::load().unwrap_or_else(|e| {
        eprintln!("yk-nudge: ignoring settings: {e}");
        Config::default()
    });
    let muted = config.is_muted(&request.commands, request.folder.as_deref());
    (!muted).then_some(request.prompt)
}

fn env_ms(name: &str, default: u64) -> Duration {
    let ms = env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default);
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
