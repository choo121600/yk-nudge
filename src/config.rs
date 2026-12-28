//! User settings in `~/.config/yk-nudge/config.toml`. A file rather than
//! environment variables, so GUI apps and terminals see the same settings.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use toml_edit::{Array, DocumentMut, Item, Table, value};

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
}

impl Config {
    pub fn load() -> io::Result<Self> {
        Self::from_document(&read_document(&path()?)?)
    }

    fn from_document(doc: &DocumentMut) -> io::Result<Self> {
        Ok(Self {
            mute: rules(doc.get("mute"))?,
        })
    }

    /// Whether a rule covers any of `commands`.
    pub fn is_muted(&self, commands: &[String]) -> bool {
        self.mute
            .iter()
            .any(|rule| commands.iter().any(|c| matches(rule, c)))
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

/// Add or remove a mute rule, keeping the rest of the file as written.
/// Returns whether the file changed.
pub fn set_muted(rule: &str, muted: bool) -> io::Result<bool> {
    let path = path()?;
    let mut doc = read_document(&path)?;
    if !update(&mut doc, rule, muted)? {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&path, doc.to_string())?;
    Ok(true)
}

fn update(doc: &mut DocumentMut, rule: &str, muted: bool) -> io::Result<bool> {
    let rule = rule.split_whitespace().collect::<Vec<_>>().join(" ");
    if rule.is_empty() {
        return Err(io::Error::other("the command is empty"));
    }
    let config = Config::from_document(doc)?;
    edit_rules(doc.as_table_mut(), &config.mute, rule, muted)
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
        assert!(update(&mut doc, "git  commit", true).unwrap());
        assert!(!update(&mut doc, "git commit", true).unwrap());
        assert_eq!(
            Config::from_document(&doc).unwrap().mute,
            ["ssh", "git commit"]
        );
        assert!(update(&mut doc, "ssh", false).unwrap());
        assert!(update(&mut doc, "git commit", false).unwrap());
        assert_eq!(doc.to_string(), "# mine\nother = 1\n");
    }

    #[test]
    fn rejects_malformed_mute() {
        for text in ["mute = \"git\"", "mute = [1]", "mute = [\"\"]"] {
            let doc = text.parse().unwrap();
            assert!(Config::from_document(&doc).is_err(), "{text}");
        }
    }
}
