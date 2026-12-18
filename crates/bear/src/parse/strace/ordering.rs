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
//! The held calls of all processes together are capped. Over the cap, the
//! process with the most held calls is marked lost: its held calls are
//! reported at once and freed, and its later calls are reported the same way.
//! A lost process is never released, not even by a `clone` that names it:
//! replaying calls with some of them dropped gives a wrong directory. It
//! leaves the lost set on its exit.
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

/// The most calls held for all processes while their parents' `clone` has not
/// returned. A child normally logs a few lines before that, so the limit only
/// stops the logs of processes that never get a parent from growing the buffer.
const MAX_WAITING_CALLS: usize = 4096;

pub struct Ordering<I> {
    tokens: I,
    known: HashSet<Pid>,
    /// Calls of a process not seen as a child yet, with their lines.
    waiting: HashMap<Pid, Vec<(usize, Call)>>,
    /// The number of calls in `waiting`, over all processes.
    held: usize,
    max_held: usize,
    /// Processes that overflowed the cap: their calls are reported, never held.
    lost: HashSet<Pid>,
    ready: VecDeque<(usize, Token)>,
    finished: bool,
}

impl<I> Ordering<I> {
    pub fn new(tokens: I) -> Self {
        Self::with_limit(tokens, MAX_WAITING_CALLS)
    }

    fn with_limit(tokens: I, max_held: usize) -> Self {
        Self {
            tokens,
            known: HashSet::new(),
            waiting: HashMap::new(),
            held: 0,
            max_held,
            lost: HashSet::new(),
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
                self.lost.remove(&pid);
                if let Some(calls) = self.waiting.remove(&pid) {
                    self.held -= calls.len();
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
        if tracked && self.lost.contains(&call.pid) {
            self.report_stranded(vec![(line, call)]);
            return;
        }
        if tracked && !self.known.contains(&call.pid) {
            self.waiting.entry(call.pid).or_default().push((line, call));
            self.held += 1;
            if self.held > self.max_held {
                self.lose_the_largest();
            }
            return;
        }
        self.pass(line, call);
    }

    /// Marks the process with the most held calls as lost and reports its calls.
    fn lose_the_largest(&mut self) {
        let Some((&pid, _)) =
            self.waiting.iter().max_by_key(|(pid, calls)| (calls.len(), std::cmp::Reverse(**pid)))
        else {
            return;
        };
        let mut calls = self.waiting.remove(&pid).unwrap_or_default();
        self.held -= calls.len();
        self.lost.insert(pid);
        calls.sort_by_key(|(line, _)| *line);
        self.report_stranded(calls);
    }

    /// Sends a call of a known process on, then releases the calls of the child it names.
    fn pass(&mut self, line: usize, call: Call) {
        let child = call.child_pid();
        self.ready.push_back((line, Token::Call(call)));
        if let Some(child) = child {
            if self.lost.contains(&child) {
                return;
            }
            self.known.insert(child);
            let released = self.waiting.remove(&child).unwrap_or_default();
            self.held -= released.len();
            for (line, held) in released {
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

    fn order_with_limit(tokens: Vec<(usize, Token)>, limit: usize) -> Vec<(usize, Token)> {
        Ordering::with_limit(tokens.into_iter().map(Ok), limit).map(|item| item.unwrap()).collect()
    }

    #[test]
    fn many_processes_holding_a_few_calls_stay_under_the_cap() {
        let mut tokens = vec![(0, Token::FirstPid(1))];
        tokens.extend((0..100).map(|i| (i * 2 + 1, exec(1000 + i as Pid))));
        tokens.extend((0..100).map(|i| (i * 2 + 2, exec(1000 + i as Pid))));
        tokens.push((300, clone(1, 1000)));

        let result = order_with_limit(tokens, 200);

        assert_eq!(result.len(), 4 + 198);
        assert_eq!(result[1], (300, clone(1, 1000)));
        assert!(result[..4].iter().all(|(_, token)| *token != unknown_directory()));
        assert!(result[4..].iter().all(|(_, token)| *token == unknown_directory()));
    }

    #[test]
    fn a_flooding_process_is_lost_and_others_are_still_released() {
        let mut tokens = vec![(0, Token::FirstPid(100)), (1, exec(300))];
        tokens.extend((2..=5).map(|line| (line, exec(200))));
        tokens.push((6, clone(100, 300)));

        let result = order_with_limit(tokens, 4);

        let expected = vec![
            (0, Token::FirstPid(100)),
            (2, unknown_directory()),
            (3, unknown_directory()),
            (4, unknown_directory()),
            (5, unknown_directory()),
            (6, clone(100, 300)),
            (1, exec(300)),
        ];
        assert_eq!(result, expected);
    }

    #[test]
    fn a_lost_process_is_not_released_by_a_clone() {
        let mut tokens = vec![(0, Token::FirstPid(100))];
        tokens.extend((1..=3).map(|line| (line, exec(200))));
        tokens.push((4, clone(100, 200)));
        tokens.push((5, exec(200)));

        let result = order_with_limit(tokens, 2);

        let expected = vec![
            (0, Token::FirstPid(100)),
            (1, unknown_directory()),
            (2, unknown_directory()),
            (3, unknown_directory()),
            (4, clone(100, 200)),
            (5, unknown_directory()),
        ];
        assert_eq!(result, expected);
    }

    #[test]
    fn a_lost_process_is_forgotten_on_its_exit() {
        let mut tokens = vec![(0, Token::FirstPid(100))];
        tokens.extend((1..=3).map(|line| (line, exec(200))));
        tokens.push((4, Token::Exit { pid: 200 }));
        tokens.push((5, clone(100, 200)));
        tokens.push((6, exec(200)));

        let result = order_with_limit(tokens, 2);

        let expected = vec![
            (0, Token::FirstPid(100)),
            (1, unknown_directory()),
            (2, unknown_directory()),
            (3, unknown_directory()),
            (4, Token::Exit { pid: 200 }),
            (5, clone(100, 200)),
            (6, exec(200)),
        ];
        assert_eq!(result, expected);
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
