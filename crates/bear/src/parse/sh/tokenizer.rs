// SPDX-License-Identifier: GPL-3.0-or-later

//! The single tokenizer for the `parse sh` producer mode: the only code in
//! this module that reads characters. It owns quotes and escapes (words are
//! emitted fully assembled), comments, backslash-newline continuations,
//! redirections (consumed, never tokens), and here-documents (the pending
//! delimiter queue and body consumption are internal; bodies are discarded,
//! not stored). See
//! `specs/rationale/parse-sh-single-tokenizer.md` for why every lexical rule
//! lives here and nowhere else.
//!
//! The tokenizer is an iterator adapter over physical lines (see
//! [`crate::parse::NumberedLines`]) and yields `io::Result<(usize, Token)>`:
//! each token comes with the 1-based physical line its logical line starts
//! on. Words are split into [`Part`]s: plain text, an unquoted glob, a
//! parameter expansion, or a command substitution. The tokenizer does not
//! decide what to do about the last three: that is the assembler's job.
//!
//! A [`Token::Skip`] is an ordinary item, not stream termination. Two
//! kinds exist. A whole-line skip (an unclosed quote or substitution, a
//! subshell parenthesis) is yielded first, before the tokens of its line:
//! the text may belong to a quote or subshell opened on an earlier line,
//! and the parser, which drains the tokens that follow, must not emit
//! anything from it. A here-document skip is yielded where `<<` stands.
//! The tokenizer keeps scanning the rest of the line either way. Stopping
//! would blind it to a later `<<` on the same line, and the here-document
//! body would then be lexed as commands. An `Err` from the line iterator
//! is passed up unchanged and is the stream's last item.

use std::collections::VecDeque;
use std::fmt;
use std::io;

/// One token of the supported shell subset. Redirections and here-document
/// bodies never appear: both are consumed inside the tokenizer.
#[derive(Debug, PartialEq, Eq)]
pub enum Token {
    Word(Word),
    /// `;`, `&&`, `||`, `|`, or `&`: ends the current command.
    Separator(Separator),
    /// End of a logical line: ends the current command and ends a drain.
    Newline,
    /// An unsupported construct, reported loudly per the contract.
    Skip(SkipReason),
}

/// The operator that ends a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Separator {
    /// `;`
    Sequence,
    /// `&&`
    And,
    /// `||`
    Or,
    /// `|`
    Pipe,
    /// `&`
    Background,
}

/// A word: quotes resolved, escapes applied, adjacent segments joined
/// (`foo'bar'baz` is one text part), and each expansion kept as a part of
/// its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word(pub Vec<Part>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Text with no expansion: quoted, escaped or plain.
    Literal(String),
    /// Text that has a `*`, `?` or `[` while genuinely unquoted. Only the
    /// assembler knows whether it ends up in executable position, where an
    /// unexpanded glob would fabricate a wrong event.
    Glob(String),
    /// `$NAME` and `${NAME}` carry the name. Every other form (`${X:-y}`,
    /// `$1`, `$@`, `$?`, a lone `$`) carries its raw text, `$` included,
    /// so no variable can match it.
    Parameter { name: String, quoted: bool },
    /// `$(...)` or backticks. The text is not kept.
    Substitution,
}

impl Word {
    /// The text, when every part is [`Part::Literal`].
    pub fn literal(&self) -> Option<String> {
        let mut text = String::new();
        for part in &self.0 {
            match part {
                Part::Literal(literal) => text.push_str(literal),
                _ => return None,
            }
        }
        Some(text)
    }

    /// The text of the literal and glob parts. Expansions contribute
    /// nothing: callers refuse a word that has one before they ask.
    pub fn text(&self) -> String {
        self.0
            .iter()
            .filter_map(|part| match part {
                Part::Literal(text) | Part::Glob(text) => Some(text.as_str()),
                Part::Parameter { .. } | Part::Substitution => None,
            })
            .collect()
    }
}

/// Why a line was skipped instead of parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// `( ... )` subshell (a child shell whose state must not leak back
    /// out, so it stays unsupported; a `{ ...; }` group runs in the
    /// current shell and is parsed transparently instead). Whole line.
    Subshell,
    /// A `}` that closes no open group, or a `{` left open at end of
    /// input: the brace nesting does not balance.
    UnbalancedBrace,
    /// Backtick or `$( ... )` command substitution. Command only.
    CommandSubstitution,
    /// A parameter expansion that does not resolve. Command only.
    ParameterExpansion,
    /// `*`, `?`, or `[` in the executable word. Command only.
    GlobInExecutable,
    /// `<<` here-document.
    HereDoc,
    /// A shell keyword (`case`, `for`, `while`, ...) in command position.
    Keyword,
    /// A `'` or `"` quote, or a substitution, opened but never closed
    /// before end of line. Whole line.
    UnterminatedQuote,
    /// A `cd`, `pushd` or `popd` form the working-directory model cannot
    /// follow (a bare `cd`, `cd -` with no known previous directory).
    UnsupportedCd,
    /// A command that would give an execution, while the working
    /// directory is unknown.
    UnknownDirectory,
    /// A function definition (`function f`, or a POSIX `f() {`).
    FunctionDefinition,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Subshell => "subshell",
            Self::UnbalancedBrace => "unbalanced brace",
            Self::CommandSubstitution => "command substitution",
            Self::ParameterExpansion => "parameter expansion",
            Self::GlobInExecutable => "glob in executable",
            Self::HereDoc => "here-document",
            Self::Keyword => "shell keyword",
            Self::UnterminatedQuote => "unterminated quote",
            Self::UnsupportedCd => "unsupported cd",
            Self::UnknownDirectory => "unknown directory",
            Self::FunctionDefinition => "function definition",
        };
        f.write_str(text)
    }
}

/// Streaming tokenizer over shell command text, consuming an iterator of
/// physical lines one logical line at a time (backslash-newline
/// continuations joined), so memory is bounded by the longest logical line. Nothing is
/// accumulated across lines but the here-doc delimiter queue. Quote state
/// can never leak across a newline: an unclosed quote at end of line is an
/// [`SkipReason::UnterminatedQuote`] skip, per the line-oriented contract.
pub struct Tokenizer<I> {
    lines: I,
    /// Tokens already produced for the current logical line.
    pending: VecDeque<(usize, Token)>,
    /// Delimiters of here-documents whose bodies start after the current
    /// line, in redirect order. While non-empty, incoming lines are body
    /// data: consumed, matched against the front delimiter, never tokens.
    heredocs: VecDeque<String>,
    /// Set at end of input or after a read error: the stream is over.
    finished: bool,
}

impl<I: Iterator<Item = io::Result<(usize, String)>>> Tokenizer<I> {
    pub fn new(lines: I) -> Self {
        Self { lines, pending: VecDeque::new(), heredocs: VecDeque::new(), finished: false }
    }

    /// Reads the next logical line: physical lines joined over
    /// backslash-newline, paired with the 1-based physical line the result
    /// starts on. Continuations are stripped textually regardless of quote
    /// context: real `sh` would treat a backslash-newline inside single
    /// quotes as literal, but that distinction is not exercised by the
    /// dry-run text this tokenizer targets, so the simpler unconditional
    /// rule wins over threading quote state through line assembly. A
    /// trailing backslash on the last line is dropped.
    fn next_logical_line(&mut self) -> io::Result<Option<(String, usize)>> {
        let mut start = None;
        let mut text = String::new();
        loop {
            match self.lines.next().transpose()? {
                None => return Ok(start.map(|start| (text, start))),
                Some((number, line)) => {
                    start.get_or_insert(number);
                    text.push_str(&line);
                }
            }
            if text.ends_with('\\') {
                text.pop();
            } else {
                return Ok(start.map(|start| (text, start)));
            }
        }
    }

    fn process_line(&mut self, text: &str, start_line: usize) {
        if let Some(delimiter) = self.heredocs.front() {
            // Here-document body lines (and the terminator itself) are
            // data, not commands: they must never be tokenized, or they
            // would fabricate execution events. Pragmatic match: leading
            // tabs are stripped before comparing (the `<<-` rule, applied
            // without tracking the dash), but nothing else: to real sh a
            // space-indented or trailing-decorated delimiter is body, and
            // ending the body early would tokenize its remaining lines.
            if text.trim_start_matches('\t') == delimiter {
                self.heredocs.pop_front();
            }
            return;
        }

        let line_skip = LineScanner {
            chars: text.chars().collect(),
            pos: 0,
            line: start_line,
            line_skip: None,
            out: &mut self.pending,
            heredocs: &mut self.heredocs,
        }
        .run();
        // `pending` is empty here, so the skip goes before this line's tokens.
        if let Some(reason) = line_skip {
            self.pending.push_front((start_line, Token::Skip(reason)));
        }
        self.pending.push_back((start_line, Token::Newline));
    }
}

impl<I: Iterator<Item = io::Result<(usize, String)>>> Iterator for Tokenizer<I> {
    type Item = io::Result<(usize, Token)>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.pending.pop_front() {
                return Some(Ok(item));
            }
            if self.finished {
                return None;
            }
            match self.next_logical_line() {
                Err(error) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                Ok(None) => {
                    self.finished = true;
                    return None;
                }
                Ok(Some((text, start_line))) => self.process_line(&text, start_line),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    None,
    Single,
    Double,
}

/// A word as read by [`LineScanner::read_word`]. A word with an unclosed
/// quote or substitution is not used: the line is skipped whole.
struct ScannedWord {
    parts: Vec<Part>,
    unterminated: bool,
}

/// Collects the parts of one word. Quoted and plain text join into one
/// text part; it becomes a glob part when an unquoted glob character was
/// among it.
#[derive(Default)]
struct WordBuilder {
    parts: Vec<Part>,
    text: String,
    glob: bool,
}

impl WordBuilder {
    fn push(&mut self, c: char) {
        self.text.push(c);
    }

    fn push_glob(&mut self, c: char) {
        self.text.push(c);
        self.glob = true;
    }

    fn flush(&mut self) {
        if self.text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text);
        self.parts.push(if std::mem::take(&mut self.glob) { Part::Glob(text) } else { Part::Literal(text) });
    }

    fn expansion(&mut self, part: Part) {
        self.flush();
        self.parts.push(part);
    }

    fn finish(mut self) -> Vec<Part> {
        self.flush();
        self.parts
    }
}

/// Tokenizes one logical line. All emitted skips carry the line's starting
/// physical line number, which is also what the parser reports.
struct LineScanner<'a> {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    /// The first whole-line skip met on the line, yielded before its tokens.
    line_skip: Option<SkipReason>,
    out: &'a mut VecDeque<(usize, Token)>,
    heredocs: &'a mut VecDeque<String>,
}

impl LineScanner<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn skip(&mut self, reason: SkipReason) {
        self.out.push_back((self.line, Token::Skip(reason)));
    }

    fn skip_whole_line(&mut self, reason: SkipReason) {
        self.line_skip.get_or_insert(reason);
    }

    fn separator(&mut self, separator: Separator) {
        self.out.push_back((self.line, Token::Separator(separator)));
    }

    fn at_separator(&self) -> bool {
        matches!(self.peek(), Some(';') | Some('&') | Some('|'))
    }

    fn run(mut self) -> Option<SkipReason> {
        loop {
            while matches!(self.peek(), Some(c) if c.is_whitespace()) {
                self.advance();
            }
            let Some(c) = self.peek() else { break };
            match c {
                // A '#' at a word boundary starts a comment to end of
                // line; '#' inside an already-started word is handled by
                // read_word and never reaches here. Nothing after it is
                // scanned, so a `<<` inside a comment cannot queue a
                // here-document.
                '#' => break,
                ';' => {
                    self.advance();
                    self.separator(Separator::Sequence);
                }
                '&' | '|' => {
                    self.advance();
                    let doubled = self.peek() == Some(c);
                    if doubled {
                        self.advance();
                    }
                    self.separator(match (c, doubled) {
                        ('&', true) => Separator::And,
                        ('&', false) => Separator::Background,
                        (_, true) => Separator::Or,
                        (_, false) => Separator::Pipe,
                    });
                }
                // An unquoted parenthesis at word start is subshell
                // grouping (in `sh` it is an operator; a command like
                // `gcc (a)` is a syntax error, never a real invocation).
                // Mid-word parentheses stay word characters, see
                // read_word. `{`/`}` are NOT handled here: they are
                // reserved words, special only in command position,
                // which only the parser can see.
                '(' | ')' => {
                    self.advance();
                    self.skip_whole_line(SkipReason::Subshell);
                }
                _ if self.looks_like_redirect_start() => self.scan_redirect(),
                _ => {
                    let word = self.read_word();
                    if word.unterminated {
                        self.skip_whole_line(SkipReason::UnterminatedQuote);
                    } else {
                        self.out.push_back((self.line, Token::Word(Word(word.parts))));
                    }
                }
            }
        }
        self.line_skip
    }

    fn looks_like_redirect_start(&self) -> bool {
        match self.peek() {
            Some('<') | Some('>') => true,
            Some(c) if c.is_ascii_digit() => {
                let mut off = 1;
                while matches!(self.peek_at(off), Some(d) if d.is_ascii_digit()) {
                    off += 1;
                }
                matches!(self.peek_at(off), Some('<') | Some('>'))
            }
            _ => false,
        }
    }

    /// Consumes one redirection (optional fd-prefix, operator, and target
    /// or dup-form) and strips it entirely: nothing from a redirect ever
    /// becomes a token. `<<<` (herestring) is an ordinary redirect to
    /// strip; only `<<` (here-document) yields a skip and queues its
    /// delimiter for body consumption.
    fn scan_redirect(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.advance();
        }

        if self.peek() == Some('<') && self.peek_at(1) == Some('<') && self.peek_at(2) == Some('<') {
            self.pos += 3;
            self.discard_target();
            return;
        }

        if self.peek() == Some('<') && self.peek_at(1) == Some('<') {
            self.pos += 2;
            if self.peek() == Some('-') {
                self.advance();
            }
            while matches!(self.peek(), Some(c) if c.is_whitespace()) {
                self.advance();
            }
            // A missing delimiter word queues nothing: there is no body
            // to consume, only the `<<` line itself to skip.
            if let Some(delimiter) = self.read_heredoc_delimiter() {
                self.heredocs.push_back(delimiter);
            }
            self.skip(SkipReason::HereDoc);
            return;
        }

        if self.peek() == Some('>') && self.peek_at(1) == Some('>') {
            self.pos += 2;
        } else if self.peek() == Some('>') {
            self.advance();
            // `>|` is the POSIX clobber redirect (`set -C` override): the
            // `|` belongs to the operator, not to a pipe.
            if self.peek() == Some('|') {
                self.advance();
            }
        } else {
            // Only '<' can reach here: the doubled/tripled forms and '>'
            // were consumed above, and looks_like_redirect_start proved
            // the operator character.
            self.advance();
        }

        // Dup form: `N>&M`, `>&2`, `2>&-`: the whole token is the
        // redirect, no separate target word follows.
        if self.peek() == Some('&') {
            self.advance();
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.advance();
            }
            if self.peek() == Some('-') {
                self.advance();
            }
            return;
        }

        self.discard_target();
    }

    /// Consumes and discards a redirect's target word, whether fused
    /// (`>file`) or separated by whitespace (`> file`). Targets are
    /// discarded uninspected. An expansion or substitution inside one
    /// does not skip the command, because its argv is still fully known
    /// and only the redirect path is unresolved (see the contract's
    /// redirection clause). The one exception is an unterminated quote or
    /// substitution: that means the line boundary itself was misread, so
    /// it must surface as a loud skip rather than let the construct's
    /// content fabricate commands on the next line.
    fn discard_target(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.advance();
        }
        if self.peek().is_none() || self.at_separator() || self.peek() == Some('#') {
            return;
        }
        if self.read_word().unterminated {
            self.skip_whole_line(SkipReason::UnterminatedQuote);
        }
    }

    /// Reads the here-document delimiter word: either a bare word, or a
    /// single run of `'...'` / `"..."` with the quotes stripped. A bare
    /// delimiter ends at whitespace or at any shell operator character --
    /// including `(`, `)`, and a backtick, so a here-doc inside a
    /// subshell (`(cat <<EOF)`) queues `EOF`, not `EOF)`.
    fn read_heredoc_delimiter(&mut self) -> Option<String> {
        let mut word = String::new();
        match self.peek() {
            Some(q @ ('\'' | '"')) => {
                self.advance();
                while let Some(c) = self.peek() {
                    if c == q {
                        self.advance();
                        break;
                    }
                    word.push(c);
                    self.advance();
                }
            }
            _ => {
                while let Some(c) = self.peek() {
                    if c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')' | '`') {
                        break;
                    }
                    word.push(c);
                    self.advance();
                }
            }
        }
        if word.is_empty() { None } else { Some(word) }
    }

    /// Reads one whitespace/metacharacter-delimited word, resolving quotes
    /// and backslash escapes, and splitting out the expansions and unquoted
    /// glob characters it meets. Assumes the caller has already ruled out
    /// comment, separator, redirect, and parenthesis starts at this
    /// position.
    fn read_word(&mut self) -> ScannedWord {
        let mut builder = WordBuilder::default();
        let mut unterminated = false;
        let mut quote = Quote::None;

        while let Some(c) = self.peek() {
            match quote {
                Quote::Single => {
                    self.advance();
                    if c == '\'' {
                        quote = Quote::None;
                    } else {
                        builder.push(c);
                    }
                }
                Quote::Double => match c {
                    '"' => {
                        self.advance();
                        quote = Quote::None;
                    }
                    '\\' => {
                        self.advance();
                        if let Some(next) = self.advance() {
                            builder.push(next);
                        }
                    }
                    '$' => unterminated |= !self.read_dollar(&mut builder, true),
                    '`' => unterminated |= !self.read_backtick(&mut builder),
                    _ => {
                        self.advance();
                        builder.push(c);
                    }
                },
                Quote::None => {
                    if c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>') {
                        break;
                    }
                    match c {
                        '\'' => {
                            self.advance();
                            quote = Quote::Single;
                        }
                        '"' => {
                            self.advance();
                            quote = Quote::Double;
                        }
                        '\\' => {
                            self.advance();
                            if let Some(next) = self.advance() {
                                builder.push(next);
                            }
                        }
                        '$' => unterminated |= !self.read_dollar(&mut builder, false),
                        '`' => unterminated |= !self.read_backtick(&mut builder),
                        '*' | '?' | '[' => {
                            self.advance();
                            builder.push_glob(c);
                        }
                        _ => {
                            self.advance();
                            builder.push(c);
                        }
                    }
                }
            }
        }

        // The read loop only exits mid-quote by running out of line (the
        // `Quote::None` arm is the only one that breaks on a delimiter).
        // Quote state never crosses a newline: the contract is
        // line-oriented, so each half of a quote that a real newline split
        // must be skipped loudly rather than lexed into a fabricated
        // command.
        ScannedWord { parts: builder.finish(), unterminated: unterminated || quote != Quote::None }
    }

    /// Reads the expansion that starts at the `$` under the cursor. Returns
    /// false when a `$(` or `${` span does not close on this line. The whole
    /// span is one part even when it holds spaces, so no fragment of it can
    /// leak out as a separate word or, after a discarded redirect target, as
    /// a fabricated argument.
    fn read_dollar(&mut self, builder: &mut WordBuilder, quoted: bool) -> bool {
        self.advance();
        match self.peek() {
            Some('(') => {
                self.advance();
                let closed = self.consume_balanced(&mut String::new(), '(', ')');
                builder.expansion(Part::Substitution);
                closed
            }
            Some('{') => {
                self.advance();
                let mut inner = String::new();
                let closed = self.consume_balanced(&mut inner, '{', '}');
                let name = match inner.strip_suffix('}') {
                    Some(name) if is_name(name) => name.to_string(),
                    _ => format!("${{{inner}"),
                };
                builder.expansion(Part::Parameter { name, quoted });
                closed
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let mut name = String::new();
                while let Some(c) = self.peek().filter(|c| c.is_ascii_alphanumeric() || *c == '_') {
                    name.push(c);
                    self.advance();
                }
                builder.expansion(Part::Parameter { name, quoted });
                true
            }
            Some(c) if c.is_ascii_digit() || matches!(c, '@' | '*' | '#' | '?' | '-' | '!' | '$') => {
                self.advance();
                builder.expansion(Part::Parameter { name: format!("${c}"), quoted });
                true
            }
            _ => {
                builder.expansion(Part::Parameter { name: "$".to_string(), quoted });
                true
            }
        }
    }

    /// Reads the backtick substitution that starts at the cursor. Returns
    /// false when it does not close on this line.
    fn read_backtick(&mut self, builder: &mut WordBuilder) -> bool {
        self.advance();
        let closed = self.consume_balanced(&mut String::new(), '`', '`');
        builder.expansion(Part::Substitution);
        closed
    }

    /// Consumes a substitution/expansion span up to the matching `close`,
    /// appending everything to `text`, quote- and escape-aware so a close
    /// character inside quotes does not end the span. Returns false when
    /// the line ends before the span closes: the construct continues on
    /// the next physical line, which this line-oriented reader must treat
    /// like an unterminated quote, or the span's tail would fabricate
    /// commands there.
    fn consume_balanced(&mut self, text: &mut String, open: char, close: char) -> bool {
        let mut depth = 1usize;
        let mut quote = Quote::None;
        while let Some(c) = self.advance() {
            text.push(c);
            match quote {
                Quote::Single => {
                    if c == '\'' {
                        quote = Quote::None;
                    }
                }
                Quote::Double => match c {
                    '\\' => {
                        if let Some(next) = self.advance() {
                            text.push(next);
                        }
                    }
                    '"' => quote = Quote::None,
                    _ => {}
                },
                Quote::None => match c {
                    '\\' => {
                        if let Some(next) = self.advance() {
                            text.push(next);
                        }
                    }
                    '\'' => quote = Quote::Single,
                    '"' => quote = Quote::Double,
                    // Close is checked first so an open==close pair (a
                    // backtick span) terminates on its second character.
                    c if c == close => {
                        depth -= 1;
                        if depth == 0 {
                            return true;
                        }
                    }
                    c if c == open => depth += 1,
                    _ => {}
                },
            }
        }
        false
    }
}

fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::NumberedLines;

    type Item = (usize, Token);

    fn tokens(input: &str) -> Vec<Item> {
        let lines = NumberedLines::new(input.as_bytes());
        Tokenizer::new(lines)
            .map(|item| {
                let (line, token) = item.expect("an in-memory reader cannot fail");
                match token {
                    Token::Separator(_) | Token::Newline => (0, token),
                    _ => (line, token),
                }
            })
            .collect()
    }

    fn word(text: &str, line: usize) -> Item {
        (line, Token::Word(Word(vec![Part::Literal(text.to_string())])))
    }

    fn glob_word(text: &str, line: usize) -> Item {
        (line, Token::Word(Word(vec![Part::Glob(text.to_string())])))
    }

    fn parts(parts: Vec<Part>, line: usize) -> Item {
        (line, Token::Word(Word(parts)))
    }

    fn literal(text: &str) -> Part {
        Part::Literal(text.to_string())
    }

    fn parameter(name: &str, quoted: bool) -> Part {
        Part::Parameter { name: name.to_string(), quoted }
    }

    fn sep(separator: Separator) -> Item {
        (0, Token::Separator(separator))
    }

    fn nl() -> Item {
        (0, Token::Newline)
    }

    fn skipped(line: usize, reason: SkipReason) -> Item {
        (line, Token::Skip(reason))
    }

    // Requirements: input-shell-text
    #[test]
    fn assembles_words_across_quotes_and_escapes() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("gcc -c foo.c", vec![word("gcc", 1), word("-c", 1), word("foo.c", 1), nl()]),
            ("gcc -DNAME='a b' foo.c", vec![word("gcc", 1), word("-DNAME=a b", 1), word("foo.c", 1), nl()]),
            ("gcc \"-DX=y z\" foo.c", vec![word("gcc", 1), word("-DX=y z", 1), word("foo.c", 1), nl()]),
            ("gcc foo\\ bar.c", vec![word("gcc", 1), word("foo bar.c", 1), nl()]),
            ("gcc foo'bar'baz", vec![word("gcc", 1), word("foobarbaz", 1), nl()]),
            ("gcc '$CFLAGS' foo.c", vec![word("gcc", 1), word("$CFLAGS", 1), word("foo.c", 1), nl()]),
            ("gcc foo#bar", vec![word("gcc", 1), word("foo#bar", 1), nl()]),
            ("gcc *.c", vec![word("gcc", 1), glob_word("*.c", 1), nl()]),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn joins_line_continuations_and_numbers_physical_lines() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("gcc -c \\\n foo.c", vec![word("gcc", 1), word("-c", 1), word("foo.c", 1), nl()]),
            ("gcc a\ngcc b", vec![word("gcc", 1), word("a", 1), nl(), word("gcc", 2), word("b", 2), nl()]),
            ("a \\\n b\ngcc c", vec![word("a", 1), word("b", 1), nl(), word("gcc", 3), word("c", 3), nl()]),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    //
    // A build log saved on Windows (or fetched through a CRLF-translating
    // channel) carries `\r\n` line endings; the carriage return must not
    // survive into the last word of the line.
    #[test]
    fn crlf_line_endings_leave_no_carriage_return_in_words() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("gcc -c foo.c\r\n", vec![word("gcc", 1), word("-c", 1), word("foo.c", 1), nl()]),
            (
                "gcc a\r\ngcc b\r\n",
                vec![word("gcc", 1), word("a", 1), nl(), word("gcc", 2), word("b", 2), nl()],
            ),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    //
    // Documented deviation (see `next_logical_line`): continuations are
    // stripped textually regardless of quote context, so a backslash-newline
    // inside single quotes joins instead of staying literal as real `sh`
    // would keep it. Pin the joined form so a change to the rule is a
    // conscious one.
    #[test]
    fn backslash_newline_inside_single_quotes_joins_the_lines() {
        let result = tokens("gcc '-DX=a\\\nb' foo.c");

        assert_eq!(result, vec![word("gcc", 1), word("-DX=ab", 1), word("foo.c", 1), nl()]);
    }

    // Requirements: input-shell-text
    #[test]
    fn emits_separators_for_the_command_operators() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("a; b", vec![word("a", 1), sep(Separator::Sequence), word("b", 1), nl()]),
            ("a && b", vec![word("a", 1), sep(Separator::And), word("b", 1), nl()]),
            ("a || b", vec![word("a", 1), sep(Separator::Or), word("b", 1), nl()]),
            ("a | b", vec![word("a", 1), sep(Separator::Pipe), word("b", 1), nl()]),
            ("a &", vec![word("a", 1), sep(Separator::Background), nl()]),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn comments_and_blank_lines_produce_only_newlines() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("# comment", vec![nl()]),
            ("", vec![]),
            ("   \n  \n", vec![nl(), nl()]),
            ("gcc foo.c # build it", vec![word("gcc", 1), word("foo.c", 1), nl()]),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn consumes_redirections_without_emitting_tokens() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("cmd < input.txt", vec![word("cmd", 1), nl()]),
            ("cmd >> log.txt", vec![word("cmd", 1), nl()]),
            ("cmd 1>out 2>err", vec![word("cmd", 1), nl()]),
            ("cmd >&2", vec![word("cmd", 1), nl()]),
            ("cmd 2>&-", vec![word("cmd", 1), nl()]),
            ("cmd <<< input", vec![word("cmd", 1), nl()]),
            // `>|` is one operator (POSIX clobber): the `|` must not be
            // read as a pipe, and the target must not become a word.
            ("cmd >| out.txt", vec![word("cmd", 1), nl()]),
            ("cmd >/dev/null 2>&1", vec![word("cmd", 1), nl()]),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unterminated_quote_in_a_redirect_target_is_a_loud_skip() {
        let result = tokens("cmd > 'oops");

        assert_eq!(result, vec![skipped(1, SkipReason::UnterminatedQuote), word("cmd", 1), nl()]);
    }

    // Requirements: input-shell-text
    #[test]
    fn substitution_in_a_discarded_redirect_target_is_not_a_skip() {
        let cases: Vec<&str> = vec![
            "gcc -c foo.c > $(logdir)/x.log",
            // The substitution is one shell word despite the space inside
            // it: no fragment (`x)/log`) may leak back as an argument.
            "gcc -c foo.c > $(dirname x)/log",
            "gcc -c foo.c > `dirname x`/log",
            "gcc -c foo.c > ${LOGDIR}/x.log",
        ];

        for input in cases {
            let result = tokens(input);
            assert_eq!(
                result,
                vec![word("gcc", 1), word("-c", 1), word("foo.c", 1), nl()],
                "case: {input:?}"
            );
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unterminated_substitution_in_a_redirect_target_is_a_loud_skip() {
        // The `$(` never closes on this line, so the line boundary is
        // misread: same loud-skip treatment as an unterminated quote.
        let result = tokens("cmd > $(oops");

        assert_eq!(result, vec![skipped(1, SkipReason::UnterminatedQuote), word("cmd", 1), nl()]);
    }

    // Requirements: input-shell-text
    #[test]
    fn expansions_are_parts_of_their_word_and_never_skips() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("gcc $CFLAGS", vec![word("gcc", 1), parts(vec![parameter("CFLAGS", false)], 1), nl()]),
            ("gcc ${CFLAGS}", vec![word("gcc", 1), parts(vec![parameter("CFLAGS", false)], 1), nl()]),
            (
                "gcc -I$D/inc",
                vec![
                    word("gcc", 1),
                    parts(vec![literal("-I"), parameter("D", false), literal("/inc")], 1),
                    nl(),
                ],
            ),
            ("gcc \"$X\"", vec![word("gcc", 1), parts(vec![parameter("X", true)], 1), nl()]),
            (
                "gcc \"a${X}b\"",
                vec![word("gcc", 1), parts(vec![literal("a"), parameter("X", true), literal("b")], 1), nl()],
            ),
            // The whole `$(...)` span is one word part; scanning resumes
            // at `foo.c`.
            (
                "gcc $(pkg-config --cflags x) foo.c",
                vec![word("gcc", 1), parts(vec![Part::Substitution], 1), word("foo.c", 1), nl()],
            ),
            ("gcc `date`", vec![word("gcc", 1), parts(vec![Part::Substitution], 1), nl()]),
            ("gcc \"$(date)\"", vec![word("gcc", 1), parts(vec![Part::Substitution], 1), nl()]),
            (
                "gcc a$(b)c",
                vec![word("gcc", 1), parts(vec![literal("a"), Part::Substitution, literal("c")], 1), nl()],
            ),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn other_parameter_forms_carry_their_raw_text() {
        let cases: Vec<(&str, &str)> = vec![
            ("echo ${X:-y}", "${X:-y}"),
            ("echo ${#X}", "${#X}"),
            ("echo $1", "$1"),
            ("echo $@", "$@"),
            ("echo $?", "$?"),
            ("echo $$", "$$"),
            // A lone `$` is a parameter with the raw text `$`, as it was
            // a parameter-expansion skip before.
            ("echo $", "$"),
            ("echo $-x", "$-"),
        ];

        for (input, name) in cases {
            let result = tokens(input);

            assert!(
                matches!(&result[1], (1, Token::Word(Word(p))) if p.first() == Some(&parameter(name, false))),
                "case: {input:?} gave {result:?}"
            );
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_glob_run_is_one_part_and_quoted_text_is_not_a_glob() {
        let cases: Vec<(&str, Vec<Part>)> = vec![
            ("a*b", vec![Part::Glob("a*b".to_string())]),
            ("a?'b'", vec![Part::Glob("a?b".to_string())]),
            ("'a*'b", vec![literal("a*b")]),
            ("a\\*", vec![literal("a*")]),
            ("*$X", vec![Part::Glob("*".to_string()), parameter("X", false)]),
            ("[ab]", vec![Part::Glob("[ab]".to_string())]),
        ];

        for (input, expected) in cases {
            let result = tokens(input);

            assert_eq!(result, vec![parts(expected, 1), nl()], "case: {input:?}");
        }
    }

    // Requirements: input-shell-text, input-log-parsing
    #[test]
    fn a_whole_line_skip_comes_before_the_tokens_of_its_line() {
        let cases: Vec<(&str, Vec<Item>)> = vec![
            ("gcc 'unterminated", vec![skipped(1, SkipReason::UnterminatedQuote), word("gcc", 1), nl()]),
            (
                "a; echo \"x",
                vec![
                    skipped(1, SkipReason::UnterminatedQuote),
                    word("a", 1),
                    sep(Separator::Sequence),
                    word("echo", 1),
                    nl(),
                ],
            ),
            ("a $(oops", vec![skipped(1, SkipReason::UnterminatedQuote), word("a", 1), nl()]),
            (
                "(a; b)",
                vec![
                    skipped(1, SkipReason::Subshell),
                    word("a", 1),
                    sep(Separator::Sequence),
                    word("b)", 1),
                    nl(),
                ],
            ),
            (
                "x\n(a)\ny",
                vec![
                    word("x", 1),
                    nl(),
                    skipped(2, SkipReason::Subshell),
                    word("a)", 2),
                    nl(),
                    word("y", 3),
                    nl(),
                ],
            ),
        ];

        for (input, expected) in cases {
            let result = tokens(input);
            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_heredoc_is_a_skip_and_its_body_produces_no_tokens() {
        let result = tokens("cat <<EOF\ngcc -c fake.c\nEOF\ngcc -c real.c\n");

        assert_eq!(
            result,
            vec![
                word("cat", 1),
                skipped(1, SkipReason::HereDoc),
                nl(),
                word("gcc", 4),
                word("-c", 4),
                word("real.c", 4),
                nl(),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn a_heredoc_inside_a_trailing_comment_is_not_detected() {
        let result = tokens("gcc -c a.c # see <<EOF docs\ngcc -c b.c\n");

        assert_eq!(
            result,
            vec![
                word("gcc", 1),
                word("-c", 1),
                word("a.c", 1),
                nl(),
                word("gcc", 2),
                word("-c", 2),
                word("b.c", 2),
                nl(),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn a_heredoc_delimiter_ends_at_a_closing_parenthesis() {
        // `(cat <<EOF)`: the delimiter is `EOF`, not `EOF)`, so the body
        // ends at the `EOF` line and later commands are tokenized again.
        let result = tokens("(cat <<EOF)\nbody\nEOF\ngcc -c after.c\n");

        assert_eq!(
            result,
            vec![
                skipped(1, SkipReason::Subshell),
                word("cat", 1),
                skipped(1, SkipReason::HereDoc),
                nl(),
                word("gcc", 4),
                word("-c", 4),
                word("after.c", 4),
                nl(),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn queues_every_heredoc_on_a_line_in_redirect_order() {
        let result = tokens("cat <<A <<B\nbody a\nA\nbody b\nB\ngcc -c x.c\n");

        assert_eq!(
            result,
            vec![
                word("cat", 1),
                skipped(1, SkipReason::HereDoc),
                skipped(1, SkipReason::HereDoc),
                nl(),
                word("gcc", 6),
                word("-c", 6),
                word("x.c", 6),
                nl(),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn tokenizes_any_iterator_of_numbered_lines() {
        let lines = vec![(7, "gcc a \\".to_string()), (8, "b".to_string()), (9, "cc c".to_string())];
        let sut = Tokenizer::new(lines.into_iter().map(Ok));

        let result: Vec<_> = sut.map(|item| item.expect("the lines cannot fail")).collect();

        assert_eq!(
            result,
            vec![
                word("gcc", 7),
                word("a", 7),
                word("b", 7),
                (7, Token::Newline),
                word("cc", 9),
                word("c", 9),
                (9, Token::Newline),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn a_read_failure_is_the_last_item_of_the_stream() {
        let lines = vec![Ok((1, "gcc a.c".to_string())), Err(io::Error::other("read failure"))];
        let mut sut = Tokenizer::new(lines.into_iter());

        assert!(matches!(sut.next(), Some(Ok((1, Token::Word(_))))));
        assert!(matches!(sut.next(), Some(Ok((1, Token::Word(_))))));
        assert!(matches!(sut.next(), Some(Ok((1, Token::Newline)))));
        assert!(matches!(sut.next(), Some(Err(_))));
        assert!(sut.next().is_none(), "the stream must be over after a read error");
    }
}
