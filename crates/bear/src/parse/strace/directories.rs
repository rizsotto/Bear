// SPDX-License-Identifier: GPL-3.0-or-later

//! Tracks the working directory of each process of an `strace -f` log. A
//! child starts where its parent was at the `clone`, `fork` or `vfork`, and
//! `chdir` and `fchdir` move it. A directory the log does not name (a
//! shortened path, a descriptor without `-y`, a relative path from an unknown
//! directory) is unknown for that process until an absolute `chdir`.
//!
//! The layer attaches the directory to each exec call and drops every other
//! call. It does not judge the exec: a failed exec in an unknown directory
//! passes on with `None`, and [`super::assembler`] decides. The log is Linux
//! output, but Bear reads it on every host: a path that starts with `/` is
//! absolute here whatever the host says, and a relative one is joined to the
//! tracked directory.

use super::cursor::Cursor;
use super::tokenizer::{Call, Pid, SkipReason, Token, is_exec};
use crate::path::lexical_normalize;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub enum Located {
    /// The first line that is not blank was read.
    FirstPid,
    /// An exec call and the directory of its process, when known.
    Exec { call: Call, directory: Option<PathBuf> },
    /// A line, or part of one, that gives nothing.
    Skip(SkipReason),
}

pub struct Directories<I> {
    tokens: I,
    initial_dir: PathBuf,
    /// `None` for a process whose directory is not known.
    directories: HashMap<Pid, Option<PathBuf>>,
}

impl<I> Directories<I> {
    pub fn new(tokens: I, initial_dir: PathBuf) -> Self {
        Self { tokens, initial_dir, directories: HashMap::new() }
    }
}

impl<I: Iterator<Item = io::Result<(usize, Token)>>> Iterator for Directories<I> {
    type Item = io::Result<(usize, Located)>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (line, token) = match self.tokens.next()? {
                Ok(item) => item,
                Err(error) => return Some(Err(error)),
            };
            match token {
                Token::FirstPid(pid) => {
                    self.directories.insert(pid, Some(self.initial_dir.clone()));
                    return Some(Ok((line, Located::FirstPid)));
                }
                Token::Call(call) => {
                    if let Some(located) = self.call(call) {
                        return Some(Ok((line, located)));
                    }
                }
                Token::Exit { pid } => {
                    self.directories.remove(&pid);
                }
                Token::Skip(reason) => return Some(Ok((line, Located::Skip(reason)))),
            }
        }
    }
}

impl<I> Directories<I> {
    /// Follows one whole call. Only an exec call is passed on.
    fn call(&mut self, call: Call) -> Option<Located> {
        let pid = call.pid;
        if is_exec(call.name()) {
            let directory = self.directories.get(&pid).cloned().flatten();
            return Some(Located::Exec { call, directory });
        }
        match call.name() {
            "chdir" => {
                if call.succeeded()
                    && let Some(Ok((path, cut))) = Cursor::new(call.arguments()).string()
                {
                    // A shortened path names no directory: the process is lost.
                    self.change_directory(pid, (!cut).then_some(path));
                }
            }
            "fchdir" => {
                if call.succeeded() {
                    self.change_directory(pid, descriptor_path(call.arguments()));
                }
            }
            _ => {
                if let Some(child) = call.child_pid() {
                    let directory = self.directories.get(&pid).cloned().flatten();
                    self.directories.insert(child, directory);
                }
            }
        }
        None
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
}

/// The path behind a descriptor that `-y` decoded: `3</opt/dir>`.
fn descriptor_path(arguments: &str) -> Option<String> {
    let start = arguments.find('<')?;
    let end = arguments.rfind('>')?;
    (start < end).then(|| arguments[start + 1..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(pid: Pid, text: &str) -> Call {
        Call::new(pid, text.to_string(), text.find('(').unwrap())
    }

    fn token(pid: Pid, text: &str) -> Token {
        Token::Call(call(pid, text))
    }

    fn exec(pid: Pid) -> Token {
        token(pid, "execve(\"/usr/bin/gcc\", [\"gcc\"], []) = 0")
    }

    fn exec_at(pid: Pid, directory: Option<&str>) -> Located {
        let Token::Call(call) = exec(pid) else { unreachable!() };
        Located::Exec { call, directory: directory.map(PathBuf::from) }
    }

    fn locate(tokens: Vec<(usize, Token)>) -> Vec<(usize, Located)> {
        Directories::new(tokens.into_iter().map(Ok), PathBuf::from("/work"))
            .map(|item| item.unwrap())
            .collect()
    }

    #[test]
    fn the_first_process_starts_in_the_initial_directory() {
        let tokens = vec![(1, Token::FirstPid(100)), (2, exec(100))];

        let result = locate(tokens);

        assert_eq!(result, vec![(1, Located::FirstPid), (2, exec_at(100, Some("/work")))]);
    }

    #[test]
    fn only_exec_calls_and_skips_are_passed_on() {
        let tokens = vec![
            (1, Token::FirstPid(100)),
            (2, token(100, "getpid() = 100")),
            (3, token(100, "chdir(\"/opt\") = 0")),
            (4, Token::Exit { pid: 100 }),
            (5, Token::Skip(SkipReason::Unfinished)),
        ];

        let result = locate(tokens);

        assert_eq!(result, vec![(1, Located::FirstPid), (5, Located::Skip(SkipReason::Unfinished))]);
    }

    #[test]
    fn directory_changes_move_the_process() {
        let cases = [
            ("chdir(\"/opt/a\") = 0", Some("/opt/a")),
            ("chdir(\"src/../lib\") = 0", Some("/work/lib")),
            ("chdir(\"/nowhere\") = -1 ENOENT (No such file or directory)", Some("/work")),
            ("chdir(\"/opt/very\"...) = 0", None),
            ("fchdir(3</opt/dir>) = 0", Some("/opt/dir")),
            ("fchdir(3) = 0", None),
        ];

        for (text, expected) in cases {
            let tokens = vec![(1, Token::FirstPid(100)), (2, token(100, text)), (3, exec(100))];

            let result = locate(tokens);

            assert_eq!(result[1], (3, exec_at(100, expected)), "case {text}");
        }
    }

    #[test]
    fn a_relative_change_from_an_unknown_directory_stays_unknown() {
        let tokens = vec![
            (1, Token::FirstPid(100)),
            (2, token(100, "fchdir(3) = 0")),
            (3, token(100, "chdir(\"src\") = 0")),
            (4, exec(100)),
        ];

        let result = locate(tokens);

        assert_eq!(result[1], (4, exec_at(100, None)));
    }

    #[test]
    fn a_child_starts_where_its_parent_was_at_the_clone() {
        let tokens = vec![
            (1, Token::FirstPid(100)),
            (2, token(100, "chdir(\"/opt\") = 0")),
            (3, token(100, "clone(child_stack=NULL, flags=SIGCHLD) = 200")),
            (4, token(100, "chdir(\"/usr\") = 0")),
            (5, exec(200)),
            (6, exec(100)),
        ];

        let result = locate(tokens);

        assert_eq!(result[1], (5, exec_at(200, Some("/opt"))));
        assert_eq!(result[2], (6, exec_at(100, Some("/usr"))));
    }

    #[test]
    fn an_exit_forgets_the_process() {
        let tokens = vec![(1, Token::FirstPid(100)), (2, Token::Exit { pid: 100 }), (3, exec(100))];

        let result = locate(tokens);

        assert_eq!(result[1], (3, exec_at(100, None)));
    }

    #[test]
    fn a_read_error_is_passed_on() {
        let items = vec![Ok((1, Token::FirstPid(100))), Err(io::Error::other("broken"))];

        let result: Vec<_> = Directories::new(items.into_iter(), PathBuf::from("/work")).collect();

        assert!(result[0].is_ok());
        assert!(result[1].is_err());
    }
}
