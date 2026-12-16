// SPDX-License-Identifier: GPL-3.0-or-later

//! Integration tests for `bear parse strace`: an `strace -f` log in,
//! compilation database out.
//!
//! See `specs/requirements/input-strace-log.md` for the contract. The
//! parsing rules have unit tests in `crates/bear/src/parse_strace/parser.rs`;
//! these tests cover the mode's observable behavior. Logs hold Linux paths
//! for the programs. Paths that name where the build ran are relative to the
//! initial directory, so the tests hold on every host.

use crate::fixtures::infrastructure::CompilationEntryMatcher;
use crate::fixtures::*;
use anyhow::Result;

const GCC_ARGUMENTS: &str = r#"["gcc", "-c", "a.c"]"#;

/// A successful `execve` of `gcc -c a.c`.
fn gcc_exec(pid: u32, environment: &str) -> String {
    format!("{pid}  execve(\"/usr/bin/gcc\", {GCC_ARGUMENTS}, {environment}) = 0\n")
}

fn entry_directories(db: &CompilationDatabase) -> Vec<String> {
    db.entries().iter().filter_map(|entry| entry["directory"].as_str().map(str::to_string)).collect()
}

fn entry_arguments(db: &CompilationDatabase) -> Vec<String> {
    db.entries()[0]["arguments"]
        .as_array()
        .map(|words| words.iter().filter_map(|word| word.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

// Requirements: input-strace-log, input-log-parsing
#[test]
fn parse_strace_stdin_default_writes_default_database() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_stdin_default")?;
    env.create_source_files(&[("a.c", "")])?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();
    let log = format!(
        "100  brk(NULL) = 0x55d0\n{}100  --- SIGCHLD {{si_signo=SIGCHLD}} ---\n100  +++ exited with 0 +++\n",
        gcc_exec(100, "[\"PATH=/usr/bin\"]")
    );

    let result = env.run_bear_with_stdin(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    assert!(!result.stderr().contains("skipped"), "other lines give no warning: {}", result.stderr());
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("a.c".to_string()).directory(temp_dir))?;
    Ok(())
}

// Requirements: input-strace-log, input-log-parsing
#[test]
fn parse_strace_file_input_and_output() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_file_io")?;
    env.create_source_files(&[("a.c", ""), ("build.log", &gcc_exec(100, "[]"))])?;

    let result = env.run_bear(&["parse", "strace", "-i", "build.log", "-o", "db.json"])?;

    result.assert_success()?;
    assert!(!env.file_exists("compile_commands.json"));
    env.load_compilation_database("db.json")?.assert_count(1)?;
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_failed_exec_gives_nothing_and_no_warning() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_failed_exec")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = format!(
        "100  execve(\"/usr/local/bin/gcc\", {GCC_ARGUMENTS}, []) = -1 ENOENT (No such file or directory)\n{}",
        gcc_exec(100, "[]")
    );

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    assert!(result.stderr().trim().is_empty(), "no warning for a failed exec: {}", result.stderr());
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_joins_unfinished_and_resumed_lines() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_unfinished")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = format!(
        "100  execve(\"/usr/bin/gcc\", {GCC_ARGUMENTS}, [] <unfinished ...>\n101  getpid() = 101\n100  <... execve resumed>) = 0\n"
    );

    let result = env.run_bear_with_stdin(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_unfinished_call_that_never_resumes_is_skipped_with_a_warning() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_never_resumed")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = format!(
        "100  execve(\"/usr/bin/gcc\", {GCC_ARGUMENTS}, [] <unfinished ...>\n100  +++ exited with 0 +++\n{}",
        gcc_exec(200, "[]")
    );

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace"], log.as_bytes())?;

    assert!(result.stderr().contains("line 1"), "{}", result.stderr());
    assert!(result.stderr().contains("skipped"), "{}", result.stderr());
    Ok(())
}

// Requirements: input-strace-log, input-log-parsing
#[test]
fn parse_strace_line_that_is_not_strace_output_is_skipped_with_a_warning() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_not_strace")?;
    env.create_source_files(&[("build.log", &format!("{}gcc -c b.c\n", gcc_exec(100, "[]"))), ("a.c", "")])?;

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace", "-i", "build.log"], b"")?;

    result.assert_success()?;
    let stderr = result.stderr();
    assert!(stderr.contains("bear: warning:"), "{stderr}");
    assert!(stderr.contains("build.log"), "the warning names the input: {stderr}");
    assert!(stderr.contains("line 2"), "the warning names the line: {stderr}");
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_directory_change_sets_the_entry_directory() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_chdir")?;
    env.create_source_files(&[("sub/a.c", "")])?;
    let expected = env.test_dir().join("sub").to_str().unwrap().to_string();
    let log = format!("100  chdir(\"sub\") = 0\n{}", gcc_exec(100, "[]"));

    let result = env.run_bear_with_stdin(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    // The tempdir may be reached through a symlink (/var -> /private/var on macOS).
    let shown: Vec<String> =
        entry_directories(&db).iter().map(|d| d.trim_start_matches("/private").to_string()).collect();
    assert_eq!(shown, vec![expected.trim_start_matches("/private").to_string()]);
    Ok(())
}

// Requirements: input-strace-log, input-log-parsing
#[test]
fn parse_strace_first_process_starts_in_the_directory_option() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_directory_option")?;
    env.create_source_files(&[("other/a.c", "")])?;
    let other = env.test_dir().join("other");
    let other = other.to_str().unwrap();

    let result =
        env.run_bear_with_stdin(&["parse", "strace", "-C", other], gcc_exec(100, "[]").as_bytes())?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(entry_directories(&db), vec![other.to_string()]);
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_child_starts_in_the_directory_of_its_parent() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_child_directory")?;
    env.create_source_files(&[("sub/a.c", "")])?;
    let expected = env.test_dir().join("sub").to_str().unwrap().to_string();
    let log = format!(
        "100  chdir(\"sub\") = 0\n100  clone(child_stack=NULL, flags=SIGCHLD) = 101\n100  chdir(\"..\") = 0\n{}",
        gcc_exec(101, "[]")
    );

    let result = env.run_bear_with_stdin(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    // The tempdir may be reached through a symlink (/var -> /private/var on macOS).
    let shown: Vec<String> =
        entry_directories(&db).iter().map(|d| d.trim_start_matches("/private").to_string()).collect();
    assert_eq!(shown, vec![expected.trim_start_matches("/private").to_string()]);
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_exec_with_unknown_directory_is_skipped_with_a_warning() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_unknown_directory")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = format!("100  getpid() = 100\n{}", gcc_exec(555, "[]"));

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace"], log.as_bytes())?;

    assert!(result.stderr().contains("line 2"), "{}", result.stderr());
    assert!(result.stderr().contains("skipped"), "{}", result.stderr());
    Ok(())
}

// Requirements: input-strace-log, output-env-derived-flags
#[test]
fn parse_strace_environment_of_the_log_gives_env_derived_flags() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_env_flags")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = gcc_exec(100, "[\"CPATH=/opt/inc\"]");

    let result = env.run_bear_with_stdin(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    let arguments = entry_arguments(&db);
    assert!(arguments.windows(2).any(|pair| pair == ["-I", "/opt/inc"]), "{arguments:?}");
    Ok(())
}

// Requirements: input-strace-log, output-env-derived-flags
#[test]
fn parse_strace_without_environment_in_the_log_gives_one_hint_and_no_flags() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_no_environment")?;
    env.create_source_files(&[("a.c", "")])?;
    let compact = "0x7ffd1c0 /* 23 vars */";
    let log = format!("{}{}", gcc_exec(100, compact), gcc_exec(100, compact));

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    let stderr = result.stderr();
    assert_eq!(stderr.matches("strace -f -v").count(), 1, "one hint with the recipe: {stderr}");
    let db = env.load_compilation_database("compile_commands.json")?;
    assert!(!entry_arguments(&db).contains(&"-I".to_string()));
    Ok(())
}

// Requirements: input-strace-log, output-env-derived-flags
#[test]
fn parse_strace_own_environment_never_adds_flags() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_own_environment")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = gcc_exec(100, "[\"PATH=/usr/bin\"]");

    let result =
        env.run_bear_with_stdin_and_env(&["parse", "strace"], log.as_bytes(), &[("CPATH", "/opt/own")])?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    assert!(!entry_arguments(&db).iter().any(|word| word.contains("/opt/own")), "{:?}", entry_arguments(&db));
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_shortened_execs_are_skipped_and_counted_once() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_shortened")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = format!(
        "100  execve(\"/usr/bin/gcc\", [\"gcc\", \"-I/very/lo\"...], []) = 0\n{}100  execve(\"/usr/bin/gcc\", [\"gcc\", ...], []) = 0\n",
        gcc_exec(100, "[]")
    );

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    let stderr = result.stderr();
    assert!(stderr.contains("line 1"), "{stderr}");
    assert!(stderr.contains("line 3"), "{stderr}");
    let closing: Vec<_> = stderr.lines().filter(|line| line.contains("-s 65535")).collect();
    assert_eq!(closing.len(), 1, "one closing warning with the recipe: {stderr}");
    assert!(closing[0].contains('2'), "the closing warning counts the execs: {}", closing[0]);
    assert!(stderr.rfind("-s 65535") > stderr.rfind("line 3"), "the closing warning comes last: {stderr}");
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;
    Ok(())
}

// Requirements: input-strace-log
#[test]
fn parse_strace_log_without_shortened_execs_has_no_closing_warning() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_no_shortened")?;
    env.create_source_files(&[("a.c", "")])?;

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace"], gcc_exec(100, "[]").as_bytes())?;

    result.assert_success()?;
    assert!(!result.stderr().contains("shortened"), "{}", result.stderr());
    Ok(())
}

// Requirements: input-strace-log, input-log-parsing, cli-exit-codes
#[test]
fn parse_strace_run_fails_when_every_exec_record_is_skipped_or_none_exists() -> Result<()> {
    let shortened = "100  execve(\"/usr/bin/gcc\", [\"gcc\", ...], []) = 0\n";
    let no_exec = "100  brk(NULL) = 0x55d0\n100  +++ exited with 0 +++\n";
    let garbage = "this is not a log\n";
    let cases = [("shortened", shortened), ("no_exec", no_exec), ("garbage", garbage)];

    for (name, log) in cases {
        let env = TestEnvironment::new(&format!("parse_strace_all_skipped_{name}"))?;

        let result = env.run_bear_with_stdin(&["parse", "strace"], log.as_bytes())?;

        result.assert_failure()?;
    }
    Ok(())
}

// Requirements: input-strace-log, input-log-parsing, cli-exit-codes
#[test]
fn parse_strace_run_succeeds_when_an_exec_record_was_read_even_if_nothing_is_written() -> Result<()> {
    let cases = [
        (
            "failed_exec_only",
            "100  execve(\"/nope\", [\"nope\"], []) = -1 ENOENT (No such file or directory)\n",
        ),
        ("not_a_compiler", "100  execve(\"/bin/ls\", [\"ls\"], []) = 0\n"),
        ("empty", ""),
    ];

    for (name, log) in cases {
        let env = TestEnvironment::new(&format!("parse_strace_success_{name}"))?;

        let result = env.run_bear_with_stdin(&["parse", "strace"], log.as_bytes())?;

        result.assert_success()?;
    }
    Ok(())
}

/// The missing-source filter is off: the recorded build tree does not exist here.
const KEEP_MISSING_SOURCES_CONFIG: &str = "schema: 5\n\nfilter:\n  missing_sources: keep\n";

/// A real recording of `make` running `gcc -c a.c -o a.o` in `/tmp/st`, taken with
/// `strace -f -v -s 65535 -y -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork`
/// from a clean environment. It holds the unfinished and resumed lines, the
/// child that logs before its parent's `clone3` returns, `cc1` and `as`.
#[cfg(unix)]
const MAKE_GCC_STRACE: &str = include_str!("../fixtures/data/make-gcc.strace");

// Requirements: input-strace-log
//
// The log holds Linux absolute paths, which a Windows host does not take as
// absolute, so the check of the resulting directory runs on Unix hosts.
#[test]
#[cfg(unix)]
fn parse_strace_reads_a_real_recording() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_real_recording")?;
    let config = env.create_config(KEEP_MISSING_SOURCES_CONFIG)?;

    let result = env.run_bear_with_stdin(
        &["-c", config.to_str().unwrap(), "parse", "strace"],
        MAKE_GCC_STRACE.as_bytes(),
    )?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(
        &CompilationEntryMatcher::new().file("a.c".to_string()).directory("/tmp/st".to_string()),
    )?;
    Ok(())
}

// Requirements: input-log-parsing, input-strace-log
#[test]
fn parse_strace_accepts_the_option_for_input_from_another_machine() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_no_local_lookups")?;
    let config = env.create_config(KEEP_MISSING_SOURCES_CONFIG)?;

    let result = env.run_bear_with_stdin(
        &["-c", config.to_str().unwrap(), "parse", "strace", "--no-local-lookups"],
        gcc_exec(100, "[]").as_bytes(),
    )?;

    result.assert_success()?;
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;
    Ok(())
}

// Requirements: input-strace-log, output-env-derived-flags
#[test]
fn parse_strace_cut_environment_variable_is_dropped_and_the_exec_is_kept() -> Result<()> {
    let env = TestEnvironment::new("parse_strace_cut_environment")?;
    env.create_source_files(&[("a.c", "")])?;
    let log = gcc_exec(100, "[\"PATH=/usr/bin\", \"LS_COLORS=rs=0:di=01;34\"..., \"CPATH=/very/lo\"...]");

    let result = env.run_bear_with_stdin_default_log(&["parse", "strace"], log.as_bytes())?;

    result.assert_success()?;
    let stderr = result.stderr();
    assert!(stderr.contains("CPATH"), "the relevant variable is named: {stderr}");
    assert!(!stderr.contains("LS_COLORS"), "an irrelevant one is silent: {stderr}");
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    assert!(!entry_arguments(&db).contains(&"-I".to_string()), "{:?}", entry_arguments(&db));
    Ok(())
}
