//! Settings window for yk-nudge. Signing and notices never depend on it.

mod approvals;

use std::{process::Command, thread, time::Duration};

use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;
use yk_nudge::{ancestry::Prompt, config, helper, notify, setup};

const TEST_NOTICE: Duration = Duration::from_secs(3);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    /// The real ssh-sk-helper, if one was found.
    real_helper: Option<String>,
    /// Whether the shell startup file has the yk-nudge block.
    shell_ready: bool,
    /// Why the login shell could not be determined.
    shell_error: Option<String>,
    /// Whether GUI apps get yk-nudge; `None` where that needs no setup step.
    gui_ready: Option<bool>,
    muted: Vec<Rule>,
    /// Folders the user already separates in their git config.
    git_folders: Vec<String>,
    /// Why the settings file is being ignored.
    config_error: Option<String>,
}

#[derive(Serialize)]
struct Rule {
    command: String,
    /// `None` applies everywhere.
    folder: Option<String>,
}

fn rules(config: config::Config) -> Vec<Rule> {
    let everywhere = config.mute.into_iter().map(|command| Rule {
        command,
        folder: None,
    });
    let in_folders = config.folders.into_iter().flat_map(|f| {
        let folder = f.path;
        f.mute.into_iter().map(move |command| Rule {
            command,
            folder: Some(folder.clone()),
        })
    });
    everywhere.chain(in_folders).collect()
}

/// Folders named by `[includeIf "gitdir:~/work/"]` in the global git config.
fn git_folders() -> Vec<String> {
    let output = Command::new("git")
        .args(["config", "--global", "--name-only", "-z"])
        .args(["--get-regexp", r"^includeif\.gitdir"])
        .output();
    output.map_or_else(
        |_| Vec::new(),
        |o| parse_git_folders(&String::from_utf8_lossy(&o.stdout)),
    )
}

fn parse_git_folders(keys: &str) -> Vec<String> {
    let mut folders: Vec<String> = keys
        .split('\0')
        .filter_map(|key| {
            let (_, pattern) = key.strip_suffix(".path")?.split_once(':')?;
            let plain = pattern.ends_with('/')
                && (pattern.starts_with("~/") || pattern.starts_with('/'))
                && !pattern.contains(['*', '?', '[']);
            plain.then(|| config::folder_name(pattern).ok()).flatten()
        })
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

#[tauri::command(async)]
fn status(shell: Option<String>) -> Status {
    let shell = setup::detect_shell(shell.as_deref());
    let (muted, config_error) = match config::Config::load() {
        Ok(c) => (rules(c), None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    Status {
        real_helper: helper::resolve_real_helper(None).map(|p| p.display().to_string()),
        shell_ready: shell.as_ref().is_ok_and(|s| setup::is_installed(*s)),
        shell_error: shell.err().map(|e| e.to_string()),
        gui_ready: gui_ready(),
        muted,
        git_folders: git_folders(),
        config_error,
    }
}

#[cfg(target_os = "macos")]
fn gui_ready() -> Option<bool> {
    use yk_nudge::launchd;
    Some(launchd::current().is_some_and(|p| launchd::is_ours(&p) && p.exists()))
}

#[cfg(not(target_os = "macos"))]
fn gui_ready() -> Option<bool> {
    None
}

/// Returns what was done, one message per step.
#[tauri::command(async)]
fn install(shell: Option<String>) -> Result<Vec<String>, String> {
    setup::detect_shell(shell.as_deref())
        .and_then(setup::install)
        .map_err(|e| e.to_string())
}

/// Returns what was done, one message per step.
#[tauri::command(async)]
fn uninstall(shell: Option<String>) -> Result<Vec<String>, String> {
    setup::detect_shell(shell.as_deref())
        .and_then(setup::uninstall)
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn set_muted(command: String, folder: Option<String>, muted: bool) -> Result<(), String> {
    config::set_muted(&command, folder.as_deref(), muted)
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Returns `None` if the user cancels.
#[tauri::command(async)]
fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    let Some(picked) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    let path = path.to_str().ok_or("the folder name is not valid UTF-8")?;
    config::folder_name(path)
        .map(Some)
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn test_notice() -> Result<(), String> {
    let notice = notify::show(
        notify::TOUCH,
        &Prompt {
            headline: "git push origin main".into(),
            detail: None,
        },
    )
    .map_err(|e| e.to_string())?;
    thread::sleep(TEST_NOTICE);
    notice.close();
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            status,
            install,
            uninstall,
            set_muted,
            pick_folder,
            test_notice,
            approvals::approvals,
            approvals::save_rules,
            approvals::set_approval_key,
            approvals::check_command,
            approvals::suggest_owners
        ])
        .run(tauri::generate_context!())
        .expect("error while running the settings app");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_plain_folders_in_git_include_conditions() {
        let keys = "includeif.gitdir:~/OpenSource/.path\0\
                    includeif.gitdir/i:/srv/work/.path\0\
                    includeif.gitdir:~/OpenSource/.path\0\
                    includeif.gitdir:**/x/.path\0\
                    includeif.gitdir:~/a/*/.path\0";
        assert_eq!(parse_git_folders(keys), ["/srv/work", "~/OpenSource"]);
    }
}
