use std::{env, path::Path, process::ExitCode, thread, time::Duration};

#[cfg(target_os = "macos")]
use yk_nudge::launchd;
use yk_nudge::{ancestry, approve, config, helper, notify, policy, setup};

const USAGE: &str = "\
usage:
  yk-nudge setup [--shell zsh|bash|fish]   set SSH_SK_HELPER in your shell startup file
  yk-nudge setup --undo [--shell ...]      remove it again
  yk-nudge doctor                          check the setup
  yk-nudge test [SECONDS]                  show the touch overlay for SECONDS (default 3)
  yk-nudge mute                            list muted commands
  yk-nudge mute [--in DIR] COMMAND...      no notice for COMMAND, e.g. `git commit` (only in DIR and below)
  yk-nudge unmute [--in DIR] COMMAND...    show the notice for COMMAND again
  yk-nudge approve COMMAND                 exit 0 only after a key touch approves COMMAND
  yk-nudge check [--in DIR] COMMAND        say what the approval rules decide, without running COMMAND

`setup` points SSH_SK_HELPER at `yk-nudge-sk-helper`, a symlink to this binary.
ssh and ssh-keygen then run yk-nudge whenever a FIDO key is used, and yk-nudge
shows the overlay while the key waits for a touch.";

fn main() -> ExitCode {
    let argv0 = env::args_os().next().unwrap_or_default();
    let invoked_as = Path::new(&argv0)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if invoked_as.ends_with("sk-helper") {
        return helper::run();
    }

    if let Some(code) = approve::dispatch() {
        return code;
    }
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check_cmd(&args[1..]),
        Some("setup") => setup_cmd(&args[1..]),
        Some("doctor") => doctor(),
        Some("mute") if args.len() == 1 => list_muted(),
        Some("mute") => set_muted(&args[1..], true),
        Some("unmute") if args.len() > 1 => set_muted(&args[1..], false),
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

fn check_cmd(args: &[String]) -> ExitCode {
    let (folder, command) = match args {
        [flag, dir, command @ ..] if flag == "--in" => (Ok(dir.into()), command),
        command => (env::current_dir(), command),
    };
    let folder = match folder.and_then(|f: std::path::PathBuf| f.canonicalize()) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("yk-nudge: cannot use the folder: {e}");
            return ExitCode::FAILURE;
        }
    };
    if command.is_empty() {
        return usage_error("check needs a command");
    }
    let check = policy::check(&command.join(" "), &folder);
    println!("{}", check.decision.name());
    if check.findings.is_empty() {
        println!("  no change that the rules cover");
    }
    for f in &check.findings {
        println!(
            "  {}: {} in {}\n    {} by {}",
            f.command,
            f.action.label(),
            f.repo.as_deref().unwrap_or("an unknown repository"),
            f.decision.name(),
            f.reason
        );
    }
    ExitCode::SUCCESS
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
    let current = env::var_os("SSH_SK_HELPER").filter(|v| !v.is_empty());
    println!(
        "SSH_SK_HELPER:      {}",
        current
            .as_deref()
            .map_or("<unset>".into(), |v| v.to_string_lossy().into_owned())
    );
    #[cfg(target_os = "macos")]
    match launchd::current() {
        Some(p) if launchd::is_ours(&p) && p.exists() => {
            println!("GUI apps:           {}", p.display());
        }
        Some(p) => println!(
            "GUI apps:           {} (not a working yk-nudge helper)",
            p.display()
        ),
        None => println!("GUI apps:           <unset>; fix it with: yk-nudge setup"),
    }
    match config::Config::load() {
        Ok(c) if muted_lines(&c).is_empty() => println!("muted commands:     none"),
        Ok(c) => println!("muted commands:     {}", muted_lines(&c).join(", ")),
        Err(e) => println!("muted commands:     settings ignored: {e}"),
    }
    match current.as_deref().map(Path::new) {
        Some(p) if p.file_name().is_some_and(|n| n == setup::HELPER_NAME) && p.exists() => {}
        Some(p) if p.file_name().is_some_and(|n| n == setup::HELPER_NAME) => {
            println!(
                "\n{} does not exist. Fix it with:\n  yk-nudge setup",
                p.display()
            );
        }
        Some(_) => println!("\nSSH_SK_HELPER points at another helper, so yk-nudge is not used."),
        None => match setup::detect_shell(None) {
            Ok(sh) if setup::is_installed(sh) => {
                println!("\nSetup is done; open a new terminal to pick it up.");
            }
            _ => println!("\nyk-nudge is not active yet. Enable it with:\n  yk-nudge setup"),
        },
    }
    if helper.is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn muted_lines(config: &config::Config) -> Vec<String> {
    let in_folders = config
        .folders
        .iter()
        .flat_map(|f| f.mute.iter().map(|rule| format!("{rule} (in {})", f.path)));
    config.mute.iter().cloned().chain(in_folders).collect()
}

fn list_muted() -> ExitCode {
    match config::Config::load() {
        Ok(c) if muted_lines(&c).is_empty() => println!("no muted commands"),
        Ok(c) => muted_lines(&c).iter().for_each(|line| println!("{line}")),
        Err(e) => {
            eprintln!("yk-nudge: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

fn set_muted(args: &[String], muted: bool) -> ExitCode {
    let (folder, command) = match args {
        [flag, dir, command @ ..] if flag == "--in" => (Some(dir.as_str()), command),
        [flag] if flag == "--in" => return usage_error("--in needs a folder"),
        command => (None, command),
    };
    let command = command.join(" ");
    match config::set_muted(&command, folder, muted) {
        Ok(changed) => {
            let state = if muted { "muted" } else { "not muted" };
            let already = if changed { "" } else { "already " };
            println!("{command}: {already}{state}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("yk-nudge: {e}");
            ExitCode::FAILURE
        }
    }
}

fn setup_cmd(args: &[String]) -> ExitCode {
    let mut undo = false;
    let mut shell = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--undo" => undo = true,
            "--shell" => match it.next() {
                Some(s) => shell = Some(s.as_str()),
                None => return usage_error("--shell needs a value"),
            },
            s if s.starts_with("--shell=") => shell = Some(&s["--shell=".len()..]),
            other => return usage_error(&format!("unknown argument {other:?}")),
        }
    }
    let result = setup::detect_shell(shell).and_then(|sh| {
        if undo {
            setup::uninstall(sh)
        } else {
            setup::install(sh)
        }
    });
    match result {
        Ok(messages) => {
            messages.iter().for_each(|m| println!("{m}"));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("yk-nudge: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("yk-nudge: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}

fn test_overlay(secs: u64) -> ExitCode {
    let prompt = ancestry::Prompt {
        headline: "git push origin main".into(),
        detail: Some("ssh git@github.com git-receive-pack 'example/repo.git'".into()),
    };
    match notify::show(notify::TOUCH, &prompt) {
        Ok(notice) => {
            thread::sleep(Duration::from_secs(secs));
            notice.close();
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("yk-nudge: cannot show overlay: {e}");
            ExitCode::FAILURE
        }
    }
}
