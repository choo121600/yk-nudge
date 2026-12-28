//! User settings in `~/.config/yk-nudge/config.toml`. A file rather than
//! environment variables, so GUI apps and terminals see the same settings.

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use crate::policy::{self, Action, Decision, Preset, RepoRule};

/// git options that take their value as a separate argument.
const GIT_VALUE_OPTIONS: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--config-env",
];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// Commands that never show a notice, e.g. `git commit`.
    pub mute: Vec<String>,
    /// Commands muted only in some folders, on top of `mute`.
    pub folders: Vec<Folder>,
    /// Public key file of the security key that approves commands.
    pub approval_key: Option<String>,
    /// Which commands need approval, by repository.
    pub repos: Vec<RepoRule>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Folder {
    /// Absolute or starting with `~`; includes everything below it.
    pub path: String,
    pub mute: Vec<String>,
}

impl Config {
    pub fn load() -> io::Result<Self> {
        Self::from_document(&read_document(&path()?)?)
    }

    fn from_document(doc: &DocumentMut) -> io::Result<Self> {
        let folders = match doc.get("folder") {
            None => Vec::new(),
            Some(item) => item
                .as_array_of_tables()
                .ok_or_else(|| io::Error::other("`folder` must be written as [[folder]]"))?
                .iter()
                .map(|table| {
                    let path = table
                        .get("path")
                        .and_then(Item::as_str)
                        .filter(|p| expand(p).is_absolute())
                        .ok_or_else(|| {
                            io::Error::other(
                                "each [[folder]] needs a `path` that is absolute or starts with ~/",
                            )
                        })?;
                    Ok(Folder {
                        path: path.to_owned(),
                        mute: rules(table.get("mute"))?,
                    })
                })
                .collect::<io::Result<_>>()?,
        };
        let approval_key = doc
            .get("approval_key")
            .map(|item| {
                item.as_str()
                    .filter(|p| expand(p).is_absolute())
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        io::Error::other(
                            "`approval_key` must be a path that is absolute or starts with ~/",
                        )
                    })
            })
            .transpose()?;
        Ok(Self {
            mute: rules(doc.get("mute"))?,
            folders,
            approval_key,
            repos: repo_rules(doc)?,
        })
    }

    /// Whether a rule covers any of `commands` run in `folder`.
    pub fn is_muted(&self, commands: &[String], folder: Option<&Path>) -> bool {
        let covers = |mute: &[String]| {
            mute.iter()
                .any(|rule| commands.iter().any(|c| matches(rule, c)))
        };
        covers(&self.mute)
            || folder.is_some_and(|folder| {
                self.folders
                    .iter()
                    .any(|f| folder.starts_with(resolve(&f.path)) && covers(&f.mute))
            })
    }
}

fn rules(item: Option<&Item>) -> io::Result<Vec<String>> {
    let Some(item) = item else {
        return Ok(Vec::new());
    };
    let invalid = || io::Error::other("`mute` must be an array of non-empty strings");
    item.as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(invalid)
        })
        .collect()
}

fn repo_rules(doc: &DocumentMut) -> io::Result<Vec<RepoRule>> {
    let Some(item) = doc.get("repo") else {
        return Ok(Vec::new());
    };
    let tables = item
        .as_array_of_tables()
        .ok_or_else(|| io::Error::other("`repo` must be written as [[repo]]"))?;
    let mut rules: Vec<RepoRule> = Vec::new();
    for table in tables {
        let text = |key: &str| table.get(key).and_then(Item::as_str);
        let pattern = policy::pattern(text("match").unwrap_or_default())?;
        if rules
            .iter()
            .any(|r| r.pattern.eq_ignore_ascii_case(&pattern))
        {
            return Err(io::Error::other(format!("two rules for {pattern}")));
        }
        let preset = text("preset").and_then(Preset::from_name).ok_or_else(|| {
            io::Error::other(format!(
                "{pattern}: `preset` must be internal, external or strict"
            ))
        })?;
        let mut overrides = BTreeMap::new();
        for (key, item) in table {
            if matches!(key, "match" | "preset") {
                continue;
            }
            // A misspelled key must not silently allow anything.
            let action = Action::from_name(key)
                .ok_or_else(|| io::Error::other(format!("{pattern}: unknown setting `{key}`")))?;
            let decision = item.as_str().and_then(Decision::from_name).ok_or_else(|| {
                io::Error::other(format!("{pattern}: `{key}` must be allow, touch or block"))
            })?;
            overrides.insert(action, decision);
        }
        rules.push(RepoRule {
            pattern,
            preset,
            overrides,
        });
    }
    Ok(rules)
}

/// Replaces all repository rules, keeping the rest of the file as written.
/// `approve` is asked first if this allows more than before.
pub fn set_repo_rules(
    rules: &[RepoRule],
    approve: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<()> {
    let path = path()?;
    let mut doc = read_document(&path)?;
    let original = doc.to_string();
    if let Some(what) = replace_repo_rules(&mut doc, rules)? {
        approve(&what)?;
        if read_document(&path)?.to_string() != original {
            return Err(io::Error::other(
                "the settings file changed in the meantime; try again",
            ));
        }
    }
    write_document(&path, &doc)
}

/// Returns what to approve, if the new rules allow more than the old ones.
fn replace_repo_rules(doc: &mut DocumentMut, rules: &[RepoRule]) -> io::Result<Option<String>> {
    let before = Config::from_document(doc)?.repos;
    let named = |rules: &[RepoRule], pattern: &str| {
        rules
            .iter()
            .any(|r| r.pattern.eq_ignore_ascii_case(pattern))
    };
    let mut changes = Vec::new();
    for old in before.iter().filter(|r| !named(rules, &r.pattern)) {
        update_repo_rule(doc, &old.pattern, None)?;
        changes.push(format!("remove {}", old.pattern));
    }
    for (i, rule) in rules.iter().enumerate() {
        let pattern = policy::pattern(&rule.pattern)?;
        if named(&rules[..i], &pattern) {
            return Err(io::Error::other(format!("two rules for {pattern}")));
        }
        if before.contains(rule) {
            continue;
        }
        let mut change = format!("{pattern} = {}", rule.preset.name());
        for (action, decision) in &rule.overrides {
            change.push_str(&format!(" {}={}", action.name(), decision.name()));
        }
        changes.push(change);
        update_repo_rule(doc, &pattern, Some((rule.preset, rule.overrides.clone())))?;
    }
    let after = Config::from_document(doc)?.repos;
    Ok(policy::loosens(&before, &after).then(|| format!("yk-nudge rules: {}", changes.join(", "))))
}

fn update_repo_rule(
    doc: &mut DocumentMut,
    pattern: &str,
    rule: Option<(Preset, BTreeMap<Action, Decision>)>,
) -> io::Result<()> {
    let tables = doc
        .entry("repo")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| io::Error::other("`repo` must be written as [[repo]]"))?;
    let index = tables.iter().position(|t| {
        t.get("match")
            .and_then(Item::as_str)
            .is_some_and(|m| m.trim().eq_ignore_ascii_case(pattern))
    });
    match (index, rule) {
        (Some(i), None) => {
            tables.remove(i);
        }
        (None, None) => {}
        (index, Some((preset, overrides))) => {
            let index = index.unwrap_or_else(|| {
                let mut table = Table::new();
                table.insert("match", value(pattern));
                tables.push(table);
                tables.len() - 1
            });
            let table = tables.get_mut(index).expect("index is in range");
            table.insert("preset", value(preset.name()));
            for action in Action::ALL {
                match overrides.get(&action) {
                    // Only what differs from the preset is worth writing.
                    Some(d) if *d != preset.decide(action) => {
                        table.insert(action.name(), value(d.name()));
                    }
                    _ => {
                        table.remove(action.name());
                    }
                }
            }
        }
    }
    if tables.is_empty() {
        doc.remove("repo");
    }
    Ok(())
}

/// Sets the key that approves commands. `approve` is asked first, with the
/// key used so far, if there is one.
pub fn set_approval_key(key: &str, approve: impl FnOnce(&str) -> io::Result<()>) -> io::Result<()> {
    let key = folder_name(key)?;
    crate::approve::read_key(&expand(&key))?;
    let path = path()?;
    let mut doc = read_document(&path)?;
    let current = Config::from_document(&doc)?.approval_key;
    if current.as_deref() == Some(key.as_str()) {
        return Ok(());
    }
    if current.is_some() {
        approve(&format!("yk-nudge rule: approve with {key}"))?;
    }
    doc.insert("approval_key", value(key));
    write_document(&path, &doc)
}

fn write_document(path: &Path, doc: &DocumentMut) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, doc.to_string())
}

fn home() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), home()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => path.into(),
    }
}

/// The real location, since processes report their folder without symlinks.
fn resolve(path: &str) -> PathBuf {
    let path = expand(path);
    path.canonicalize().unwrap_or(path)
}

/// How a folder is written to the settings file: absolute, with `~` for home.
pub fn folder_name(path: &str) -> io::Result<String> {
    let path = std::path::absolute(expand(path))?;
    // Rebuilt from its components, which drops a trailing slash.
    let path: PathBuf = path.components().collect();
    let short = home().and_then(|h| Some(Path::new("~").join(path.strip_prefix(h).ok()?)));
    let name: PathBuf = short.unwrap_or(path).components().collect();
    name.into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("the folder name is not valid UTF-8"))
}

/// Whether `command` starts with the words of `rule`, ignoring the program's
/// directory and git's global options.
fn matches(rule: &str, command: &str) -> bool {
    let command = words(command);
    let rule = words(rule);
    !rule.is_empty() && command.starts_with(&rule)
}

fn words(command: &str) -> Vec<&str> {
    let mut it = command.split_whitespace().peekable();
    let Some(program) = it.next() else {
        return Vec::new();
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    let mut out = vec![program];
    if program == "git" {
        while let Some(option) = it.next_if(|a| a.starts_with('-')) {
            if GIT_VALUE_OPTIONS.contains(&option) {
                it.next();
            }
        }
    }
    out.extend(it);
    out
}

pub fn path() -> io::Result<PathBuf> {
    let set = |name| {
        env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    set("XDG_CONFIG_HOME")
        .or_else(|| set("HOME").map(|h| h.join(".config")))
        .map(|d| d.join("yk-nudge/config.toml"))
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

fn read_document(path: &Path) -> io::Result<DocumentMut> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    text.parse()
        .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))
}

/// Add or remove a mute rule, for one folder or everywhere, keeping the rest
/// of the file as written. Returns whether the file changed.
pub fn set_muted(rule: &str, folder: Option<&str>, muted: bool) -> io::Result<bool> {
    let folder = folder.map(folder_name).transpose()?;
    if let Some(f) = folder.as_deref().filter(|f| muted && !expand(f).is_dir()) {
        return Err(io::Error::other(format!("{f} is not a folder")));
    }
    let path = path()?;
    let mut doc = read_document(&path)?;
    if !update(&mut doc, rule, folder.as_deref(), muted)? {
        return Ok(false);
    }
    write_document(&path, &doc)?;
    Ok(true)
}

fn update(
    doc: &mut DocumentMut,
    rule: &str,
    folder: Option<&str>,
    muted: bool,
) -> io::Result<bool> {
    let rule = rule.split_whitespace().collect::<Vec<_>>().join(" ");
    if rule.is_empty() {
        return Err(io::Error::other("the command is empty"));
    }
    let config = Config::from_document(doc)?;
    let Some(folder) = folder else {
        return edit_rules(doc.as_table_mut(), &config.mute, rule, muted);
    };

    let index = config
        .folders
        .iter()
        .position(|f| resolve(&f.path) == resolve(folder));
    if index.is_none() && !muted {
        return Ok(false);
    }
    let tables = doc
        .entry("folder")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| io::Error::other("`folder` must be written as [[folder]]"))?;
    let index = index.unwrap_or_else(|| {
        let mut table = Table::new();
        table.insert("path", value(folder));
        tables.push(table);
        tables.len() - 1
    });
    let current = config.folders.get(index).map_or(&[][..], |f| &f.mute);
    let table = tables.get_mut(index).expect("index is in range");
    let changed = edit_rules(table, current, rule, muted)?;
    if changed && !table.contains_key("mute") {
        tables.remove(index);
    }
    if tables.is_empty() {
        doc.remove("folder");
    }
    Ok(changed)
}

fn edit_rules(
    table: &mut Table,
    current: &[String],
    rule: String,
    muted: bool,
) -> io::Result<bool> {
    if current.contains(&rule) == muted {
        return Ok(false);
    }
    let rules = table
        .entry("mute")
        .or_insert_with(|| value(Array::new()))
        .as_array_mut()
        .ok_or_else(|| io::Error::other("`mute` must be an array"))?;
    if muted {
        rules.push(rule);
    } else {
        rules.retain(|v| v.as_str() != Some(rule.as_str()));
    }
    if rules.is_empty() {
        table.insert("mute", Item::None);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_match_whole_leading_words() {
        assert!(matches("git commit", "git commit -m wip"));
        assert!(matches("git", "/opt/homebrew/bin/git push"));
        assert!(matches(
            "git commit",
            "git -C /repo -c a=b --no-pager commit"
        ));
        assert!(!matches("git commit", "git commit-tree HEAD"));
        assert!(!matches("git commit", "git push origin commit"));
        assert!(!matches("ssh", "ssh-keygen -Y sign"));
        assert!(!matches("", "git push"));
    }

    #[test]
    fn updates_keep_comments_and_other_settings() {
        let mut doc: DocumentMut = "# mine\nother = 1\nmute = [\"ssh\"]\n".parse().unwrap();
        assert!(update(&mut doc, "git  commit", None, true).unwrap());
        assert!(!update(&mut doc, "git commit", None, true).unwrap());
        assert_eq!(
            Config::from_document(&doc).unwrap().mute,
            ["ssh", "git commit"]
        );
        assert!(update(&mut doc, "ssh", None, false).unwrap());
        assert!(update(&mut doc, "git commit", None, false).unwrap());
        assert_eq!(doc.to_string(), "# mine\nother = 1\n");
    }

    #[test]
    fn folder_rules_are_added_and_removed() {
        let mut doc = DocumentMut::new();
        assert!(update(&mut doc, "git push", Some("/x/a"), true).unwrap());
        assert!(update(&mut doc, "git commit", Some("/x/a"), true).unwrap());
        assert!(!update(&mut doc, "git commit", Some("/x/a"), true).unwrap());
        assert!(update(&mut doc, "ssh", None, true).unwrap());
        // Read back as text: a top-level key must not end up inside a folder.
        let mut doc: DocumentMut = doc.to_string().parse().unwrap();
        assert_eq!(
            Config::from_document(&doc).unwrap(),
            Config {
                mute: vec!["ssh".into()],
                folders: vec![Folder {
                    path: "/x/a".into(),
                    mute: vec!["git push".into(), "git commit".into()],
                }],
                approval_key: None,
                repos: Vec::new(),
            }
        );
        assert!(!update(&mut doc, "ssh", Some("/x/a"), false).unwrap());
        assert!(!update(&mut doc, "git push", Some("/x/b"), false).unwrap());
        assert!(update(&mut doc, "git push", Some("/x/a"), false).unwrap());
        assert!(update(&mut doc, "git commit", Some("/x/a"), false).unwrap());
        assert_eq!(doc.to_string().trim(), "mute = [\"ssh\"]");
    }

    #[test]
    fn folder_rules_cover_only_that_folder_and_below() {
        let doc = "[[folder]]\npath = \"/x/a\"\nmute = [\"git pull\"]\n"
            .parse()
            .unwrap();
        let config = Config::from_document(&doc).unwrap();
        let pull = ["git fetch".to_owned(), "git pull origin".to_owned()];
        let muted = |folder| config.is_muted(&pull, folder);
        assert!(muted(Some(Path::new("/x/a"))));
        assert!(muted(Some(Path::new("/x/a/repo"))));
        assert!(!muted(Some(Path::new("/x/ab"))));
        assert!(!muted(None));
        assert!(!config.is_muted(&pull[..1], Some(Path::new("/x/a"))));
    }

    #[test]
    fn folder_names_are_short_and_round_trip() {
        let home = home().unwrap();
        let name = folder_name(&format!("{}/a b/", home.display())).unwrap();
        assert_eq!(name, "~/a b");
        assert_eq!(expand(&name), home.join("a b"));
        assert_eq!(folder_name("~").unwrap(), "~");
        assert_eq!(expand("~other/a"), Path::new("~other/a"));
    }

    #[test]
    fn saving_rules_asks_only_when_they_allow_more() {
        let rule = |pattern: &str, preset, overrides: &[(Action, Decision)]| RepoRule {
            pattern: pattern.into(),
            preset,
            overrides: overrides.iter().copied().collect(),
        };
        let mut doc: DocumentMut = "# mine\nmute = [\"ssh\"]\n".parse().unwrap();
        let internal = rule("me/*", Preset::Internal, &[]);
        let strict = rule("me/app", Preset::Strict, &[]);
        let both = [internal.clone(), strict.clone()];

        let asked = replace_repo_rules(&mut doc, &both).unwrap();
        let what = "yk-nudge rules: me/* = internal, me/app = strict";
        assert_eq!(asked.as_deref(), Some(what));
        assert_eq!(replace_repo_rules(&mut doc, &both).unwrap(), None);

        let careful = rule(
            "me/*",
            Preset::Internal,
            &[(Action::Merge, Decision::Touch)],
        );
        let tighter = [careful, strict];
        assert_eq!(replace_repo_rules(&mut doc, &tighter).unwrap(), None);
        assert_eq!(Config::from_document(&doc).unwrap().repos, tighter);
        assert!(doc.to_string().starts_with("# mine\nmute = [\"ssh\"]\n"));

        // Without its own rule, the strict repository falls back to `me/*`.
        let asked = replace_repo_rules(&mut doc, &tighter[..1]).unwrap();
        assert_eq!(asked.as_deref(), Some("yk-nudge rules: remove me/app"));

        let twice = [internal.clone(), rule("ME/*", Preset::Strict, &[])];
        assert!(replace_repo_rules(&mut doc, &twice).is_err());
    }

    #[test]
    fn repository_rules_round_trip_and_keep_the_rest() {
        let mut doc: DocumentMut = "# mine\nmute = [\"ssh\"]\n".parse().unwrap();
        let overrides = BTreeMap::from([
            (Action::Merge, Decision::Touch),
            (Action::Release, Decision::Touch), // same as the preset
        ]);
        update_repo_rule(&mut doc, "me/*", Some((Preset::Internal, overrides))).unwrap();
        assert_eq!(
            Config::from_document(&doc).unwrap().repos,
            [RepoRule {
                pattern: "me/*".into(),
                preset: Preset::Internal,
                overrides: BTreeMap::from([(Action::Merge, Decision::Touch)]),
            }]
        );
        let strict = Some((Preset::Strict, BTreeMap::new()));
        update_repo_rule(&mut doc, "ME/*", strict).unwrap();
        let repos = Config::from_document(&doc).unwrap().repos;
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].preset, Preset::Strict);
        assert!(repos[0].overrides.is_empty());
        update_repo_rule(&mut doc, "me/*", None).unwrap();
        assert_eq!(doc.to_string(), "# mine\nmute = [\"ssh\"]\n");
    }

    #[test]
    fn rejects_malformed_settings() {
        for text in [
            "mute = \"git\"",
            "mute = [1]",
            "mute = [\"\"]",
            "folder = 1",
            "approval_key = 1",
            "[[repo]]\npreset = \"internal\"",
            "[[repo]]\nmatch = \"me\"\npreset = \"internal\"",
            "[[repo]]\nmatch = \"me/*\"",
            "[[repo]]\nmatch = \"me/*\"\npreset = \"internal\"\nmerges = \"touch\"",
            "[[repo]]\nmatch = \"me/*\"\npreset = \"internal\"\nmerge = \"ask\"",
            "[[repo]]\nmatch = \"me/*\"\npreset = \"strict\"\n[[repo]]\nmatch = \"ME/*\"\npreset = \"internal\"",
            "approval_key = \"relative.pub\"",
            "[[folder]]\nmute = [\"git\"]",
            "[[folder]]\npath = \"relative\"",
        ] {
            let doc = text.parse().unwrap();
            assert!(Config::from_document(&doc).is_err(), "{text}");
        }
    }
}
