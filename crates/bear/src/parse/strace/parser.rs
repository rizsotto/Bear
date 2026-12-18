// SPDX-License-Identifier: GPL-3.0-or-later

//! Parses an `strace -f` log into [`Event`]s, as a streaming iterator.
//! [`parse`] chains the layers, each an iterator adapter over the one below
//! it: the tokenizer joins the calls that strace split into an unfinished and
//! a resumed line, [`super::ordering`] puts a child's calls after its parent's
//! `clone`, [`super::directories`] tracks the working directory of each
//! process, and [`super::assembler`] decodes the exec calls.
//!
//! No ambient I/O: the layers read only the supplied reader, through
//! `NumberedLines` and the tokenizer.

use super::assembler::Assembler;
use super::directories::Directories;
use super::ordering::Ordering;
use super::tokenizer::Tokenizer;
use crate::parse::NumberedLines;
use std::io;
use std::path::PathBuf;

/// What the caller controls: the directory the first process of the log starts in.
pub struct Context {
    pub working_dir: PathBuf,
}

/// Parses the `strace` log in `input`. A read failure surfaces as an `Err`
/// item and ends the stream.
pub fn parse<R: io::BufRead>(
    input: R,
    context: &Context,
) -> Assembler<Directories<Ordering<Tokenizer<NumberedLines<R>>>>> {
    let tokens = Ordering::new(Tokenizer::new(NumberedLines::new(input)));
    Assembler::new(Directories::new(tokens, context.working_dir.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::strace::assembler::{Event, SkippedLine};
    use crate::parse::strace::tokenizer::SkipReason;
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

    // Requirements: input-strace-log
    #[test]
    fn a_strace_line_gives_the_first_pid_the_initial_directory() {
        let text = format!("strace: Process 100 attached\n{}", gcc(100, "[]"));

        let result = skips(&text);

        assert_eq!(result, vec![(2, SkipReason::UnknownDirectory)]);
    }

    // Requirements: input-strace-log
    #[test]
    fn an_unfinished_first_line_gives_its_pid_the_initial_directory() {
        let text = "100  execve(\"/usr/bin/gcc\", [\"gcc\", \"-c\", \"a.c\"], [] <unfinished ...>\n\
                    100  <... execve resumed>) = 0\n";

        let result = executions(text);

        assert_eq!(result, vec![gcc_execution("/work")]);
    }

    // Requirements: input-strace-log
    #[test]
    fn content_is_any_line_that_is_not_blank() {
        let cases = [
            ("", false),
            ("\n\n", false),
            ("   \n\t\n", false),
            ("strace: Process 100 attached\n", true),
            ("garbage\n", true),
        ];

        for (text, expected) in cases {
            let mut sut = parse(text.as_bytes(), &context());
            for event in sut.by_ref() {
                event.unwrap();
            }

            assert_eq!(sut.has_content(), expected, "input: {text:?}");
        }
    }
}
