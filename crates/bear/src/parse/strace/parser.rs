// SPDX-License-Identifier: GPL-3.0-or-later

//! Folds the lines of an `strace -f` log into [`intercept::Execution`]
//! values, as a streaming iterator. The parser tracks, per process, the
//! working directory: a child starts where its parent was at the fork, and
//! `chdir` and `fchdir` move it. Calls that strace split into an unfinished
//! and a resumed line are joined.
//!
//! The log is Linux output, but Bear reads it on every host. A path that
//! starts with `/` is absolute here whatever the host says, and a relative
//! one is joined to the tracked directory.
//!
//! No ambient I/O: the parser reads only the supplied reader.

use crate::parse::Lines;
use crate::path::lexical_normalize;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io;
use std::path::PathBuf;

/// What the caller controls: the directory the first process of the log starts in.
pub struct Context {
    pub working_dir: PathBuf,
}

/// One streamed result of parsing.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// A call to `execve` or `execveat` that succeeded.
    Execution(intercept::Execution),
    /// A line that gave nothing, and the reason.
    Skipped(SkippedLine),
    /// A call to `execve` or `execveat` that failed. It is read, and gives nothing.
    FailedExec,
    /// An exec whose environment strace cut. The cut variable is dropped. This
    /// is sent only when the variable is relevant to the build, or when the
    /// cut hid its name (`name` is `None`).
    EnvironmentCut { line: usize, name: Option<String> },
    /// An exec without an environment in the log. Sent once, before the first such exec.
    NoEnvironment,
}

/// A line that was not turned into an execution, with its physical line number.
#[derive(Debug, PartialEq)]
pub struct SkippedLine {
    pub line: usize,
    pub reason: SkipReason,
}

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

/// Parses the `strace` log in `input`. A read failure surfaces as an `Err`
/// item and ends the stream.
pub fn parse<R: io::BufRead>(input: R, context: &Context) -> Parser<R> {
    Parser {
        input: Lines::new(input),
        initial_dir: context.working_dir.clone(),
        line: 0,
        first_pid: None,
        directories: HashMap::new(),
        unfinished: HashMap::new(),
        waiting: HashMap::new(),
        ready: VecDeque::new(),
        warned_no_environment: false,
        has_content: false,
        finished: false,
    }
}

type Pid = u32;

/// The most calls held for one process while its parent's `clone` has not
/// returned. A child normally logs a few lines before that, so the limit only
/// stops a log of a process that never gets a parent from growing the buffer.
const MAX_WAITING_CALLS: usize = 4096;

/// The start of a call that strace printed as unfinished.
struct Unfinished {
    line: usize,
    text: String,
}

pub struct Parser<R> {
    input: Lines<R>,
    initial_dir: PathBuf,
    line: usize,
    first_pid: Option<Pid>,
    /// `None` for a process whose directory is not known.
    directories: HashMap<Pid, Option<PathBuf>>,
    unfinished: HashMap<Pid, Unfinished>,
    /// Calls of a process not seen as a child yet. With `-f` the child can log
    /// before the parent's `clone` returns, so its calls wait for that return.
    waiting: HashMap<Pid, Vec<Unfinished>>,
    ready: VecDeque<Event>,
    warned_no_environment: bool,
    has_content: bool,
    finished: bool,
}

impl<R> Parser<R> {
    /// Whether any line read so far was not blank.
    pub fn has_content(&self) -> bool {
        self.has_content
    }
}

impl<R: io::BufRead> Iterator for Parser<R> {
    type Item = io::Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Some(Ok(event));
            }
            if self.finished {
                return None;
            }
            match self.input.next() {
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                None => {
                    self.finished = true;
                    self.end_of_input();
                }
                Some(Ok((number, text))) => {
                    self.line = number;
                    self.read_line(&text);
                }
            }
        }
    }
}

impl<R> Parser<R> {
    fn skip(&mut self, line: usize, reason: SkipReason) {
        self.ready.push_back(Event::Skipped(SkippedLine { line, reason }));
    }

    fn end_of_input(&mut self) {
        let mut lost: Vec<_> = self.unfinished.drain().map(|(_, call)| call).collect();
        lost.sort_by_key(|call| call.line);
        for call in lost {
            if is_exec(call.text.split('(').next().unwrap_or("")) {
                self.skip(call.line, SkipReason::Unfinished);
            }
        }
        let mut stranded: Vec<_> = self.waiting.drain().flat_map(|(_, calls)| calls).collect();
        stranded.sort_by_key(|call| call.line);
        self.report_stranded(stranded);
    }

    /// Calls of a process whose directory never became known: a successful exec is skipped.
    fn report_stranded(&mut self, calls: Vec<Unfinished>) {
        for call in calls {
            let succeeded_exec = is_exec(call_name(&call.text).unwrap_or(""))
                && call.text.rfind(" = ").is_some_and(|at| succeeded(Some(call.text[at + 3..].trim())));
            if succeeded_exec {
                self.skip(call.line, SkipReason::UnknownDirectory);
            }
        }
    }

    fn read_line(&mut self, text: &str) {
        let line = self.line;
        if text.trim().is_empty() {
            return;
        }
        self.has_content = true;
        let (pid, rest) = split_pid(text);
        let pid = pid.unwrap_or(0);
        if self.first_pid.is_none() {
            self.first_pid = Some(pid);
            self.directories.insert(pid, Some(self.initial_dir.clone()));
        }

        if rest.starts_with("+++ ") {
            self.directories.remove(&pid);
            if let Some(calls) = self.waiting.remove(&pid) {
                self.report_stranded(calls);
            }
            if let Some(call) = self.unfinished.remove(&pid)
                && is_exec(call.text.split('(').next().unwrap_or(""))
            {
                self.skip(call.line, SkipReason::Unfinished);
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
                return self.skip(line, SkipReason::Unreadable(format!("{name} resumed without a start")));
            };
            let joined = format!("{}{}", start.text, tail);
            return self.call(pid, start.line, &joined);
        }

        if call_name(rest).is_none() {
            return self.skip(line, SkipReason::NotStrace);
        }
        if let Some(head) = rest.trim_end().strip_suffix("<unfinished ...>") {
            let previous =
                self.unfinished.insert(pid, Unfinished { line, text: head.trim_end().to_string() });
            if let Some(lost) = previous
                && is_exec(call_name(&lost.text).unwrap_or(""))
            {
                self.skip(lost.line, SkipReason::Unfinished);
            }
            return;
        }
        self.call(pid, line, rest);
    }

    /// Handles one whole call. `line` is where the call began.
    fn call(&mut self, pid: Pid, line: usize, text: &str) {
        let Some(name) = call_name(text) else {
            return self.skip(line, SkipReason::NotStrace);
        };
        let tracked = matches!(
            name,
            "execve" | "execveat" | "chdir" | "fchdir" | "clone" | "clone3" | "fork" | "vfork"
        );
        if tracked && !self.directories.contains_key(&pid) {
            let call = Unfinished { line, text: text.to_string() };
            let calls = self.waiting.entry(pid).or_default();
            if calls.len() < MAX_WAITING_CALLS {
                calls.push(call);
            } else {
                self.report_stranded(vec![call]);
            }
            return;
        }
        let arguments = &text[name.len() + 1..];
        let (arguments, result) = match arguments.rfind(" = ") {
            Some(at) => (&arguments[..at], Some(arguments[at + 3..].trim())),
            None => (arguments, None),
        };
        match name {
            "execve" | "execveat" => self.exec(pid, line, name == "execveat", arguments, result),
            "chdir" => {
                if succeeded(result)
                    && let Some(Ok((path, cut))) = Cursor::new(arguments).string()
                {
                    // A shortened path names no directory: the process is lost.
                    self.change_directory(pid, (!cut).then_some(path));
                }
            }
            "fchdir" => {
                if succeeded(result) {
                    self.change_directory(pid, descriptor_path(arguments));
                }
            }
            "clone" | "clone3" | "fork" | "vfork" => {
                let child = result
                    .and_then(|result| result.split_whitespace().next())
                    .and_then(|token| token.parse::<Pid>().ok());
                if let Some(child) = child
                    && child > 0
                {
                    let directory = self.directories.get(&pid).cloned().flatten();
                    self.directories.insert(child, directory);
                    for waiting in self.waiting.remove(&child).unwrap_or_default() {
                        self.call(child, waiting.line, &waiting.text);
                    }
                }
            }
            _ => {}
        }
    }

    fn change_directory(&mut self, pid: Pid, path: Option<String>) {
        let current = self.directories.get(&pid).cloned().flatten();
        let next = match path {
            Some(path) if path.starts_with('/') => Some(lexical_normalize(&PathBuf::from(path))),
            Some(path) => current.map(|base| lexical_normalize(&base.join(path))),
            None => None,
        };
        self.directories.insert(pid, next);
    }

    fn exec(&mut self, pid: Pid, line: usize, at: bool, arguments: &str, result: Option<&str>) {
        match result.and_then(|result| result.split_whitespace().next()) {
            Some("0") => {}
            Some(code) if code.starts_with('-') => {
                self.ready.push_back(Event::FailedExec);
                return;
            }
            _ => return self.skip(line, SkipReason::Unreadable("the call has no result".to_string())),
        }

        let record = match read_exec(arguments, at) {
            Ok(record) => record,
            Err(ExecError::Shortened) => return self.skip(line, SkipReason::Shortened),
            Err(ExecError::Unreadable(why)) => return self.skip(line, SkipReason::Unreadable(why)),
        };
        let Some(Some(directory)) = self.directories.get(&pid).cloned() else {
            return self.skip(line, SkipReason::UnknownDirectory);
        };
        for name in record.cut_variables {
            if name.as_deref().is_none_or(intercept::environment::relevant_env) {
                self.ready.push_back(Event::EnvironmentCut { line, name });
            }
        }
        if record.environment.is_none() && !self.warned_no_environment {
            self.warned_no_environment = true;
            self.ready.push_back(Event::NoEnvironment);
        }
        self.ready.push_back(Event::Execution(intercept::Execution {
            executable: PathBuf::from(record.program),
            arguments: record.arguments,
            working_dir: directory,
            environment: record.environment.unwrap_or_default(),
        }));
    }
}

fn is_exec(name: &str) -> bool {
    name == "execve" || name == "execveat"
}

fn succeeded(result: Option<&str>) -> bool {
    result.and_then(|result| result.split_whitespace().next()) == Some("0")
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

/// The path behind a descriptor that `-y` decoded: `3</opt/dir>`.
fn descriptor_path(arguments: &str) -> Option<String> {
    let start = arguments.find('<')?;
    let end = arguments.rfind('>')?;
    (start < end).then(|| arguments[start + 1..end].to_string())
}

struct ExecRecord {
    program: String,
    arguments: Vec<String>,
    /// `None` when the log does not hold the environment.
    environment: Option<HashMap<String, String>>,
    /// Entries of the environment that strace cut. `None` stands for a cut that hid the name.
    cut_variables: Vec<Option<String>>,
}

enum ExecError {
    Shortened,
    Unreadable(String),
}

fn unreadable(why: &str) -> ExecError {
    ExecError::Unreadable(why.to_string())
}

/// Reads `"program", [argv], [envp]` (with a leading directory descriptor for `execveat`).
fn read_exec(arguments: &str, at: bool) -> Result<ExecRecord, ExecError> {
    let mut cursor = Cursor::new(arguments);
    if at {
        // A relative program path is not joined to the directory descriptor. It
        // is kept as printed and only drives recognition.
        let descriptor = cursor.until_comma();
        if descriptor != "AT_FDCWD" && !descriptor.contains('<') {
            return Err(unreadable("the directory descriptor of execveat is not known"));
        }
    }
    let (program, shortened) =
        cursor.string().ok_or_else(|| unreadable("no program path"))?.map_err(ExecError::Unreadable)?;
    let mut cut = shortened;
    if !cursor.comma() {
        return Err(unreadable("no argument list"));
    }
    let (arguments, cut_arguments) =
        cursor.array().ok_or_else(|| unreadable("no argument list"))?.map_err(ExecError::Unreadable)?;
    cut |= cut_arguments.cut || arguments.iter().any(|(_, cut)| *cut);
    let arguments: Vec<String> = arguments.into_iter().map(|(word, _)| word).collect();
    if cut {
        return Err(ExecError::Shortened);
    }
    if !cursor.comma() {
        return Err(unreadable("no environment field"));
    }
    let mut cut_variables = Vec::new();
    let environment = match cursor.array() {
        Some(Ok((words, list))) => {
            if list.cut {
                cut_variables.push(None);
            }
            let mut variables = HashMap::new();
            for (word, cut) in words {
                match word.split_once('=') {
                    // A cut value would give a wrong flag: the variable is dropped.
                    Some((name, _)) if cut => cut_variables.push(Some(name.to_string())),
                    None if cut => cut_variables.push(None),
                    Some((name, value)) => {
                        variables.insert(name.to_string(), value.to_string());
                    }
                    None => {}
                }
            }
            Some(variables)
        }
        Some(Err(why)) => return Err(ExecError::Unreadable(why)),
        None => None,
    };
    Ok(ExecRecord { program, arguments, environment, cut_variables })
}

/// A cursor over the argument text of a call.
struct Cursor<'a> {
    text: &'a str,
    at: usize,
}

/// How an array ended.
struct ListEnd {
    cut: bool,
}

/// A string and whether strace cut it short.
type Quote = (String, bool);

type Quoted = Option<Result<(String, bool), String>>;

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn blanks(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }

    fn comma(&mut self) -> bool {
        self.blanks();
        if self.rest().starts_with(',') {
            self.at += 1;
            self.blanks();
            true
        } else {
            false
        }
    }

    fn until_comma(&mut self) -> &'a str {
        self.blanks();
        let end = self.rest().find(',').unwrap_or(self.rest().len());
        let word = &self.rest()[..end];
        self.at += end;
        self.comma();
        word.trim()
    }

    /// A quoted string. `None` when the cursor is not at one. The flag is
    /// true when strace cut the string short (`"..."...`).
    fn string(&mut self) -> Quoted {
        self.blanks();
        if !self.rest().starts_with('"') {
            return None;
        }
        let bytes = self.rest().as_bytes();
        let mut decoded = Vec::new();
        let mut index = 1;
        loop {
            let Some(&byte) = bytes.get(index) else {
                return Some(Err("a string is not closed".to_string()));
            };
            match byte {
                b'"' => {
                    index += 1;
                    break;
                }
                b'\\' => {
                    index += 1;
                    let Some(&escape) = bytes.get(index) else {
                        return Some(Err("a string is not closed".to_string()));
                    };
                    index += 1;
                    match escape {
                        b'n' => decoded.push(b'\n'),
                        b't' => decoded.push(b'\t'),
                        b'r' => decoded.push(b'\r'),
                        b'a' => decoded.push(7),
                        b'b' => decoded.push(8),
                        b'f' => decoded.push(12),
                        b'v' => decoded.push(11),
                        b'0'..=b'7' => {
                            let mut value = u32::from(escape - b'0');
                            for _ in 0..2 {
                                match bytes.get(index) {
                                    Some(digit @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(digit - b'0');
                                        index += 1;
                                    }
                                    _ => break,
                                }
                            }
                            decoded.push(value as u8);
                        }
                        b'x' => {
                            let mut value = 0u32;
                            let mut count = 0;
                            while count < 2
                                && let Some(digit) =
                                    bytes.get(index).and_then(|byte| (*byte as char).to_digit(16))
                            {
                                value = value * 16 + digit;
                                index += 1;
                                count += 1;
                            }
                            decoded.push(value as u8);
                        }
                        other => decoded.push(other),
                    }
                }
                other => {
                    decoded.push(other);
                    index += 1;
                }
            }
        }
        self.at += index;
        let cut = self.rest().starts_with("...");
        if cut {
            self.at += 3;
        }
        Some(Ok((String::from_utf8_lossy(&decoded).into_owned(), cut)))
    }

    /// An array of strings, each with its cut flag. `None` when the cursor is
    /// not at `[`. The second part tells that the list itself is cut short.
    fn array(&mut self) -> Option<Result<(Vec<Quote>, ListEnd), String>> {
        self.blanks();
        if !self.rest().starts_with('[') {
            return None;
        }
        self.at += 1;
        let mut words = Vec::new();
        let mut cut = false;
        loop {
            self.blanks();
            if self.rest().starts_with(']') {
                self.at += 1;
                return Some(Ok((words, ListEnd { cut })));
            }
            if self.rest().starts_with("...") {
                self.at += 3;
                cut = true;
            } else {
                match self.string() {
                    Some(Ok(word)) => words.push(word),
                    Some(Err(why)) => return Some(Err(why)),
                    None => return Some(Err("a list holds something that is not a string".to_string())),
                }
            }
            self.blanks();
            if self.rest().starts_with(',') {
                self.at += 1;
            } else if !self.rest().starts_with(']') {
                return Some(Err("a list is not closed".to_string()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;

    fn context() -> Context {
        Context { working_dir: PathBuf::from("/work") }
    }

    fn events(text: &str) -> Vec<Event> {
        parse(text.as_bytes(), &context()).map(|event| event.unwrap()).collect()
    }

    fn executions(text: &str) -> Vec<intercept::Execution> {
        events(text)
            .into_iter()
            .filter_map(|event| match event {
                Event::Execution(execution) => Some(execution),
                _ => None,
            })
            .collect()
    }

    fn skips(text: &str) -> Vec<(usize, SkipReason)> {
        events(text)
            .into_iter()
            .filter_map(|event| match event {
                Event::Skipped(skipped) => Some((skipped.line, skipped.reason)),
                _ => None,
            })
            .collect()
    }

    fn execution(
        executable: &str,
        arguments: &[&str],
        directory: impl AsRef<Path>,
        environment: &[(&str, &str)],
    ) -> intercept::Execution {
        intercept::Execution {
            executable: PathBuf::from(executable),
            arguments: arguments.iter().map(|word| word.to_string()).collect(),
            working_dir: directory.as_ref().to_path_buf(),
            environment: environment
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect::<HashMap<_, _>>(),
        }
    }

    /// A successful `execve` of `gcc -c a.c` by `pid`, with the given environment text.
    fn gcc(pid: u32, environment: &str) -> String {
        format!("{pid}  execve(\"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a.c\"], {environment}) = 0\n")
    }

    fn gcc_execution(directory: impl AsRef<Path>) -> intercept::Execution {
        execution("/usr/bin/gcc", &["gcc", "-c", "a.c"], directory, &[])
    }

    // Requirements: input-strace-log
    #[test]
    fn successful_execve_gives_one_execution() {
        let text = gcc(100, "[\"PATH=/usr/bin\", \"HOME=/root\"]");

        let result = executions(&text);

        let expected = execution(
            "/usr/bin/gcc",
            &["gcc", "-c", "a.c"],
            "/work",
            &[("PATH", "/usr/bin"), ("HOME", "/root")],
        );
        assert_eq!(result, vec![expected]);
    }

    // Requirements: input-strace-log
    #[test]
    fn failed_execve_gives_nothing_and_no_warning() {
        let text = "100  execve(\"/usr/local/bin/gcc\", [\"gcc\"], [\"A=b\"]) = -1 ENOENT (No such file or directory)\n";

        let result = events(text);

        assert_eq!(result, vec![Event::FailedExec]);
    }

    // Requirements: input-strace-log
    #[test]
    fn strace_escapes_are_decoded() {
        let cases = [
            (r#"a\tb"#, "a\tb"),
            (r#"a\nb"#, "a\nb"),
            (r#"say \"hi\""#, "say \"hi\""),
            (r#"back\\slash"#, "back\\slash"),
            (r#"\101\102"#, "AB"),
            (r#"\x41"#, "A"),
            (r#"\33[0m"#, "\u{1b}[0m"),
            (r#"\303\251"#, "\u{e9}"),
        ];

        for (encoded, decoded) in cases {
            let text = format!("100  execve(\"/bin/x\", [\"x\", \"{encoded}\"], []) = 0\n");

            let result = executions(&text);

            assert_eq!(result.len(), 1, "case {encoded}");
            assert_eq!(result[0].arguments, vec!["x".to_string(), decoded.to_string()], "case {encoded}");
        }
    }

    // Requirements: input-strace-log
    #[test]
    fn unfinished_and_resumed_lines_are_joined() {
        let text = "\
100  execve(\"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a.c\"], [\"A=b\"] <unfinished ...>
101  getpid()                          = 101
100  <... execve resumed>)             = 0
";

        let result = executions(text);

        assert_eq!(result, vec![execution("/usr/bin/gcc", &["gcc", "-c", "a.c"], "/work", &[("A", "b")])]);
        assert!(skips(text).is_empty());
    }

    // Requirements: input-strace-log
    #[test]
    fn unfinished_call_that_never_resumes_is_skipped() {
        let text = "\
100  execve(\"/usr/bin/gcc\", [\"gcc\"], [] <unfinished ...>
101  +++ exited with 0 +++
";

        let result = events(text);

        assert_eq!(result, vec![Event::Skipped(SkippedLine { line: 1, reason: SkipReason::Unfinished })]);
    }

    // Requirements: input-strace-log
    #[test]
    fn other_system_calls_signals_and_exits_give_nothing() {
        let text = format!(
            "{}{}",
            "\
100  brk(NULL)                         = 0x55d0c8e10000
100  openat(AT_FDCWD, \"/etc/ld.so.cache\", O_RDONLY|O_CLOEXEC) = 3
100  write(1, \"hello\\n\", 6)             = 6
100  --- SIGCHLD {si_signo=SIGCHLD, si_code=CLD_EXITED, si_pid=101, si_uid=0, si_status=0, si_utime=0, si_stime=0} ---
strace: Process 101 attached
101  exit_group(0)                     = ?
101  +++ exited with 0 +++

",
            gcc(100, "[]")
        );

        let result = events(&text);

        assert_eq!(result, vec![Event::Execution(gcc_execution("/work"))]);
    }

    // Requirements: input-strace-log
    #[test]
    fn line_that_is_not_strace_output_is_skipped() {
        let text = format!("{}hello, this is not a log\n", gcc(100, "[]"));

        let result = skips(&text);

        assert_eq!(result, vec![(2, SkipReason::NotStrace)]);
    }

    // Requirements: input-strace-log
    #[test]
    fn pid_prefix_forms_are_read() {
        let body = "execve(\"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a.c\"], []) = 0";
        let cases = [format!("100  {body}\n"), format!("[pid  100] {body}\n"), format!("{body}\n")];

        for text in cases {
            let result = executions(&text);

            assert_eq!(result, vec![gcc_execution("/work")], "case {text}");
        }
    }

    // Requirements: input-strace-log
    #[test]
    fn directory_change_applies_to_later_execs() {
        let cases = [
            ("chdir(\"/opt/src\") = 0", PathBuf::from("/opt/src")),
            ("chdir(\"sub/dir\") = 0", Path::new("/work").join("sub").join("dir")),
            ("chdir(\"..\") = 0", PathBuf::from("/")),
            ("fchdir(3</opt/other>) = 0", PathBuf::from("/opt/other")),
        ];

        for (call, expected) in cases {
            let text = format!("100  {call}\n{}", gcc(100, "[]"));

            let result = executions(&text);

            assert_eq!(result, vec![gcc_execution(&expected)], "case {call}");
        }
    }

    // Requirements: input-strace-log
    #[test]
    fn relative_directory_changes_add_up() {
        let text = format!("100  chdir(\"a\") = 0\n100  chdir(\"b\") = 0\n{}", gcc(100, "[]"));

        let result = executions(&text);

        assert_eq!(result, vec![gcc_execution(Path::new("/work").join("a").join("b"))]);
    }

    // Requirements: input-strace-log
    #[test]
    fn shortened_directory_change_loses_the_directory() {
        let text = format!("100  chdir(\"/very/long/pa\"...) = 0\n{}", gcc(100, "[]"));

        let result = events(&text);

        assert_eq!(
            result,
            vec![Event::Skipped(SkippedLine { line: 2, reason: SkipReason::UnknownDirectory })]
        );
    }

    // Requirements: input-strace-log
    #[test]
    fn calls_waiting_for_a_parent_are_reported_when_the_process_exits() {
        let text = format!("100  getpid() = 100\n{}555  +++ exited with 0 +++\n", gcc(555, "[]"));

        let result = events(&text);

        assert_eq!(
            result,
            vec![Event::Skipped(SkippedLine { line: 2, reason: SkipReason::UnknownDirectory })]
        );
    }

    // Requirements: input-strace-log
    #[test]
    fn failed_directory_change_is_ignored() {
        let text =
            format!("100  chdir(\"/nowhere\") = -1 ENOENT (No such file or directory)\n{}", gcc(100, "[]"));

        let result = executions(&text);

        assert_eq!(result, vec![gcc_execution("/work")]);
    }

    // Requirements: input-strace-log
    #[test]
    fn directory_change_by_descriptor_without_a_path_loses_the_directory() {
        let text = format!("100  fchdir(3) = 0\n{}", gcc(100, "[]"));

        let result = events(&text);

        assert_eq!(
            result,
            vec![Event::Skipped(SkippedLine { line: 2, reason: SkipReason::UnknownDirectory })]
        );
    }

    // Requirements: input-strace-log
    #[test]
    fn child_starts_in_the_directory_of_its_parent_at_the_fork() {
        let spawns = [
            "clone(child_stack=NULL, flags=CLONE_CHILD_CLEARTID|CLONE_CHILD_SETTID|SIGCHLD, child_tidptr=0x7f0) = 101",
            "clone3({flags=CLONE_VM|CLONE_VFORK, exit_signal=SIGCHLD, stack=0x7f0, stack_size=0x9000}, 88) = 101",
            "fork() = 101",
            "vfork() = 101",
        ];

        for spawn in spawns {
            let text = format!(
                "100  chdir(\"/opt/a\") = 0\n100  {spawn}\n100  chdir(\"/opt/b\") = 0\n{}",
                gcc(101, "[]")
            );

            let result = executions(&text);

            assert_eq!(result, vec![gcc_execution("/opt/a")], "case {spawn}");
        }
    }

    // Requirements: input-strace-log
    #[test]
    fn child_directory_follows_a_clone_split_in_two_lines() {
        let text = format!(
            "\
100  chdir(\"/opt/a\") = 0
100  clone(child_stack=NULL, flags=SIGCHLD <unfinished ...>
102  getpid() = 102
100  <... clone resumed>, child_tidptr=0x7f0) = 101
{}",
            gcc(101, "[]")
        );

        let result = executions(&text);

        assert_eq!(result, vec![gcc_execution("/opt/a")]);
    }

    // Requirements: input-strace-log
    #[test]
    fn child_that_logs_before_the_clone_of_its_parent_returns_is_still_placed() {
        let text = format!(
            "\
100  chdir(\"/opt/a\") = 0
100  clone3({{flags=CLONE_VM|CLONE_VFORK}}, 88 <unfinished ...>
{}100  <... clone3 resumed>)             = 101
",
            gcc(101, "[]")
        );

        let result = events(&text);

        assert_eq!(result, vec![Event::Execution(gcc_execution("/opt/a"))]);
    }

    // Requirements: input-strace-log
    #[test]
    fn exec_in_a_process_with_an_unknown_directory_is_skipped() {
        let text = gcc(555, "[]");
        let first = "100  getpid() = 100\n";

        let result = skips(&format!("{first}{text}"));

        assert_eq!(result, vec![(2, SkipReason::UnknownDirectory)]);
    }

    // Requirements: input-strace-log
    #[test]
    fn missing_environment_gives_empty_environment_and_one_hint_event() {
        let compact = "0x7ffd1c0 /* 23 vars */";
        let text = format!("{}{}", gcc(100, compact), gcc(100, compact));

        let result = events(&text);

        let hints = result.iter().filter(|event| **event == Event::NoEnvironment).count();
        assert_eq!(hints, 1);
        assert_eq!(executions(&text), vec![gcc_execution("/work"), gcc_execution("/work")]);
    }

    // Requirements: input-strace-log
    #[test]
    fn logged_environment_gives_no_hint() {
        let text = gcc(100, "[\"CPATH=/opt/inc\"]");

        let result = events(&text);

        assert!(!result.contains(&Event::NoEnvironment));
    }

    // Requirements: input-strace-log
    #[test]
    fn shortened_records_are_skipped() {
        let cases = [
            "100  execve(\"/usr/bin/gcc\", [\"gcc\", \"-I/very/long/pa\"...], [\"A=b\"]) = 0\n",
            "100  execve(\"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a.c\", ...], [\"A=b\"]) = 0\n",
            "100  execve(\"/usr/bin/gcc\"..., [\"gcc\"], [\"A=b\"]) = 0\n",
        ];

        for text in cases {
            let result = events(text);

            assert_eq!(
                result,
                vec![Event::Skipped(SkippedLine { line: 1, reason: SkipReason::Shortened })],
                "case {text}"
            );
        }
    }

    // Requirements: input-strace-log
    #[test]
    fn cut_environment_variable_that_is_not_relevant_is_dropped_silently() {
        let text = gcc(100, "[\"PATH=/usr/bin\", \"LS_COLORS=rs=0:di=01;34\"..., \"HOME=/root\"]");

        let result = events(&text);

        let expected = execution(
            "/usr/bin/gcc",
            &["gcc", "-c", "a.c"],
            "/work",
            &[("PATH", "/usr/bin"), ("HOME", "/root")],
        );
        assert_eq!(result, vec![Event::Execution(expected)]);
    }

    // Requirements: input-strace-log
    #[test]
    fn cut_environment_variable_that_is_relevant_is_dropped_and_reported() {
        let text = gcc(100, "[\"PATH=/usr/bin\", \"CPATH=/very/lo\"...]");

        let result = events(&text);

        let expected = execution("/usr/bin/gcc", &["gcc", "-c", "a.c"], "/work", &[("PATH", "/usr/bin")]);
        assert_eq!(
            result,
            vec![
                Event::EnvironmentCut { line: 1, name: Some("CPATH".to_string()) },
                Event::Execution(expected)
            ]
        );
    }

    // Requirements: input-strace-log
    #[test]
    fn cut_environment_list_is_reported_without_a_name() {
        let text = gcc(100, "[\"PATH=/usr/bin\", ...]");

        let result = events(&text);

        assert!(result.contains(&Event::EnvironmentCut { line: 1, name: None }), "{result:?}");
        assert_eq!(executions(&text).len(), 1);
    }

    // Requirements: input-strace-log
    #[test]
    fn execveat_relative_to_the_working_directory_is_an_exec() {
        let text = "100  execveat(AT_FDCWD, \"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a.c\"], [], 0) = 0\n";

        let result = executions(text);

        assert_eq!(result, vec![gcc_execution("/work")]);
    }

    // Requirements: input-strace-log
    #[test]
    fn malformed_exec_record_is_skipped_with_its_line() {
        let text = "100  execve(\"/usr/bin/gcc\", [\"gcc\", = 0\n";

        let result = skips(text);

        assert!(matches!(result.as_slice(), [(1, SkipReason::Unreadable(_))]), "{result:?}");
    }

    // Requirements: input-log-parsing
    #[test]
    fn crlf_line_ends_and_a_bad_byte_are_read() {
        let text = b"100  execve(\"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a\xff.c\"], [\"A=b\"]) = 0\r\n";

        let result: Vec<Event> = parse(&text[..], &context()).map(|event| event.unwrap()).collect();

        let expected = execution("/usr/bin/gcc", &["gcc", "-c", "a\u{fffd}.c"], "/work", &[("A", "b")]);
        assert_eq!(result, vec![Event::Execution(expected)]);
    }
}
