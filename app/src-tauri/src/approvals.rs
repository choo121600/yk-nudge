//! The approval rules, as the settings window shows and edits them.

use std::{
    collections::BTreeMap, env, io, os::unix::fs::MetadataExt, path::PathBuf, process::Command,
};

use serde::{Deserialize, Serialize};
use yk_nudge::{
    approve,
    config::{self, Config},
    policy::{self, Action, Decision, Preset, RepoRule},
};

/// Decisions by action, both by their names in the settings file.
type Decisions = BTreeMap<String, String>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Approvals {
    key: Option<String>,
    /// Security keys that could be used.
    keys: Vec<String>,
    rules: Vec<Rule>,
    actions: Vec<ActionInfo>,
    presets: BTreeMap<&'static str, Decisions>,
    config_error: Option<String>,
}

#[derive(Serialize)]
struct ActionInfo {
    name: &'static str,
    label: &'static str,
}

#[derive(Serialize, Deserialize)]
pub struct Rule {
    pattern: String,
    preset: String,
    overrides: Decisions,
}

impl From<RepoRule> for Rule {
    fn from(rule: RepoRule) -> Self {
        let name = |(a, d): (Action, Decision)| (a.name().to_owned(), d.name().to_owned());
        Self {
            pattern: rule.pattern,
            preset: rule.preset.name().into(),
            overrides: rule.overrides.into_iter().map(name).collect(),
        }
    }
}

impl TryFrom<Rule> for RepoRule {
    type Error = String;

    fn try_from(rule: Rule) -> Result<Self, String> {
        let unknown = |name: &str| format!("unknown value {name:?}");
        let mut overrides = BTreeMap::new();
        for (action, decision) in &rule.overrides {
            overrides.insert(
                Action::from_name(action).ok_or_else(|| unknown(action))?,
                Decision::from_name(decision).ok_or_else(|| unknown(decision))?,
            );
        }
        Ok(Self {
            pattern: policy::pattern(&rule.pattern).map_err(|e| e.to_string())?,
            preset: Preset::from_name(&rule.preset).ok_or_else(|| unknown(&rule.preset))?,
            overrides,
        })
    }
}

#[tauri::command(async)]
pub fn approvals() -> Approvals {
    let (config, config_error) = match Config::load() {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e.to_string())),
    };
    let decisions = |preset: Preset| {
        let decide = |a: Action| (a.name().to_owned(), preset.decide(a).name().to_owned());
        Action::ALL.into_iter().map(decide).collect()
    };
    Approvals {
        key: config.approval_key,
        keys: approve::local_keys(),
        rules: config.repos.into_iter().map(Rule::from).collect(),
        actions: Action::ALL
            .into_iter()
            .map(|a| ActionInfo {
                name: a.name(),
                label: a.label(),
            })
            .collect(),
        presets: Preset::ALL
            .into_iter()
            .map(|p| (p.name(), decisions(p)))
            .collect(),
        config_error,
    }
}

/// Asks for a touch in a process of its own: an approval handles signals,
/// which would keep this app from being stopped by them.
fn ask(what: &str) -> io::Result<()> {
    let out = Command::new(env::current_exe()?)
        .args(["approve", what])
        .output()?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let reason = stderr
        .lines()
        .find_map(|l| l.strip_prefix("yk-nudge: not approved: "))
        .unwrap_or("the approval ended early");
    Err(io::Error::other(format!("Not approved: {reason}")))
}

#[tauri::command(async)]
pub fn save_rules(rules: Vec<Rule>) -> Result<(), String> {
    let rules = rules
        .into_iter()
        .map(RepoRule::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    config::set_repo_rules(&rules, ask).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn set_approval_key(key: String) -> Result<(), String> {
    config::set_approval_key(&key, ask).map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct Checked {
    decision: &'static str,
    findings: Vec<CheckedChange>,
}

#[derive(Serialize)]
struct CheckedChange {
    command: String,
    action: &'static str,
    repo: Option<String>,
    decision: &'static str,
    reason: String,
}

/// Judges `command` with the saved rules. Does not run it.
#[tauri::command(async)]
pub fn check_command(command: String, folder: Option<String>) -> Result<Checked, String> {
    let home = || env::var("HOME").map_err(|_| "HOME is not set".to_owned());
    let folder = match folder {
        Some(f) => match f.strip_prefix('~') {
            Some(rest) => home()? + rest,
            None => f,
        },
        None => home()?,
    };
    let check = policy::check(&command, &PathBuf::from(folder));
    Ok(Checked {
        decision: check.decision.name(),
        findings: check
            .findings
            .into_iter()
            .map(|f| CheckedChange {
                command: f.command,
                action: f.action.label(),
                repo: f.repo,
                decision: f.decision.name(),
                reason: f.reason,
            })
            .collect(),
    })
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Owner {
    pattern: String,
    reason: String,
    /// Repositories of this owner cloned on this computer.
    clones: usize,
}

/// The user's own account and the organizations they administer.
#[tauri::command(async)]
pub fn suggest_owners() -> Result<Vec<Owner>, String> {
    let login = gh(&["api", "user", "--jq", ".login"])?;
    let admin = r#".[] | select(.role == "admin" and .state == "active") | .organization.login"#;
    let orgs =
        gh(&["api", "--paginate", "user/memberships/orgs", "--jq", admin]).unwrap_or_default();
    Ok(owners(login.trim(), &orgs, &policy::local_owners(&roots())))
}

fn owners(login: &str, orgs: &str, clones: &BTreeMap<String, usize>) -> Vec<Owner> {
    let owner = |name: &str, reason: &str| Owner {
        pattern: format!("{name}/*"),
        reason: reason.into(),
        clones: clones.get(&name.to_lowercase()).copied().unwrap_or(0),
    };
    let mut orgs: Vec<Owner> = orgs
        .lines()
        .map(|o| owner(o, "You administer this organization"))
        .collect();
    orgs.sort_by_key(|o| std::cmp::Reverse(o.clones));
    orgs.insert(0, owner(login, "Your account"));
    orgs
}

/// Folders in the home folder, without those that macOS asks permission for
/// and those on another disk.
fn roots() -> Vec<PathBuf> {
    const SKIP: &[&str] = &[
        "Applications",
        "Desktop",
        "Documents",
        "Downloads",
        "Library",
        "Movies",
        "Music",
        "Pictures",
        "Public",
    ];
    let Some(home) = env::var_os("HOME") else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    let disk = home.metadata().map(|m| m.dev()).ok();
    let entries = home.read_dir().into_iter().flatten().flatten();
    entries
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.')
                && !SKIP.contains(&name.as_ref())
                && e.file_type().is_ok_and(|t| t.is_dir())
                && e.metadata().map(|m| m.dev()).ok() == disk
        })
        .map(|e| e.path())
        .collect()
}

fn gh(args: &[&str]) -> Result<String, String> {
    // Apps started from the Dock do not have Homebrew on their PATH.
    let path = env::var_os("PATH").unwrap_or_default();
    let program = env::split_paths(&path)
        .chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into()])
        .map(|dir| dir.join("gh"))
        .find(|p| p.is_file())
        .ok_or("the GitHub CLI (gh) is not installed")?;
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err("the GitHub CLI (gh) did not answer; check `gh auth status`".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_the_account_first_and_cloned_organizations_next() {
        let clones = BTreeMap::from([("me".into(), 2), ("busy".into(), 3)]);
        let found = owners("Me", "quiet\nBusy\n", &clones);
        let found: Vec<_> = found
            .iter()
            .map(|o| (o.pattern.as_str(), o.clones))
            .collect();
        assert_eq!(found, [("Me/*", 2), ("Busy/*", 3), ("quiet/*", 0)]);
    }

    #[test]
    fn refuses_rules_it_does_not_understand() {
        let rule = |pattern: &str, preset: &str, action: &str| Rule {
            pattern: pattern.into(),
            preset: preset.into(),
            overrides: BTreeMap::from([(action.into(), "touch".into())]),
        };
        assert!(RepoRule::try_from(rule("me/*", "internal", "merge")).is_ok());
        assert!(RepoRule::try_from(rule("me", "internal", "merge")).is_err());
        assert!(RepoRule::try_from(rule("me/*", "open", "merge")).is_err());
        assert!(RepoRule::try_from(rule("me/*", "internal", "merges")).is_err());
    }
}
