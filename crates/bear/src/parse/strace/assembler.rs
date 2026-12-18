// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns the located calls of an `strace -f` log (see
//! [`super::directories`]) into [`Event`]s. It decodes the record of an exec
//! call (`"program", [argv], [envp]`), checks the result first and the
//! directory second, so a failed exec in an unknown directory is still a
//! silent [`Event::FailedExec`], and applies the environment rules: a cut
//! variable is dropped and reported when it matters, and a log without
//! environments gets one [`Event::NoEnvironment`] before the first exec.
//!
//! It is the last layer, and it remembers whether the log had a first pid, for
//! [`Assembler::has_content`].

use super::cursor::Cursor;
use super::directories::Located;
use super::tokenizer::{Call, SkipReason};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::PathBuf;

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

pub struct Assembler<I> {
    located: I,
    seen_first_pid: bool,
    ready: VecDeque<Event>,
    warned_no_environment: bool,
    finished: bool,
}

impl<I> Assembler<I> {
    pub fn new(located: I) -> Self {
        Self {
            located,
            seen_first_pid: false,
            ready: VecDeque::new(),
            warned_no_environment: false,
            finished: false,
        }
    }

    /// Whether any line read so far was not blank.
    pub fn has_content(&self) -> bool {
        self.seen_first_pid
    }
}

impl<I: Iterator<Item = io::Result<(usize, Located)>>> Iterator for Assembler<I> {
    type Item = io::Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Some(Ok(event));
            }
            if self.finished {
                return None;
            }
            match self.located.next() {
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                None => self.finished = true,
                Some(Ok((line, located))) => self.accept(line, located),
            }
        }
    }
}

impl<I> Assembler<I> {
    fn skip(&mut self, line: usize, reason: SkipReason) {
        self.ready.push_back(Event::Skipped(SkippedLine { line, reason }));
    }

    fn accept(&mut self, line: usize, located: Located) {
        match located {
            Located::FirstPid => self.seen_first_pid = true,
            Located::Exec { call, directory } => self.exec(line, &call, directory),
            Located::Skip(reason) => self.skip(line, reason),
        }
    }

    fn exec(&mut self, line: usize, call: &Call, directory: Option<PathBuf>) {
        match call.result().and_then(|result| result.split_whitespace().next()) {
            Some("0") => {}
            Some(code) if code.starts_with('-') => {
                self.ready.push_back(Event::FailedExec);
                return;
            }
            _ => return self.skip(line, SkipReason::Unreadable("the call has no result".to_string())),
        }

        let record = match read_exec(call.arguments(), call.name() == "execveat") {
            Ok(record) => record,
            Err(ExecError::Shortened) => return self.skip(line, SkipReason::Shortened),
            Err(ExecError::Unreadable(why)) => return self.skip(line, SkipReason::Unreadable(why)),
        };
        let Some(directory) = directory else {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(text: &str, directory: Option<&str>) -> Located {
        let call = Call::new(100, text.to_string(), text.find('(').unwrap());
        Located::Exec { call, directory: directory.map(PathBuf::from) }
    }

    fn gcc(directory: Option<&str>) -> Located {
        exec("execve(\"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a.c\"], [\"A=b\"]) = 0", directory)
    }

    fn assemble(items: Vec<(usize, Located)>) -> Vec<Event> {
        Assembler::new(items.into_iter().map(Ok)).map(|event| event.unwrap()).collect()
    }

    #[test]
    fn an_exec_with_a_directory_gives_an_execution() {
        let items = vec![(1, Located::FirstPid), (2, gcc(Some("/work")))];

        let result = assemble(items);

        let expected = intercept::Execution {
            executable: PathBuf::from("/usr/bin/gcc"),
            arguments: vec!["gcc".to_string(), "-c".to_string(), "a.c".to_string()],
            working_dir: PathBuf::from("/work"),
            environment: HashMap::from([("A".to_string(), "b".to_string())]),
        };
        assert_eq!(result, vec![Event::Execution(expected)]);
    }

    #[test]
    fn an_exec_in_an_unknown_directory_is_skipped() {
        let result = assemble(vec![(2, gcc(None))]);

        assert_eq!(
            result,
            vec![Event::Skipped(SkippedLine { line: 2, reason: SkipReason::UnknownDirectory })]
        );
    }

    #[test]
    fn a_failed_exec_in_an_unknown_directory_stays_silent() {
        let failed = "execve(\"/usr/bin/gcc\", [\"gcc\"], []) = -1 ENOENT (No such file or directory)";

        let result = assemble(vec![(2, exec(failed, None))]);

        assert_eq!(result, vec![Event::FailedExec]);
    }

    #[test]
    fn a_shortened_exec_is_skipped_before_the_directory_is_checked() {
        let cut = "execve(\"/usr/bin/gcc\", [\"gcc\"...], []) = 0";

        let result = assemble(vec![(2, exec(cut, None))]);

        assert_eq!(result, vec![Event::Skipped(SkippedLine { line: 2, reason: SkipReason::Shortened })]);
    }

    #[test]
    fn a_skip_passes_on_with_its_line() {
        let result = assemble(vec![(7, Located::Skip(SkipReason::Unfinished))]);

        assert_eq!(result, vec![Event::Skipped(SkippedLine { line: 7, reason: SkipReason::Unfinished })]);
    }

    #[test]
    fn a_missing_environment_is_reported_once() {
        let bare = "execve(\"/usr/bin/gcc\", [\"gcc\"], 0x7ffd1c0 /* 23 vars */) = 0";
        let items = vec![(1, exec(bare, Some("/work"))), (2, exec(bare, Some("/work")))];

        let result = assemble(items);

        assert_eq!(result.len(), 3);
        assert_eq!(result[0], Event::NoEnvironment);
        assert!(matches!(result[1], Event::Execution(_)));
        assert!(matches!(result[2], Event::Execution(_)));
    }

    #[test]
    fn a_cut_relevant_variable_is_reported() {
        let cut = "execve(\"/usr/bin/gcc\", [\"gcc\"], [\"PATH=/usr\"..., \"A=b\"]) = 0";

        let result = assemble(vec![(3, exec(cut, Some("/work")))]);

        assert_eq!(result[0], Event::EnvironmentCut { line: 3, name: Some("PATH".to_string()) });
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn content_is_seen_from_the_first_pid_on() {
        let cases = [(vec![], false), (vec![(1, Located::FirstPid)], true)];

        for (items, expected) in cases {
            let mut sut = Assembler::new(items.into_iter().map(Ok));
            for event in sut.by_ref() {
                event.unwrap();
            }

            assert_eq!(sut.has_content(), expected);
        }
    }

    #[test]
    fn a_read_error_is_the_last_item() {
        let items =
            vec![Ok((1, Located::FirstPid)), Err(io::Error::other("broken")), Ok((2, gcc(Some("/work"))))];

        let result: Vec<_> = Assembler::new(items.into_iter()).collect();

        assert_eq!(result.len(), 1);
        assert!(result[0].is_err());
    }
}
