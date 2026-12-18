// SPDX-License-Identifier: GPL-3.0-or-later

//! Gives each [`Unit`] of the shell text a meaning, as a streaming
//! iterator of [`Event`]s. The assembler owns all interpreter state: the
//! working directory (driven by `cd`, `pushd` and `popd`, the last two
//! also standing for the recursive-make `Entering/Leaving directory`
//! lines) and the per-command environment overlay. It builds the
//! [`intercept::Execution`] values.

use super::parser::Unit;
use super::tokenizer::SkipReason;
use std::collections::{HashMap, VecDeque};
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

/// The streaming assembler: an [`Iterator`] of [`Event`]s over the
/// parser's units. Its only buffer is the current line's not-yet-committed
/// executions (a skip must still be able to poison the line), bounded by
/// one logical line.
pub struct Assembler<'a, I> {
    units: I,
    working_dir: PathBuf,
    /// The directory before the last `cd`, so `cd -` can restore it; the
    /// parse-time model of the shell's OLDPWD.
    previous_working_dir: Option<PathBuf>,
    /// Directories pushed by `pushd` (make's `Entering directory` lines
    /// arrive as `pushd`), popped by `popd`; the best-effort
    /// recursive-make model.
    directory_stack: Vec<PathBuf>,
    /// Fallback for a `popd` on an empty stack.
    initial_working_dir: PathBuf,
    base_environment: &'a HashMap<String, String>,
    /// Events completed and ready to be yielded, in input order.
    ready: VecDeque<Event>,
    /// Executions completed on the current line, not yet committed. A
    /// skip poisons its whole line, so nothing is emitted until the
    /// line's Newline proves the line held no unsupported construct.
    line_executions: Vec<intercept::Execution>,
    /// Set from a skip until the next Newline: the rest of the line is
    /// discarded, and further skips on it are not reported again.
    draining: bool,
    /// Set when the unit stream ended or a read error was yielded.
    finished: bool,
}

impl<'a, I> Assembler<'a, I> {
    pub fn new(units: I, context: &'a Context) -> Self {
        Assembler {
            units,
            working_dir: context.working_dir.clone(),
            previous_working_dir: None,
            directory_stack: Vec::new(),
            initial_working_dir: context.working_dir.clone(),
            base_environment: &context.environment,
            ready: VecDeque::new(),
            line_executions: Vec::new(),
            draining: false,
            finished: false,
        }
    }
}

impl<I: Iterator<Item = io::Result<(usize, Unit)>>> Iterator for Assembler<'_, I> {
    type Item = io::Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Some(Ok(event));
            }
            if self.finished {
                return None;
            }
            match self.units.next() {
                None => {
                    self.finished = true;
                    self.commit_line();
                }
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                Some(Ok((line, unit))) => self.accept(line, unit),
            }
        }
    }
}

impl<I> Assembler<'_, I> {
    fn accept(&mut self, line: usize, unit: Unit) {
        match unit {
            Unit::Newline => {
                self.commit_line();
                self.draining = false;
            }
            Unit::Skip(reason) => self.skip_line(line, reason),
            Unit::Command { assignments, words } => {
                if !self.draining {
                    self.finish_command(line, assignments, words);
                }
            }
        }
    }

    /// The line held no unsupported construct: its executions become
    /// yieldable events.
    fn commit_line(&mut self) {
        for execution in self.line_executions.drain(..) {
            self.ready.push_back(Event::Execution(execution));
        }
    }

    /// Records one loud skip for the current line (the first reason wins)
    /// and discards everything the line produced or still produces.
    fn skip_line(&mut self, line: usize, reason: SkipReason) {
        if !self.draining {
            self.ready.push_back(Event::Skipped(SkippedLine { line, reason }));
            self.draining = true;
        }
        self.line_executions.clear();
    }

    /// Completes a command: `cd` mutates the working directory and
    /// produces no event (it is a shell builtin that never reaches
    /// `exec()`), and everything else becomes an execution on the line
    /// buffer.
    fn finish_command(&mut self, line: usize, assignments: Vec<(String, String)>, words: Vec<String>) {
        match words[0].as_str() {
            "cd" => self.apply_cd(line, &words),
            "pushd" => self.apply_pushd(line, &words),
            "popd" => self.apply_popd(line, &words),
            _ => {
                let execution = self.build_execution(assignments, words);
                self.line_executions.push(execution);
            }
        }
    }

    fn build_execution(
        &self,
        assignments: Vec<(String, String)>,
        words: Vec<String>,
    ) -> intercept::Execution {
        let mut environment = self.base_environment.clone();
        environment.extend(assignments);
        intercept::Execution {
            executable: PathBuf::from(&words[0]),
            arguments: words,
            working_dir: self.working_dir.clone(),
            environment,
        }
    }

    /// A bare `cd` leaves the model unchanged (the real target would be
    /// `$HOME`, which an expansion-bearing line never reaches anyway).
    /// `cd -` restores the previous directory when one is known and is a
    /// loud skip otherwise. The `-` is an OLDPWD reference, never a
    /// directory name to join.
    fn apply_cd(&mut self, line: usize, words: &[String]) {
        let Some(target) = words.get(1) else {
            return;
        };
        if target == "-" {
            match self.previous_working_dir.take() {
                Some(previous) => {
                    self.previous_working_dir = Some(self.working_dir.clone());
                    self.working_dir = previous;
                }
                None => self.skip_line(line, SkipReason::UnsupportedCd),
            }
            return;
        }
        self.previous_working_dir = Some(self.working_dir.clone());
        self.working_dir = resolve_path(&self.working_dir, target);
    }

    /// `pushd <dir>` saves the current directory and goes to `dir`. It
    /// leaves the previous directory (`cd -`) alone. Other forms (bare,
    /// `+N`, `-n`, several words) are a loud skip.
    fn apply_pushd(&mut self, line: usize, words: &[String]) {
        match words {
            [_, target] if !target.starts_with(['-', '+']) => {
                let target = resolve_path(&self.working_dir, target);
                self.directory_stack.push(std::mem::replace(&mut self.working_dir, target));
            }
            _ => self.skip_line(line, SkipReason::UnsupportedCd),
        }
    }

    /// A bare `popd` restores the saved directory, or the start directory
    /// on an empty stack. It leaves the previous directory alone.
    fn apply_popd(&mut self, line: usize, words: &[String]) {
        if words.len() != 1 {
            self.skip_line(line, SkipReason::UnsupportedCd);
            return;
        }
        self.working_dir = self.directory_stack.pop().unwrap_or_else(|| self.initial_working_dir.clone());
    }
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

    fn command(assignments: &[(&str, &str)], words: &[&str]) -> Unit {
        Unit::Command {
            assignments: assignments.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect(),
            words: words.iter().map(|w| w.to_string()).collect(),
        }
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

    // Requirements: input-shell-text
    #[test]
    fn a_command_with_assignments_overlays_the_environment() {
        let context = context("/build", &[("A", "base"), ("B", "base")]);
        let units = vec![(1, command(&[("B", "new")], &["make"])), (1, Unit::Newline)];

        let result = events(&context, units);

        let Event::Execution(execution) = &result[0] else { panic!("expected an execution") };
        assert_eq!(execution.environment.get("A").map(String::as_str), Some("base"));
        assert_eq!(execution.environment.get("B").map(String::as_str), Some("new"));
        assert_eq!(result.len(), 1);
    }

    // Requirements: input-shell-text
    #[test]
    fn executions_are_held_until_the_newline() {
        let context = context("/build", &[]);
        let units = vec![(1, command(&[], &["a"])), (1, Unit::Newline), (2, command(&[], &["b"]))];
        let mut sut = Assembler::new(units.into_iter().map(Ok), &context);

        let first = sut.next().unwrap().unwrap();
        let second = sut.next().unwrap().unwrap();

        assert_eq!(executed(&first).0, ["a"]);
        assert_eq!(executed(&second).0, ["b"], "the stream end commits the pending line");
        assert!(sut.next().is_none());
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skip_discards_the_executions_of_its_whole_line() {
        let context = context("/build", &[]);
        let units = vec![
            (1, command(&[], &["a"])),
            (1, Unit::Skip(SkipReason::Keyword)),
            (1, command(&[], &["b"])),
            (1, Unit::Skip(SkipReason::Subshell)),
            (1, Unit::Newline),
            (2, command(&[], &["c"])),
            (2, Unit::Newline),
        ];

        let result = events(&context, units);

        assert_eq!(result.len(), 2);
        assert!(matches!(&result[0], Event::Skipped(s) if s.line == 1 && s.reason == SkipReason::Keyword));
        assert_eq!(executed(&result[1]).0, ["c"]);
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
            (1, Unit::Newline),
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
    fn an_unsupported_cd_form_is_a_skip_of_its_line() {
        let context = context("/build", &[]);
        let units = vec![(4, command(&[], &["a"])), (4, command(&[], &["cd", "-"])), (4, Unit::Newline)];

        let result = events(&context, units);

        assert_eq!(result.len(), 1);
        assert!(
            matches!(&result[0], Event::Skipped(s) if s.line == 4 && s.reason == SkipReason::UnsupportedCd)
        );
    }
}
