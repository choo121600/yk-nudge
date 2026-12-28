//! Finds the programs a shell command would run, without running anything.
//! Values that are only known at run time are marked with [`UNKNOWN`].

use std::{
    collections::HashMap,
    env,
    path::{Path, PathBuf},
};

use brush_parser::{
    Parser, ParserOptions, SourceInfo,
    ast::{
        AndOr, AssignmentName, AssignmentValue, Command, CommandPrefixOrSuffixItem as Item,
        CompoundCommand, CompoundList, IoFileRedirectTarget, IoRedirect, Pipeline,
        SeparatorOperator, SimpleCommand, Word,
    },
    word::{self, Parameter, ParameterExpr, WordPiece, WordPieceWithSource},
};

/// Stands for the part of a word that is not known before the command runs.
/// No real argument can contain it.
pub const UNKNOWN: char = '\0';

const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];
/// Nested `sh -c` and `$(...)` deeper than this count as not understood.
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// The program, without its directory, and its arguments.
    pub words: Vec<String>,
    /// Variables set for this program only.
    pub vars: Vec<(String, String)>,
    /// Where it runs, or `None` if that is not known.
    pub folder: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Script {
    pub commands: Vec<Invocation>,
    /// Source text that could not be fully understood.
    pub unclear: Vec<String>,
}

pub fn parse(command: &str, folder: &Path) -> Script {
    let mut walker = Walker::default();
    let mut state = State {
        folder: Some(folder.to_owned()),
        vars: HashMap::new(),
    };
    walker.source(command, &mut state);
    walker.script
}

#[derive(Clone)]
struct State {
    folder: Option<PathBuf>,
    vars: HashMap<String, String>,
}

impl State {
    /// After code that may or may not have run, only what stayed the same is
    /// known.
    fn forget_changes(&mut self, before: &Self) {
        if self.folder != before.folder {
            self.folder = None;
        }
        for (name, value) in &mut self.vars {
            if before.vars.get(name) != Some(value) {
                *value = UNKNOWN.into();
            }
        }
    }

    fn var(&self, name: &str) -> String {
        self.vars
            .get(name)
            .cloned()
            .or_else(|| env::var(name).ok())
            .unwrap_or_else(|| UNKNOWN.into())
    }
}

#[derive(Default)]
struct Walker {
    script: Script,
    depth: usize,
}

impl Walker {
    fn source(&mut self, text: &str, state: &mut State) {
        let options = ParserOptions::default();
        let program =
            Parser::new(text.as_bytes(), &options, &SourceInfo::default()).parse_program();
        match program {
            Ok(program) if self.depth < MAX_DEPTH => {
                self.depth += 1;
                for list in &program.complete_commands {
                    self.list(list, state);
                }
                self.depth -= 1;
            }
            _ => self.script.unclear.push(text.to_owned()),
        }
    }

    fn list(&mut self, list: &CompoundList, state: &mut State) {
        for item in &list.0 {
            let background = matches!(item.1, SeparatorOperator::Async);
            let mut copy = state.clone();
            let state = if background { &mut copy } else { &mut *state };
            self.pipeline(&item.0.first, state);
            for next in &item.0.additional {
                let (AndOr::And(pipeline) | AndOr::Or(pipeline)) = next;
                self.pipeline(pipeline, state);
            }
        }
    }

    fn pipeline(&mut self, pipeline: &Pipeline, state: &mut State) {
        if let [command] = &pipeline.seq[..] {
            return self.command(command, state);
        }
        for command in &pipeline.seq {
            self.command(command, &mut state.clone());
        }
    }

    fn command(&mut self, command: &Command, state: &mut State) {
        match command {
            Command::Simple(simple) => self.simple(simple, state),
            Command::Compound(compound, redirects) => {
                let stdin = redirects
                    .iter()
                    .flat_map(|r| &r.0)
                    .fold(None, |stdin, r| self.redirect(r, state).or(stdin));
                if stdin.is_some_and(|s| !s.trim().is_empty()) {
                    // A shell inside could read it as commands.
                    self.script.unclear.push(compound.to_string());
                }
                self.compound(compound, state);
            }
            Command::Function(f) => self.compound(&f.body.0, &mut state.clone()),
            Command::ExtendedTest(test) => self.substitutions(&test.to_string(), state),
        }
    }

    fn compound(&mut self, compound: &CompoundCommand, state: &mut State) {
        let before = state.clone();
        match compound {
            CompoundCommand::BraceGroup(group) => return self.list(&group.0, state),
            CompoundCommand::Subshell(shell) => {
                return self.list(&shell.0, &mut state.clone());
            }
            CompoundCommand::Arithmetic(a) => self.substitutions(&a.expr.value, state),
            CompoundCommand::ArithmeticForClause(f) => {
                for e in [&f.initializer, &f.condition, &f.updater]
                    .into_iter()
                    .flatten()
                {
                    self.substitutions(&e.value, state);
                }
                self.list(&f.body.0, state);
            }
            CompoundCommand::ForClause(f) => {
                for value in f.values.iter().flatten() {
                    self.word(value, state);
                }
                state.vars.insert(f.variable_name.clone(), UNKNOWN.into());
                self.list(&f.body.0, state);
            }
            CompoundCommand::CaseClause(c) => {
                self.word(&c.value, state);
                for case in &c.cases {
                    if let Some(list) = &case.cmd {
                        self.list(list, state);
                    }
                }
            }
            CompoundCommand::IfClause(i) => {
                self.list(&i.condition, state);
                self.list(&i.then, state);
                for e in i.elses.iter().flatten() {
                    if let Some(condition) = &e.condition {
                        self.list(condition, state);
                    }
                    self.list(&e.body, state);
                }
            }
            CompoundCommand::WhileClause(w) | CompoundCommand::UntilClause(w) => {
                self.list(&w.0, state);
                self.list(&w.1.0, state);
            }
        }
        state.forget_changes(&before);
    }

    fn simple(&mut self, simple: &SimpleCommand, state: &mut State) {
        let mut vars = Vec::new();
        let mut words = Vec::new();
        let mut stdin = None;
        let items = |i: &SimpleCommand| -> (Vec<Item>, Vec<Item>) {
            (
                i.prefix.as_ref().map(|p| p.0.clone()).unwrap_or_default(),
                i.suffix.as_ref().map(|s| s.0.clone()).unwrap_or_default(),
            )
        };
        let (prefix, suffix) = items(simple);
        for item in &prefix {
            match item {
                Item::AssignmentWord(assignment, _) => {
                    let value = match &assignment.value {
                        AssignmentValue::Scalar(w) if !assignment.append => {
                            self.word(w, state).join(" ")
                        }
                        AssignmentValue::Scalar(w) => {
                            self.word(w, state);
                            UNKNOWN.into()
                        }
                        AssignmentValue::Array(values) => {
                            for (_, w) in values {
                                self.word(w, state);
                            }
                            UNKNOWN.into()
                        }
                    };
                    let (AssignmentName::VariableName(name)
                    | AssignmentName::ArrayElementName(name, _)) = &assignment.name;
                    vars.push((name.clone(), value));
                }
                Item::IoRedirect(r) => stdin = self.redirect(r, state).or(stdin),
                Item::Word(w) => words.extend(self.word(w, state)),
                Item::ProcessSubstitution(_, shell) => self.list(&shell.0, &mut state.clone()),
            }
        }
        let Some(name) = &simple.word_or_name else {
            state.vars.extend(vars);
            return;
        };
        words.extend(self.word(name, state));
        for item in &suffix {
            match item {
                Item::AssignmentWord(_, w) | Item::Word(w) => words.extend(self.word(w, state)),
                Item::IoRedirect(r) => stdin = self.redirect(r, state).or(stdin),
                Item::ProcessSubstitution(_, shell) => {
                    self.list(&shell.0, &mut state.clone());
                    words.push(UNKNOWN.into());
                }
            }
        }
        self.run(words, vars, stdin, state);
    }

    /// Returns the text a here-document or here-string feeds to the command.
    fn redirect(&mut self, redirect: &IoRedirect, state: &mut State) -> Option<String> {
        match redirect {
            IoRedirect::File(_, _, target) => {
                match target {
                    IoFileRedirectTarget::Filename(w) | IoFileRedirectTarget::Duplicate(w) => {
                        self.word(w, state);
                    }
                    IoFileRedirectTarget::ProcessSubstitution(_, shell) => {
                        self.list(&shell.0, &mut state.clone());
                    }
                    IoFileRedirectTarget::Fd(_) => {}
                }
                None
            }
            IoRedirect::HereDocument(_, doc) => {
                if doc.requires_expansion {
                    self.substitutions(&doc.doc.value, state);
                }
                Some(doc.doc.value.clone())
            }
            IoRedirect::HereString(_, w) => Some(self.word(w, state).join(" ")),
            IoRedirect::OutputAndError(w, _) => {
                self.word(w, state);
                None
            }
        }
    }

    /// Follows `$(...)` in text where quotes have no meaning.
    fn substitutions(&mut self, text: &str, state: &mut State) {
        if text.contains("$(") || text.contains('`') || text.contains("${") {
            let quoted = format!("\"{}\"", text.replace('"', "\\\""));
            self.word(&Word::new(&quoted), state);
        }
    }

    fn word(&mut self, word: &Word, state: &mut State) -> Vec<String> {
        let Ok(pieces) = word::parse(&word.value, &ParserOptions::default()) else {
            self.script.unclear.push(word.value.clone());
            return vec![UNKNOWN.into()];
        };
        let mut words = vec![String::new()];
        self.pieces(&pieces, false, &word.value, &mut words, state);
        // An unquoted empty variable is no argument at all.
        if words.len() == 1 && words[0].is_empty() && !word.value.contains(['"', '\'']) {
            words.clear();
        }
        words
    }

    fn pieces(
        &mut self,
        pieces: &[WordPieceWithSource],
        quoted: bool,
        source: &str,
        words: &mut Vec<String>,
        state: &mut State,
    ) {
        for piece in pieces {
            let text = match &piece.piece {
                WordPiece::Text(t) | WordPiece::SingleQuotedText(t) => t.clone(),
                WordPiece::AnsiCQuotedText(t) if !t.contains('\\') => t.clone(),
                WordPiece::EscapeSequence(t) => match t.strip_prefix('\\') {
                    Some("\n") => String::new(),
                    Some(c) => c.to_owned(),
                    None => t.clone(),
                },
                WordPiece::DoubleQuotedSequence(inner)
                | WordPiece::GettextDoubleQuotedSequence(inner) => {
                    self.pieces(inner, true, source, words, state);
                    continue;
                }
                WordPiece::TildePrefix(user) if user.is_empty() => state.var("HOME"),
                WordPiece::CommandSubstitution(inner) => {
                    self.source(inner, &mut state.clone());
                    UNKNOWN.into()
                }
                WordPiece::BackquotedCommandSubstitution(inner) => {
                    self.source(&inner.replace("\\`", "`"), &mut state.clone());
                    UNKNOWN.into()
                }
                WordPiece::ParameterExpansion(ParameterExpr::Parameter {
                    parameter: Parameter::Named(name),
                    indirect: false,
                }) => {
                    let value = state.var(name);
                    if !quoted && value.contains(char::is_whitespace) {
                        let mut parts = value.split_whitespace();
                        if let Some(first) = parts.next() {
                            words.last_mut().expect("never empty").push_str(first);
                        }
                        words.extend(parts.map(str::to_owned));
                        continue;
                    }
                    value
                }
                WordPiece::ParameterExpansion(_) | WordPiece::ArithmeticExpression(_) => {
                    if source.contains("$(") || source.contains('`') {
                        self.script.unclear.push(source.to_owned());
                    }
                    UNKNOWN.into()
                }
                WordPiece::AnsiCQuotedText(_) | WordPiece::TildePrefix(_) => UNKNOWN.into(),
            };
            words.last_mut().expect("never empty").push_str(&text);
        }
    }

    /// Records a program, looking through the ones that only start another.
    fn run(
        &mut self,
        mut words: Vec<String>,
        mut vars: Vec<(String, String)>,
        stdin: Option<String>,
        state: &mut State,
    ) {
        loop {
            let Some(first) = words.first() else {
                return;
            };
            let program = first.rsplit('/').next().unwrap_or(first).to_owned();
            let skip = match program.as_str() {
                "cd" | "pushd" | "popd" => {
                    let target = words[1..].iter().find(|w| !w.starts_with('-') || *w == "-");
                    state.folder = match target.map(String::as_str) {
                        _ if program == "popd" => None,
                        Some("-") => None,
                        Some(t) if t.contains(UNKNOWN) => None,
                        Some(t) => state.folder.as_ref().map(|f| f.join(t)),
                        None => env::var_os("HOME").map(PathBuf::from),
                    };
                    return;
                }
                "export" | "declare" | "local" | "typeset" | "readonly" => {
                    for w in &words[1..] {
                        if let Some((name, value)) = w.split_once('=') {
                            state.vars.insert(name.into(), value.into());
                        }
                    }
                    return;
                }
                "read" | "mapfile" | "readarray" | "unset" => {
                    for w in &words[1..] {
                        state.vars.insert(w.clone(), UNKNOWN.into());
                    }
                    return;
                }
                "command" if words.get(1).is_some_and(|w| w == "-v" || w == "-V") => return,
                "command" | "builtin" | "exec" | "nohup" | "time" | "noglob" | "then" => {
                    options(&words, &["-a", "-f", "-o"])
                }
                "sudo" | "doas" => options(&words, &["-u", "-g", "-h", "-p", "-C", "-D"]),
                "nice" => options(&words, &["-n"]),
                "caffeinate" => options(&words, &["-t", "-w"]),
                "timeout" | "gtimeout" => options(&words, &["-s", "-k"]) + 1,
                "env" => {
                    let mut i = options(&words, &["-u", "-C", "-P"]);
                    if words[..i]
                        .iter()
                        .any(|w| w.starts_with("-S") || w.starts_with("--split"))
                    {
                        self.script.unclear.push(words.join(" "));
                        return;
                    }
                    while let Some((name, value)) = words.get(i).and_then(|w| w.split_once('=')) {
                        vars.push((name.into(), value.into()));
                        i += 1;
                    }
                    i
                }
                "xargs" => {
                    let i = options(
                        &words,
                        &["-I", "-n", "-P", "-L", "-d", "-s", "-a", "-E", "-J", "-R"],
                    );
                    // The arguments read from its input.
                    words.push(UNKNOWN.into());
                    i
                }
                "find" => {
                    for (i, w) in words.iter().enumerate() {
                        if matches!(w.as_str(), "-exec" | "-execdir" | "-ok") {
                            let command = words[i + 1..]
                                .iter()
                                .take_while(|w| *w != ";" && *w != "+")
                                .map(|w| w.replace("{}", "\0"))
                                .collect();
                            self.run(command, vars.clone(), None, &mut state.clone());
                        }
                    }
                    return;
                }
                "eval" => return self.source(&words[1..].join(" "), state),
                shell if SHELLS.contains(&shell) => {
                    let mut state = state.clone();
                    state.vars.extend(vars);
                    let flag = words[1..]
                        .iter()
                        .take_while(|w| w.starts_with(['-', '+']))
                        .position(|w| !w.starts_with("--") && w.contains('c'));
                    if let Some(i) = flag {
                        if let Some(script) = words.get(i + 2) {
                            self.source(script, &mut state);
                        }
                    } else if words[1..].iter().all(|w| w.starts_with('-')) {
                        match stdin {
                            Some(script) => self.source(&script, &mut state),
                            // It reads its commands from a pipe.
                            None => self.script.unclear.push(PIPED_SHELL.into()),
                        }
                    }
                    return;
                }
                _ => {
                    words[0] = program;
                    self.script.commands.push(Invocation {
                        words,
                        vars,
                        folder: state.folder.clone(),
                    });
                    return;
                }
            };
            words.drain(..skip.min(words.len()));
        }
    }
}

/// Reported for a shell that reads its commands from a pipe.
pub const PIPED_SHELL: &str = "| sh";

/// The number of leading words that are the program and its options.
fn options(words: &[String], with_value: &[&str]) -> usize {
    let mut i = 1;
    while let Some(w) = words.get(i).filter(|w| w.starts_with('-')) {
        i += 1;
        if w == "--" {
            break;
        }
        if with_value.contains(&w.as_str()) {
            i += 1;
        }
    }
    i.min(words.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(command: &str) -> Vec<String> {
        let script = parse(command, Path::new("/start"));
        assert!(script.unclear.is_empty(), "{command}: {:?}", script.unclear);
        script
            .commands
            .iter()
            .map(|c| c.words.join(" ").replace(UNKNOWN, "?"))
            .collect()
    }

    #[test]
    fn finds_commands_wherever_they_run() {
        for command in [
            "gh pr merge 1",
            "true && /opt/homebrew/bin/gh pr merge 1",
            "if true; then gh pr merge 1; fi",
            "for i in 1; do gh pr merge 1; done",
            "echo $(gh pr merge 1)",
            "echo \"`gh pr merge 1`\"",
            "bash -lc 'gh pr merge 1'",
            "sh -c \"sh -c 'gh pr merge 1'\"",
            "eval 'gh pr merge 1'",
            "bash <<'EOF'\ngh pr merge 1\nEOF",
            "env A=b timeout -k 5 10 gh pr merge 1",
            "sudo -u me nohup gh pr merge 1 &",
            "(cd /x; gh pr merge 1) | cat",
            "f() { gh pr merge 1; }; f",
            "cat <<EOF\nit's $(gh pr merge 1)\nEOF",
            "N=1; gh pr merge $N",
            "gh pr 'mer'ge \"1\"",
            "gh pr \\\n  merge 1",
            "diff <(gh pr merge 1) x",
        ] {
            assert!(
                lines(command).contains(&"gh pr merge 1".into()),
                "{command}: {:?}",
                lines(command)
            );
        }
    }

    #[test]
    fn mentioned_commands_are_not_run() {
        for command in [
            "git commit -m 'gh pr merge 1; git push'",
            "echo gh pr merge 1 # gh pr merge 1",
            "cat <<'EOF'\n$(gh pr merge 1)\nEOF",
            "command -v gh",
            "ssh host 'gh pr merge 1'",
        ] {
            assert!(
                lines(command).iter().all(|l| !l.starts_with("gh ")),
                "{command}"
            );
        }
    }

    #[test]
    fn values_from_run_time_are_unknown() {
        assert_eq!(lines("gh pr merge $(cat n)")[1], "gh pr merge ?");
        assert_eq!(lines("for r in a b; do gh x $r; done"), ["gh x ?"]);
        assert_eq!(lines("X=1; if y; then X=2; fi; gh $X")[1], "gh ?");
        assert_eq!(lines("ls | xargs -n 1 gh pr merge")[1], "gh pr merge ?");
    }

    #[test]
    fn follows_the_folder() {
        let folder = |command| {
            let script = parse(command, Path::new("/start"));
            script.commands.last().unwrap().folder.clone()
        };
        assert_eq!(folder("cd a && gh x"), Some("/start/a".into()));
        assert_eq!(folder("(cd a); gh x"), Some("/start".into()));
        assert_eq!(folder("cd /b; cd c; gh x"), Some("/b/c".into()));
        assert_eq!(folder("cd $(pick); gh x"), None);
        assert_eq!(folder("if y; then cd a; fi; gh x"), None);
    }

    #[test]
    fn reports_what_it_cannot_follow() {
        for command in ["gh pr merge 1 'open", "curl x | sh", "env -S 'gh x'"] {
            let script = parse(command, Path::new("/"));
            assert!(!script.unclear.is_empty(), "{command}");
        }
    }
}
