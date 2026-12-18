// SPDX-License-Identifier: GPL-3.0-or-later

//! Groups the token stream (see [`super::tokenizer`]) into [`Unit`]s, as a
//! streaming iterator. The positional classification of words (leading
//! `VAR=value` assignments, keywords, function definitions and group
//! braces in command position) lives here, and nothing else: giving a
//! command a meaning is the job of [`super::assembler`]. It never looks at
//! characters: everything lexical was resolved by the tokenizer.
//!
//! A command is yielded the moment its terminator arrives, so nothing waits
//! for the end of the line. Each token gives at most one unit; at end of
//! input the last command comes first, then a group still open. A line skip (a keyword, a function definition,
//! a here-document, an unbalanced brace, or a whole-line skip from the
//! tokenizer) drops the command in progress and drains the rest of the
//! line. Commands yielded before it stand: a skip never reaches back.
//!
//! No ambient I/O: the parser reads only the supplied reader, never
//! `std::env` or `std::fs`. The initial working directory and base
//! environment are inputs supplied by the caller through [`Context`]; the
//! mode layer is responsible for reading them from the real process.

use super::assembler::Assembler;
pub use super::assembler::Context;
use super::make::MakePrintDirectoryFilter;
use super::tokenizer::{Separator, SkipReason, Token, Tokenizer, Word};
use crate::parse::NumberedLines;
use std::io;

/// Parses shell command text from `input`, starting from
/// `context.working_dir` and `context.environment`. Returns an iterator
/// of [`Event`]s; a read failure surfaces as an `Err` item and ends the
/// stream. Memory is bounded by the longest logical line.
pub fn parse<R: io::BufRead>(
    input: R,
    context: &Context,
) -> Assembler<'_, ShellParser<Tokenizer<MakePrintDirectoryFilter<NumberedLines<R>>>>> {
    let tokens = Tokenizer::new(MakePrintDirectoryFilter::new(NumberedLines::new(input)));
    Assembler::new(ShellParser::new(tokens), context)
}

/// Shell keywords that put a command in "not a simple command" territory
/// when found in the executable position.
const KEYWORDS: &[&str] =
    &["case", "for", "while", "until", "if", "do", "done", "then", "else", "elif", "fi", "esac"];

/// One grouped item of the shell text, carrying the physical line it
/// belongs to in the stream.
#[derive(Debug, PartialEq, Eq)]
pub enum Unit {
    /// A simple command: its leading assignments and its words.
    Command { assignments: Vec<(String, Word)>, words: Vec<Word> },
    /// An assignment-only command: each name has its value from here on.
    Assignment(Vec<(String, Word)>),
    /// An assignment-only command that may not have run, or ran in a child
    /// process (after `&&`, `||` or `|`, before `|` or `&`, or inside a
    /// group), or a form whose value is not tracked: the names are no
    /// longer known.
    Unset(Vec<String>),
    /// A group still open at end of input, on the line its outermost `{`
    /// opened on. The commands inside were already yielded.
    UnclosedGroup,
    /// A line skip: the rest of the line is drained, so no further skip or
    /// command follows on it.
    Skip(SkipReason),
}

/// The streaming parser: an [`Iterator`] of [`Unit`]s over the
/// tokenizer's output. A lightweight state machine: its only buffer is
/// the current command's words, bounded by one logical line.
pub struct ShellParser<I> {
    tokens: I,
    /// Set from a line skip until the next Newline: the rest of the line
    /// is discarded, and further skips on it are not reported again.
    draining: bool,
    assignments: Vec<(String, Word)>,
    words: Vec<Word>,
    /// Line of the current command's first word.
    command_line: usize,
    /// The separator that ended the previous command, while nothing but
    /// blank lines came since. It survives a newline: `a &&` then a
    /// line break goes on in `sh`.
    before: Option<Separator>,
    /// How many `{` groups are open, and the line the outermost opened
    /// on. A `{ ...; }` group runs in the current shell, so it needs no
    /// state snapshot. They only catch a `}` with no matching `{`, as a
    /// skip, and a `{` still open at end of input, as an unclosed group.
    /// Persists across lines: groups may span newlines.
    open_braces: usize,
    first_open_line: usize,
    /// Set when the token stream ended: only the unclosed group is left.
    ended: bool,
    /// Set when nothing more will be yielded.
    finished: bool,
}

impl<I> ShellParser<I> {
    pub fn new(tokens: I) -> Self {
        ShellParser {
            tokens,
            draining: false,
            assignments: Vec::new(),
            words: Vec::new(),
            command_line: 0,
            before: None,
            open_braces: 0,
            first_open_line: 0,
            ended: false,
            finished: false,
        }
    }
}

impl<I: Iterator<Item = io::Result<(usize, Token)>>> Iterator for ShellParser<I> {
    type Item = io::Result<(usize, Unit)>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.finished {
                return None;
            }
            if self.ended {
                self.finished = true;
                // A group left open at end of input is a syntax error `sh`
                // would have rejected; its inner commands were already
                // emitted (best-effort), so flag it against the earliest
                // still-open `{` rather than retract them.
                return (self.open_braces > 0).then_some(Ok((self.first_open_line, Unit::UnclosedGroup)));
            }
            match self.tokens.next() {
                None => {
                    self.ended = true;
                    // The tokenizer ends every line with a Newline token,
                    // so nothing is pending; flush defensively.
                    if let Some(unit) = self.finish_command(None) {
                        return Some(Ok(unit));
                    }
                }
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                Some(Ok((line, token))) => {
                    if let Some(unit) = self.accept(line, token) {
                        return Some(Ok(unit));
                    }
                }
            }
        }
    }
}

impl<I> ShellParser<I> {
    fn accept(&mut self, line: usize, token: Token) -> Option<(usize, Unit)> {
        match token {
            Token::Newline => {
                let unit = self.finish_command(None);
                self.draining = false;
                unit
            }
            Token::Separator(separator) => {
                if self.draining {
                    return None;
                }
                let unit = self.finish_command(Some(separator));
                self.before = Some(separator);
                unit
            }
            Token::Skip(reason) => self.skip_line(line, reason),
            Token::Word(word) => {
                // Group braces are reserved words only in command position
                // (no words pending on the current command). They must be
                // tracked even while draining (see `accept_brace`), so
                // brace handling runs before the drain gate; everything
                // else on a drained line is discarded.
                let brace = if self.words.is_empty() {
                    word.literal().filter(|t| t == "{" || t == "}")
                } else {
                    None
                };
                if let Some(brace) = brace {
                    self.accept_brace(&brace, line)
                } else if !self.draining {
                    self.accept_word(word, line)
                } else {
                    None
                }
            }
        }
    }

    /// Handles a group brace found in command position. A `{ ...; }` group
    /// runs in the current shell, so the braces are pure structure and
    /// neither emits a command; the stack only tracks nesting depth.
    ///
    /// Tracking must survive draining, or a `{`...`}` pair split by a
    /// skip on one line (`{ for x; }`) would desync: the `{` is recorded
    /// before the skip, and swallowing the `}` after it would leak a
    /// phantom "still open" entry and fabricate an unclosed-group
    /// report. So a close is always honored: it may balance a real earlier
    /// open, and over-popping is a harmless skip, while an open is ignored
    /// once draining, because the drained text's command position is
    /// untrustworthy and a spurious open would itself fabricate the
    /// imbalance. Any leading assignment before a brace is meaningless
    /// (`sh` rejects `VAR=x {`) and is discarded.
    fn accept_brace(&mut self, text: &str, line: usize) -> Option<(usize, Unit)> {
        self.assignments.clear();
        if text == "{" {
            if !self.draining {
                if self.open_braces == 0 {
                    self.first_open_line = line;
                }
                self.open_braces += 1;
            }
        } else if self.open_braces == 0 {
            return self.skip_line(line, SkipReason::UnbalancedBrace);
        } else {
            self.open_braces -= 1;
        }
        None
    }

    /// Emits one skip for the current line and drains the rest of it. The
    /// command in progress is dropped; commands already emitted stand.
    fn skip_line(&mut self, line: usize, reason: SkipReason) -> Option<(usize, Unit)> {
        let unit = (!self.draining).then_some((line, Unit::Skip(reason)));
        self.draining = true;
        self.before = None;
        self.clear_command();
        unit
    }

    fn clear_command(&mut self) {
        self.assignments.clear();
        self.words.clear();
    }

    fn accept_word(&mut self, word: Word, line: usize) -> Option<(usize, Unit)> {
        if self.words.is_empty() {
            if self.assignments.is_empty() {
                self.command_line = line;
            }
            if let Some(assignment) = split_assignment(&word) {
                self.assignments.push(assignment);
                return None;
            }
            if let Some(name) = unreadable_assignment_name(&word) {
                return Some((line, Unit::Unset(vec![name])));
            }
            if let Some(text) = word.literal() {
                if KEYWORDS.contains(&text.as_str()) {
                    return self.skip_line(line, SkipReason::Keyword);
                }
                if text == "function" || is_function_head(&text) {
                    return self.skip_line(line, SkipReason::FunctionDefinition);
                }
            }
        }
        let after_prefix_keyword = matches!(self.words.as_slice(), [first] if matches!(first.literal().as_deref(), Some("!" | "time")));
        let unset = if after_prefix_keyword { split_assignment(&word) } else { None };
        self.words.push(word);
        unset.map(|(name, _)| (line, Unit::Unset(vec![name])))
    }

    /// Completes the current command, ended by `after` (none at a
    /// newline). An empty segment produces nothing. An assignment-only
    /// command gives one [`Unit::Assignment`] with all its names, or a
    /// [`Unit::Unset`] when it may not have run in this shell: after
    /// `&&`, `||` or `|`, before `|` or `&`, or inside a group.
    fn finish_command(&mut self, after: Option<Separator>) -> Option<(usize, Unit)> {
        if self.words.is_empty() && self.assignments.is_empty() {
            return None;
        }
        let before = self.before.take();
        let line = self.command_line;
        let assignments = std::mem::take(&mut self.assignments);
        if !self.words.is_empty() {
            let words = std::mem::take(&mut self.words);
            return Some((line, Unit::Command { assignments, words }));
        }
        let conditional = matches!(before, Some(Separator::And | Separator::Or | Separator::Pipe))
            || matches!(after, Some(Separator::Pipe | Separator::Background))
            || self.open_braces > 0;
        let unit = if conditional {
            Unit::Unset(assignments.into_iter().map(|(name, _)| name).collect())
        } else {
            Unit::Assignment(assignments)
        };
        Some((line, unit))
    }
}

/// `name()` as the first word of a command: the head of a POSIX function
/// definition (`f() {`).
fn is_function_head(text: &str) -> bool {
    text.strip_suffix("()").is_some_and(|name| !name.is_empty())
}

/// The name of a `NAME+=value` or `NAME[index]=value` word. Bear does not
/// track what these store, so the name becomes unknown.
fn unreadable_assignment_name(word: &Word) -> Option<String> {
    use super::tokenizer::Part;
    let mut text = String::new();
    for part in &word.0 {
        match part {
            Part::Literal(piece) | Part::Glob(piece) => text.push_str(piece),
            _ => break,
        }
    }
    let head = &text[..text.find('=')?];
    let name = head.strip_suffix('+').or_else(|| head.split_once('[').map(|(name, _)| name))?;
    let mut chars = name.chars();
    let start = chars.next()?;
    let valid =
        (start.is_ascii_alphabetic() || start == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then(|| name.to_string())
}

/// Splits a word into a `(name, value)` assignment pair when it looks like
/// `IDENT=value`. The name sits in the word's first part: a valid name can
/// never hold an expansion, and quotes were already resolved.
fn split_assignment(word: &Word) -> Option<(String, Word)> {
    use super::tokenizer::Part;
    let (first, is_glob) = match word.0.first()? {
        Part::Literal(text) => (text, false),
        Part::Glob(text) => (text, true),
        _ => return None,
    };
    let eq = first.find('=')?;
    let name = &first[..eq];
    let mut chars = name.chars();
    let head = chars.next()?;
    if !(head.is_ascii_alphabetic() || head == '_') || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let rest = &first[eq + 1..];
    let mut value = Vec::with_capacity(word.0.len());
    if !rest.is_empty() {
        value.push(if is_glob { Part::Glob(rest.to_string()) } else { Part::Literal(rest.to_string()) });
    }
    value.extend(word.0[1..].iter().cloned());
    Some((name.to_string(), Word(value)))
}

#[cfg(test)]
mod layer_tests {
    use super::super::tokenizer::{Part, Separator};
    use super::*;

    fn word(text: &str) -> Token {
        Token::Word(literal(text))
    }

    fn literal(text: &str) -> Word {
        Word(vec![Part::Literal(text.to_string())])
    }

    fn glob_word(text: &str) -> Token {
        Token::Word(Word(vec![Part::Glob(text.to_string())]))
    }

    fn sep() -> Token {
        Token::Separator(Separator::Sequence)
    }

    fn units(tokens: Vec<(usize, Token)>) -> Vec<(usize, Unit)> {
        ShellParser::new(tokens.into_iter().map(Ok)).map(|item| item.unwrap()).collect()
    }

    fn command(assignments: &[(&str, &str)], words: &[&str]) -> Unit {
        Unit::Command {
            assignments: assignments.iter().map(|(n, v)| (n.to_string(), literal(v))).collect(),
            words: words.iter().map(|w| literal(w)).collect(),
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_command_takes_its_leading_assignments() {
        let tokens = vec![
            (1, word("CC=gcc")),
            (1, word("X=1")),
            (1, word("make")),
            (1, word("all")),
            (1, Token::Newline),
        ];

        let result = units(tokens);

        assert_eq!(result, vec![(1, command(&[("CC", "gcc"), ("X", "1")], &["make", "all"]))]);
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_value_keeps_the_parts_after_the_equals_sign() {
        let parameter = Part::Parameter { name: "X".to_string(), quoted: true };
        let token = Token::Word(Word(vec![Part::Literal("CC=a".to_string()), parameter.clone()]));
        let tokens = vec![(1, token), (1, word("gcc")), (1, Token::Newline)];

        let result = units(tokens);

        let value = Word(vec![Part::Literal("a".to_string()), parameter]);
        let expected =
            Unit::Command { assignments: vec![("CC".to_string(), value)], words: vec![literal("gcc")] };
        assert_eq!(result, vec![(1, expected)]);
    }

    fn assignment(name: &str, value: &str) -> Unit {
        Unit::Assignment(vec![(name.to_string(), literal(value))])
    }

    fn unset(name: &str) -> Unit {
        Unit::Unset(vec![name.to_string()])
    }

    fn sep_of(separator: Separator) -> Token {
        Token::Separator(separator)
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_only_command_gives_one_unit_with_all_its_names() {
        let tokens = vec![(1, word("A=1")), (1, word("B=2")), (1, Token::Newline)];

        let result = units(tokens);

        let expected =
            Unit::Assignment(vec![("A".to_string(), literal("1")), ("B".to_string(), literal("2"))]);
        assert_eq!(result, vec![(1, expected)]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_conditional_assignment_only_command_gives_one_unset_with_all_its_names() {
        let tokens = vec![
            (1, word("a")),
            (1, sep_of(Separator::And)),
            (1, word("A=1")),
            (1, word("B=2")),
            (1, Token::Newline),
        ];

        let result = units(tokens);

        let expected = Unit::Unset(vec!["A".to_string(), "B".to_string()]);
        assert_eq!(result, vec![(1, command(&[], &["a"])), (1, expected)]);
    }

    // Requirements: input-shell-text
    #[test]
    fn each_token_gives_at_most_one_unit() {
        let tokens =
            vec![(1, word("{")), (1, word("CC=x")), (1, word("D=y")), (1, Token::Newline), (2, word("gcc"))];
        let mut sut = ShellParser::new(tokens.into_iter().map(Ok));

        let first = sut.next().unwrap().unwrap();
        let second = sut.next().unwrap().unwrap();
        let third = sut.next();

        assert_eq!(first, (1, Unit::Unset(vec!["CC".to_string(), "D".to_string()])));
        assert_eq!(second, (2, command(&[], &["gcc"])));
        assert_eq!(third.unwrap().unwrap(), (1, Unit::UnclosedGroup));
        assert!(sut.next().is_none());
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_that_may_not_have_run_gives_unset() {
        let cases: Vec<(&str, Vec<(usize, Token)>)> = vec![
            ("a && CC=x", vec![(1, word("a")), (1, sep_of(Separator::And)), (1, word("CC=x"))]),
            ("a || CC=x", vec![(1, word("a")), (1, sep_of(Separator::Or)), (1, word("CC=x"))]),
            ("a | CC=x", vec![(1, word("a")), (1, sep_of(Separator::Pipe)), (1, word("CC=x"))]),
            ("CC=x | cat", vec![(1, word("CC=x")), (1, sep_of(Separator::Pipe)), (1, word("cat"))]),
            ("CC=x &", vec![(1, word("CC=x")), (1, sep_of(Separator::Background))]),
            ("{ CC=x; }", vec![(1, word("{")), (1, word("CC=x")), (1, sep()), (1, word("}"))]),
            (
                "a &&<newline>CC=x",
                vec![(1, word("a")), (1, sep_of(Separator::And)), (1, Token::Newline), (2, word("CC=x"))],
            ),
        ];

        for (input, mut tokens) in cases {
            tokens.push((2, Token::Newline));

            let result = units(tokens);

            assert!(result.iter().any(|(_, unit)| *unit == unset("CC")), "{input}: {result:?}");
            assert!(!result.iter().any(|(_, unit)| matches!(unit, Unit::Assignment(..))), "{input}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_plain_assignment_after_a_sequence_or_a_finished_line_stays_an_assignment() {
        let tokens = vec![
            (1, word("a")),
            (1, sep_of(Separator::And)),
            (1, word("b")),
            (1, Token::Newline),
            (2, word("CC=x")),
            (2, Token::Newline),
            (3, word("a")),
            (3, sep()),
            (3, word("D=y")),
            (3, Token::Newline),
        ];

        let result = units(tokens);

        assert_eq!(
            result,
            vec![
                (1, command(&[], &["a"])),
                (1, command(&[], &["b"])),
                (2, assignment("CC", "x")),
                (3, command(&[], &["a"])),
                (3, assignment("D", "y")),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_after_the_group_closed_is_plain_again() {
        let tokens = vec![
            (1, word("{")),
            (1, word("a")),
            (1, sep()),
            (1, word("}")),
            (1, Token::Newline),
            (2, word("CC=x")),
            (2, Token::Newline),
        ];

        let result = units(tokens);

        assert_eq!(result, vec![(1, command(&[], &["a"])), (2, assignment("CC", "x"))]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_command_is_emitted_at_its_terminator() {
        let tokens = vec![(1, word("a")), (1, sep())];

        let mut sut = ShellParser::new(tokens.into_iter().map(Ok));

        assert_eq!(sut.next().unwrap().unwrap(), (1, command(&[], &["a"])), "no Newline needed");
    }

    // Requirements: input-shell-text
    #[test]
    fn separators_end_commands() {
        let tokens = vec![(1, word("a")), (1, sep()), (1, word("b")), (1, Token::Newline)];

        let result = units(tokens);

        assert_eq!(result, vec![(1, command(&[], &["a"])), (1, command(&[], &["b"]))]);
    }

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn a_keyword_skips_and_drains_the_rest_of_the_line() {
        let tokens = vec![
            (1, word("a")),
            (1, sep()),
            (1, word("if")),
            (1, word("b")),
            (1, sep()),
            (1, word("c")),
            (1, Token::Skip(SkipReason::HereDoc)),
            (1, Token::Newline),
            (2, word("d")),
            (2, Token::Newline),
        ];

        let result = units(tokens);

        assert_eq!(
            result,
            vec![(1, command(&[], &["a"])), (1, Unit::Skip(SkipReason::Keyword)), (2, command(&[], &["d"]))]
        );
    }

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn a_skip_from_the_tokenizer_drains_its_line_but_not_the_braces() {
        let tokens = vec![
            (1, word("{")),
            (1, word("a")),
            (1, Token::Newline),
            (2, Token::Skip(SkipReason::Subshell)),
            (2, word("x")),
            (2, sep()),
            (2, word("}")),
            (2, Token::Newline),
        ];

        let result = units(tokens);

        assert_eq!(result, vec![(1, command(&[], &["a"])), (2, Unit::Skip(SkipReason::Subshell))]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_function_head_is_a_line_skip() {
        let cases = [vec![word("f()"), word("{")], vec![word("function"), word("f")]];

        for words in cases {
            let tokens: Vec<_> = words.into_iter().map(|w| (1, w)).chain([(1, Token::Newline)]).collect();

            let result = units(tokens);

            assert_eq!(result, vec![(1, Unit::Skip(SkipReason::FunctionDefinition))]);
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_glob_in_the_executable_position_is_left_to_the_assembler() {
        let tokens = vec![(1, glob_word("*.sh")), (1, word("arg")), (1, Token::Newline)];

        let result = units(tokens);

        assert_eq!(
            result,
            vec![(
                1,
                Unit::Command {
                    assignments: vec![],
                    words: vec![Word(vec![Part::Glob("*.sh".to_string())]), literal("arg")],
                }
            )]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn braces_in_command_position_group_without_a_unit() {
        let tokens = vec![
            (1, word("{")),
            (1, word("a")),
            (1, sep()),
            (1, word("}")),
            (1, sep()),
            (1, word("b")),
            (1, Token::Newline),
        ];

        let result = units(tokens);

        assert_eq!(result, vec![(1, command(&[], &["a"])), (1, command(&[], &["b"]))]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_stray_close_is_a_skip_and_a_group_left_open_is_an_unclosed_group() {
        let stray_close = units(vec![(3, word("}")), (3, Token::Newline)]);
        let left_open = units(vec![(2, word("{")), (2, Token::Newline)]);

        assert_eq!(stray_close, vec![(3, Unit::Skip(SkipReason::UnbalancedBrace))]);
        assert_eq!(left_open, vec![(2, Unit::UnclosedGroup)]);
    }
}

#[cfg(test)]
mod tests {
    use super::super::assembler::Event;
    use super::*;
    use std::path::PathBuf;

    /// The collected form of a whole parse, for assertion convenience;
    /// production callers consume [`parse`] incrementally instead.
    #[derive(Debug, PartialEq)]
    struct SkippedLine {
        line: usize,
        reason: SkipReason,
    }

    struct Interpretation {
        executions: Vec<intercept::Execution>,
        skipped: Vec<SkippedLine>,
        unclosed: Vec<usize>,
    }

    fn interpret(input: &str, context: &Context) -> Interpretation {
        let mut executions = Vec::new();
        let mut skipped = Vec::new();
        let mut unclosed = Vec::new();
        for event in parse(input.as_bytes(), context) {
            match event.expect("an in-memory reader cannot fail") {
                Event::Execution(execution) => executions.push(execution),
                Event::Skipped { line, reason } => skipped.push(SkippedLine { line, reason }),
                Event::UnclosedGroup { line } => unclosed.push(line),
            }
        }
        Interpretation { executions, skipped, unclosed }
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
        assert!(matches!(&result[1], Event::Skipped { line: 2, .. }));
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

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn a_command_skip_drops_only_its_own_command() {
        let cases: Vec<&str> = vec!["gcc -c ok.c && gcc $X bad.c", "gcc $X bad.c && gcc -c ok.c"];

        for input in cases {
            let result = interpret(input, &context("/build", &[]));
            assert_eq!(
                result.executions,
                vec![execution("gcc", &["gcc", "-c", "ok.c"], "/build", &[])],
                "case: {input:?}"
            );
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
    fn cd_dash_without_a_previous_directory_makes_the_directory_unknown() {
        let result = interpret("cd -\ngcc x.c", &context("/build", &[]));

        assert!(result.executions.is_empty(), "the directory is unknown after the cd");
        assert_eq!(result.skipped.len(), 2);
        assert_eq!((result.skipped[0].line, result.skipped[0].reason), (1, SkipReason::UnsupportedCd));
        assert_eq!((result.skipped[1].line, result.skipped[1].reason), (2, SkipReason::UnknownDirectory));
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn bare_cd_makes_the_directory_unknown() {
        let result = interpret("cd\ngcc -c foo.c", &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(result.skipped.len(), 2);
        assert_eq!((result.skipped[0].line, result.skipped[0].reason), (1, SkipReason::UnsupportedCd));
        assert_eq!((result.skipped[1].line, result.skipped[1].reason), (2, SkipReason::UnknownDirectory));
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
    fn unsupported_pushd_and_popd_forms_make_the_directory_unknown() {
        for line in ["pushd", "pushd +1", "pushd -n x", "popd +1"] {
            let input = format!("{line}\ngcc -c a.c\n");

            let result = interpret(&input, &context("/build", &[]));

            assert_eq!(result.skipped.len(), 2, "input: {line}");
            assert_eq!(result.skipped[0].reason, SkipReason::UnsupportedCd, "input: {line}");
            assert_eq!(result.skipped[0].line, 1, "input: {line}");
            assert_eq!(result.skipped[1].reason, SkipReason::UnknownDirectory, "input: {line}");
            assert_eq!(result.skipped[1].line, 2, "input: {line}");
            assert!(result.executions.is_empty(), "input: {line}");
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
    fn an_unmatched_closing_brace_skips_from_there_on() {
        let result = interpret("echo a; }", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("echo", &["echo", "a"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::UnbalancedBrace);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skip_between_matching_braces_does_not_leak_a_phantom_open() {
        // The `{` opens before the keyword skip drains the line and the
        // `}` closes after it: the pair is balanced in the source, so the
        // run must report only the keyword, never a fabricated unbalanced
        // brace at end of input from a half-tracked group.
        let result = interpret("{ for x; }", &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(result.skipped.len(), 1, "one skip only: the braces balance");
        assert_eq!(result.skipped[0].reason, SkipReason::Keyword);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_phantom_open_does_not_mask_a_later_unmatched_brace() {
        // Line 1's braces balance despite its skip; the stray `}` on line
        // 2 must still be caught, not absorbed by a leaked open from line
        // 1. `echo a` on line 2 comes before the `}` and still counts.
        let result = interpret("{ for x; }\necho a; }", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("echo", &["echo", "a"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 2);
        assert_eq!(result.skipped[0].reason, SkipReason::Keyword);
        assert_eq!(result.skipped[0].line, 1);
        assert_eq!(result.skipped[1].reason, SkipReason::UnbalancedBrace);
        assert_eq!(result.skipped[1].line, 2);
    }

    // Requirements: input-shell-text
    #[test]
    fn braces_around_a_subshell_still_balance() {
        let result = interpret("{ (x); }", &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(result.skipped.len(), 1, "the braces balance: only the subshell is reported");
        assert_eq!(result.skipped[0].reason, SkipReason::Subshell);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_group_left_open_at_end_of_input_is_reported_against_its_opening_line() {
        // The inner command is best-effort kept (it is very likely real),
        // but the unclosed group is flagged on the `{` line, apart from
        // the skipped lines.
        let input = "gcc -c a.c\n{ gcc -c b.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
            ]
        );
        assert!(result.skipped.is_empty());
        assert_eq!(result.unclosed, vec![2], "the warning cites the line the open brace was on");
    }

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn a_good_command_before_a_command_skip_still_counts() {
        let result = interpret("gcc -c a.c; echo $(date); gcc -c b.c", &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "-c", "a.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
            ]
        );
        assert_eq!(result.skipped.len(), 1, "the line is reported once");
        assert_eq!(result.skipped[0].reason, SkipReason::CommandSubstitution);
    }

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn a_line_skip_after_a_good_command_keeps_the_command() {
        let cases: Vec<(&str, SkipReason)> = vec![
            ("gcc -c a.c; for f in *.c; do gcc -c $f; done", SkipReason::Keyword),
            ("gcc -c a.c; cat <<EOF", SkipReason::HereDoc),
        ];

        for (input, reason) in cases {
            let result = interpret(input, &context("/build", &[]));

            assert_eq!(
                result.executions,
                vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])],
                "case: {input:?}"
            );
            assert_eq!(result.skipped.len(), 1, "case: {input:?}");
            assert_eq!(result.skipped[0].reason, reason, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn text_after_an_unclosed_quote_or_subshell_gives_nothing() {
        let cases: Vec<(&str, SkipReason)> = vec![
            ("echo \"x\ngcc -c fake.c; echo y\"\n", SkipReason::UnterminatedQuote),
            ("(cd sub &&\ngcc -c a.c; true )\n", SkipReason::Subshell),
        ];

        for (input, reason) in cases {
            let result = interpret(input, &context("/build", &[]));

            assert!(result.executions.is_empty(), "case: {input:?}");
            assert_eq!(result.skipped.len(), 2, "case: {input:?}");
            assert_eq!((result.skipped[0].line, result.skipped[0].reason), (1, reason), "case: {input:?}");
            assert_eq!((result.skipped[1].line, result.skipped[1].reason), (2, reason), "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_whole_line_skip_still_lets_its_closing_brace_close_the_group() {
        let result = interpret("{ gcc -c a.c\n(x); }\n", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1);
        assert!(result.unclosed.is_empty(), "the group is closed");
        assert_eq!((result.skipped[0].line, result.skipped[0].reason), (2, SkipReason::Subshell));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_line_with_several_skips_is_reported_once() {
        let result = interpret("echo $(a); echo $B; for x; do", &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::CommandSubstitution);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_group_open_on_an_already_reported_line_is_still_reported_as_unclosed() {
        let result = interpret("{ echo $X", &context("/build", &[]));

        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::ParameterExpansion);
        assert_eq!(result.unclosed, vec![1]);
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn an_unresolvable_cd_makes_later_commands_skip_as_unknown_directory() {
        let input = "cd $X\ngcc -c a.c\ncd /abs\ngcc -c b.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "b.c"], "/abs", &[])]);
        assert_eq!(result.skipped.len(), 2);
        assert_eq!((result.skipped[0].line, result.skipped[0].reason), (1, SkipReason::ParameterExpansion));
        assert_eq!((result.skipped[1].line, result.skipped[1].reason), (2, SkipReason::UnknownDirectory));
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn a_cd_with_a_substitution_or_glob_makes_the_directory_unknown() {
        for line in ["cd $(pwd)", "cd s*", "cd `pwd`"] {
            let input = format!("{line}\ngcc -c a.c\n");

            let result = interpret(&input, &context("/build", &[]));

            assert!(result.executions.is_empty(), "input: {line}");
            assert_eq!(result.skipped.len(), 2, "input: {line}");
            assert_eq!(result.skipped[1].reason, SkipReason::UnknownDirectory, "input: {line}");
        }
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn a_relative_cd_keeps_the_directory_unknown_and_is_reported() {
        let input = "cd\ncd sub\ngcc -c a.c\nmake: Entering directory '/abs'\ngcc -c b.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "b.c"], "/abs", &[])]);
        let lines: Vec<(usize, SkipReason)> = result.skipped.iter().map(|s| (s.line, s.reason)).collect();
        assert_eq!(
            lines,
            vec![
                (1, SkipReason::UnsupportedCd),
                (2, SkipReason::UnknownDirectory),
                (3, SkipReason::UnknownDirectory),
            ]
        );
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn popd_restoring_an_unknown_directory_keeps_it_unknown() {
        let result = interpret("cd\npushd /x\npopd\ngcc -c a.c\n", &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(
            result.skipped.last().map(|s| (s.line, s.reason)),
            Some((4, SkipReason::UnknownDirectory))
        );
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn popd_restoring_a_known_directory_makes_it_known_again() {
        let result = interpret("pushd /a\ncd $X\npopd\ngcc -c a.c\n", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1);
    }

    // Requirements: input-shell-text
    #[cfg(unix)]
    #[test]
    fn cd_dash_goes_back_to_a_known_directory_from_an_unknown_one() {
        let result = interpret("cd /a\ncd $X\ncd -\ngcc -c a.c\n", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/a", &[])]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_posix_function_definition_is_a_line_skip() {
        let result = interpret("gcc -c a.c; f() { gcc -c b.c; }\n", &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/build", &[])]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::FunctionDefinition);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_function_definition_opening_line_is_skipped() {
        let result = interpret("f() {\ngcc -c a.c\n}\n", &context("/build", &[]));

        assert_eq!((result.skipped[0].line, result.skipped[0].reason), (1, SkipReason::FunctionDefinition));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_glob_in_an_argument_is_text_and_in_the_executable_is_a_command_skip() {
        let result = interpret("gcc *.c; *.sh arg; gcc -c b.c", &context("/build", &[]));

        assert_eq!(
            result.executions,
            vec![
                execution("gcc", &["gcc", "*.c"], "/build", &[]),
                execution("gcc", &["gcc", "-c", "b.c"], "/build", &[]),
            ]
        );
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].reason, SkipReason::GlobInExecutable);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_lone_dollar_is_still_a_parameter_expansion_skip() {
        for input in ["echo $", "echo \"a$\"", "echo $1", "echo $@", "echo ${X:-y}", "echo \"$X\""] {
            let result = interpret(input, &context("/build", &[]));

            assert!(result.executions.is_empty(), "case: {input:?}");
            assert_eq!(result.skipped.len(), 1, "case: {input:?}");
            assert_eq!(result.skipped[0].reason, SkipReason::ParameterExpansion, "case: {input:?}");
        }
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

    // Requirements: input-shell-text
    #[test]
    fn a_name_set_earlier_in_the_text_resolves_and_the_base_environment_does_not() {
        let input = "OUT=/o\ngcc -c a.c -o $OUT/a.o\ngcc -c b.c -o ${OUT}/b.o\ngcc -c c.c -o $HOME/c.o\n";

        let result = interpret(input, &context("/build", &[("HOME", "/h")]));

        let compiled: Vec<_> = result.executions.iter().map(|e| e.arguments[4].clone()).collect();
        assert_eq!(compiled, ["/o/a.o", "/o/b.o"]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].line, 4);
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_that_may_not_have_run_leaves_the_name_unknown() {
        let cases = [
            "false && CC=gcc\n$CC -c a.c\n",
            "false || CC=gcc\n$CC -c a.c\n",
            "true | CC=gcc\n$CC -c a.c\n",
            "CC=gcc | cat\n$CC -c a.c\n",
            "CC=gcc &\n$CC -c a.c\n",
            "{ CC=gcc; }\n$CC -c a.c\n",
            "true &&\nCC=gcc\n$CC -c a.c\n",
        ];

        for input in cases {
            let result = interpret(input, &context("/build", &[]));

            assert!(result.executions.iter().all(|e| e.arguments[0] != "gcc"), "case: {input:?}");
            assert_eq!(result.skipped.last().map(|s| s.line), Some(input.lines().count()), "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_skipped_line_a_marker_and_a_function_definition_clear_the_names() {
        let cases = [
            "CC=gcc\nfor CC in a b; do :; done\n$CC -c a.c\n",
            "CC=gcc\nmake: Entering directory '/sub'\n$CC -c a.c\n",
            "CC=gcc\nmake: Leaving directory '/sub'\n$CC -c a.c\n",
            "CC=gcc\nf() {\n}\nCC=gcc\n$CC -c a.c\n",
        ];

        for input in cases {
            let result = interpret(input, &context("/build", &[]));

            assert!(result.executions.is_empty(), "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_to_a_known_name_is_followed() {
        let input = "D=/abs\ncd $D\ngcc -c a.c\n";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "a.c"], "/abs", &[])]);
    }

    fn lines_of(result: &Interpretation) -> Vec<usize> {
        result.skipped.iter().map(|s| s.line).collect()
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_the_table_never_sees_makes_the_name_unknown() {
        let cases = [
            "F=-O2\nF+=-g\ngcc $F -c a.c",
            "CC=cc\nCC[0]=gcc\n$CC -c a.c",
            "CC=gcc\ntrue |& CC=clang\n$CC -c a.c",
            "CC=gcc\n! CC=clang\n$CC -c a.c",
            "CC=gcc\ntime CC=clang\n$CC -c a.c",
        ];

        for input in cases {
            let result = interpret(input, &context("/build", &[]));

            assert!(
                result.executions.iter().all(|e| !e.arguments.contains(&"a.c".to_string())),
                "{input:?}: {:?}",
                result.executions
            );
            assert_eq!(
                result.skipped.last().map(|s| s.reason),
                Some(SkipReason::ParameterExpansion),
                "{input:?}"
            );
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn an_open_group_is_reported_apart_from_the_skipped_lines() {
        let input = "{ echo $X\necho $Y\ngcc -c a.c";

        let result = interpret(input, &context("/build", &[]));

        assert_eq!(lines_of(&result), vec![1, 2]);
        assert_eq!(result.unclosed, vec![1]);
        assert_eq!(result.executions.len(), 1);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_cd_form_that_needs_the_shell_makes_the_directory_unknown() {
        for cd in ["cd -P /x", "cd ~/src", "pushd ~/x"] {
            let input = format!("{cd}\ngcc -c a.c");

            let result = interpret(&input, &context("/build", &[]));

            assert!(result.executions.is_empty(), "{input:?}");
            let reasons: Vec<_> = result.skipped.iter().map(|s| s.reason).collect();
            assert_eq!(reasons, vec![SkipReason::UnsupportedCd, SkipReason::UnknownDirectory], "{input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_subshell_line_gives_nothing_even_before_the_subshell() {
        let result = interpret("gcc -c a.c; (cd x; gcc -c b.c)", &context("/build", &[]));

        assert!(result.executions.is_empty());
        assert_eq!(lines_of(&result), vec![1]);
    }

    // Requirements: input-shell-text
    #[test]
    fn pushd_leaves_the_previous_directory_for_cd_dash() {
        let result = interpret("cd /a\npushd /b\ncd -\ngcc -c x.c", &context("/build", &[]));

        assert!(result.skipped.is_empty());
        assert_eq!(result.executions, vec![execution("gcc", &["gcc", "-c", "x.c"], "/build", &[])]);
    }
}
