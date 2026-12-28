//! Decides whether a command may run, needs a key touch, or is blocked, from
//! what it changes and whose repository that is. Nothing is executed except
//! read-only `git` queries.

use std::{
    collections::BTreeMap,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::{
    config::Config,
    shell::{self, Invocation, UNKNOWN},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Decision {
    Allow,
    Touch,
    Block,
}

impl Decision {
    pub const ALL: [Self; 3] = [Self::Allow, Self::Touch, Self::Block];

    pub fn name(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Touch => "touch",
            Self::Block => "block",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.name() == name)
    }
}

/// What a command changes, by how hard it is to undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    Branch,
    Contribute,
    Merge,
    ForceMain,
    Release,
    Admin,
}

impl Action {
    pub const ALL: [Self; 6] = [
        Self::Branch,
        Self::Contribute,
        Self::Merge,
        Self::ForceMain,
        Self::Release,
        Self::Admin,
    ];

    /// The key in the settings file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::Contribute => "contribute",
            Self::Merge => "merge",
            Self::ForceMain => "force_main",
            Self::Release => "release",
            Self::Admin => "admin",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Branch => "push a work branch",
            Self::Contribute => "open, comment or review",
            Self::Merge => "merge or push the main branch",
            Self::ForceMain => "overwrite or delete the main branch",
            Self::Release => "release, publish or run a workflow",
            Self::Admin => "change keys, secrets or the repository",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Internal,
    External,
    Strict,
}

impl Preset {
    pub const ALL: [Self; 3] = [Self::Internal, Self::External, Self::Strict];

    pub fn name(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::External => "external",
            Self::Strict => "strict",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    pub fn decide(self, action: Action) -> Decision {
        use Decision::{Allow, Block, Touch};
        match (action, self) {
            (Action::Branch, Self::Internal | Self::External) => Allow,
            (Action::Contribute | Action::Merge, Self::Internal) => Allow,
            (Action::ForceMain, Self::External | Self::Strict) => Block,
            _ => Touch,
        }
    }
}

/// How to treat the repositories that `pattern` covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRule {
    /// `owner/*` or `owner/name`.
    pub pattern: String,
    pub preset: Preset,
    /// Decisions that differ from the preset.
    pub overrides: BTreeMap<Action, Decision>,
}

impl RepoRule {
    pub fn decide(&self, action: Action) -> Decision {
        self.overrides
            .get(&action)
            .copied()
            .unwrap_or_else(|| self.preset.decide(action))
    }
}

/// Checks and tidies a pattern typed by the user.
pub fn pattern(text: &str) -> io::Result<String> {
    let text = text.trim();
    let part = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    match text.split_once('/') {
        Some((owner, name)) if part(owner) && (name == "*" || part(name)) => Ok(text.to_owned()),
        _ => Err(io::Error::other(format!(
            "{text:?} is not a repository; write owner/* or owner/name"
        ))),
    }
}

/// The rule for `repo`: one that names it, else one for its owner.
pub fn rule_for<'a>(rules: &'a [RepoRule], repo: &str) -> Option<&'a RepoRule> {
    let owner = repo.split_once('/').map(|(owner, _)| format!("{owner}/*"));
    let find = |pattern: &str| {
        rules
            .iter()
            .find(|r| r.pattern.eq_ignore_ascii_case(pattern))
    };
    find(repo).or_else(|| owner.and_then(|o| find(&o)))
}

/// The decision for `repo` under `rules`; repositories without a rule are
/// external.
fn decide(rules: &[RepoRule], repo: &str, action: Action) -> Decision {
    rule_for(rules, repo).map_or_else(|| Preset::External.decide(action), |r| r.decide(action))
}

/// Whether replacing `before` by `after` allows anything that needed more.
pub fn loosens(before: &[RepoRule], after: &[RepoRule]) -> bool {
    before.iter().chain(after).any(|r| {
        // `*` names no repository, so it stands for "any other of this owner".
        Action::ALL
            .into_iter()
            .any(|a| decide(after, &r.pattern, a) < decide(before, &r.pattern, a))
    })
}

/// One change that a command makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub command: String,
    pub action: Action,
    /// `owner/name`, or `None` if it could not be determined.
    pub repo: Option<String>,
    pub decision: Decision,
    /// The rule behind the decision.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub decision: Decision,
    /// Empty if the command changes nothing that rules cover.
    pub findings: Vec<Finding>,
}

/// Decides about `command` as run in `folder`.
pub fn check(command: &str, folder: &Path) -> Check {
    check_with(Config::load(), command, folder)
}

fn check_with(config: io::Result<Config>, command: &str, folder: &Path) -> Check {
    let findings: Vec<Finding> = changes(command, folder)
        .into_iter()
        .map(|change| {
            let (decision, reason) = match (&config, &change.repo) {
                (Err(e), _) => (Decision::Touch, format!("the settings are broken: {e}")),
                (Ok(_), None) => (Decision::Touch, "the repository is not known".into()),
                (Ok(c), Some(repo)) => match rule_for(&c.repos, repo) {
                    Some(r) => (
                        r.decide(change.action),
                        format!("{} ({})", r.pattern, r.preset.name()),
                    ),
                    None => (
                        Preset::External.decide(change.action),
                        "no rule, so external".into(),
                    ),
                },
            };
            Finding {
                command: change.command,
                action: change.action,
                repo: change.repo,
                decision,
                reason,
            }
        })
        .collect();
    Check {
        decision: findings
            .iter()
            .map(|f| f.decision)
            .max()
            .unwrap_or(Decision::Allow),
        findings,
    }
}

struct Change {
    command: String,
    action: Action,
    repo: Option<String>,
}

fn changes(command: &str, folder: &Path) -> Vec<Change> {
    let script = shell::parse(command, folder);
    let mut out = Vec::new();
    let mut earlier = Earlier::default();
    for invocation in &script.commands {
        let found = match invocation.words[0].as_str() {
            "git" => git(invocation, &mut earlier),
            "gh" => gh(invocation, &mut earlier),
            program if program.contains(UNKNOWN) && mentions_change(command) => {
                vec![(Action::Contribute, None)]
            }
            _ if publishes(&invocation.words) => vec![(Action::Release, None)],
            _ => Vec::new(),
        };
        let shown = invocation.words.join(" ").replace(UNKNOWN, "…");
        out.extend(found.into_iter().map(|(action, repo)| Change {
            command: shown.clone(),
            action,
            repo,
        }));
    }
    for text in &script.unclear {
        let relevant = if text == shell::PIPED_SHELL {
            mentions_change(command)
        } else {
            mentions_change(text)
        };
        if relevant {
            out.push(Change {
                command: text.replace(UNKNOWN, "…"),
                action: Action::Contribute,
                repo: None,
            });
        }
    }
    out
}

/// Whether text that was not understood could make a change.
fn mentions_change(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .collect();
    let has = |w: &str| words.contains(&w);
    has("gh") || has("publish") || (has("push") && (has("git") || has("docker")))
}

fn publishes(words: &[String]) -> bool {
    let args: Vec<&str> = words[1..].iter().map(String::as_str).collect();
    if args.contains(&"--dry-run") {
        return false;
    }
    let first = args.iter().find(|a| !a.starts_with(['-', '+'])).copied();
    match words[0].as_str() {
        "npm" | "pnpm" | "yarn" | "bun" | "cargo" | "uv" | "poetry" => args.contains(&"publish"),
        "twine" => first == Some("upload"),
        "gem" => first == Some("push"),
        "docker" | "podman" => args.contains(&"push") || args.contains(&"--push"),
        _ => false,
    }
}

/// What earlier commands on the same line may have changed, so that asking
/// git now would give an outdated answer.
#[derive(Default)]
struct Earlier {
    branch: bool,
    remotes: bool,
    tags: bool,
}

type Found = Vec<(Action, Option<String>)>;

/// Asks git in `folder`; `None` if it fails or prints nothing.
fn ask_git(folder: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
}

const GIT_WITHOUT_PUSH: &[&str] = &[
    "add",
    "am",
    "apply",
    "bisect",
    "blame",
    "branch",
    "cat-file",
    "checkout",
    "cherry-pick",
    "clean",
    "clone",
    "commit",
    "config",
    "describe",
    "diff",
    "fetch",
    "for-each-ref",
    "grep",
    "init",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge",
    "merge-base",
    "mv",
    "pull",
    "rebase",
    "reflog",
    "remote",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "show",
    "show-ref",
    "stash",
    "status",
    "submodule",
    "switch",
    "symbolic-ref",
    "tag",
    "worktree",
];

fn git(invocation: &Invocation, earlier: &mut Earlier) -> Found {
    let mut folder = invocation.folder.clone();
    // Settings on the command line can send a push anywhere.
    let mut redirected = invocation.vars.iter().any(|(n, _)| {
        n.starts_with("GIT_CONFIG")
            || matches!(
                n.as_str(),
                "GIT_DIR" | "GIT_WORK_TREE" | "GIT_COMMON_DIR" | "GIT_NAMESPACE"
            )
    });
    let words = &invocation.words;
    let mut i = 1;
    while let Some(option) = words.get(i).filter(|w| w.starts_with('-')) {
        i += 1;
        match option.as_str() {
            "-C" => {
                let to = words.get(i).filter(|w| !w.contains(UNKNOWN));
                folder = folder.zip(to).map(|(f, to)| f.join(to));
                i += 1;
            }
            "-c" | "--config-env" => {
                let setting = words.get(i).map_or("", |w| w).to_lowercase();
                redirected |= ["url.", "remote.", "branch.", "push.", "alias."]
                    .iter()
                    .any(|p| setting.starts_with(p));
                i += 1;
            }
            "--git-dir" | "--work-tree" | "--namespace" => {
                redirected = true;
                i += 1;
            }
            o if o.starts_with("--git-dir=") || o.starts_with("--namespace=") => redirected = true,
            _ => {}
        }
    }
    let Some(sub) = words.get(i).map(String::as_str) else {
        return Vec::new();
    };
    if redirected || earlier.remotes {
        folder = None;
    }
    match sub {
        "push" => return push(&words[i + 1..], folder.as_deref(), earlier),
        "branch" if words[i + 1..].iter().all(|w| w == "--show-current") => {}
        "checkout" | "switch" | "branch" | "clone" | "init" | "worktree" => earlier.branch = true,
        "remote" => {
            let args = &words[i + 1..];
            let first = args.iter().find(|w| !w.starts_with('-'));
            earlier.remotes |= first.is_some_and(|w| w != "get-url" && w != "show");
        }
        "config" => {
            let reads = |w: &String| {
                w.starts_with("--get") || matches!(w.as_str(), "get" | "list" | "-l" | "--list")
            };
            earlier.remotes |= !words[i + 1..].iter().any(reads);
        }
        "tag" => earlier.tags = true,
        _ => {}
    }
    if GIT_WITHOUT_PUSH.contains(&sub) {
        return Vec::new();
    }
    let alias = invocation
        .folder
        .as_deref()
        .and_then(|f| ask_git(f, &["config", "--get", &format!("alias.{sub}")]));
    if sub.contains(UNKNOWN) || alias.is_some_and(|a| a.contains("push")) {
        return vec![(Action::Merge, None)];
    }
    Vec::new()
}

fn push(args: &[String], folder: Option<&Path>, earlier: &Earlier) -> Found {
    let (mut force, mut delete, mut all, mut tags) = (false, false, false, false);
    let mut remote = None;
    let mut positional = Vec::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(arg) = it.next() {
        match arg {
            "--dry-run" => return Vec::new(),
            "--force" | "--force-if-includes" => force = true,
            a if a.starts_with("--force-with-lease") => force = true,
            "--delete" => delete = true,
            "--all" | "--branches" => all = true,
            "--mirror" | "--prune" => (all, force) = (true, true),
            "--tags" | "--follow-tags" => tags = true,
            "--repo" => remote = it.next(),
            "-o" | "--push-option" | "--receive-pack" | "--exec" => {
                it.next();
            }
            a if a.starts_with("--repo=") => remote = a.strip_prefix("--repo="),
            a if a.starts_with("--") => {}
            a if a.starts_with('-') => {
                if a.contains('n') {
                    return Vec::new();
                }
                force |= a.contains('f');
                delete |= a.contains('d');
            }
            a => positional.push(a),
        }
    }
    let mut refs = positional.into_iter();
    remote = refs.next().or(remote);
    let refs: Vec<&str> = refs.collect();

    let branch = (!earlier.branch)
        .then(|| ask_git(folder?, &["symbolic-ref", "--short", "HEAD"]))
        .flatten();
    let get = |key: &str| ask_git(folder?, &["config", "--get", key]);
    let remote = remote.map(str::to_owned).or_else(|| {
        let Some(b) = branch.as_deref() else {
            let remotes = ask_git(folder?, &["remote"])?;
            return (remotes.lines().count() == 1).then_some(remotes);
        };
        get(&format!("branch.{b}.pushremote"))
            .or_else(|| get("remote.pushdefault"))
            .or_else(|| get(&format!("branch.{b}.remote")))
            .or(Some("origin".into()))
    });
    let Some(repos) = push_repos(remote.as_deref(), folder) else {
        return Vec::new();
    };

    let main = remote
        .as_deref()
        .zip(folder)
        .and_then(|(r, f)| {
            let head = format!("refs/remotes/{r}/HEAD");
            let name = ask_git(f, &["symbolic-ref", "--short", &head])?;
            Some(name.strip_prefix(&format!("{r}/"))?.to_owned())
        })
        .unwrap_or_else(|| "main".into());
    let is_main = |name: &str| {
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        name == main || name == "main" || name == "master" || name.contains([UNKNOWN, '*'])
    };
    let to_branch = |name: Option<&str>, overwrite: bool| match name {
        Some(n) if !is_main(n) => Action::Branch,
        // The branch may be the main one, if it is not known.
        _ if overwrite => Action::ForceMain,
        _ => Action::Merge,
    };
    let exists = |name: String| {
        folder.is_some_and(|f| ask_git(f, &["show-ref", "--verify", &name]).is_some())
    };

    let mut actions = Vec::new();
    if tags {
        actions.push(Action::Release);
    }
    if all {
        actions.push(to_branch(None, force));
    } else if refs.is_empty() && !args.iter().any(|a| a == "--tags") {
        let target = match get("push.default").as_deref() {
            Some("upstream" | "tracking") => branch
                .as_deref()
                .and_then(|b| get(&format!("branch.{b}.merge"))),
            Some("matching") => None,
            _ => branch.clone(),
        };
        actions.push(to_branch(target.as_deref(), force));
    }
    let mut refs = refs.into_iter();
    while let Some(spec) = refs.next() {
        if spec == "tag" {
            refs.next();
            actions.push(Action::Release);
            continue;
        }
        let overwrite = force || spec.starts_with('+');
        let spec = spec.trim_start_matches('+');
        let (source, target) = spec.split_once(':').unwrap_or((spec, spec));
        let removes = delete || source.is_empty();
        let is_tag = target.starts_with("refs/tags/")
            || (!target.starts_with("refs/")
                && !is_main(target)
                && (exists(format!("refs/tags/{target}"))
                    || (earlier.tags && !exists(format!("refs/heads/{target}")))));
        actions.push(if is_tag {
            Action::Release
        } else if target == "HEAD" || target == "@" {
            to_branch(branch.as_deref(), overwrite)
        } else {
            to_branch(Some(target), overwrite || removes)
        });
    }
    actions.sort();
    actions.dedup();
    actions
        .into_iter()
        .flat_map(|a| repos.iter().map(move |r| (a, r.clone())))
        .collect()
}

/// The repositories a push to `remote` changes; `None` if it stays on this
/// computer.
fn push_repos(remote: Option<&str>, folder: Option<&Path>) -> Option<Vec<Option<String>>> {
    let unknown = Some(vec![None]);
    let Some(remote) = remote.filter(|r| !r.contains(UNKNOWN)) else {
        return unknown;
    };
    let is_url = remote.contains(':') || remote.contains('/') || remote.starts_with('.');
    let urls = if is_url {
        remote.to_owned()
    } else {
        let args = ["remote", "get-url", "--push", "--all", remote];
        match folder.and_then(|f| ask_git(f, &args)) {
            Some(urls) => urls,
            None => return unknown,
        }
    };
    let repos: Vec<_> = urls
        .lines()
        .filter(|u| !is_local(u))
        .map(|u| repo_of(u).or_else(|| Some(u.to_owned())))
        .collect();
    (!repos.is_empty()).then_some(repos)
}

fn is_local(url: &str) -> bool {
    url.starts_with("file://") || url.starts_with(['/', '.', '~']) || !url.contains(':')
}

/// `owner/name` if `url` is a GitHub repository or a page in one.
fn repo_of(url: &str) -> Option<String> {
    let rest = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .rsplit_once('@')
        .map_or_else(|| url.split_once("://").map_or(url, |(_, r)| r), |(_, r)| r);
    let path = ["github.com", "www.github.com", "ssh.github.com:443"]
        .iter()
        .find_map(|host| {
            let head = rest.get(..host.len())?;
            head.eq_ignore_ascii_case(host)
                .then(|| rest[host.len()..].strip_prefix(['/', ':']))?
        })?;
    let mut parts = path.trim_start_matches('/').split(['/', '?', '#']);
    let (owner, name) = (parts.next()?, parts.next()?);
    let name = name.strip_suffix(".git").unwrap_or(name);
    pattern(&format!("{owner}/{name}")).ok()
}

/// The repository `gh` uses when none is named: the one it was told to use,
/// else the first remote in its order.
fn gh_repo(folder: Option<&Path>) -> Option<String> {
    let folder = folder?;
    let resolved = ask_git(
        folder,
        &["config", "--get-regexp", r"^remote\..*\.gh-resolved$"],
    );
    let url = |remote: &str| ask_git(folder, &["remote", "get-url", remote]);
    if let Some(line) = resolved.as_deref().and_then(|r| r.lines().next()) {
        let (key, value) = line.split_once(' ')?;
        if value != "base" {
            return pattern(value).ok();
        }
        let remote = key.strip_prefix("remote.")?.strip_suffix(".gh-resolved")?;
        return repo_of(&url(remote)?);
    }
    let remotes = ask_git(folder, &["remote"])?;
    let mut remotes: Vec<&str> = remotes.lines().collect();
    remotes.sort_by_key(|r| match r.to_lowercase().as_str() {
        "upstream" => 0,
        "github" => 1,
        "origin" => 2,
        _ => 3,
    });
    remotes.iter().find_map(|r| repo_of(&url(r)?))
}

fn gh(invocation: &Invocation, earlier: &mut Earlier) -> Found {
    let words: Vec<&str> = invocation.words[1..].iter().map(String::as_str).collect();
    let folder = if earlier.remotes {
        None
    } else {
        invocation.folder.as_deref()
    };
    if let [.., before, "--help" | "-h"] = words[..] {
        if !before.starts_with('-') {
            return Vec::new();
        }
    }
    let mut names = Vec::new();
    let mut repo = Named::No;
    let mut i = 0;
    while let Some(&word) = words.get(i) {
        i += 1;
        let value = if matches!(word, "-R" | "--repo") {
            i += 1;
            words.get(i - 1).copied()
        } else if let Some(v) = word.strip_prefix("--repo=") {
            Some(v)
        } else if let Some(v) = word.strip_prefix("-R") {
            Some(v.trim_start_matches('='))
        } else {
            if !word.starts_with('-') {
                names.push(word);
            }
            continue;
        };
        repo = Named::parse(value.unwrap_or_default());
    }
    let group = names.first().copied().unwrap_or_default();
    let sub = names.get(1).copied().unwrap_or_default();
    if group == "api" {
        return api(&words, folder);
    }
    match (group, sub) {
        ("repo", "set-default" | "clone" | "fork" | "rename") => earlier.remotes = true,
        ("pr", "checkout") | ("co", _) => earlier.branch = true,
        _ => {}
    }
    let Some(action) = gh_action(group, sub, &names) else {
        return Vec::new();
    };
    // These belong to an account, not to a repository.
    let account = matches!(
        group,
        "gist" | "project" | "ssh-key" | "gpg-key" | "codespace" | "auth"
    ) || matches!((group, sub), ("repo", "create" | "new" | "fork"))
        || (matches!(group, "secret" | "variable")
            && words.iter().any(|w| {
                w.starts_with("--org") || w.starts_with("-o") || matches!(*w, "-u" | "--user")
            }));
    if account {
        let named = names.get(2).filter(|_| group == "repo" && sub != "fork");
        return vec![(action, named.and_then(|n| pattern(n).ok()))];
    }
    if group == "repo" && !matches!(sub, "deploy-key" | "autolink") {
        if let Some(named) = names.get(2) {
            repo = Named::parse(named);
        }
    } else if let Some(url) = names[2.min(names.len())..].iter().find_map(|n| repo_of(n)) {
        // A pull request named by its address.
        repo = Named::Repo(url);
    }
    if matches!(repo, Named::No) {
        let var = invocation.vars.iter().rev().find(|(n, _)| n == "GH_REPO");
        let var = var
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var("GH_REPO").ok());
        repo = var.map_or(Named::No, |v| Named::parse(&v));
    }
    vec![(
        action,
        match repo {
            Named::Repo(r) => Some(r),
            Named::Unknown => None,
            Named::No => gh_repo(folder),
        },
    )]
}

/// A repository given to `gh` as an argument.
enum Named {
    No,
    Repo(String),
    Unknown,
}

impl Named {
    fn parse(text: &str) -> Self {
        repo_of(text)
            .or_else(|| pattern(text).ok())
            .or_else(|| pattern(text.strip_prefix("github.com/")?).ok())
            .map_or(Self::Unknown, Self::Repo)
    }
}

/// Commands of `gh` that do nothing without a subcommand. Any other name could
/// be an alias or an extension.
const GH_GROUPS: &[&str] = &[
    "agent-task",
    "auth",
    "cache",
    "codespace",
    "discussion",
    "gist",
    "gpg-key",
    "issue",
    "label",
    "pr",
    "project",
    "release",
    "repo",
    "run",
    "secret",
    "skill",
    "ssh-key",
    "variable",
    "workflow",
];

/// `None` if the command only reads or stays on this computer. Commands that
/// are not known count as changes.
fn gh_action(group: &str, sub: &str, names: &[&str]) -> Option<Action> {
    let read = matches!(
        group,
        "" | "browse"
            | "co"
            | "completion"
            | "config"
            | "copilot"
            | "help"
            | "licenses"
            | "org"
            | "preview"
            | "ruleset"
            | "search"
            | "status"
            | "version"
            | "attestation"
            | "alias"
            | "extension"
    ) || matches!(sub, "list" | "ls" | "view" | "status" | "download" | "get");
    if read {
        return None;
    }
    if sub.is_empty() && GH_GROUPS.contains(&group) {
        // Only prints help.
        return None;
    }
    let third = names.get(2).copied().unwrap_or_default();
    match (group, sub) {
        ("pr", "checkout" | "checks" | "diff")
        | ("repo", "clone" | "set-default" | "gitignore" | "license" | "read-dir" | "read-file")
        | ("run", "watch")
        | ("gist", "clone")
        | ("release", "verify" | "verify-asset")
        | ("project", "field-list" | "item-list")
        | ("auth", "token" | "setup-git")
        | ("skill", "install" | "preview" | "search" | "update")
        | ("codespace", "logs" | "ports") => None,
        ("repo", "deploy-key" | "autolink") if matches!(third, "list" | "view" | "") => None,
        ("pr", "merge") | ("repo", "sync") => Some(Action::Merge),
        ("pr", "update-branch") | ("issue", "develop") => Some(Action::Branch),
        ("release", _) | ("workflow", "run") | ("skill", "publish") => Some(Action::Release),
        ("issue", "delete" | "transfer") => Some(Action::Admin),
        ("repo" | "secret" | "variable" | "ssh-key" | "gpg-key" | "auth" | "workflow", _) => {
            Some(Action::Admin)
        }
        _ => Some(Action::Contribute),
    }
}

fn api(words: &[&str], folder: Option<&Path>) -> Found {
    let mut method = None;
    let mut body = false;
    let mut other_host = false;
    let mut path = None;
    let mut it = words[1..].iter().copied();
    while let Some(word) = it.next() {
        match word {
            "-X" | "--method" => method = it.next(),
            "-f" | "-F" | "--field" | "--raw-field" | "--input" => {
                it.next();
                body = true;
            }
            "--hostname" => {
                it.next();
                other_host = true;
            }
            "-H" | "--header" | "-q" | "--jq" | "-t" | "--template" | "-p" | "--preview"
            | "--cache" => {
                it.next();
            }
            w if w.starts_with("--method=") => method = w.strip_prefix("--method="),
            w if w.starts_with("-X") => method = Some(w[2..].trim_start_matches('=')),
            w if ["--field=", "--raw-field=", "--input=", "-f", "-F"]
                .iter()
                .any(|p| w.starts_with(p)) =>
            {
                body = true;
            }
            w if w.starts_with("--hostname=") => other_host = true,
            w if w.starts_with('-') => {}
            w => path = path.or(Some(w)),
        }
    }
    let path = path.unwrap_or_default();
    let path = path
        .strip_prefix("https://api.github.com")
        .unwrap_or(path)
        .trim_start_matches('/');
    let path = path.split('?').next().unwrap_or(path);
    if path == "graphql" {
        // A query from a file or a variable could be a mutation.
        let reads = !words.iter().any(|w| {
            w.contains("mutation")
                || w.contains("query=@")
                || w.starts_with("--input")
                || (w.contains("query=") && w.contains(UNKNOWN))
        });
        return if reads {
            Vec::new()
        } else {
            vec![(Action::Contribute, None)]
        };
    }
    let method = method.unwrap_or(if body { "POST" } else { "GET" });
    if matches!(method.to_uppercase().as_str(), "GET" | "HEAD") {
        return Vec::new();
    }
    let parts: Vec<&str> = path.split('/').collect();
    let ["repos", owner, name, rest @ ..] = &parts[..] else {
        return vec![(Action::Admin, None)];
    };
    let repo = if other_host {
        None
    } else if owner.starts_with(['{', ':']) || name.starts_with(['{', ':']) {
        gh_repo(folder)
    } else {
        pattern(&format!("{owner}/{name}")).ok()
    };
    let action = match rest {
        ["pulls", _, "merge"] | ["merges" | "merge-upstream" | "contents" | "git", ..] => {
            Action::Merge
        }
        ["releases", ..] | ["dispatches"] | ["actions", "workflows", _, "dispatches"] => {
            Action::Release
        }
        [
            "issues" | "pulls" | "comments" | "commits" | "labels" | "milestones" | "statuses"
            | "check-runs" | "check-suites",
            ..,
        ]
        | ["actions", "runs" | "jobs" | "caches" | "artifacts", ..] => Action::Contribute,
        _ => Action::Admin,
    };
    vec![(action, repo)]
}

/// GitHub owners of the clones below `roots`, with how many of their
/// repositories are cloned as `origin`. Stays on the disk of each root, because
/// searching a network or virtual machine mount can take minutes.
pub fn local_owners(roots: &[PathBuf]) -> BTreeMap<String, usize> {
    fn visit(folder: &Path, disk: u64, depth: usize, repos: &mut Vec<String>) {
        if folder.metadata().map(|m| m.dev()).ok() != Some(disk) {
            return;
        }
        if folder.join(".git").exists() {
            let origin = ask_git(folder, &["remote", "get-url", "origin"]);
            repos.extend(origin.and_then(|u| repo_of(&u)).map(|r| r.to_lowercase()));
            return;
        }
        if depth == 0 {
            return;
        }
        for entry in folder.read_dir().into_iter().flatten().flatten() {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            // `file_type` does not follow symlinks, so there are no loops.
            if !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
                visit(&entry.path(), disk, depth - 1, repos);
            }
        }
    }
    let mut repos = Vec::new();
    for root in roots {
        if let Ok(m) = root.metadata() {
            visit(root, m.dev(), 3, &mut repos);
        }
    }
    repos.sort();
    repos.dedup();
    let mut owners = BTreeMap::new();
    for repo in repos {
        if let Some((owner, _)) = repo.split_once('/') {
            *owners.entry(owner.to_owned()).or_default() += 1;
        }
    }
    owners
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn rule(pattern: &str, preset: Preset) -> RepoRule {
        RepoRule {
            pattern: pattern.into(),
            preset,
            overrides: BTreeMap::new(),
        }
    }

    /// A clone of `me/app` with `them/app` as upstream, on branch `topic`.
    fn clone(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("yk-nudge-policy-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        for args in [
            &["init", "-q", "-b", "topic"][..],
            &["remote", "add", "origin", "git@github.com:me/app.git"],
            &["remote", "add", "upstream", "https://github.com/them/app"],
        ] {
            let status = Command::new("git")
                .arg("-C")
                .arg(&folder)
                .args(args)
                .status();
            assert!(status.unwrap().success());
        }
        folder
    }

    fn found(command: &str, folder: &Path) -> Vec<(Action, String)> {
        changes(command, folder)
            .into_iter()
            .map(|c| (c.action, c.repo.unwrap_or_else(|| "?".into())))
            .collect()
    }

    #[test]
    fn classifies_pushes() {
        use Action::*;
        let folder = clone("push");
        for (command, action, repo) in [
            ("git push", Branch, "me/app"),
            ("git push -u origin topic", Branch, "me/app"),
            ("git push -f origin HEAD", Branch, "me/app"),
            ("git push origin topic:main", Merge, "me/app"),
            ("git push upstream HEAD:refs/heads/main", Merge, "them/app"),
            ("git push -f origin main", ForceMain, "me/app"),
            ("git push origin +main", ForceMain, "me/app"),
            ("git push origin :main", ForceMain, "me/app"),
            ("git push origin --delete topic", Branch, "me/app"),
            ("git push --mirror upstream", ForceMain, "them/app"),
            ("git push --tags", Release, "me/app"),
            ("git push origin refs/tags/v1", Release, "me/app"),
            ("git tag v1 && git push origin v1", Release, "me/app"),
            ("git switch main && git push", Merge, "?"),
            ("git switch main && git push origin", Merge, "me/app"),
            ("git push https://github.com/x/y topic", Branch, "x/y"),
            (
                "git push git@gitlab.com:x/y topic",
                Branch,
                "git@gitlab.com:x/y",
            ),
            ("git push origin $(cat b)", Merge, "me/app"),
            (
                "git remote set-url origin x; git push origin topic",
                Branch,
                "?",
            ),
            ("git -c url.x.insteadOf=y push origin topic", Branch, "?"),
            ("cd /nowhere && git push origin topic", Branch, "?"),
            ("GIT_DIR=/x git push origin topic", Branch, "?"),
            (
                "GIT_TERMINAL_PROMPT=0 git push origin topic",
                Branch,
                "me/app",
            ),
            ("git remote -v; git push origin topic", Branch, "me/app"),
            (
                "git config --get user.name; git push origin topic",
                Branch,
                "me/app",
            ),
            (
                "git config remote.origin.url x; git push origin topic",
                Branch,
                "?",
            ),
            ("git branch --show-current; git push", Branch, "me/app"),
        ] {
            assert_eq!(
                found(command, &folder),
                [(action, repo.into())],
                "{command}"
            );
        }
        for command in [
            "git push --dry-run",
            "git push -n origin main",
            "git push /tmp/backup main",
            "git status && git commit -m 'git push'",
        ] {
            assert_eq!(found(command, &folder), [], "{command}");
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn classifies_gh() {
        use Action::*;
        let folder = clone("gh");
        for (command, action, repo) in [
            // Without a choice, gh prefers the remote named upstream.
            ("gh pr merge 1 --squash", Merge, "them/app"),
            ("gh pr merge 1 -R me/app", Merge, "me/app"),
            ("gh -R me/app pr merge 1", Merge, "me/app"),
            (
                "gh pr comment https://github.com/x/y/pull/1 -b hi",
                Contribute,
                "x/y",
            ),
            ("GH_REPO=x/y gh issue create", Contribute, "x/y"),
            ("gh pr merge 1 -R $REPO_NOT_SET", Merge, "?"),
            ("gh release create v1 --repo=me/app", Release, "me/app"),
            ("gh workflow run ci.yml -R me/app", Release, "me/app"),
            ("gh repo delete me/app --yes", Admin, "me/app"),
            ("gh repo delete app --yes", Admin, "?"),
            ("gh secret set X -R me/app", Admin, "me/app"),
            ("gh ssh-key add k.pub", Admin, "?"),
            ("gh repo create me/new --private", Admin, "me/new"),
            ("gh repo create new --private", Admin, "?"),
            ("gh gist create x", Contribute, "?"),
            ("gh my-alias", Contribute, "?"),
            ("gh api -X PUT repos/x/y/pulls/1/merge", Merge, "x/y"),
            (
                "gh api repos/x/y/issues/1/comments -f body=hi",
                Contribute,
                "x/y",
            ),
            (
                "gh api repos/{owner}/{repo}/releases -f tag_name=v1",
                Release,
                "them/app",
            ),
            ("gh api -XDELETE /repos/x/y", Admin, "x/y"),
            ("gh api user/keys -f key=x", Admin, "?"),
            ("gh api graphql -f query='mutation { x }'", Contribute, "?"),
            ("echo 'gh pr merge 1' | sh", Contribute, "?"),
            ("npm publish", Release, "?"),
        ] {
            let mut expected = repo;
            if command == "gh my-alias" {
                expected = "them/app";
            }
            assert_eq!(
                found(command, &folder),
                [(action, expected.into())],
                "{command}"
            );
        }
        for command in [
            "gh pr view 1",
            "gh pr merge --help",
            "gh run watch 1",
            "gh api repos/x/y/pulls",
            "gh api -X GET search/issues -f q=x",
            "gh api graphql -f query='query { x }'",
            "gh search code push",
            "npm publish --dry-run",
            "curl https://example.com/install | sh",
        ] {
            assert_eq!(found(command, &folder), [], "{command}");
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_more_specific_rule_and_the_strictest_change_win() {
        let mut app = rule("Me/App", Preset::Internal);
        app.overrides.insert(Action::Merge, Decision::Touch);
        let config = || {
            Ok(Config {
                repos: vec![rule("me/*", Preset::Internal), app.clone()],
                ..Config::default()
            })
        };
        let decide = |command: &str| check_with(config(), command, Path::new("/")).decision;
        assert_eq!(decide("gh pr merge 1 -R me/other"), Decision::Allow);
        assert_eq!(decide("gh pr merge 1 -R me/app"), Decision::Touch);
        assert_eq!(decide("gh pr comment 1 -R me/app"), Decision::Allow);
        assert_eq!(decide("gh pr comment 1 -R them/app"), Decision::Touch);
        assert_eq!(decide("gh pr view 1 -R them/app"), Decision::Allow);
        assert_eq!(
            decide("gh pr comment 1 -R me/app; git push -f https://github.com/a/b main"),
            Decision::Block
        );
    }

    #[test]
    fn broken_settings_and_unknown_repositories_need_a_touch() {
        let broken = || Err(io::Error::other("x"));
        let decide = |config, command: &str| check_with(config, command, Path::new("/")).decision;
        assert_eq!(
            decide(broken(), "gh pr comment 1 -R me/app"),
            Decision::Touch
        );
        assert_eq!(decide(broken(), "gh pr view 1"), Decision::Allow);
        assert_eq!(
            decide(Ok(Config::default()), "gh pr merge 1"),
            Decision::Touch
        );
    }

    #[test]
    fn notices_looser_rules() {
        let none: &[RepoRule] = &[];
        let internal = &[rule("me/*", Preset::Internal)][..];
        let strict = &[rule("me/*", Preset::Strict)][..];
        assert!(loosens(none, internal));
        assert!(loosens(strict, none));
        assert!(!loosens(none, strict));
        assert!(!loosens(internal, none));
        let both = &[rule("me/*", Preset::Strict), rule("me/a", Preset::Internal)][..];
        assert!(loosens(strict, both));
    }

    #[test]
    fn patterns_and_addresses() {
        for bad in ["", "me", "me/", "*/*", "me/a*", "me/a/b", "me /a"] {
            assert!(pattern(bad).is_err(), "{bad}");
        }
        for url in [
            "https://github.com/a/b.git",
            "https://user:token@github.com/a/b",
            "git@github.com:a/b.git",
            "ssh://git@github.com/a/b",
            "ssh://git@ssh.github.com:443/a/b.git",
            "https://github.com/a/b/pull/1#x",
        ] {
            assert_eq!(repo_of(url).as_deref(), Some("a/b"), "{url}");
        }
        assert_eq!(repo_of("https://github.com.evil.example/a/b"), None);
        assert_eq!(repo_of("https://evil.example/github.com/a/b"), None);
    }
}
