mod ancestry;
mod helper;
mod notify;

use std::{env, path::Path, process::ExitCode, thread, time::Duration};

const USAGE: &str = "\
usage:
  yk-nudge doctor          show which helper and overlay would be used
  yk-nudge test [SECONDS]  show the touch overlay for SECONDS (default 3)

Install a symlink named `yk-nudge-sk-helper` pointing at this binary and set
SSH_SK_HELPER to it. ssh and ssh-keygen then run yk-nudge whenever a FIDO key
is used, and yk-nudge shows the overlay while the key waits for a touch.";

fn main() -> ExitCode {
    let argv0 = env::args_os().next().unwrap_or_default();
    let invoked_as = Path::new(&argv0)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if invoked_as.ends_with("sk-helper") {
        return helper::run();
    }

    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("doctor") => doctor(),
        Some("test") => {
            let secs = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3);
            test_overlay(secs)
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn doctor() -> ExitCode {
    let helper = helper::resolve_real_helper(None);
    let overlay = notify::backend_description();
    println!(
        "real ssh-sk-helper: {}",
        helper
            .as_deref()
            .map_or("NOT FOUND".into(), |p| p.display().to_string())
    );
    println!("notifier:           {overlay}");
    println!(
        "SSH_SK_HELPER:      {}",
        env::var("SSH_SK_HELPER").unwrap_or_else(|_| "<unset>".into())
    );
    if helper.is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn test_overlay(secs: u64) -> ExitCode {
    let prompt = ancestry::Prompt {
        headline: "git push origin main".into(),
        detail: Some("ssh git@github.com git-receive-pack 'example/repo.git'".into()),
    };
    match notify::show(&prompt) {
        Ok(mut child) => {
            thread::sleep(Duration::from_secs(secs));
            let _ = child.kill();
            let _ = child.wait();
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("yk-nudge: cannot show overlay: {e}");
            ExitCode::FAILURE
        }
    }
}
