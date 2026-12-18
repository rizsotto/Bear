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
//! parameter expansion or a substitution (no variable is known yet), or a
//! glob in the executable. A directory Bear cannot follow is `Unknown`, and
//! every command that would give an execution is skipped until a `cd`,
//! `pushd` or `popd` makes it known again.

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
}

/// One line that was not turned into an execution event, with the reason
/// and the absolute physical line it started on.
pub struct SkippedLine {
    pub line: usize,
    pub reason: SkipReason,
}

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
            Directory::Unknown if Path::new(target).is_absolute() => {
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
            Unit::Skip(reason) => self.report(line, reason),
            Unit::Command { assignments, words } => self.command(line, assignments, words),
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
        let reason = match words[0].literal().as_deref() {
            Some("cd") => self.apply_cd(&words),
            Some("pushd") => self.apply_pushd(&words),
            Some("popd") => self.apply_popd(&words),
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
        let in_assignments = assignments.iter().find_map(|(_, value)| unresolved(value, false));
        let in_words = || words.iter().enumerate().find_map(|(i, word)| unresolved(word, i == 0));
        if let Some(reason) = in_assignments.or_else(in_words) {
            return self.report(line, reason);
        }
        let Directory::Known(working_dir) = &self.current else {
            return self.report(line, SkipReason::UnknownDirectory);
        };
        let mut environment = self.base_environment.clone();
        environment.extend(assignments.into_iter().map(|(name, value)| (name, value.text())));
        let arguments: Vec<String> = words.iter().map(Word::text).collect();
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
        match target.literal().as_deref() {
            Some("-") => {
                std::mem::swap(&mut self.current, &mut self.previous);
                (self.current == Directory::Unknown).then_some(SkipReason::UnsupportedCd)
            }
            Some(text) => {
                let next = self.current.go(text);
                self.previous = std::mem::replace(&mut self.current, next);
                None
            }
            None => {
                self.previous = std::mem::replace(&mut self.current, Directory::Unknown);
                Some(unresolved(target, false).unwrap_or(SkipReason::UnsupportedCd))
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
        match target.literal().as_deref() {
            Some(text) if text.starts_with(['-', '+']) => {
                self.current = Directory::Unknown;
                Some(SkipReason::UnsupportedCd)
            }
            Some(text) => {
                let next = self.current.go(text);
                self.stack.push(std::mem::replace(&mut self.current, next));
                None
            }
            None => {
                self.stack.push(std::mem::replace(&mut self.current, Directory::Unknown));
                Some(unresolved(target, false).unwrap_or(SkipReason::UnsupportedCd))
            }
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

/// Why a command cannot be read in full because of this word: an
/// expansion, or a glob in the executable. A glob in an argument is text.
fn unresolved(word: &Word, executable: bool) -> Option<SkipReason> {
    word.0.iter().find_map(|part| match part {
        Part::Parameter { .. } => Some(SkipReason::ParameterExpansion),
        Part::Substitution => Some(SkipReason::CommandSubstitution),
        Part::Glob(_) if executable => Some(SkipReason::GlobInExecutable),
        Part::Glob(_) | Part::Literal(_) => None,
    })
}

/// Lexically resolves `target` against `base`: an absolute target replaces
/// `base` outright, a relative one is joined onto it; `.` components are
/// dropped and `..` pops the previous normal component. Purely textual --
/// no filesystem access, so symlinks are not resolved.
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
    let target_is_absolute = target_path.is_absolute();
    let result_is_absolute = target_is_absolute || base.is_absolute();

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
            Event::Skipped(_) => panic!("expected an execution"),
        }
    }

    fn skipped(event: &Event) -> (usize, SkipReason) {
        match event {
            Event::Skipped(s) => (s.line, s.reason),
            Event::Execution(_) => panic!("expected a skip"),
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

    // Requirements: input-shell-text
    #[test]
    fn a_skip_on_an_already_reported_line_is_dropped() {
        let context = context("/build", &[]);
        let units = vec![(3, Unit::Skip(SkipReason::Keyword)), (3, Unit::Skip(SkipReason::UnbalancedBrace))];

        let result = events(&context, units);

        assert_eq!(result.len(), 1);
        assert_eq!(skipped(&result[0]), (3, SkipReason::Keyword));
    }
}
