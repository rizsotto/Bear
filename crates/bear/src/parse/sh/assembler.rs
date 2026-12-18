// SPDX-License-Identifier: GPL-3.0-or-later

//! Gives each [`Unit`] of the shell text a meaning, as a streaming
//! iterator of [`Event`]s. The assembler owns all interpreter state: the
//! working directory (driven by `cd`, `pushd` and `popd`, the last two
//! also standing for the recursive-make `Entering/Leaving directory`
//! lines) and the per-command environment overlay. It builds the
//! [`intercept::Execution`] values.
//!
//! A command becomes an event the moment it arrives; nothing is held back.
//! A command Bear cannot read in full is skipped alone: one with a
//! parameter expansion whose name is not known, a substitution, or a
//! glob in the executable. The variable table holds only names whose
//! value is fully known, and anything doubtful makes a name unknown. A
//! directory Bear cannot follow is `Unknown`, and every command that would
//! give an execution is skipped until a `cd`, `pushd` or `popd` makes it
//! known again.

use super::parser::Unit;
use super::tokenizer::{Part, SkipReason, Word};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

/// Inputs the caller controls: the working directory in effect at the
/// start of the input, and the base environment to overlay per-command
/// assignments onto.
pub struct Context {
    pub working_dir: PathBuf,
    pub environment: HashMap<String, String>,
}

/// One streamed result of parsing: a recognized command, or a line that
/// was loudly skipped. Both are ordinary items so the caller can forward
/// executions and report skips in input order without buffering either.
pub enum Event {
    Execution(intercept::Execution),
    Skipped(SkippedLine),
    /// A `{` group still open at end of input, opened on `line`. It is
    /// not a skipped line.
    UnclosedGroup {
        line: usize,
    },
}

/// One line that was not turned into an execution event, with the reason
/// and the absolute physical line it started on.
pub struct SkippedLine {
    pub line: usize,
    pub reason: SkipReason,
}

/// The most names the variable table keeps. A name over the cap becomes
/// unknown instead.
const MAX_VARIABLES: usize = 1024;

/// A working directory, or the fact that Bear cannot tell which.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Directory {
    Known(PathBuf),
    Unknown,
}

impl Directory {
    /// Where `target` leads from here. A relative target from an unknown
    /// directory leads nowhere known.
    fn go(&self, target: &str) -> Directory {
        match self {
            Directory::Known(base) => Directory::Known(resolve_path(base, target)),
            Directory::Unknown if Path::new(target).has_root() => {
                Directory::Known(resolve_path(Path::new("/"), target))
            }
            Directory::Unknown => Directory::Unknown,
        }
    }
}

/// The streaming assembler: an [`Iterator`] of [`Event`]s over the
/// parser's units. It holds no commands, only the directory state and the
/// last line it reported.
pub struct Assembler<'a, I> {
    units: I,
    current: Directory,
    /// The directory before the last `cd`, so `cd -` can restore it; the
    /// parse-time model of the shell's OLDPWD. Unknown until a `cd`.
    previous: Directory,
    /// Directories pushed by `pushd` (make's `Entering directory` lines
    /// arrive as `pushd`), popped by `popd`; the best-effort
    /// recursive-make model.
    stack: Vec<Directory>,
    /// Fallback for a `popd` on an empty stack.
    initial_working_dir: PathBuf,
    base_environment: &'a HashMap<String, String>,
    /// The line of the last skip reported: a line is reported once.
    last_reported: Option<usize>,
    /// Names with a fully known value, set earlier in the input.
    variables: HashMap<String, String>,
    /// Set by an assignment to `IFS`: from then on word splitting is
    /// unknown, and an unquoted expansion skips its command.
    splitting_unknown: bool,
    /// Set after a function definition: a call can change any name, so
    /// nothing resolves for the rest of the input.
    resolving_stopped: bool,
    /// Set when the unit stream ended or a read error was yielded.
    finished: bool,
}

impl<'a, I> Assembler<'a, I> {
    pub fn new(units: I, context: &'a Context) -> Self {
        Assembler {
            units,
            current: Directory::Known(context.working_dir.clone()),
            previous: Directory::Unknown,
            stack: Vec::new(),
            initial_working_dir: context.working_dir.clone(),
            base_environment: &context.environment,
            last_reported: None,
            variables: HashMap::new(),
            splitting_unknown: false,
            resolving_stopped: false,
            finished: false,
        }
    }
}

impl<I: Iterator<Item = io::Result<(usize, Unit)>>> Iterator for Assembler<'_, I> {
    type Item = io::Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.finished {
            match self.units.next() {
                None => self.finished = true,
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                Some(Ok((line, unit))) => {
                    if let Some(event) = self.accept(line, unit) {
                        return Some(Ok(event));
                    }
                }
            }
        }
        None
    }
}

impl<I> Assembler<'_, I> {
    fn accept(&mut self, line: usize, unit: Unit) -> Option<Event> {
        match unit {
            Unit::Skip(reason) => {
                self.variables.clear();
                self.resolving_stopped |= reason == SkipReason::FunctionDefinition;
                self.report(line, reason)
            }
            Unit::Command { assignments, words } => self.command(line, assignments, words),
            Unit::UnclosedGroup => Some(Event::UnclosedGroup { line }),
            Unit::Assignment(assignments) => {
                for (name, value) in assignments {
                    self.assign(name, &value);
                }
                None
            }
            Unit::Unset(names) => {
                for name in &names {
                    self.forget(name);
                }
                None
            }
        }
    }

    /// Stores the value when every part of it is known, else forgets the
    /// name. Over the cap, a new name is forgotten too.
    fn assign(&mut self, name: String, value: &Word) {
        match self.value(value, &HashMap::new()) {
            Ok(text) if self.variables.contains_key(&name) || self.variables.len() < MAX_VARIABLES => {
                self.splitting_unknown |= name == "IFS";
                self.variables.insert(name, text);
            }
            _ => self.forget(&name),
        }
    }

    fn forget(&mut self, name: &str) {
        self.splitting_unknown |= name == "IFS";
        self.variables.remove(name);
    }

    fn lookup<'s>(&'s self, name: &str, overlay: &'s HashMap<String, String>) -> Option<&'s str> {
        if self.resolving_stopped {
            return None;
        }
        overlay.get(name).or_else(|| self.variables.get(name)).map(String::as_str)
    }

    /// The text of an assignment value: no splitting happens, and a glob
    /// is plain text. `overlay` holds the names set earlier in the same
    /// command.
    fn value(&self, word: &Word, overlay: &HashMap<String, String>) -> Result<String, SkipReason> {
        let mut text = String::new();
        for part in &word.0 {
            match part {
                Part::Literal(literal) | Part::Glob(literal) => text.push_str(literal),
                Part::Parameter { name, .. } => {
                    text.push_str(self.lookup(name, overlay).ok_or(SkipReason::ParameterExpansion)?)
                }
                Part::Substitution => return Err(SkipReason::CommandSubstitution),
            }
        }
        Ok(text)
    }

    /// The words one command word becomes. An unquoted expansion that is
    /// the whole word splits on whitespace, so it can give several words,
    /// or none. Next to other text it must not have whitespace to split
    /// on. An unquoted value with a glob character is refused, and so is
    /// any unquoted expansion once `IFS` was assigned.
    fn expand(&self, word: &Word, executable: bool) -> Result<Vec<String>, SkipReason> {
        let no_overlay = HashMap::new();
        let whole = word.0.len() == 1;
        let mut text = String::new();
        for part in &word.0 {
            match part {
                Part::Literal(literal) => text.push_str(literal),
                Part::Glob(_) if executable => return Err(SkipReason::GlobInExecutable),
                Part::Glob(literal) => text.push_str(literal),
                Part::Substitution => return Err(SkipReason::CommandSubstitution),
                Part::Parameter { name, quoted } => {
                    let value = self.lookup(name, &no_overlay).ok_or(SkipReason::ParameterExpansion)?;
                    if *quoted {
                        text.push_str(value);
                        continue;
                    }
                    let refused = self.splitting_unknown
                        || value.contains(['*', '?', '['])
                        || (!whole && value.contains(char::is_whitespace));
                    if refused {
                        return Err(SkipReason::ParameterExpansion);
                    }
                    if whole {
                        return Ok(value.split_whitespace().map(str::to_string).collect());
                    }
                    text.push_str(value);
                }
            }
        }
        Ok(vec![text])
    }

    /// Acts on the builtins that change what Bear knows. It runs before
    /// any skip rule, so a command that is skipped still counts.
    fn apply_builtin(&mut self, words: &[Word]) {
        let Some(first) = words[0].literal() else { return };
        let arguments = &words[1..];
        match first.as_str() {
            "." | "source" | "eval" | "getopts" | "let" | "mapfile" | "readarray" | "command" | "builtin" => {
                self.variables.clear()
            }
            "printf" if arguments.first().and_then(Word::literal).as_deref() == Some("-v") => {
                self.variables.clear()
            }
            "unset" | "read" => {
                for argument in arguments {
                    match argument.literal() {
                        Some(name) => self.forget(&name),
                        None => self.variables.clear(),
                    }
                }
            }
            "export" | "readonly" | "local" | "declare" | "typeset" => {
                for argument in arguments {
                    match argument.0.first() {
                        Some(Part::Literal(head)) if head.contains('=') => {
                            self.forget(head.split('=').next().unwrap_or_default());
                        }
                        _ if argument.literal().is_some() => {}
                        _ => self.variables.clear(),
                    }
                }
            }
            _ => {}
        }
    }

    /// Reports a skip, unless its line was the last one reported.
    fn report(&mut self, line: usize, reason: SkipReason) -> Option<Event> {
        if self.last_reported == Some(line) {
            return None;
        }
        self.last_reported = Some(line);
        Some(Event::Skipped(SkippedLine { line, reason }))
    }

    /// `cd`, `pushd` and `popd` mutate the directory and give no event
    /// unless they leave it unknown (they are shell builtins that never
    /// reach `exec()`); everything else becomes an execution, or a skip.
    fn command(&mut self, line: usize, assignments: Vec<(String, Word)>, words: Vec<Word>) -> Option<Event> {
        self.apply_builtin(&words);
        let reason = match words[0].literal().as_deref() {
            Some("cd") => self.apply_cd(&words),
            Some("pushd") => {
                self.variables.clear();
                self.apply_pushd(&words)
            }
            Some("popd") => {
                self.variables.clear();
                self.apply_popd(&words)
            }
            _ => return self.execution(line, assignments, words),
        };
        match (reason, &self.current) {
            (Some(reason), _) => self.report(line, reason),
            (None, Directory::Unknown) => self.report(line, SkipReason::UnknownDirectory),
            (None, Directory::Known(_)) => None,
        }
    }

    fn execution(
        &mut self,
        line: usize,
        assignments: Vec<(String, Word)>,
        words: Vec<Word>,
    ) -> Option<Event> {
        let mut overlay = HashMap::new();
        for (name, value) in assignments {
            match self.value(&value, &overlay) {
                Ok(text) => overlay.insert(name, text),
                Err(reason) => return self.report(line, reason),
            };
        }
        let mut arguments = Vec::new();
        for (index, word) in words.iter().enumerate() {
            match self.expand(word, index == 0) {
                Ok(expanded) => arguments.extend(expanded),
                Err(reason) => return self.report(line, reason),
            }
        }
        let Directory::Known(working_dir) = &self.current else {
            return self.report(line, SkipReason::UnknownDirectory);
        };
        if arguments.is_empty() {
            return None;
        }
        let mut environment = self.base_environment.clone();
        environment.extend(overlay);
        Some(Event::Execution(intercept::Execution {
            executable: PathBuf::from(&arguments[0]),
            arguments,
            working_dir: working_dir.clone(),
            environment,
        }))
    }

    /// `cd <dir>` goes to a directory that is fully known. A bare `cd`
    /// (the real target is `$HOME`) and a target with an expansion or a
    /// glob leave the directory unknown. `cd -` swaps with the previous
    /// directory, unknown included. The `-` is an OLDPWD reference, never
    /// a directory name to join. Returns the reason to report, when the
    /// form itself is the problem.
    fn apply_cd(&mut self, words: &[Word]) -> Option<SkipReason> {
        let Some(target) = words.get(1) else {
            self.previous = std::mem::replace(&mut self.current, Directory::Unknown);
            return Some(SkipReason::UnsupportedCd);
        };
        match self.directory_word(target) {
            Ok(text) if text == "-" => {
                std::mem::swap(&mut self.current, &mut self.previous);
                (self.current == Directory::Unknown).then_some(SkipReason::UnsupportedCd)
            }
            Ok(text) if text.starts_with(['-', '~']) => {
                self.previous = std::mem::replace(&mut self.current, Directory::Unknown);
                Some(SkipReason::UnsupportedCd)
            }
            Ok(text) => {
                let next = self.current.go(&text);
                self.previous = std::mem::replace(&mut self.current, next);
                None
            }
            Err(reason) => {
                self.previous = std::mem::replace(&mut self.current, Directory::Unknown);
                Some(reason)
            }
        }
    }

    /// `pushd <dir>` saves the current directory and goes to `dir`. It
    /// leaves the previous directory (`cd -`) alone. Other forms (bare,
    /// `+N`, `-n`, several words) leave the directory unknown.
    fn apply_pushd(&mut self, words: &[Word]) -> Option<SkipReason> {
        let [_, target] = words else {
            self.current = Directory::Unknown;
            return Some(SkipReason::UnsupportedCd);
        };
        match self.directory_word(target) {
            Ok(text) if text.starts_with(['-', '+', '~']) => {
                self.current = Directory::Unknown;
                Some(SkipReason::UnsupportedCd)
            }
            Ok(text) => {
                let next = self.current.go(&text);
                self.stack.push(std::mem::replace(&mut self.current, next));
                None
            }
            Err(reason) => {
                self.stack.push(std::mem::replace(&mut self.current, Directory::Unknown));
                Some(reason)
            }
        }
    }

    /// The directory a word names: one fully known text with no glob.
    /// Otherwise the reason it cannot be followed.
    fn directory_word(&self, word: &Word) -> Result<String, SkipReason> {
        let has_glob = word.0.iter().any(|part| matches!(part, Part::Glob(_)));
        match self.expand(word, false)?.as_slice() {
            [text] if !has_glob => Ok(text.clone()),
            _ => Err(SkipReason::UnsupportedCd),
        }
    }

    /// A bare `popd` restores the saved directory, unknown included, or
    /// the start directory on an empty stack. It leaves the previous
    /// directory alone.
    fn apply_popd(&mut self, words: &[Word]) -> Option<SkipReason> {
        if words.len() != 1 {
            self.current = Directory::Unknown;
            return Some(SkipReason::UnsupportedCd);
        }
        self.current = self.stack.pop().unwrap_or_else(|| Directory::Known(self.initial_working_dir.clone()));
        None
    }
}

/// Lexically resolves `target` against `base`: an absolute target replaces
/// `base` outright, a relative one is joined onto it; `.` components are
/// dropped and `..` pops the previous normal component. The work is purely
/// textual. It does no filesystem access, so symlinks are not resolved.
///
/// The result is only ever built from a stack of "normal" (real) path
/// segments; root-ness is tracked separately as a flag rather than as a
/// poppable stack entry. That is what pins `..` at the filesystem root:
/// popping an empty stack is a no-op, so an absolute base can never be
/// popped past its root (real `cd /..` stays at `/`, it does not become a
/// relative or empty path) while `cd /abs/x` still replaces the base
/// outright.
fn resolve_path(base: &Path, target: &str) -> PathBuf {
    let target_path = Path::new(target);
    let target_is_absolute = target_path.has_root();
    let result_is_absolute = target_is_absolute || base.has_root();

    let mut stack: Vec<std::ffi::OsString> = Vec::new();
    if !target_is_absolute {
        push_components(base, &mut stack);
    }
    push_components(target_path, &mut stack);

    let mut resolved = if result_is_absolute {
        PathBuf::from(std::path::MAIN_SEPARATOR.to_string())
    } else {
        PathBuf::new()
    };
    for part in &stack {
        resolved.push(part);
    }
    resolved
}

/// Folds `path`'s components onto `stack`: `.` is dropped, `..` pops the
/// previous normal segment (a no-op on an empty stack), and root/prefix
/// markers contribute nothing (root-ness is tracked separately by the
/// caller).
fn push_components(path: &Path, stack: &mut Vec<std::ffi::OsString>) {
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                stack.pop();
            }
            std::path::Component::Normal(part) => stack.push(part.to_os_string()),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(working_dir: &str, environment: &[(&str, &str)]) -> Context {
        Context {
            working_dir: PathBuf::from(working_dir),
            environment: environment.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    fn literal(text: &str) -> Word {
        Word(vec![Part::Literal(text.to_string())])
    }

    fn parameter(name: &str) -> Word {
        Word(vec![Part::Parameter { name: name.to_string(), quoted: false }])
    }

    fn command(assignments: &[(&str, &str)], words: &[&str]) -> Unit {
        Unit::Command {
            assignments: assignments.iter().map(|(n, v)| (n.to_string(), literal(v))).collect(),
            words: words.iter().map(|w| literal(w)).collect(),
        }
    }

    fn command_of(words: Vec<Word>) -> Unit {
        Unit::Command { assignments: vec![], words }
    }

    fn events(context: &Context, units: Vec<(usize, Unit)>) -> Vec<Event> {
        Assembler::new(units.into_iter().map(Ok), context).map(|item| item.unwrap()).collect()
    }

    fn executed(event: &Event) -> (&[String], &PathBuf) {
        match event {
            Event::Execution(e) => (&e.arguments, &e.working_dir),
            Event::Skipped(_) | Event::UnclosedGroup { .. } => panic!("expected an execution"),
        }
    }

    fn skipped(event: &Event) -> (usize, SkipReason) {
        match event {
            Event::Skipped(s) => (s.line, s.reason),
            Event::Execution(_) | Event::UnclosedGroup { .. } => panic!("expected a skip"),
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_command_with_assignments_overlays_the_environment() {
        let context = context("/build", &[("A", "base"), ("B", "base")]);
        let units = vec![(1, command(&[("B", "new")], &["make"]))];

        let result = events(&context, units);

        let Event::Execution(execution) = &result[0] else { panic!("expected an execution") };
        assert_eq!(execution.environment.get("A").map(String::as_str), Some("base"));
        assert_eq!(execution.environment.get("B").map(String::as_str), Some("new"));
        assert_eq!(result.len(), 1);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_command_is_yielded_as_soon_as_it_arrives() {
        let context = context("/build", &[]);
        let units = vec![(1, command(&[], &["a"])), (2, command(&[], &["b"]))];
        let mut sut = Assembler::new(units.into_iter().map(Ok), &context);

        let first = sut.next().unwrap().unwrap();
        let second = sut.next().unwrap().unwrap();

        assert_eq!(executed(&first).0, ["a"]);
        assert_eq!(executed(&second).0, ["b"]);
        assert!(sut.next().is_none());
    }

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn a_skip_does_not_reach_back_to_an_earlier_command() {
        let context = context("/build", &[]);
        let units =
            vec![(1, command(&[], &["a"])), (1, Unit::Skip(SkipReason::Keyword)), (2, command(&[], &["c"]))];

        let result = events(&context, units);

        assert_eq!(result.len(), 3);
        assert_eq!(executed(&result[0]).0, ["a"]);
        assert_eq!(skipped(&result[1]), (1, SkipReason::Keyword));
        assert_eq!(executed(&result[2]).0, ["c"]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_command_with_an_expansion_is_skipped_and_the_others_stay() {
        let context = context("/build", &[]);
        let units = vec![
            (1, command(&[], &["a"])),
            (1, command_of(vec![literal("b"), parameter("X")])),
            (1, command_of(vec![Word(vec![Part::Substitution])])),
            (1, command(&[], &["c"])),
        ];

        let result = events(&context, units);

        assert_eq!(result.len(), 3, "the line is reported once");
        assert_eq!(executed(&result[0]).0, ["a"]);
        assert_eq!(skipped(&result[1]), (1, SkipReason::ParameterExpansion));
        assert_eq!(executed(&result[2]).0, ["c"]);
    }

    // Requirements: input-shell-text
    #[test]
    fn an_expansion_in_an_assignment_value_skips_the_command() {
        let context = context("/build", &[]);
        let units = vec![(
            1,
            Unit::Command {
                assignments: vec![("CC".to_string(), parameter("X"))],
                words: vec![literal("gcc")],
            },
        )];

        let result = events(&context, units);

        assert_eq!(skipped(&result[0]), (1, SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_glob_is_text_in_an_argument_and_a_skip_in_the_executable() {
        let context = context("/build", &[]);
        let glob = |text: &str| Word(vec![Part::Glob(text.to_string())]);
        let units = vec![
            (1, command_of(vec![literal("gcc"), glob("*.c")])),
            (2, command_of(vec![glob("*.sh"), literal("a")])),
        ];

        let result = events(&context, units);

        assert_eq!(executed(&result[0]).0, ["gcc", "*.c"]);
        assert_eq!(skipped(&result[1]), (2, SkipReason::GlobInExecutable));
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_pushd_and_popd_drive_the_working_directory() {
        let context = context("/build", &[]);
        let units = vec![
            (1, command(&[], &["cd", "src"])),
            (1, command(&[], &["a"])),
            (1, command(&[], &["pushd", "/other"])),
            (1, command(&[], &["b"])),
            (1, command(&[], &["popd"])),
            (1, command(&[], &["c"])),
            (1, command(&[], &["cd", "-"])),
            (1, command(&[], &["d"])),
        ];

        let result = events(&context, units);

        let seen: Vec<(String, PathBuf)> =
            result.iter().map(|e| (executed(e).0[0].clone(), executed(e).1.clone())).collect();
        let expected: Vec<(String, PathBuf)> =
            [("a", "/build/src"), ("b", "/other"), ("c", "/build/src"), ("d", "/build")]
                .iter()
                .map(|(a, d)| (a.to_string(), PathBuf::from(d)))
                .collect();
        assert_eq!(seen, expected);
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unsupported_cd_form_makes_the_directory_unknown() {
        let context = context("/build", &[]);
        let units =
            vec![(4, command(&[], &["a"])), (4, command(&[], &["cd", "-"])), (5, command(&[], &["b"]))];

        let result = events(&context, units);

        assert_eq!(result.len(), 3);
        assert_eq!(executed(&result[0]).0, ["a"]);
        assert_eq!(skipped(&result[1]), (4, SkipReason::UnsupportedCd));
        assert_eq!(skipped(&result[2]), (5, SkipReason::UnknownDirectory));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unknown_directory_is_known_again_after_an_absolute_cd() {
        let context = context("/build", &[]);
        let units = vec![
            (1, command_of(vec![literal("cd"), parameter("X")])),
            (2, command(&[], &["cd", "sub"])),
            (3, command(&[], &["a"])),
            (4, command(&[], &["cd", "/abs"])),
            (5, command(&[], &["b"])),
        ];

        let result = events(&context, units);

        assert_eq!(result.len(), 4);
        assert_eq!(skipped(&result[0]), (1, SkipReason::ParameterExpansion));
        assert_eq!(skipped(&result[1]), (2, SkipReason::UnknownDirectory));
        assert_eq!(skipped(&result[2]), (3, SkipReason::UnknownDirectory));
        assert_eq!(executed(&result[3]), (&["b".to_string()][..], &PathBuf::from("/abs")));
    }

    fn assign(name: &str, value: &str) -> Unit {
        Unit::Assignment(vec![(name.to_string(), literal(value))])
    }

    fn param(name: &str, quoted: bool) -> Word {
        Word(vec![Part::Parameter { name: name.to_string(), quoted }])
    }

    fn mixed(parts: Vec<Part>) -> Word {
        Word(parts)
    }

    fn lit(text: &str) -> Part {
        Part::Literal(text.to_string())
    }

    fn var(name: &str) -> Part {
        Part::Parameter { name: name.to_string(), quoted: false }
    }

    fn arguments_of(event: &Event) -> Vec<String> {
        executed(event).0.to_vec()
    }

    fn run(units: Vec<Unit>) -> Vec<Event> {
        let context = context("/build", &[("OUT", "/env")]);
        let numbered = units.into_iter().enumerate().map(|(i, unit)| (i + 1, unit)).collect();
        events(&context, numbered)
    }

    fn last_arguments(units: Vec<Unit>) -> Option<Vec<String>> {
        match run(units).last().unwrap() {
            Event::Execution(e) => Some(e.arguments.clone()),
            Event::Skipped(_) | Event::UnclosedGroup { .. } => None,
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_known_name_resolves_in_the_executable_and_in_an_argument() {
        let units = vec![
            assign("CC", "gcc"),
            assign("OUT", "/o"),
            command_of(vec![param("CC", false), literal("-o"), mixed(vec![var("OUT"), lit("/a.o")])]),
        ];

        let result = last_arguments(units);

        assert_eq!(result, Some(vec!["gcc".into(), "-o".into(), "/o/a.o".into()]));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unknown_name_skips_the_command_and_the_base_environment_is_not_used() {
        let units = vec![command_of(vec![literal("gcc"), param("OUT", false)])];

        let result = run(units);

        assert_eq!(skipped(&result[0]), (1, SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_with_an_unknown_value_forgets_the_old_value() {
        let cases = [
            Word(vec![var("UNSET")]),
            Word(vec![Part::Substitution]),
            Word(vec![lit("a"), Part::Substitution]),
        ];

        for value in cases {
            let units = vec![
                assign("B", "old"),
                Unit::Assignment(vec![("B".to_string(), value.clone())]),
                command_of(vec![literal("gcc"), param("B", false)]),
            ];

            let result = last_arguments(units);

            assert_eq!(result, None, "{value:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_value_built_from_an_unknown_name_is_unknown_too() {
        let units = vec![
            Unit::Assignment(vec![("A".to_string(), param("UNSET", false))]),
            Unit::Assignment(vec![("B".to_string(), param("A", false))]),
            command_of(vec![literal("gcc"), mixed(vec![var("B"), lit(".c")])]),
        ];

        assert_eq!(last_arguments(units), None);
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unset_makes_the_name_unknown() {
        let units = vec![
            assign("CC", "gcc"),
            Unit::Unset(vec!["CC".to_string()]),
            command_of(vec![param("CC", false), literal("a.c")]),
        ];

        assert_eq!(last_arguments(units), None);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_whole_word_unquoted_name_splits_and_a_quoted_one_does_not() {
        let cases = [(false, vec!["gcc", "-O2", "-g", "a.c"]), (true, vec!["gcc", "-O2 -g", "a.c"])];

        for (quoted, expected) in cases {
            let units = vec![
                assign("FLAGS", "-O2 -g"),
                command_of(vec![literal("gcc"), param("FLAGS", quoted), literal("a.c")]),
            ];

            let result = last_arguments(units);

            assert_eq!(result, Some(expected.iter().map(|s| s.to_string()).collect()), "quoted: {quoted}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unquoted_name_next_to_text_skips_when_the_value_has_whitespace() {
        let units = vec![
            assign("D", "a b"),
            command_of(vec![literal("gcc"), mixed(vec![lit("-I"), var("D"), lit("/inc")])]),
        ];
        let fine = vec![
            assign("D", "ab"),
            command_of(vec![literal("gcc"), mixed(vec![lit("-I"), var("D"), lit("/inc")])]),
        ];

        assert_eq!(last_arguments(units), None);
        assert_eq!(last_arguments(fine), Some(vec!["gcc".into(), "-Iab/inc".into()]));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unquoted_value_with_a_glob_character_skips_and_a_quoted_one_does_not() {
        let cases = [(false, false), (true, true)];

        for (quoted, gives_entry) in cases {
            let units = vec![assign("G", "*.c"), command_of(vec![literal("gcc"), param("G", quoted)])];

            let result = last_arguments(units);

            assert_eq!(result.is_some(), gives_entry, "quoted: {quoted}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_glob_part_in_an_assignment_value_is_literal_text() {
        let units = vec![
            Unit::Assignment(vec![("G".to_string(), Word(vec![Part::Glob("*.c".to_string())]))]),
            command_of(vec![literal("gcc"), param("G", true)]),
        ];

        assert_eq!(last_arguments(units), Some(vec!["gcc".into(), "*.c".into()]));
    }

    // Requirements: input-shell-text
    #[test]
    fn after_an_ifs_assignment_an_unquoted_name_skips() {
        let cases = [(false, false), (true, true)];

        for (quoted, gives_entry) in cases {
            let units = vec![
                assign("IFS", ":"),
                assign("FLAGS", "-O2"),
                command_of(vec![literal("gcc"), param("FLAGS", quoted)]),
            ];

            let result = last_arguments(units);

            assert_eq!(result.is_some(), gives_entry, "quoted: {quoted}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_command_words_use_the_names_from_before_its_own_assignments() {
        let units = vec![
            assign("CC", "gcc"),
            Unit::Command {
                assignments: vec![("CC".to_string(), literal("clang"))],
                words: vec![param("CC", false), literal("a.c")],
            },
            command_of(vec![param("CC", false), literal("b.c")]),
        ];

        let result = run(units);

        assert_eq!(arguments_of(&result[0]), ["gcc", "a.c"]);
        assert_eq!(arguments_of(&result[1]), ["gcc", "b.c"]);
    }

    // Requirements: input-shell-text
    #[test]
    fn prefix_assignments_read_left_to_right_and_reach_the_environment() {
        let units = vec![Unit::Command {
            assignments: vec![("a".to_string(), literal("1")), ("b".to_string(), param("a", false))],
            words: vec![literal("gcc")],
        }];

        let result = run(units);

        let Event::Execution(execution) = &result[0] else { panic!("expected an execution") };
        assert_eq!(execution.environment.get("a").map(String::as_str), Some("1"));
        assert_eq!(execution.environment.get("b").map(String::as_str), Some("1"));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_builtin_that_may_change_a_name_makes_it_unknown() {
        let builtins: Vec<Vec<Word>> = vec![
            vec![literal("unset"), literal("CC")],
            vec![literal("read"), literal("CC")],
            vec![literal("read"), literal("-r"), literal("CC")],
            vec![literal("export"), literal("CC=cc")],
            vec![literal("readonly"), literal("CC=cc")],
            vec![literal("local"), literal("CC=cc")],
            vec![literal("declare"), literal("CC=clang")],
            vec![literal("typeset"), literal("CC=clang")],
            vec![literal("export"), mixed(vec![lit("CC="), Part::Substitution])],
        ];

        for words in builtins {
            let units = vec![
                assign("CC", "gcc"),
                command_of(words.clone()),
                command_of(vec![param("CC", false), literal("a.c")]),
            ];

            let result = last_arguments(units);

            assert_eq!(result, None, "{words:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn export_of_a_name_alone_changes_nothing() {
        let units = vec![
            assign("CC", "gcc"),
            command_of(vec![literal("export"), literal("CC")]),
            command_of(vec![param("CC", false), literal("a.c")]),
        ];

        assert_eq!(last_arguments(units), Some(vec!["gcc".into(), "a.c".into()]));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_builtin_that_may_change_anything_clears_the_table() {
        let builtins: Vec<Vec<Word>> = vec![
            vec![literal("."), literal("./env.sh")],
            vec![literal("source"), literal("env.sh")],
            vec![literal("eval"), literal("CC=cc")],
            vec![literal("unset"), param("X", false)],
            vec![literal("export"), param("X", false)],
            vec![literal("printf"), literal("-v"), literal("CC"), literal("x")],
            vec![literal("getopts"), literal("o"), literal("CC")],
            vec![literal("let"), literal("CC=1")],
            vec![literal("mapfile"), literal("CC")],
            vec![literal("readarray"), literal("CC")],
            vec![literal("command"), literal("export"), literal("CC=x")],
            vec![literal("builtin"), literal("unset"), literal("CC")],
        ];

        for words in builtins {
            let units = vec![
                assign("CC", "gcc"),
                command_of(words.clone()),
                command_of(vec![param("CC", false), literal("a.c")]),
            ];

            let result = last_arguments(units);

            assert_eq!(result, None, "{words:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skipped_clearing_builtin_still_clears_the_table() {
        let units = vec![
            assign("CC", "gcc"),
            command_of(vec![literal("let"), mixed(vec![lit("CC="), Part::Substitution])]),
            command_of(vec![param("CC", false), literal("a.c")]),
        ];

        let result = run(units);

        assert_eq!(skipped(&result[0]), (2, SkipReason::CommandSubstitution));
        assert_eq!(skipped(&result[1]), (3, SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skipped_builtin_still_updates_the_table() {
        let units = vec![
            assign("CC", "gcc"),
            command_of(vec![literal("unset"), param("X", false), literal("CC")]),
            command_of(vec![param("CC", false), literal("a.c")]),
        ];

        let result = run(units);

        assert_eq!(skipped(&result[0]), (2, SkipReason::ParameterExpansion));
        assert_eq!(skipped(&result[1]), (3, SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_line_skip_and_a_directory_change_clear_the_table() {
        let clearing: Vec<Unit> = vec![
            Unit::Skip(SkipReason::Keyword),
            Unit::Skip(SkipReason::Subshell),
            command(&[], &["pushd", "/x"]),
            command(&[], &["popd"]),
        ];

        for unit in clearing {
            let label = format!("{unit:?}");
            let units = vec![
                assign("CC", "gcc"),
                unit,
                command(&[], &["cd", "/build"]),
                command_of(vec![param("CC", false), literal("a.c")]),
            ];

            let result = last_arguments(units);

            assert_eq!(result, None, "{label}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn after_a_function_definition_no_name_resolves() {
        let units = vec![
            Unit::Skip(SkipReason::FunctionDefinition),
            assign("CC", "gcc"),
            command_of(vec![param("CC", false), literal("a.c")]),
        ];

        assert_eq!(last_arguments(units), None);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_known_name_in_a_cd_target_is_followed() {
        let units = vec![
            assign("D", "/abs"),
            command_of(vec![literal("cd"), param("D", false)]),
            command(&[], &["gcc"]),
        ];

        let result = run(units);

        assert_eq!(result.len(), 1);
        assert_eq!(executed(&result[0]).1, &PathBuf::from("/abs"));
    }

    // Requirements: input-shell-text
    #[test]
    fn the_table_keeps_at_most_1024_names() {
        let mut units: Vec<Unit> = (0..=1024).map(|i| assign(&format!("V{i}"), "x")).collect();
        units.push(assign("V0", "y"));
        units.push(command_of(vec![literal("a"), param("V1024", false)]));
        units.push(command_of(vec![literal("b"), param("V0", false)]));

        let result = run(units);

        assert_eq!(skipped(&result[0]), (1027, SkipReason::ParameterExpansion));
        assert_eq!(arguments_of(&result[1]), ["b", "y"]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skip_on_an_already_reported_line_is_dropped() {
        let context = context("/build", &[]);
        let units = vec![(3, Unit::Skip(SkipReason::Keyword)), (3, Unit::Skip(SkipReason::UnbalancedBrace))];

        let result = events(&context, units);

        assert_eq!(result.len(), 1);
        assert_eq!(skipped(&result[0]), (3, SkipReason::Keyword));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unclosed_group_is_an_event_of_its_own_and_not_a_skip() {
        let context = context("/build", &[]);
        let units =
            vec![(2, command(&[], &["a"])), (2, Unit::Skip(SkipReason::Keyword)), (2, Unit::UnclosedGroup)];

        let result = events(&context, units);

        assert_eq!(result.len(), 3);
        assert_eq!(skipped(&result[1]), (2, SkipReason::Keyword));
        assert!(matches!(result[2], Event::UnclosedGroup { line: 2 }));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_unit_with_two_names_sets_both() {
        let context = context("/build", &[]);
        let units = vec![
            (1, Unit::Assignment(vec![("A".to_string(), literal("x")), ("B".to_string(), literal("y"))])),
            (2, command_of(vec![literal("echo"), param("A", true), param("B", true)])),
        ];

        let result = events(&context, units);

        assert_eq!(result.len(), 1);
        assert_eq!(arguments_of(&result[0]), ["echo", "x", "y"]);
    }
}
