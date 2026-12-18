// SPDX-License-Identifier: GPL-3.0-or-later

//! Puts the calls of an `strace -f` log in the order a reader needs: a
//! child's calls come after the `clone` of its parent that names it. With
//! `-f` a child can log before its parent's `clone` returns, so the calls
//! that matter to the directory and exec tracking (`execve`, `execveat`,
//! `chdir`, `fchdir` and the clone family) of a process not yet seen as a
//! child are held. The first pid of the log and the results of `clone`,
//! `clone3`, `fork` and `vfork` make a pid known. A held call is released
//! right after the `clone` that names its pid.
//!
//! A process that exits with held calls, or a log that ends with them, never
//! got a parent: a held exec that succeeded is reported as an
//! [`SkipReason::UnknownDirectory`] skip. On an exit the skips come before the
//! [`Token::Exit`]; at the end of input they come after everything else, sorted
//! by line.
//!
//! The layer is an iterator adapter over the tokenizer and yields the same
//! item type.

use super::tokenizer::{Call, Pid, SkipReason, Token, is_exec};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;

/// The most calls held for one process while its parent's `clone` has not
/// returned. A child normally logs a few lines before that, so the limit only
/// stops a log of a process that never gets a parent from growing the buffer.
const MAX_WAITING_CALLS: usize = 4096;

pub struct Ordering<I> {
    tokens: I,
    known: HashSet<Pid>,
    /// Calls of a process not seen as a child yet, with their lines.
    waiting: HashMap<Pid, Vec<(usize, Call)>>,
    ready: VecDeque<(usize, Token)>,
    finished: bool,
}

impl<I> Ordering<I> {
    pub fn new(tokens: I) -> Self {
        Self {
            tokens,
            known: HashSet::new(),
            waiting: HashMap::new(),
            ready: VecDeque::new(),
            finished: false,
        }
    }
}

impl<I: Iterator<Item = io::Result<(usize, Token)>>> Iterator for Ordering<I> {
    type Item = io::Result<(usize, Token)>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                return Some(Ok(item));
            }
            if self.finished {
                return None;
            }
            match self.tokens.next() {
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(error));
                }
                None => {
                    self.finished = true;
                    self.end_of_input();
                }
                Some(Ok((line, token))) => self.accept(line, token),
            }
        }
    }
}

impl<I> Ordering<I> {
    fn end_of_input(&mut self) {
        let mut stranded: Vec<_> = self.waiting.drain().flat_map(|(_, calls)| calls).collect();
        stranded.sort_by_key(|(line, _)| *line);
        self.report_stranded(stranded);
    }

    /// Calls of a process whose directory never became known: a successful exec is skipped.
    fn report_stranded(&mut self, calls: Vec<(usize, Call)>) {
        for (line, call) in calls {
            if is_exec(call.name()) && call.succeeded() {
                self.ready.push_back((line, Token::Skip(SkipReason::UnknownDirectory)));
            }
        }
    }

    fn accept(&mut self, line: usize, token: Token) {
        match token {
            Token::FirstPid(pid) => {
                self.known.insert(pid);
                self.ready.push_back((line, Token::FirstPid(pid)));
            }
            Token::Call(call) => self.call(line, call),
            Token::Exit { pid } => {
                self.known.remove(&pid);
                if let Some(calls) = self.waiting.remove(&pid) {
                    self.report_stranded(calls);
                }
                self.ready.push_back((line, Token::Exit { pid }));
            }
            Token::Skip(reason) => self.ready.push_back((line, Token::Skip(reason))),
        }
    }

    /// Handles one whole call. `line` is where the call began.
    fn call(&mut self, line: usize, call: Call) {
        let tracked = matches!(
            call.name(),
            "execve" | "execveat" | "chdir" | "fchdir" | "clone" | "clone3" | "fork" | "vfork"
        );
        if tracked && !self.known.contains(&call.pid) {
            let calls = self.waiting.entry(call.pid).or_default();
            if calls.len() < MAX_WAITING_CALLS {
                calls.push((line, call));
            } else {
                self.report_stranded(vec![(line, call)]);
            }
            return;
        }
        self.pass(line, call);
    }

    /// Sends a call of a known process on, then releases the calls of the child it names.
    fn pass(&mut self, line: usize, call: Call) {
        let child = call.child_pid();
        self.ready.push_back((line, Token::Call(call)));
        if let Some(child) = child {
            self.known.insert(child);
            for (line, held) in self.waiting.remove(&child).unwrap_or_default() {
                self.pass(line, held);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(pid: Pid, text: &str) -> Token {
        let name_end = text.find('(').unwrap();
        Token::Call(Call::new(pid, text.to_string(), name_end))
    }

    fn exec(pid: Pid) -> Token {
        call(pid, "execve(\"/usr/bin/gcc\", [\"gcc\"], []) = 0")
    }

    fn failed_exec(pid: Pid) -> Token {
        call(pid, "execve(\"/usr/bin/gcc\", [\"gcc\"], []) = -1 ENOENT (No such file or directory)")
    }

    fn chdir(pid: Pid) -> Token {
        call(pid, "chdir(\"/opt\") = 0")
    }

    fn clone(pid: Pid, child: Pid) -> Token {
        call(pid, &format!("clone(child_stack=NULL, flags=SIGCHLD) = {child}"))
    }

    fn order(tokens: Vec<(usize, Token)>) -> Vec<(usize, Token)> {
        Ordering::new(tokens.into_iter().map(Ok)).map(|item| item.unwrap()).collect()
    }

    fn unknown_directory() -> Token {
        Token::Skip(SkipReason::UnknownDirectory)
    }

    #[test]
    fn calls_of_a_known_process_pass_in_order() {
        let tokens =
            vec![(1, Token::FirstPid(100)), (1, chdir(100)), (2, exec(100)), (3, Token::Exit { pid: 100 })];

        let result = order(tokens);

        let expected =
            vec![(1, Token::FirstPid(100)), (1, chdir(100)), (2, exec(100)), (3, Token::Exit { pid: 100 })];
        assert_eq!(result, expected);
    }

    #[test]
    fn calls_of_a_child_wait_for_the_clone_of_its_parent() {
        let tokens = vec![(1, Token::FirstPid(100)), (2, chdir(200)), (3, exec(200)), (4, clone(100, 200))];

        let result = order(tokens);

        let expected = vec![(1, Token::FirstPid(100)), (4, clone(100, 200)), (2, chdir(200)), (3, exec(200))];
        assert_eq!(result, expected);
    }

    #[test]
    fn a_released_clone_releases_its_own_child() {
        let tokens =
            vec![(1, Token::FirstPid(100)), (2, exec(300)), (3, clone(200, 300)), (4, clone(100, 200))];

        let result = order(tokens);

        let expected =
            vec![(1, Token::FirstPid(100)), (4, clone(100, 200)), (3, clone(200, 300)), (2, exec(300))];
        assert_eq!(result, expected);
    }

    #[test]
    fn calls_that_are_not_tracked_are_not_held() {
        let tokens = vec![(1, Token::FirstPid(100)), (2, call(200, "getpid() = 200"))];

        let result = order(tokens);

        assert_eq!(result, vec![(1, Token::FirstPid(100)), (2, call(200, "getpid() = 200"))]);
    }

    #[test]
    fn held_execs_are_reported_before_the_exit() {
        let tokens = vec![
            (1, Token::FirstPid(100)),
            (2, exec(200)),
            (3, chdir(200)),
            (4, failed_exec(200)),
            (5, Token::Exit { pid: 200 }),
        ];

        let result = order(tokens);

        let expected =
            vec![(1, Token::FirstPid(100)), (2, unknown_directory()), (5, Token::Exit { pid: 200 })];
        assert_eq!(result, expected);
    }

    #[test]
    fn a_process_is_unknown_again_after_its_exit() {
        let tokens = vec![(1, Token::FirstPid(100)), (2, Token::Exit { pid: 100 }), (3, exec(100))];

        let result = order(tokens);

        let expected =
            vec![(1, Token::FirstPid(100)), (2, Token::Exit { pid: 100 }), (3, unknown_directory())];
        assert_eq!(result, expected);
    }

    #[test]
    fn held_execs_at_the_end_come_last_sorted_by_line() {
        let tokens = vec![
            (1, Token::FirstPid(100)),
            (2, exec(300)),
            (3, exec(200)),
            (4, Token::Skip(SkipReason::Unfinished)),
            (5, exec(300)),
        ];

        let result = order(tokens);

        let expected = vec![
            (1, Token::FirstPid(100)),
            (4, Token::Skip(SkipReason::Unfinished)),
            (2, unknown_directory()),
            (3, unknown_directory()),
            (5, unknown_directory()),
        ];
        assert_eq!(result, expected);
    }

    #[test]
    fn a_call_over_the_cap_of_a_process_is_reported_at_once() {
        let mut tokens = vec![(0, Token::FirstPid(100))];
        tokens.extend((1..=MAX_WAITING_CALLS + 1).map(|line| (line, exec(200))));

        let result = order(tokens);

        assert_eq!(result.len(), MAX_WAITING_CALLS + 2);
        assert_eq!(result[1], (MAX_WAITING_CALLS + 1, unknown_directory()));
        let lines: Vec<usize> = result[2..].iter().map(|(line, _)| *line).collect();
        assert_eq!(lines, (1..=MAX_WAITING_CALLS).collect::<Vec<_>>());
    }

    #[test]
    fn a_read_error_is_the_last_item() {
        let items = vec![
            Ok((1, Token::FirstPid(100))),
            Ok((2, exec(200))),
            Err(io::Error::other("broken")),
            Ok((3, exec(200))),
        ];

        let result: Vec<_> = Ordering::new(items.into_iter()).collect();

        assert_eq!(result.len(), 2);
        assert!(result[0].is_ok());
        assert!(result[1].is_err());
    }
}
