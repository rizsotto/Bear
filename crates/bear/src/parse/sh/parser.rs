// SPDX-License-Identifier: GPL-3.0-or-later

//! Folds the token stream (see [`super::tokenizer`]) into
//! [`intercept::Execution`] values, as a streaming iterator: each event is
//! yielded as soon as its line completes, nothing is accumulated across
//! lines. The parser owns all interpreter state: the working directory
//! (driven by `cd`, `pushd` and `popd`, the last two also standing for
//! the recursive-make `Entering/Leaving directory` lines), the per-command environment overlay, and the positional
//! classification of words (leading `VAR=value` assignments, keywords and
//! group braces in command position). It never looks at characters:
//! everything lexical was resolved by the tokenizer.
//!
//! No ambient I/O: the parser reads only the supplied reader, never
//! `std::env` or `std::fs`. The initial working directory and base
//! environment are inputs supplied by the caller through [`Context`]; the
//! mode layer is responsible for reading them from the real process.

use super::make::MakePrintDirectoryFilter;
use super::tokenizer::{SkipReason, Token, Tokenizer, Word};
use crate::parse::NumberedLines;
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

/// Parses shell command text from `input`, starting from
/// `context.working_dir` and `context.environment`. Returns an iterator
/// of [`Event`]s; a read failure surfaces as an `Err` item and ends the
/// stream. Memory is bounded by the longest logical line.
pub fn parse<R: io::BufRead>(
    input: R,
    context: &Context,
) -> Parser<'_, Tokenizer<MakePrintDirectoryFilter<NumberedLines<R>>>> {
    Parser {
        tokens: Tokenizer::new(MakePrintDirectoryFilter::new(NumberedLines::new(input))),
        working_dir: context.working_dir.clone(),
        previous_working_dir: None,
        directory_stack: Vec::new(),
        initial_working_dir: context.working_dir.clone(),
        base_environment: &context.environment,
        ready: VecDeque::new(),
        line_executions: Vec::new(),
        draining: false,
        assignments: Vec::new(),
        words: Vec::new(),
        command_line: 0,
        open_braces: Vec::new(),
        finished: false,
    }
}

/// Shell keywords that put a command in "not a simple command" territory
/// when found in the executable position.
const KEYWORDS: &[&str] =
    &["case", "for", "while", "until", "if", "do", "done", "then", "else", "elif", "fi", "esac", "function"];

/// The streaming parser: an [`Iterator`] of parsed [`Event`]s over the
/// tokenizer's output. A lightweight state machine: its only buffers are
/// the current command's words, the current line's not-yet-committed
/// executions (a skip must still be able to poison the line), and the
/// `ready` handover queue, all bounded by one logical line.
pub struct Parser<'a, I> {
    tokens: I,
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
    assignments: Vec<(String, String)>,
    words: Vec<String>,
    /// Line of the current command's first word, for parser-side skips.
    command_line: usize,
    /// Opening physical lines of `{` groups currently open, innermost
    /// last. A `{ ...; }` group runs in the current shell, so it needs no
    /// state snapshot. The stack only tracks nesting depth so a `}`
    /// with no matching `{`, and a `{` still open at end of input, are
    /// caught as unbalanced braces. Persists across lines: groups may
    /// span newlines.
    open_braces: Vec<usize>,
    /// Set when the token stream ended or a read error was yielded.
    finished: bool,
}

impl<I: Iterator<Item = io::Result<(usize, Token)>>> Iterator for Parser<'_, I> {
    type Item = io::Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Some(Ok(event));
            }
            if self.finished {
                return None;
            }
            match self.tokens.next() {
                None => {
                    self.finished = true;
                    // The tokenizer ends every line with a Newline token,
                    // so these buffers are already committed; drain them
                    // defensively and let the loop yield anything left.
                    self.finish_command();
                    self.commit_line();
                    // A group left open at end of input is a syntax error
                    // `sh` would have rejected; its inner commands were
                    // already emitted (best-effort), so flag the imbalance
                    // loudly against the earliest still-open `{` rather
                    // than retract them.
                    if let Some(&line) = self.open_braces.first() {
                        self.ready.push_back(Event::Skipped(SkippedLine {
                            line,
                            reason: SkipReason::UnbalancedBrace,
                        }));
                    }
                }
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                Some(Ok((line, token))) => self.accept(line, token),
            }
        }
    }
}

impl<I> Parser<'_, I> {
    fn accept(&mut self, line: usize, token: Token) {
        match token {
            Token::Newline => {
                self.finish_command();
                self.commit_line();
                self.draining = false;
            }
            Token::Separator => {
                if !self.draining {
                    self.finish_command();
                }
            }
            Token::Skip(reason) => self.skip_line(line, reason),
            Token::Word(word) => {
                // Group braces are reserved words only in command position
                // (no words pending on the current command). They must be
                // tracked even while draining (see `accept_brace`), so
                // brace handling runs before the drain gate; everything
                // else on a drained line is discarded.
                if self.words.is_empty() && (word.text == "{" || word.text == "}") {
                    self.accept_brace(&word.text, line);
                } else if !self.draining {
                    self.accept_word(word, line);
                }
            }
        }
    }

    /// Handles a group brace found in command position. A `{ ...; }` group
    /// runs in the current shell, so the braces are pure structure and
    /// neither emits a command; the stack only tracks nesting depth.
    ///
    /// Tracking must survive draining, or a `{`...`}` pair split by an
    /// unrelated skip on one line (`{ gcc $X a.c; }`) would desync: the
    /// `{` is recorded before the skip, and swallowing the `}` after it
    /// would leak a phantom "still open" entry and fabricate an
    /// unbalanced-brace report. So a close is always honored: it may
    /// balance a real earlier open, and over-popping is a harmless skip,
    /// while an open is ignored once draining, because the drained
    /// text's command position is untrustworthy and a spurious open would
    /// itself fabricate the imbalance. Any leading assignment before a
    /// brace is meaningless (`sh` rejects `VAR=x {`) and is discarded.
    fn accept_brace(&mut self, text: &str, line: usize) {
        self.assignments.clear();
        if text == "{" {
            if !self.draining {
                self.open_braces.push(line);
            }
        } else if self.open_braces.pop().is_none() {
            self.skip_line(line, SkipReason::UnbalancedBrace);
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
    /// and discards everything the line produced or still produces: a
    /// construct the parser cannot follow makes the whole line untrusted,
    /// per the contract's "never guesses" clause.
    fn skip_line(&mut self, line: usize, reason: SkipReason) {
        if !self.draining {
            self.ready.push_back(Event::Skipped(SkippedLine { line, reason }));
            self.draining = true;
        }
        self.clear_command();
        self.line_executions.clear();
    }

    fn clear_command(&mut self) {
        self.assignments.clear();
        self.words.clear();
    }

    fn accept_word(&mut self, word: Word, line: usize) {
        if self.words.is_empty() {
            if let Some((name, value)) = split_assignment(&word.text) {
                self.assignments.push((name, value));
                return;
            }
            // The executable position: the one place where an unexpanded
            // glob or a shell control word means the line is not a simple
            // command.
            if word.has_unquoted_glob {
                self.skip_line(line, SkipReason::GlobInExecutable);
                return;
            }
            if KEYWORDS.contains(&word.text.as_str()) {
                self.skip_line(line, SkipReason::Keyword);
                return;
            }
            // Group braces in command position are intercepted before the
            // drain gate in `accept`, so they never reach here; a `{`/`}`
            // that does arrive is a plain argument in a later position.
            self.command_line = line;
        }
        self.words.push(word.text);
    }

    /// Completes the current command: `cd` mutates the working directory
    /// and produces no event (it is a shell builtin that never reaches
    /// `exec()`), an assignment-only or empty segment produces nothing,
    /// and everything else becomes an execution on the line buffer.
    fn finish_command(&mut self) {
        if self.words.is_empty() {
            self.assignments.clear();
            return;
        }
        match self.words[0].as_str() {
            "cd" => {
                self.apply_cd();
                self.clear_command();
                return;
            }
            "pushd" => {
                self.apply_pushd();
                self.clear_command();
                return;
            }
            "popd" => {
                self.apply_popd();
                self.clear_command();
                return;
            }
            _ => {}
        }
        let execution = self.build_execution();
        self.line_executions.push(execution);
        self.clear_command();
    }

    fn build_execution(&mut self) -> intercept::Execution {
        let mut environment = self.base_environment.clone();
        for (name, value) in self.assignments.drain(..) {
            environment.insert(name, value);
        }
        let executable = PathBuf::from(&self.words[0]);
        intercept::Execution {
            executable,
            arguments: std::mem::take(&mut self.words),
            working_dir: self.working_dir.clone(),
            environment,
        }
    }

    /// A bare `cd` leaves the model unchanged (the real target would be
    /// `$HOME`, which an expansion-bearing line never reaches anyway).
    /// `cd -` restores the previous directory when one is known and is a
    /// loud skip otherwise. The `-` is an OLDPWD reference, never a
    /// directory name to join.
    fn apply_cd(&mut self) {
        let Some(target) = self.words.get(1) else {
            return;
        };
        if target == "-" {
            match self.previous_working_dir.take() {
                Some(previous) => {
                    self.previous_working_dir = Some(self.working_dir.clone());
                    self.working_dir = previous;
                }
                None => self.skip_line(self.command_line, SkipReason::UnsupportedCd),
            }
            return;
        }
        self.previous_working_dir = Some(self.working_dir.clone());
        self.working_dir = resolve_path(&self.working_dir, target);
    }

    /// `pushd <dir>` saves the current directory and goes to `dir`. It
    /// leaves the previous directory (`cd -`) alone. Other forms (bare,
    /// `+N`, `-n`, several words) are a loud skip.
    fn apply_pushd(&mut self) {
        match self.words.as_slice() {
            [_, target] if !target.starts_with(['-', '+']) => {
                let target = resolve_path(&self.working_dir, target);
                self.directory_stack.push(std::mem::replace(&mut self.working_dir, target));
            }
            _ => self.skip_line(self.command_line, SkipReason::UnsupportedCd),
        }
    }

    /// A bare `popd` restores the saved directory, or the start directory
    /// on an empty stack. It leaves the previous directory alone.
    fn apply_popd(&mut self) {
        if self.words.len() != 1 {
            self.skip_line(self.command_line, SkipReason::UnsupportedCd);
            return;
        }
        self.working_dir = self.directory_stack.pop().unwrap_or_else(|| self.initial_working_dir.clone());
    }
}

/// Splits a fully-resolved word into a `(name, value)` assignment pair when
/// it looks like `IDENT=value`. Operates on the already quote-resolved text:
/// a valid assignment's name portion can never itself contain quotes, so
/// checking the resolved text is equivalent to checking the raw prefix.
fn split_assignment(text: &str) -> Option<(String, String)> {
    let eq = text.find('=')?;
    let name = &text[..eq];
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some((name.to_string(), text[eq + 1..].to_string()))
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

    /// The collected form of a whole parse, for assertion convenience;
    /// production callers consume [`parse`] incrementally instead.
    struct Interpretation {
        executions: Vec<intercept::Execution>,
        skipped: Vec<SkippedLine>,
    }

    fn interpret(input: &str, context: &Context) -> Interpretation {
        let mut executions = Vec::new();
        let mut skipped = Vec::new();
        for event in parse(input.as_bytes(), context) {
            match event.expect("an in-memory reader cannot fail") {
                Event::Execution(execution) => executions.push(execution),
                Event::Skipped(line) => skipped.push(line),
            }
        }
        Interpretation { executions, skipped }
    }

    fn context(working_dir: &str, environment: &[(&str, &str)]) -> Context {
        Context {
            working_dir: PathBuf::from(working_dir),
            environment: environment.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    fn execution(
        executable: &str,
        arguments: &[&str],
        working_dir: &str,
        environment: &[(&str, &str)],
    ) -> intercept::Execution {
        intercept::Execution {
            executable: PathBuf::from(executable),
            arguments: arguments.iter().map(|a| a.to_string()).collect(),
            working_dir: PathBuf::from(working_dir),
            environment: environment.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    /// Shorthand for the common shape: commands from `/build` with an
    /// empty base environment, asserting only the argument vectors.
    fn arguments_of(input: &str) -> Vec<Vec<String>> {
        let result = interpret(input, &context("/build", &[]));
        assert!(result.skipped.is_empty(), "unexpected skips for {input:?}");
        result.executions.into_iter().map(|e| e.arguments).collect()
    }

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    // Requirements: input-shell-text
    #[test]
    fn events_stream_in_input_order() {
        let input = "gcc -c a.c\ngcc $X b.c\ngcc -c c.c\n";

        let result: Vec<Event> = parse(input.as_bytes(), &context("/build", &[]))
            .map(|event| event.expect("an in-memory reader cannot fail"))
            .collect();

        assert_eq!(result.len(), 3);
        assert!(matches!(&result[0], Event::Execution(e) if e.arguments == args(&["gcc", "-c", "a.c"])));
        assert!(matches!(&result[1], Event::Skipped(s) if s.line == 2));
        assert!(matches!(&result[2], Event::Execution(e) if e.arguments == args(&["gcc", "-c", "c.c"])));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_read_failure_surfaces_as_the_last_event() {
        struct FailingReader;

        impl std::io::Read for FailingReader {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("read failure"))
            }
        }

        let context = context("/build", &[]);
        let mut sut = parse(std::io::BufReader::new(FailingReader), &context);

        assert!(matches!(sut.next(), Some(Err(_))));
        assert!(sut.next().is_none(), "the stream must be over after a read error");
    }

    // Requirements: input-shell-text
    #[test]
    fn emits_one_execution_per_simple_command() {
        let result = interpret("mv objs/a.o a.lo", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("mv", &["mv", "objs/a.o", "a.lo"], "/build", &[])]);
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn emits_execution_for_a_compile_command() {
        let result = interpret("gcc -c -o foo.o foo.c", &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![execution("gcc", &["gcc", "-c", "-o", "foo.o", "foo.c"], "/build", &[])]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn resolves_quotes_escapes_and_continuations_into_arguments() {
        let cases: Vec<(&str, Vec<Vec<String>>)> = vec![
            (
                "gcc -O3 -I. -include zconf.h -c -o adler32.o ../zlib-1.3.1/adler32.c",
                vec![args(&[
                    "gcc",
                    "-O3",
                    "-I.",
                    "-include",
                    "zconf.h",
                    "-c",
                    "-o",
                    "adler32.o",
                    "../zlib-1.3.1/adler32.c",
                ])],
            ),
            ("ar rc libz.a a.o b.o ", vec![args(&["ar", "rc", "libz.a", "a.o", "b.o"])]),
            ("gcc -DNAME='a b' foo.c", vec![args(&["gcc", "-DNAME=a b", "foo.c"])]),
            ("gcc \"-DX=y z\" foo.c", vec![args(&["gcc", "-DX=y z", "foo.c"])]),
            ("gcc foo\\ bar.c", vec![args(&["gcc", "foo bar.c"])]),
            ("gcc -c \\\n foo.c", vec![args(&["gcc", "-c", "foo.c"])]),
            ("gcc foo.c # build it", vec![args(&["gcc", "foo.c"])]),
            ("# comment", vec![]),
            ("", vec![]),
            ("   \n  \n", vec![]),
            ("gcc X=y foo.c", vec![args(&["gcc", "X=y", "foo.c"])]),
            ("gcc *.c", vec![args(&["gcc", "*.c"])]),
            ("gcc '$CFLAGS' foo.c", vec![args(&["gcc", "$CFLAGS", "foo.c"])]),
        ];

        for (input, expected) in cases {
            let result = arguments_of(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn splits_commands_on_separators() {
        let cases: Vec<(&str, Vec<Vec<String>>)> = vec![
            (
                "mkdir objs 2>/dev/null || test -d objs",
                vec![args(&["mkdir", "objs"]), args(&["test", "-d", "objs"])],
            ),
            ("echo a; echo b", vec![args(&["echo", "a"]), args(&["echo", "b"])]),
            ("echo a\necho b", vec![args(&["echo", "a"]), args(&["echo", "b"])]),
            ("echo a && echo b", vec![args(&["echo", "a"]), args(&["echo", "b"])]),
            ("echo a | echo b", vec![args(&["echo", "a"]), args(&["echo", "b"])]),
            ("echo a &", vec![args(&["echo", "a"])]),
        ];

        for (input, expected) in cases {
            let result = arguments_of(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn strips_redirections_from_arguments() {
        let cases: Vec<(&str, Vec<Vec<String>>)> = vec![
            ("cmd < input.txt", vec![args(&["cmd"])]),
            ("cmd >> log.txt", vec![args(&["cmd"])]),
            ("cmd 1>out 2>err", vec![args(&["cmd"])]),
            ("cmd >&2", vec![args(&["cmd"])]),
            ("cmd <<< input", vec![args(&["cmd"])]),
            ("cmd >| out.txt", vec![args(&["cmd"])]),
        ];

        for (input, expected) in cases {
            let result = arguments_of(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn skips_unsupported_constructs_with_the_right_reason() {
        let cases: Vec<(&str, SkipReason)> = vec![
            ("gcc $(pkg-config --cflags x) foo.c", SkipReason::CommandSubstitution),
            ("gcc `date`", SkipReason::CommandSubstitution),
            ("gcc $CFLAGS foo.c", SkipReason::ParameterExpansion),
            ("gcc ${CFLAGS} foo.c", SkipReason::ParameterExpansion),
            ("*.sh arg", SkipReason::GlobInExecutable),
            ("cat <<EOF", SkipReason::HereDoc),
            ("(ranlib libz.a || true) >/dev/null 2>&1", SkipReason::Subshell),
            ("gcc 'unterminated", SkipReason::UnterminatedQuote),
            ("gcc \"also unterminated", SkipReason::UnterminatedQuote),
        ];

        for (input, reason) in cases {
            let result = interpret(input, &context("/build", &[]));
            assert!(result.executions.is_empty(), "no executions expected for {input:?}");
            assert_eq!(result.skipped.len(), 1, "exactly one skip expected for {input:?}");
            assert_eq!(result.skipped[0].reason, reason, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_line_with_several_unsupported_constructs_is_one_skip() {
        // Two keyword segments (`for ...; do`) and a `; done` would each
        // have been a skip per segment; the line-granular rule reports the
        // line once, with the first reason.
        let result = interpret("for i in a b; do", &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(result.skipped.len(), 1, "one skip per line, not one per segment");
        assert_eq!(result.skipped[0].reason, SkipReason::Keyword);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skip_poisons_the_whole_line_in_both_directions() {
        // The contract skips the whole line, so a supported command
        // sharing a line with an unsupported construct is dropped no
        // matter which side of the separator it is on.
        let cases: Vec<&str> = vec!["gcc -c ok.c && gcc $X bad.c", "gcc $X bad.c && gcc -c ok.c"];

        for input in cases {
            let result = interpret(input, &context("/build", &[]));
            assert!(result.executions.is_empty(), "whole line must be dropped for {input:?}");
            assert_eq!(result.skipped.len(), 1, "case: {input:?}");
            assert_eq!(result.skipped[0].reason, SkipReason::ParameterExpansion, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    // `cd`/`..` resolution goes through `std::path`, so these POSIX
    // absolute-path assertions hold on Unix only; on Windows the same
    // input yields backslash-separated, drive-relative paths. parse sh
    // targets POSIX `sh` dry-run output, so Unix is where this matters.
    #[cfg(unix)]
    #[test]
    fn cd_on_same_line_affects_the_following_command_only() {
        let result = interpret("cd sub && gcc -c foo.c", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "foo.c"], "/build/sub", &[])]);
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn cd_persists_across_logical_lines() {
        let result = interpret("cd sub\ngcc -c foo.c", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "foo.c"], "/build/sub", &[])]);
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn relative_cd_with_dotdot_normalizes_lexically() {
        let result = interpret("cd ../bar && gcc x.c", &context("/build/foo", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "x.c"], "/build/bar", &[])]);
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn cd_dotdot_stays_pinned_at_the_filesystem_root() {
        let cases: Vec<(&str, &str, &str)> = vec![
            ("/build/foo", "cd ../bar && gcc x.c", "/build/bar"),
            ("/build", "cd ../../other && gcc x.c", "/other"),
            ("/", "cd .. && gcc x.c", "/"),
            ("/build", "cd /abs/x && gcc x.c", "/abs/x"),
            ("/build", "cd . && gcc x.c", "/build"),
        ];

        for (working_dir, input, expected_dir) in cases {
            let result = interpret(input, &context(working_dir, &[]));
            assert_eq!(
                result.executions,
                vec![execution("gcc", &["gcc", "x.c"], expected_dir, &[])],
                "case: {input:?} from {working_dir:?}"
            );
        }
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn cd_dash_restores_the_previous_working_directory() {
        let result = interpret("cd sub\ncd -\ngcc x.c", &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![execution("gcc", &["gcc", "x.c"], "/build", &[])],
            "cd - must restore the previous directory, never join a l l `-`"
        );
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn cd_dash_toggles_between_the_last_two_directories() {
        let result = interpret("cd sub\ncd -\ncd -\ngcc x.c", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "x.c"], "/build/sub", &[])]);
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn cd_dash_without_a_previous_directory_is_a_loud_skip() {
        let result = interpret("cd -\ngcc x.c", &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![execution("gcc", &["gcc", "x.c"], "/build", &[])],
            "the working directory must stay unchanged"
        );
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::UnsupportedCd);
        assert_eq!(result.skipped[0].line, 1);
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn bare_cd_leaves_the_working_directory_unchanged() {
        let result = interpret("cd\ngcc -c foo.c", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "foo.c"], "/build", &[])]);
        assert!(result.skipped.is_empty(), "a bare cd must not be a skip");
    }

    // Requirements: input-shell-text
    #[test]
    fn make_markers_push_and_pop_the_working_directory() {
        let input = "make[1]: Entering directory '/build/lib'\n\
                     gcc -c a.c\n\
                     make[1]: Leaving directory '/build/lib'\n\
                     gcc -c b.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/build/lib", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
            ]
        );
        assert!(result.skipped.is_empty(), "markers must not be reported as skips");
    }

    // Requirements: input-shell-text
    #[test]
    fn recognizes_entering_marker_without_job_number() {
        let input = "make: Entering directory `/build/lib'\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build/lib", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn leaving_marker_with_empty_stack_falls_back_to_initial_working_dir() {
        let input = "make[1]: Leaving directory '/build/lib'\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn nested_make_markers_pop_to_the_enclosing_directory() {
        let input = "make[1]: Entering directory '/a/b'\n\
                     make[2]: Entering directory '/a/b/c'\n\
                     gcc -c inner.c\n\
                     make[2]: Leaving directory '/a/b/c'\n\
                     gcc -c outer.c\n";

        let result = interpret(input, &context("/a", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "inner.c"], "/a/b/c", &[]),
                execution("gcc", &["gcc", "-c", "outer.c"], "/a/b", &[]),
            ]
        );
        assert!(result.skipped.is_empty(), "markers must not be reported as skips");
    }

    // Requirements: input-shell-text
    #[test]
    fn leaving_past_the_bottom_of_the_stack_falls_back_to_initial_working_dir() {
        let input = "make[1]: Entering directory '/a/b'\n\
                     make[1]: Leaving directory '/a/b'\n\
                     make[1]: Leaving directory '/a/b'\n\
                     gcc -c a.c\n";

        let result = interpret(input, &context("/a", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/a", &[])]);
    }

    // Requirements: input-shell-text
    //
    // A recursive-make log saved on Windows carries `\r\n` line endings;
    // the marker must still parse and the directory must carry no `\r`.
    #[test]
    fn crlf_terminated_make_marker_still_parses() {
        let input = "make[1]: Entering directory '/build/lib'\r\ngcc -c a.c\r\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build/lib", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_cd_before_entering_is_restored_after_leaving() {
        let input = "cd /x\n\
                     make[1]: Entering directory '/b/lib'\n\
                     make[1]: Leaving directory '/b/lib'\n\
                     gcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/x", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_sibling_entering_after_leaving_with_a_cd_between_goes_to_the_sibling() {
        let input = "make[1]: Entering directory '/b/lib'\n\
                     cd gen\n\
                     make[1]: Leaving directory '/b/lib'\n\
                     make[1]: Entering directory '/b/src'\n\
                     gcc -c a.c\n";

        let result = interpret(input, &context("/b", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/b/src", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn entering_and_leaving_with_no_command_between_change_nothing() {
        let input = "make[1]: Entering directory '/b/lib'\n\
                     make[1]: Leaving directory '/b/lib'\n\
                     gcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn leaving_on_an_empty_stack_after_a_cd_goes_to_the_start_directory() {
        let input = "cd /x\n\
                     make[1]: Leaving directory '/b/lib'\n\
                     gcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn markers_do_not_touch_the_previous_directory_of_cd_dash() {
        let input = "cd /x\n\
                     make[1]: Entering directory '/b/lib'\n\
                     make[1]: Leaving directory '/b/lib'\n\
                     cd -\n\
                     gcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_marker_split_by_a_continuation_is_not_a_marker() {
        let input = "make[1]: Entering \\\ndirectory '/a'\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1, "the joined text is a command, here with a glob executable");
    }

    // Requirements: input-shell-text
    #[test]
    fn a_marker_line_after_a_continuation_is_joined_to_the_previous_command() {
        let input = "gcc -c a.c \\\nmake[1]: Entering directory '/a b'\ngcc -c b.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c", "pushd", "/a b"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn a_marker_inside_a_heredoc_body_stays_body_text() {
        let input = "cat <<EOF\nmake[1]: Entering directory '/a'\nEOF\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1, "only the `<<` line itself is a loud skip");
    }

    // Requirements: input-shell-text
    #[test]
    fn pushd_and_popd_commands_move_the_working_directory() {
        let input = "pushd /a\ngcc -c a.c\npushd sub\ngcc -c b.c\npopd\ngcc -c c.c\npopd\ngcc -c d.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/a", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/a/sub", &[]),
                execution("gcc", &["gcc", "-c", "c.c"], "/a", &[]),
                execution("gcc", &["gcc", "-c", "d.c"], "/build", &[]),
            ]
        );
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn popd_on_an_empty_stack_goes_to_the_start_directory() {
        let input = "cd /x\npopd\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn pushd_and_popd_leave_the_previous_directory_of_cd_dash_alone() {
        let input = "cd /x\npushd /a\npopd\ncd -\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn unsupported_pushd_and_popd_forms_are_skipped() {
        for line in ["pushd", "pushd +1", "pushd -n x", "popd +1"] {
            let input = format!("{line}\ngcc -c a.c\n");

            let result = interpret(&input, &context("/build", &[]));

            assert_eq!(result.skipped.len(), 1, "input: {line}");
            assert_eq!(result.skipped[0].reason, SkipReason::UnsupportedCd, "input: {line}");
            assert_eq!(result.skipped[0].line, 1, "input: {line}");
            assert_eq!(
                result.executions,
                vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])],
                "input: {line}"
            );
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn per_command_assignment_overlays_the_base_environment() {
        let result = interpret("CC=gcc gcc -c foo.c", &context("/build", &[("PATH", "/usr/bin")]));

        assert_eq!(
            result.executions,
            vec![execution("gcc", &["gcc", "-c", "foo.c"], "/build", &[("PATH", "/usr/bin"), ("CC", "gcc")])]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn a_plain_command_keeps_the_base_environment_unchanged() {
        let result = interpret("gcc -c foo.c", &context("/build", &[("PATH", "/usr/bin")]));

        assert_eq!(
            result.executions,
            vec![execution("gcc", &["gcc", "-c", "foo.c"], "/build", &[("PATH", "/usr/bin")])]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn skips_propagate_with_the_absolute_physical_line() {
        let input = "gcc -c foo.c\n(ranlib libz.a || true) >/dev/null 2>&1\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "foo.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(
            result.skipped[0].line, 2,
            "skip must report the physical start line, not the lexer's line-1"
        );
        assert_eq!(result.skipped[0].reason, SkipReason::Subshell);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_quoted_value_split_by_a_real_newline_yields_no_fabricated_executions() {
        // `gcc 'a` / `b' foo.c`: quote state never crosses a newline, so
        // the quote that spans one never gets to close: each half must be
        // skipped loudly as UnterminatedQuote, and neither half may
        // fabricate a command.
        let input = "gcc 'a\nb' foo.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert!(result.executions.is_empty(), "must not fabricate a command from a split quote");
        assert_eq!(result.skipped.len(), 2);
        assert_eq!(result.skipped[0].reason, SkipReason::UnterminatedQuote);
        assert_eq!(result.skipped[1].reason, SkipReason::UnterminatedQuote);
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unterminated_quote_in_a_redirect_target_is_a_loud_skip() {
        let result = interpret("cmd > 'oops", &context("/build", &[]));

        assert!(result.executions.is_empty(), "the command before the redirect must not survive");
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::UnterminatedQuote);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_quoted_redirect_target_spanning_a_newline_fabricates_nothing() {
        // The double-quoted target swallows the newline in real sh; here
        // each physical line must be an UnterminatedQuote skip, and the
        // `gcc -c fake.c` text inside the quote must not become an event.
        let input = "cmd > \"a\ngcc -c fake.c > b\"\n";

        let result = interpret(input, &context("/build", &[]));

        assert!(result.executions.is_empty(), "must not fabricate commands from quoted redirect text");
        assert_eq!(result.skipped.len(), 2);
        assert_eq!(result.skipped[0].line, 1);
        assert_eq!(result.skipped[0].reason, SkipReason::UnterminatedQuote);
        assert_eq!(result.skipped[1].line, 2);
        assert_eq!(result.skipped[1].reason, SkipReason::UnterminatedQuote);
    }

    // Requirements: input-shell-text
    #[test]
    fn substitution_in_a_discarded_redirect_target_is_not_a_skip() {
        // The redirect target never reaches the argv, so an unresolved
        // path there loses nothing the database needs: the event is
        // emitted cleanly, and no fragment of the target (even one with
        // a space inside the substitution) leaks into the arguments.
        let cases: Vec<&str> = vec!["gcc -c foo.c > $(logdir)/x.log", "gcc -c foo.c > $(dirname x)/log"];

        for input in cases {
            let result = interpret(input, &context("/build", &[]));
            assert_eq!(
                result.executions,
                vec![execution("gcc", &["gcc", "-c", "foo.c"], "/build", &[])],
                "case: {input:?}"
            );
            assert!(result.skipped.is_empty(), "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unterminated_substitution_in_a_redirect_target_is_a_loud_skip() {
        let result = interpret("cmd > $(oops\ngcc -c a.c\n", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].line, 1);
        assert_eq!(result.skipped[0].reason, SkipReason::UnterminatedQuote);
    }

    // Requirements: input-shell-text
    #[test]
    fn all_skipped_input_yields_no_executions() {
        let input = "(ranlib libz.a || true) >/dev/null 2>&1\ngcc $CFLAGS foo.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(result.skipped.len(), 2);
        assert_eq!(result.skipped[0].reason, SkipReason::Subshell);
        assert_eq!(result.skipped[1].reason, SkipReason::ParameterExpansion);
    }

    // Requirements: input-shell-text
    #[test]
    fn heredoc_body_lines_are_swallowed_not_fabricated_into_commands() {
        let input = "cat <<EOF\nsome random text\nEOF\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1, "only the `<<` line itself is a loud skip");
        assert_eq!(result.skipped[0].reason, SkipReason::HereDoc);
    }

    // Requirements: input-shell-text
    #[test]
    fn heredoc_with_quoted_delimiter_swallows_its_body() {
        let input = "cat <<'EOF'\n$notexpanded\nEOF\ngcc -c b.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "b.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_space_indented_delimiter_line_is_body_not_terminator() {
        // Real sh ends a `<<EOF` body only at an undecorated delimiter
        // line; `  EOF` and `echo pwned` are body text and must not be
        // tokenized into commands.
        let input = "cat <<EOF\n  EOF\necho pwned\nEOF\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::HereDoc);
    }

    // Requirements: input-shell-text
    #[test]
    fn dash_heredoc_matches_a_tab_indented_terminator() {
        let input = "cat <<-EOF\n\tbody\n\tEOF\ngcc -c c.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "c.c"], "/build", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn herestring_is_not_mistaken_for_a_heredoc() {
        let result = interpret("cmd <<< input\n", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("cmd", &["cmd"], "/build", &[])]);
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn heredoc_inside_a_trailing_comment_swallows_nothing() {
        let input = "gcc -c a.c # see <<EOF docs\ngcc -c b.c\ngcc -c c.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "c.c"], "/build", &[]),
            ]
        );
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn heredoc_inside_a_subshell_does_not_swallow_the_rest_of_the_input() {
        let input = "(cat <<EOF)\ngcc -c real.c\nEOF\ngcc -c after.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![execution("gcc", &["gcc", "-c", "after.c"], "/build", &[])],
            "the delimiter is EOF, not EOF), so the body ends at line 3"
        );
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::Subshell);
    }

    // Requirements: input-shell-text
    #[test]
    fn clobber_redirect_does_not_fabricate_an_execution() {
        let result = interpret("cc -c x.c >| out.txt", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("cc", &["cc", "-c", "x.c"], "/build", &[])]);
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn a_brace_group_is_transparent_and_emits_its_inner_commands() {
        let cases: Vec<(&str, Vec<Vec<String>>)> = vec![
            ("{ echo a; }", vec![args(&["echo", "a"])]),
            ("{ echo a;}", vec![args(&["echo", "a"])]),
            ("{ gcc -c a.c; gcc -c b.c; }", vec![args(&["gcc", "-c", "a.c"]), args(&["gcc", "-c", "b.c"])]),
            // The braces are structural: a trailing redirect on the group
            // is stripped like any other, and nothing brace-shaped leaks
            // into an argument vector.
            ("{ echo a; } > log", vec![args(&["echo", "a"])]),
        ];

        for (input, expected) in cases {
            let result = arguments_of(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_brace_group_may_span_lines() {
        let input = "{\ngcc -c a.c\ngcc -c b.c\n}\ngcc -c c.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "c.c"], "/build", &[]),
            ]
        );
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn nested_brace_groups_balance_by_depth() {
        let result = interpret("{ { echo a; }; echo b; }", &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("echo", &["echo", "a"], "/build", &[]),
                execution("echo", &["echo", "b"], "/build", &[]),
            ]
        );
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn cd_inside_a_group_persists_after_the_closing_brace() {
        // A brace group runs in the current shell, so unlike a subshell
        // its `cd` leaks out: the command after the group must be recorded
        // in the directory the group changed to.
        let result = interpret("{ cd sub; gcc -c a.c; }\ngcc -c b.c", &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/build/sub", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build/sub", &[]),
            ]
        );
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn a_closing_brace_keeps_being_an_argument_when_not_in_command_position() {
        // `}` is a reserved word only in command position; after other
        // words it is an ordinary argument, and must not be read as a
        // group close (which would then look unbalanced).
        let result = interpret("echo a }", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("echo", &["echo", "a", "}"], "/build", &[])]);
        assert!(result.skipped.is_empty());
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unmatched_closing_brace_skips_its_line_loudly() {
        let result = interpret("echo a; }", &context("/build", &[]));

        assert!(result.executions.is_empty(), "an unmatched `}}` is a syntax error: the line is skipped");
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::UnbalancedBrace);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skip_between_matching_braces_does_not_leak_a_phantom_open() {
        // The `{` opens before the `$X` skip poisons the line and the `}`
        // closes after it: the pair is balanced in the source, so the run
        // must report only the parameter expansion, never a fabricated
        // unbalanced brace at end of input from a half-tracked group.
        let result = interpret("{ gcc $X foo.c; }", &context("/build", &[]));

        assert!(result.executions.is_empty(), "the poisoned line emits nothing");
        assert_eq!(result.skipped.len(), 1, "one skip only: the braces balance");
        assert_eq!(result.skipped[0].reason, SkipReason::ParameterExpansion);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_phantom_open_does_not_mask_a_later_unmatched_brace() {
        // Line 1's braces balance despite its skip; the stray `}` on line
        // 2 must still be caught, not absorbed by a leaked open from line
        // 1. Both lines are fully skipped, so nothing is emitted.
        let result = interpret("{ gcc $X foo.c; }\necho a; }", &context("/build", &[]));

        assert!(result.executions.is_empty(), "both lines are skipped");
        assert_eq!(result.skipped.len(), 2);
        assert_eq!(result.skipped[0].reason, SkipReason::ParameterExpansion);
        assert_eq!(result.skipped[0].line, 1);
        assert_eq!(result.skipped[1].reason, SkipReason::UnbalancedBrace);
        assert_eq!(result.skipped[1].line, 2);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_group_left_open_at_end_of_input_is_reported_against_its_opening_line() {
        // The inner command is best-effort kept (it is very likely real),
        // but the unclosed group is flagged loudly on the `{` line.
        let input = "gcc -c a.c\n{ gcc -c b.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
            ]
        );
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::UnbalancedBrace);
        assert_eq!(result.skipped[0].line, 2, "the skip cites the line the open brace was on");
    }

    // Requirements: input-log-parsing
    #[test]
    fn a_crlf_continuation_joins_the_lines() {
        let result = arguments_of("gcc -c \\\r\n foo.c\r\n");

        assert_eq!(result, vec![args(&["gcc", "-c", "foo.c"])]);
    }

    // Requirements: input-log-parsing
    #[test]
    fn a_crlf_heredoc_terminator_ends_the_body() {
        let input = "cat <<EOF\r\nsome text\r\nEOF\r\ngcc -c a.c\r\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
    }

    // Requirements: input-log-parsing
    #[test]
    fn a_backslash_on_the_last_line_is_dropped() {
        let cases = ["gcc -c a.c \\", "gcc -c a.c \\\n", "gcc -c a.c \\\r\n"];

        for input in cases {
            let result = arguments_of(input);

            assert_eq!(result, vec![args(&["gcc", "-c", "a.c"])], "case: {input:?}");
        }
    }
}
