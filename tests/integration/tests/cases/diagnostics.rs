// SPDX-License-Identifier: GPL-3.0-or-later

//! User-facing error messages.
//!
//! Each case runs Bear without opting into logging and checks the one
//! diagnostic line it prints. The line is matched exactly up to the cause,
//! which is the operating system's text and varies by platform.

#[cfg(all(has_preload_library, has_executable_echo, has_executable_shell))]
use crate::fixtures::constants::*;
use crate::fixtures::infrastructure::TestEnvironment;
use anyhow::{Context, Result};

/// How a case prepares the test directory before Bear runs.
type Setup = fn(&TestEnvironment) -> Result<()>;

fn nothing(_: &TestEnvironment) -> Result<()> {
    Ok(())
}

fn output_is_a_directory(env: &TestEnvironment) -> Result<()> {
    std::fs::create_dir(env.test_dir().join("out"))?;
    Ok(())
}

fn invalid_existing_database(env: &TestEnvironment) -> Result<()> {
    env.create_source_files(&[("compile_commands.json", "this is not json")])
}

fn broken_configuration(env: &TestEnvironment) -> Result<()> {
    env.create_source_files(&[("broken.yml", "schema: 5\nbogus: [\n")])
}

/// Runs Bear and returns its standard error lines, checking the exit status.
fn run(env: &TestEnvironment, args: &[&str], stdin: &[u8], succeeds: bool) -> Result<Vec<String>> {
    let result = env.run_bear_with_stdin_default_log(args, stdin)?;
    if succeeds {
        result.assert_success()?;
    } else {
        result.assert_failure()?;
    }
    Ok(result.stderr().lines().map(str::to_string).collect())
}

/// Asserts that `lines` is a single diagnostic that starts with `expected`
/// and carries a cause after it.
fn assert_one_diagnostic(case: &str, lines: &[String], expected: &str) {
    assert_eq!(lines.len(), 1, "{case}: expected one diagnostic line, got {lines:?}");
    let line = &lines[0];
    assert!(line.starts_with(expected), "{case}: expected {expected:?}..., got {line:?}");
    assert!(line.len() > expected.len(), "{case}: no cause after {expected:?} in {line:?}");
}

// Requirements: cli-diagnostic-format
#[test]
fn errors_name_the_file_and_the_cause() -> Result<()> {
    let cases: [(&str, Setup, &[&str], &str); 8] = [
        (
            "output directory is missing",
            nothing,
            &["--output", "missing/db.json", "--", "nosuchcmd"],
            "bear: error: cannot create missing/db.json: ",
        ),
        (
            "output is a directory",
            output_is_a_directory,
            &["--output", "out", "--", "nosuchcmd"],
            "bear: error: cannot create out: ",
        ),
        (
            "events output directory is missing",
            nothing,
            &["intercept", "--output", "missing/events.json", "--", "nosuchcmd"],
            "bear: error: cannot create missing/events.json: ",
        ),
        (
            "events input is missing",
            nothing,
            &["rewrite", "--input", "missing.json", "--output", "db.json"],
            "bear: error: cannot read missing.json: ",
        ),
        (
            "shell text input is missing",
            nothing,
            &["parse", "sh", "--input", "missing.sh", "--output", "db.json"],
            "bear: error: cannot read missing.sh: ",
        ),
        (
            "configuration is missing",
            nothing,
            &["--config", "missing.yml", "--", "nosuchcmd"],
            "bear: error: cannot read missing.yml: ",
        ),
        (
            "configuration cannot be parsed",
            broken_configuration,
            &["--config", "broken.yml", "--", "nosuchcmd"],
            "bear: error: cannot parse broken.yml: ",
        ),
        ("build cannot start", nothing, &["--", "nosuchcmd"], "bear: error: cannot run 'nosuchcmd': "),
    ];

    for (case, setup, args, expected) in cases {
        let env = TestEnvironment::new("diagnostics_errors")?;
        setup(&env)?;

        let result = run(&env, args, b"", false)?;

        assert_one_diagnostic(case, &result, expected);
    }

    Ok(())
}

// Requirements: cli-diagnostic-format
#[test]
#[cfg(unix)]
fn error_when_the_output_cannot_be_written() -> Result<()> {
    // A device that fails every write; not every unix has one.
    if !std::path::Path::new("/dev/full").exists() {
        return Ok(());
    }
    let env = TestEnvironment::new("diagnostics_write_error")?;
    env.create_source_files(&[("a.c", "")])?;

    let result = run(&env, &["parse", "sh", "--overwrite", "--output", "/dev/full"], b"gcc -c a.c\n", false)?;

    assert_one_diagnostic("disk full", &result, "bear: error: cannot write /dev/full: ");
    Ok(())
}

// Requirements: cli-diagnostic-format, input-compilation-database
#[test]
fn warning_when_previous_entries_cannot_be_read() -> Result<()> {
    let env = TestEnvironment::new("diagnostics_append_warning")?;
    invalid_existing_database(&env)?;
    env.create_source_files(&[("a.c", "")])?;

    let result =
        run(&env, &["parse", "sh", "--append", "--output", "compile_commands.json"], b"gcc -c a.c\n", true)?;

    assert_one_diagnostic(
        "invalid previous database",
        &result,
        "bear: warning: cannot read previous entries from compile_commands.json: ",
    );
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;
    Ok(())
}

// Requirements: cli-diagnostic-format, input-compilation-database, output-json-compilation-database
#[test]
fn warning_at_the_end_counts_invalid_previous_entries() -> Result<()> {
    let env = TestEnvironment::new("diagnostics_append_invalid_entries")?;
    let dir = env.test_dir().to_str().context("test dir is UTF-8")?.replace('\\', "/");
    let existing = format!(
        r#"[
  {{"directory": "{dir}", "file": "b.c", "arguments": ["gcc", "-c", "b.c"]}},
  {{"directory": "", "file": "c.c", "arguments": ["gcc", "-c", "c.c"]}},
  {{"file": "d.c"}}
]"#
    );
    env.create_source_files(&[("compile_commands.json", &existing), ("a.c", ""), ("b.c", "")])?;

    let result =
        run(&env, &["parse", "sh", "--append", "--output", "compile_commands.json"], b"gcc -c a.c\n", true)?;

    assert_one_diagnostic(
        "invalid previous entries",
        &result,
        "bear: warning: 2 invalid entries were dropped",
    );
    env.load_compilation_database("compile_commands.json")?.assert_count(2)?;
    Ok(())
}

// Requirements: cli-diagnostic-format, input-compilation-database, output-json-compilation-database
#[test]
fn error_when_only_invalid_previous_entries_leave_the_database_empty() -> Result<()> {
    let env = TestEnvironment::new("diagnostics_append_only_invalid")?;
    env.create_source_files(&[("compile_commands.json", r#"[{"file": "x.c"}]"#)])?;

    let result =
        run(&env, &["parse", "sh", "--append", "--output", "compile_commands.json"], b"echo hi\n", true)?;

    assert_one_diagnostic(
        "only invalid previous entries",
        &result,
        "bear: error: Compilation database is empty",
    );
    env.load_compilation_database("compile_commands.json")?.assert_count(0)?;
    Ok(())
}

// Requirements: cli-diagnostic-format, input-compilation-database
#[test]
fn warning_when_previous_entries_are_empty_or_truncated() -> Result<()> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    for (content, count) in [("", 1), ("[", 1), ("ONE_ENTRY", 2)] {
        let env = TestEnvironment::new("diagnostics_append_truncated")?;
        let dir = env.test_dir().to_str().context("test dir is UTF-8")?.replace('\\', "/");
        let one_entry =
            format!(r#"[ {{"directory": "{dir}", "file": "b.c", "arguments": ["gcc", "-c", "b.c"]}} ,"#);
        let content = if content == "ONE_ENTRY" { one_entry.as_str() } else { content };
        env.create_source_files(&[("compile_commands.json", content), ("a.c", ""), ("b.c", "")])?;

        // Spawned with a deadline: the reader used to loop on EOF forever.
        let mut child = Command::new(env.bear_path())
            .current_dir(env.test_dir())
            .env("RUST_BACKTRACE", "1")
            .env_remove("RUST_LOG")
            .args(["parse", "sh", "--append", "--output", "compile_commands.json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        child.stdin.take().context("stdin is piped")?.write_all(b"gcc -c a.c\n")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("{content:?}: bear did not exit within 10s");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut stderr = String::new();
        child.stderr.take().context("stderr is piped")?.read_to_string(&mut stderr)?;
        let result: Vec<String> = stderr.lines().map(str::to_string).collect();

        assert!(status.success(), "{content:?}: bear failed: {stderr}");
        assert_one_diagnostic(
            &format!("previous database {content:?}"),
            &result,
            "bear: warning: cannot read previous entries from compile_commands.json: ",
        );
        env.load_compilation_database("compile_commands.json")?.assert_count(count)?;
    }
    Ok(())
}

// Requirements: cli-diagnostic-format, output-append
#[test]
#[cfg(unix)]
fn error_when_previous_entries_cannot_be_opened() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnvironment::new("diagnostics_append_unreadable")?;
    invalid_existing_database(&env)?;
    let database = env.test_dir().join("compile_commands.json");
    std::fs::set_permissions(&database, std::fs::Permissions::from_mode(0o000))?;
    // Permissions do not stop a privileged user (root), so there is nothing to test.
    if std::fs::File::open(&database).is_ok() {
        return Ok(());
    }

    let result =
        run(&env, &["--append", "--output", "compile_commands.json", "--", "nosuchcmd"], b"", false)?;

    assert_one_diagnostic(
        "unreadable previous database",
        &result,
        "bear: error: cannot read compile_commands.json: ",
    );
    Ok(())
}

/// The process ids that appear as `name[pid]` in the developer view lines.
#[cfg(all(has_preload_library, has_executable_echo, has_executable_shell))]
fn pids_of(name: &str, stderr: &str) -> std::collections::BTreeSet<u32> {
    let tag = format!(" {name}[");
    stderr
        .lines()
        .filter(|line| line.starts_with('['))
        .filter_map(|line| {
            let rest = line.split_once(&tag)?.1;
            rest.split_once(']')?.0.parse().ok()
        })
        .collect()
}

/// With debug logging on, a build whose tool starts subprocesses under the
/// preload mechanism makes `bear` and `preload` lines, each with its own pid.
// Requirements: cli-diagnostic-format
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_preload_library, has_executable_echo, has_executable_shell))]
fn debug_logging_under_preload_shows_bear_and_preload_pids() -> Result<()> {
    let env = TestEnvironment::new("diagnostics_debug_preload")?;
    let config = env.create_config("schema: 5\n\nintercept:\n  mode: preload\n")?;
    // A "compiler" that starts subprocesses, without a compiler cache in the way.
    let build = format!("{SHELL_PATH} -c '{ECHO_PATH} one; {ECHO_PATH} two'");
    let script = env.create_shell_script("build.sh", &build)?;

    let result = env
        .command_bear()
        .current_dir(env.test_dir())
        .env("RUST_LOG", "debug")
        .args(["--config", config.to_str().unwrap(), "--output", "db.json", "--", SHELL_PATH])
        .arg(&script)
        .stdin(std::process::Stdio::null())
        .output()?;

    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert!(result.status.success(), "bear failed:\n{stderr}");
    let bear = pids_of("bear", &stderr);
    let preload = pids_of("preload", &stderr);
    assert!(!bear.is_empty(), "no bear line in stderr:\n{stderr}");
    assert!(!preload.is_empty(), "no preload line in stderr:\n{stderr}");
    assert!(bear.is_disjoint(&preload), "bear {bear:?} and preload {preload:?} share a pid:\n{stderr}");
    Ok(())
}
