// SPDX-License-Identifier: GPL-3.0-or-later

//! Splits the lines of an `strace -f` log into [`Token`]s. It is an
//! iterator adapter over numbered lines (see [`crate::parse::Lines`]).
//!
//! Every lexical rule lives here: the pid prefix, the pairing of an
//! `<unfinished ...>` line with its `<... resumed>` line by pid, and the
//! split of a call into name, arguments and result. What a call means (the
//! working directory, the exec record) is left to the parser.
//!
//! Each token carries the physical line it started on. A problem that
//! loses a line is a [`Token::Skip`], not an error: the only `Err` item is
//! a read failure, which is passed up and is the last item.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io;

pub type Pid = u32;

#[derive(Debug, PartialEq)]
pub enum SkipReason {
    NotStrace,
    /// strace cut the record short (shown with `...`).
    Shortened,
    /// An unfinished exec call that never resumed.
    Unfinished,
    UnknownDirectory,
    Unreadable(String),
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStrace => write!(f, "not strace output"),
            Self::Shortened => write!(f, "strace cut the record short (\"...\")"),
            Self::Unfinished => write!(f, "the call never resumed"),
            Self::UnknownDirectory => write!(f, "the working directory of the process is not known"),
            Self::Unreadable(why) => write!(f, "{why}"),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Token {
    /// The pid of the first line that is not blank, of any kind.
    FirstPid(Pid),
    /// A whole call, after the join of an unfinished and a resumed line.
    Call(Call),
    /// The process exited. A lost exec of that process follows as a skip.
    Exit { pid: Pid },
    /// A line, or part of one, that gives nothing.
    Skip(SkipReason),
}

/// One system call. It owns the text and reads the parts from it.
#[derive(Debug, PartialEq)]
pub struct Call {
    pub pid: Pid,
    text: String,
    name_end: usize,
    result_at: Option<usize>,
}

impl Call {
    /// `text` starts with the name of the call, which ends at `name_end`
    /// where the `(` is.
    pub(super) fn new(pid: Pid, text: String, name_end: usize) -> Self {
        let result_at = text[name_end + 1..].rfind(" = ").map(|at| name_end + 1 + at);
        Self { pid, text, name_end, result_at }
    }

    pub fn name(&self) -> &str {
        &self.text[..self.name_end]
    }

    /// The text after the `(` up to the result, with the closing `)`. A call that strace did not
    /// close has all of the rest.
    pub fn arguments(&self) -> &str {
        &self.text[self.name_end + 1..self.result_at.unwrap_or(self.text.len())]
    }

    pub fn result(&self) -> Option<&str> {
        self.result_at.map(|at| self.text[at + 3..].trim())
    }

    /// Whether the call returned `0`.
    pub fn succeeded(&self) -> bool {
        self.result().and_then(|result| result.split_whitespace().next()) == Some("0")
    }

    /// The pid of the child that a `clone`, `clone3`, `fork` or `vfork` returned.
    pub fn child_pid(&self) -> Option<Pid> {
        if !matches!(self.name(), "clone" | "clone3" | "fork" | "vfork") {
            return None;
        }
        self.result()
            .and_then(|result| result.split_whitespace().next())
            .and_then(|token| token.parse::<Pid>().ok())
            .filter(|child| *child > 0)
    }
}

/// The start of a call that strace printed as unfinished.
struct Unfinished {
    line: usize,
    text: String,
}

pub struct Tokenizer<I> {
    lines: I,
    seen_pid: bool,
    unfinished: HashMap<Pid, Unfinished>,
    pending: VecDeque<(usize, Token)>,
    finished: bool,
}

impl<I: Iterator<Item = io::Result<(usize, String)>>> Tokenizer<I> {
    pub fn new(lines: I) -> Self {
        Self { lines, seen_pid: false, unfinished: HashMap::new(), pending: VecDeque::new(), finished: false }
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
            match self.lines.next() {
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                None => {
                    self.finished = true;
                    self.end_of_input();
                }
                Some(Ok((number, text))) => self.read_line(number, text),
            }
        }
    }
}

impl<I> Tokenizer<I> {
    fn skip(&mut self, line: usize, reason: SkipReason) {
        self.pending.push_back((line, Token::Skip(reason)));
    }

    fn lose(&mut self, call: Unfinished) {
        if is_exec(call_name(&call.text).unwrap_or("")) {
            self.skip(call.line, SkipReason::Unfinished);
        }
    }

    fn end_of_input(&mut self) {
        let mut lost: Vec<_> = self.unfinished.drain().map(|(_, call)| call).collect();
        lost.sort_by_key(|call| call.line);
        for call in lost {
            self.lose(call);
        }
    }

    fn read_line(&mut self, line: usize, mut text: String) {
        if text.trim().is_empty() {
            return;
        }
        let (pid, rest) = split_pid(&text);
        let pid = pid.unwrap_or(0);
        let prefix = text.len() - rest.len();
        if !self.seen_pid {
            self.seen_pid = true;
            self.pending.push_back((line, Token::FirstPid(pid)));
        }

        if rest.starts_with("+++ ") {
            self.pending.push_back((line, Token::Exit { pid }));
            if let Some(call) = self.unfinished.remove(&pid) {
                self.lose(call);
            }
            return;
        }
        if rest.starts_with("--- ") || rest.starts_with("strace: ") {
            return;
        }

        if let Some(after) = rest.strip_prefix("<... ") {
            let Some((name, tail)) = after.split_once(" resumed>") else {
                return self.skip(line, SkipReason::NotStrace);
            };
            let Some(start) = self.unfinished.remove(&pid) else {
                let reason = SkipReason::Unreadable(format!("{name} resumed without a start"));
                return self.skip(line, reason);
            };
            let mut joined = start.text;
            joined.push_str(tail);
            return self.call(pid, start.line, joined);
        }

        if call_name(rest).is_none() {
            return self.skip(line, SkipReason::NotStrace);
        }
        if let Some(head) = rest.trim_end().strip_suffix("<unfinished ...>") {
            let end = prefix + head.trim_end().len();
            text.truncate(end);
            text.drain(..prefix);
            if let Some(lost) = self.unfinished.insert(pid, Unfinished { line, text }) {
                self.lose(lost);
            }
            return;
        }
        text.drain(..prefix);
        self.call(pid, line, text);
    }

    fn call(&mut self, pid: Pid, line: usize, text: String) {
        match call_name(&text).map(str::len) {
            Some(name_end) => self.pending.push_back((line, Token::Call(Call::new(pid, text, name_end)))),
            None => self.skip(line, SkipReason::NotStrace),
        }
    }
}

pub(super) fn is_exec(name: &str) -> bool {
    name == "execve" || name == "execveat"
}

/// The pid prefix of a line, and the rest. Without `-f` a line has no prefix.
fn split_pid(text: &str) -> (Option<Pid>, &str) {
    if let Some(after) = text.strip_prefix("[pid")
        && let Some((number, rest)) = after.trim_start().split_once(']')
        && let Ok(pid) = number.trim().parse()
    {
        return (Some(pid), rest.trim_start());
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &text[digits..];
    if digits > 0
        && rest.starts_with(char::is_whitespace)
        && let Ok(pid) = text[..digits].parse()
    {
        return (Some(pid), rest.trim_start());
    }
    (None, text)
}

/// The name of the system call a line starts with.
fn call_name(text: &str) -> Option<&str> {
    let length = text.bytes().take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_').count();
    (length > 0 && text[length..].starts_with('(') && !text.as_bytes()[0].is_ascii_digit())
        .then(|| &text[..length])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(lines: &[&str]) -> Vec<io::Result<(usize, String)>> {
        lines.iter().enumerate().map(|(at, text)| Ok((at + 1, text.to_string()))).collect()
    }

    fn tokens(lines: &[&str]) -> Vec<(usize, Token)> {
        Tokenizer::new(numbered(lines).into_iter()).map(|item| item.unwrap()).collect()
    }

    fn call(pid: Pid, text: &str) -> Token {
        let name_end = text.find('(').unwrap();
        Token::Call(Call::new(pid, text.to_string(), name_end))
    }

    // Requirements: input-strace-log
    #[test]
    fn pid_prefix_forms_are_read() {
        let cases = [
            ("100  chdir(\"/a\") = 0", 100),
            ("[pid  100] chdir(\"/a\") = 0", 100),
            ("[pid 100] chdir(\"/a\") = 0", 100),
            ("chdir(\"/a\") = 0", 0),
        ];

        for (text, pid) in cases {
            let result = tokens(&[text]);

            let expected = vec![(1, Token::FirstPid(pid)), (1, call(pid, "chdir(\"/a\") = 0"))];
            assert_eq!(result, expected, "input: {text:?}");
        }
    }

    // Requirements: input-strace-log
    #[test]
    fn first_pid_comes_once() {
        let result = tokens(&["100 chdir(\"/a\") = 0", "200 chdir(\"/b\") = 0"]);

        let pids: Vec<_> = result.iter().filter(|(_, token)| matches!(token, Token::FirstPid(_))).collect();
        assert_eq!(pids, vec![&(1, Token::FirstPid(100))]);
    }

    // Requirements: input-strace-log
    #[test]
    fn first_pid_comes_from_a_line_of_any_kind() {
        let cases = [
            ("strace: Process 100 attached", vec![(1, Token::FirstPid(0))]),
            ("100 --- SIGCHLD {si_signo=SIGCHLD} ---", vec![(1, Token::FirstPid(100))]),
            ("100 +++ exited with 0 +++", vec![(1, Token::FirstPid(100)), (1, Token::Exit { pid: 100 })]),
            ("garbage", vec![(1, Token::FirstPid(0)), (1, Token::Skip(SkipReason::NotStrace))]),
        ];

        for (text, expected) in cases {
            let result = tokens(&[text]);

            assert_eq!(result, expected, "input: {text:?}");
        }
    }

    // Requirements: input-strace-log
    #[test]
    fn blank_lines_give_no_first_pid() {
        let result = tokens(&["", "   ", "\t", "100 chdir(\"/a\") = 0"]);

        let expected = vec![(4, Token::FirstPid(100)), (4, call(100, "chdir(\"/a\") = 0"))];
        assert_eq!(result, expected);
    }

    // Requirements: input-strace-log
    #[test]
    fn only_blank_lines_give_nothing() {
        let result = tokens(&["", "  "]);

        assert_eq!(result, vec![]);
    }

    // Requirements: input-strace-log
    #[test]
    fn unfinished_and_resumed_lines_are_one_call_at_the_start_line() {
        let lines = [
            "100 execve(\"/bin/a\", [\"a\"], [] <unfinished ...>",
            "200 chdir(\"/x\") = 0",
            "100 <... execve resumed>) = 0",
        ];

        let result = tokens(&lines);

        let expected = vec![
            (1, Token::FirstPid(100)),
            (2, call(200, "chdir(\"/x\") = 0")),
            (1, call(100, "execve(\"/bin/a\", [\"a\"], []) = 0")),
        ];
        assert_eq!(result, expected);
    }

    // Requirements: input-strace-log
    #[test]
    fn a_resume_without_a_start_is_a_skip() {
        let result = tokens(&["100 <... execve resumed>) = 0"]);

        let reason = SkipReason::Unreadable("execve resumed without a start".to_string());
        assert_eq!(result, vec![(1, Token::FirstPid(100)), (1, Token::Skip(reason))]);
    }

    // Requirements: input-strace-log
    #[test]
    fn a_malformed_resume_is_not_strace() {
        let result = tokens(&["100 <... execve"]);

        assert_eq!(result, vec![(1, Token::FirstPid(100)), (1, Token::Skip(SkipReason::NotStrace))]);
    }

    // Requirements: input-strace-log
    #[test]
    fn the_exit_comes_before_the_lost_exec_skip() {
        let lines = ["100 execve(\"/bin/a\", [\"a\"], [] <unfinished ...>", "100 +++ exited with 0 +++"];

        let result = tokens(&lines);

        let expected = vec![
            (1, Token::FirstPid(100)),
            (2, Token::Exit { pid: 100 }),
            (1, Token::Skip(SkipReason::Unfinished)),
        ];
        assert_eq!(result, expected);
    }

    // Requirements: input-strace-log
    #[test]
    fn an_unfinished_call_that_is_not_an_exec_is_not_reported_when_lost() {
        let lines = ["100 chdir(\"/a\" <unfinished ...>", "100 +++ exited with 0 +++"];

        let result = tokens(&lines);

        assert_eq!(result, vec![(1, Token::FirstPid(100)), (2, Token::Exit { pid: 100 })]);
    }

    // Requirements: input-strace-log
    #[test]
    fn a_second_unfinished_call_loses_the_first_exec() {
        let lines = [
            "100 execve(\"/bin/a\", [\"a\"], [] <unfinished ...>",
            "100 execve(\"/bin/b\", [\"b\"], [] <unfinished ...>",
            "100 <... execve resumed>) = 0",
        ];

        let result = tokens(&lines);

        let expected = vec![
            (1, Token::FirstPid(100)),
            (1, Token::Skip(SkipReason::Unfinished)),
            (2, call(100, "execve(\"/bin/b\", [\"b\"], []) = 0")),
        ];
        assert_eq!(result, expected);
    }

    // Requirements: input-strace-log
    #[test]
    fn lost_execs_at_the_end_come_sorted_by_line() {
        let lines = [
            "300 execve(\"/bin/c\", [\"c\"], [] <unfinished ...>",
            "100 execve(\"/bin/a\", [\"a\"], [] <unfinished ...>",
            "200 chdir(\"/a\" <unfinished ...>",
            "200 execve(\"/bin/b\", [\"b\"], [] <unfinished ...>",
        ];

        let result = tokens(&lines);

        let expected = vec![
            (1, Token::FirstPid(300)),
            (1, Token::Skip(SkipReason::Unfinished)),
            (2, Token::Skip(SkipReason::Unfinished)),
            (4, Token::Skip(SkipReason::Unfinished)),
        ];
        assert_eq!(result, expected);
    }

    // Requirements: input-strace-log
    #[test]
    fn signals_and_strace_notes_give_nothing_more() {
        let result = tokens(&["100 --- SIGCHLD ---", "strace: Process 200 attached"]);

        assert_eq!(result, vec![(1, Token::FirstPid(100))]);
    }

    // Requirements: input-log-parsing
    #[test]
    fn a_read_error_is_the_last_item() {
        let lines = vec![
            Ok((1, "100 execve(\"/bin/a\", [\"a\"], [] <unfinished ...>".to_string())),
            Err(io::Error::other("boom")),
            Ok((3, "100 chdir(\"/a\") = 0".to_string())),
        ];
        let mut sut = Tokenizer::new(lines.into_iter());

        let first = sut.next().unwrap().unwrap();
        let second = sut.next().unwrap();
        let rest = sut.next();

        assert_eq!(first, (1, Token::FirstPid(100)));
        assert_eq!(second.unwrap_err().to_string(), "boom");
        assert!(rest.is_none());
    }

    // Requirements: input-strace-log
    #[test]
    fn a_call_is_split_into_name_arguments_and_result() {
        let cases = [
            ("execve(\"/bin/a\", [\"a\"], []) = 0", "execve", "\"/bin/a\", [\"a\"], [])", Some("0")),
            ("brk(NULL) = 0x55d0  ", "brk", "NULL)", Some("0x55d0")),
            ("exit_group(0", "exit_group", "0", None),
            ("write(1, \"a = b\", 5) = 5", "write", "1, \"a = b\", 5)", Some("5")),
        ];

        for (text, name, arguments, result) in cases {
            let sut = Call::new(7, text.to_string(), text.find('(').unwrap());

            assert_eq!(sut.name(), name, "input: {text:?}");
            assert_eq!(sut.arguments(), arguments, "input: {text:?}");
            assert_eq!(sut.result(), result, "input: {text:?}");
        }
    }
}
