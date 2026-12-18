// SPDX-License-Identifier: GPL-3.0-or-later

//! Integration tests for the `bear parse sh` subcommand: dry-run shell text
//! in, compilation database out. The wiring of the pure lex/interpret stages
//! to the semantic analysis and output pipeline (stdin/file input, the
//! default and named database destinations, stdout streaming, config,
//! append, the `--directory` override, and the exit-code policy).
//!
//! See `specs/requirements/input-shell-text.md` for the
//! contract; the crate-level unit tests in
//! `crates/bear/src/parse/sh/parser.rs` cover the parsing rules
//! themselves, so these tests focus on the mode's observable behavior.

use crate::fixtures::infrastructure::{CompilationEntryMatcher, compilation_entry};
use crate::fixtures::*;
use anyhow::{Context, Result};
use serde_json::{Value, json};

/// The captured build trees in these tests do not exist on the test host, so
/// the missing-source filter is turned off.
const KEEP_MISSING_SOURCES_CONFIG: &str = "schema: 5\n\nfilter:\n  missing_sources: keep\n";

/// A real `make -n` capture of zlib 1.3.1's build (77 lines; 34 compile
/// commands among the gcc/ar/mv/mkdir/ln/subshell/redirect noise). See
/// `tests/integration/tests/fixtures/data/zlib.make-n.sh`.
const ZLIB_SH: &str = include_str!("../fixtures/data/zlib.make-n.sh");

/// The same zlib 1.3.1 build, captured with `make -n -w`: byte-identical to
/// `ZLIB_SH` except for a leading `make: Entering directory '/tmp/build'`
/// and a trailing `make: Leaving directory '/tmp/build'` marker.
const ZLIB_SH_W: &str = include_str!("../fixtures/data/zlib.make-n-w.sh");

// Requirements: input-shell-text
//
// The headline usage: shell text on standard input, nothing else named,
// and the database appears under the ecosystem-contracted default name.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_stdin_default_writes_default_database() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_stdin_default")?;
    env.create_source_files(&[("foo.c", "")])?;
    let temp_dir = env.test_dir().to_str().unwrap();

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"gcc -c foo.c\n")?;
    result.assert_success()?;
    assert!(
        result.stdout().trim().is_empty(),
        "the database goes to the file, not stdout: {}",
        result.stdout()
    );

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&compilation_entry!(
        file: "foo.c".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec!["gcc".to_string(), "-c".to_string(), "foo.c".to_string()]
    ))?;

    Ok(())
}

// Requirements: input-shell-text
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_file_input_and_output() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_file_io")?;

    env.create_source_files(&[("build.sh", "gcc -c foo.c\n"), ("foo.c", "")])?;

    let result = env.run_bear(&["parse", "sh", "-i", "build.sh", "-o", "db.json"])?;
    result.assert_success()?;
    assert!(!env.file_exists("compile_commands.json"), "a named output must not also write the default");

    let db = env.load_compilation_database("db.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("foo.c".to_string()))?;

    Ok(())
}

// Requirements: input-shell-text, output-json-compilation-database
//
// The database itself may stream to standard output: parse sh runs no
// build, so stdout is free. Diagnostics stay on stderr, and no file is
// created anywhere.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_stdout_streaming_emits_database() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_stdout_streaming")?;
    env.create_source_files(&[("foo.c", "")])?;

    let result = env.run_bear_with_stdin(&["parse", "sh", "--output", "-"], b"gcc -c foo.c\n")?;
    result.assert_success()?;

    let entries: Vec<Value> =
        serde_json::from_str(&result.stdout()).context("stdout must be a valid JSON compilation database")?;
    assert_eq!(entries.len(), 1, "expected exactly one compilation entry: {entries:?}");
    assert_eq!(entries[0]["file"], "foo.c");
    assert_eq!(entries[0]["arguments"], json!(["gcc", "-c", "foo.c"]));

    assert!(!env.file_exists("-"), "must not create a file literally named `-`");
    assert!(!env.file_exists("compile_commands.json"), "streaming must not also write the default file");

    Ok(())
}

// Requirements: input-shell-text, output-json-compilation-database
//
// A streamed database cannot be combined with appending; the combination
// is rejected before any parsing happens.
#[test]
fn parse_sh_stdout_streaming_rejects_append() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_stdout_append")?;

    let result = env.run_bear_with_stdin(&["parse", "sh", "--output", "-", "--append"], b"gcc -c foo.c\n")?;

    result.assert_failure()?;
    assert!(
        result.stderr().contains("append"),
        "stderr must explain the append/stdout conflict: {}",
        result.stderr()
    );

    Ok(())
}

// Requirements: input-shell-text, output-append
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_appends_by_default_and_overwrites_on_request() -> Result<()> {
    // The flags of the second run, and the files the database holds after it.
    let cases: [(&str, &[&str], &[&str]); 3] = [
        ("parse_sh_append_default", &[], &["b.c", "a.c"]),
        ("parse_sh_append_flag", &["--append"], &["b.c", "a.c"]),
        ("parse_sh_overwrite_flag", &["--overwrite"], &["b.c"]),
    ];

    for (case, flags, expected) in cases {
        let env = TestEnvironment::new(case)?;
        env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
        env.run_bear_with_stdin(&["parse", "sh"], b"gcc -c a.c\n")?.assert_success()?;
        let mut arguments = vec!["parse", "sh"];
        arguments.extend_from_slice(flags);

        let result = env.run_bear_with_stdin(&arguments, b"gcc -c b.c\n")?;

        result.assert_success()?;
        let db = env.load_compilation_database("compile_commands.json")?;
        let files: Vec<_> = db.entries().iter().filter_map(|entry| entry["file"].as_str()).collect();
        assert_eq!(files, expected, "case {case}");
    }

    Ok(())
}

// Requirements: output-append
#[test]
fn parse_sh_that_adds_nothing_logs_one_info_line() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_adds_nothing")?;
    env.create_source_files(&[("a.c", "")])?;
    env.run_bear_with_stdin(&["parse", "sh"], b"gcc -c a.c\n")?.assert_success()?;

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"echo hi\n")?;

    result.assert_success()?;
    let stderr = result.stderr();
    let lines: Vec<_> = stderr.lines().filter(|line| line.contains("nothing was added")).collect();
    assert_eq!(lines.len(), 1, "stderr:\n{stderr}");
    assert!(lines[0].contains("the input held no compiler call"), "{}", lines[0]);
    assert!(lines[0].contains("kept 1 entry"), "{}", lines[0]);
    Ok(())
}

// Requirements: input-shell-text
//
// Configuration applies to parse sh exactly as to the other
// database-producing modes: with `arguments` added to the duplicate key,
// the plain and `-fPIC` compiles of each zlib source no longer collapse,
// so all 34 compile commands survive as distinct entries (the default
// key yields 17; see `parse_sh_zlib_capture_writes_default_deduped_database`).
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_config_widens_duplicate_detection() -> Result<()> {
    const CONFIG: &str = r#"schema: 5

filter:
  duplicates:
    - directory
    - file
    - arguments
  missing_sources: keep
"#;

    let env = TestEnvironment::new("parse_sh_config_dedup")?;
    let config_path = env.create_config(CONFIG)?;
    let config_path = config_path.to_str().context("config path is not valid UTF-8")?;

    let result = env.run_bear_with_stdin(&["-c", config_path, "parse", "sh"], ZLIB_SH.as_bytes())?;
    result.assert_success()?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(34)?;

    Ok(())
}

// Requirements: input-shell-text, cli-configuration-file, cli-exit-codes
//
// parse sh now consumes configuration, so a malformed config in a default
// search location (`bear.yml` in the working directory) aborts the run
// like it aborts every other config-consuming mode. This inverts the
// pre-4.2.0 filter design, where parse sh loaded no config at all.
#[test]
fn parse_sh_malformed_default_location_config_fails() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_malformed_default_config")?;
    // An unclosed flow sequence is a hard YAML parse error.
    std::fs::write(env.test_dir().join("bear.yml"), "entry:\n  paths: [unclosed\n")?;

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"gcc -c foo.c\n")?;

    result.assert_failure()?;
    assert!(
        !result.stderr().trim().is_empty(),
        "the config load failure must be reported on stderr, not silent"
    );

    Ok(())
}

// Requirements: input-shell-text, cli-exit-codes
#[test]
fn parse_sh_all_skipped_input_exits_non_zero() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_all_skipped")?;

    // A subshell group is outside the supported shell subset: the whole
    // line must be skipped, not guessed at.
    let result = env.run_bear_with_stdin(&["parse", "sh"], b"(ranlib libz.a || true) >/dev/null 2>&1\n")?;
    result.assert_failure()?;
    assert!(result.stderr().contains("skipped"), "stderr must report the skip: {}", result.stderr());

    Ok(())
}

// Requirements: input-shell-text, cli-exit-codes
//
// A clean parse with no recognized compiler is not an error: non-compiler
// commands are valid candidates that simply produce no entries, silently.
// This is distinct from the all-skipped failure above, where the parser
// could not handle the input at all. Runs at the default log level, where
// a nothing-skipped run keeps stderr quiet (the harness's `RUST_LOG=info`
// default would surface the zero-skip summary line).
#[test]
fn parse_sh_non_compiler_only_input_writes_empty_database() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_non_compiler_only")?;

    let result = env.run_bear_with_stdin_default_log(&["parse", "sh"], b"mv objs/a.o a.lo\n")?;

    result.assert_success()?;
    assert!(
        !result.stderr().contains("skipped"),
        "a parsed non-compiler line is not a skip and must not be reported as one: {}",
        result.stderr()
    );
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(0)?;

    Ok(())
}

// Requirements: input-shell-text
//
// Skip reports must reach stderr by default, without the caller having to
// opt in via `RUST_LOG`. Runs with `RUST_LOG` explicitly unset (the harness's
// other helpers default it to `info`, which would hide a regression in
// bear-driver's own built-in default log level).
#[test]
fn parse_sh_default_log_level_reports_skips_without_rust_log() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_default_log_level")?;

    let script = b"(subshell command) >/dev/null\ngcc -c foo.c\n";
    let result = env.run_bear_with_stdin_default_log(&["parse", "sh"], script)?;
    result.assert_success()?;

    let stderr = result.stderr();
    assert!(stderr.contains("skipped"), "stderr must report the skip without RUST_LOG set: {stderr}");
    assert!(stderr.contains("line 1"), "stderr must cite the skipped line number: {stderr}");
    assert!(stderr.contains("subshell"), "stderr must name the subshell as the skip reason: {stderr}");

    Ok(())
}

// Requirements: cli-diagnostic-format
//
// Without `RUST_LOG`, diagnostics use the UNIX user format: each line is
// prefixed with the emitting process (`bear`) and warnings carry a
// `warning:` qualifier. The developer tag `bear[<pid>]` must be absent, so
// this pins the user view rather than merely "some text on stderr".
#[test]
fn parse_sh_user_format_prefixes_program_and_severity() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_user_format")?;

    let script = b"(subshell command) >/dev/null\ngcc -c foo.c\n";
    let result = env.run_bear_with_stdin_default_log(&["parse", "sh"], script)?;
    result.assert_success()?;

    let stderr = result.stderr();
    assert!(
        stderr.contains("bear: warning:"),
        "user format prefixes the process and qualifies the severity: {stderr}"
    );
    assert!(
        !stderr.contains("bear["),
        "the developer process[pid] tag must not appear without RUST_LOG: {stderr}"
    );

    Ok(())
}

// Requirements: cli-diagnostic-format
//
// With `RUST_LOG` set (the harness defaults it to `info`), diagnostics use
// the developer format: every line carries the process identity and pid as
// `bear[<pid>]`, distinguishing Bear's processes when they interleave.
#[test]
fn parse_sh_developer_format_tags_process_identity() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_developer_format")?;

    let script = b"(subshell command) >/dev/null\ngcc -c foo.c\n";
    let result = env.run_bear_with_stdin(&["parse", "sh"], script)?;
    result.assert_success()?;

    let stderr = result.stderr();
    assert!(
        stderr.contains("bear["),
        "developer format tags each line with the process identity and pid: {stderr}"
    );
    assert!(
        !stderr.contains("bear: warning:"),
        "the user-format prefix must not appear once RUST_LOG selects the developer view: {stderr}"
    );

    Ok(())
}

// Requirements: input-shell-text
//
// When any line is skipped, a stderr summary reports both counts, and the
// skip count is physical lines, not command segments: the `for` line below
// holds three segments but is one skipped line. The per-line warnings also
// say "skipped", so this pins the summary text itself, which no other
// assertion covers -- the summary could vanish or regress to counting
// segments without any other test failing.
#[test]
fn parse_sh_skip_summary_counts_lines_not_segments() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_skip_summary")?;

    let script = b"gcc -c foo.c\nfor f in *.c; do gcc -c $f; done\n";
    let result = env.run_bear_with_stdin(&["parse", "sh"], script)?;

    result.assert_success()?;
    let stderr = result.stderr();
    assert!(
        stderr.contains("1 command(s) parsed, 1 line(s) skipped"),
        "the summary must count lines, not segments: {stderr}"
    );

    Ok(())
}

// Requirements: input-shell-text
//
// A group still open at end of input is a warning on its own: it names the
// line of the `{`, and it is not a skipped line, so the summary counts only
// the two reported `echo` lines.
#[test]
fn parse_sh_an_unclosed_group_is_a_warning_and_not_a_skipped_line() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_unclosed_group")?;

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"{ echo $X\necho $Y\ngcc -c a.c\n")?;

    result.assert_success()?;
    let stderr = result.stderr();
    assert!(
        stderr.contains("a `{` opened on line 1 is never closed"),
        "the warning names the line: {stderr}"
    );
    assert!(
        stderr.contains("1 command(s) parsed, 2 line(s) skipped"),
        "the open group is not a skipped line: {stderr}"
    );
    assert!(stderr.contains("line 1: skipped") && stderr.contains("line 2: skipped"), "{stderr}");

    Ok(())
}

// Requirements: input-shell-text, input-log-parsing
//
// A skip never reaches back: the command before a skipped one on the same
// line still gives an entry, and the line is reported once.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_a_skip_does_not_reach_back() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_skip_no_reach_back")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let temp_dir = env.test_dir().to_str().unwrap();

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"gcc -c a.c; echo $(date); gcc -c b.c\n")?;

    result.assert_success()?;
    assert!(
        result.stderr().contains("2 command(s) parsed, 1 line(s) skipped"),
        "the line is reported once: {}",
        result.stderr()
    );
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;
    db.assert_contains(&compilation_entry!(
        file: "a.c".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec!["gcc".to_string(), "-c".to_string(), "a.c".to_string()]
    ))?;
    db.assert_contains(&compilation_entry!(
        file: "b.c".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec!["gcc".to_string(), "-c".to_string(), "b.c".to_string()]
    ))?;

    Ok(())
}

// Requirements: input-shell-text
//
// After a `cd` Bear cannot follow, commands are skipped as an unknown
// directory until an absolute `cd` makes it known again.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_an_unknown_directory_skips_commands_until_an_absolute_cd() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_unknown_directory")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let temp_dir = env.test_dir().to_str().unwrap();
    let script = format!("cd $X\ngcc -c a.c\ncd {temp_dir}\ngcc -c b.c\n");

    let result = env.run_bear_with_stdin(&["parse", "sh"], script.as_bytes())?;

    result.assert_success()?;
    assert!(result.stderr().contains("unknown directory"), "{}", result.stderr());
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&compilation_entry!(
        file: "b.c".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec!["gcc".to_string(), "-c".to_string(), "b.c".to_string()]
    ))?;

    Ok(())
}

// Requirements: input-shell-text, output-env-derived-flags
//
// A leading `VAR=value` assignment is that command's environment, not its
// executable, and it participates in semantic analysis like an intercepted
// execution's environment: `CPATH` folds into the entry as explicit include
// flags (the default; see output-env-derived-flags). The redirection is
// stripped from the recorded arguments.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_leading_assignment_reaches_semantic_as_environment() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_environment")?;
    env.create_source_files(&[("foo.c", "")])?;

    let script = b"CPATH=/opt/include gcc -c foo.c -o foo.o >/dev/null 2>&1\n";
    let result = env.run_bear_with_stdin(&["parse", "sh"], script)?;
    result.assert_success()?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    let entry = &db.entries()[0];
    let arguments: Vec<&str> = entry["arguments"]
        .as_array()
        .context("arguments must be an array")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(arguments[0], "gcc", "the assignment must not be taken as the executable: {arguments:?}");
    let include_at = arguments.iter().position(|arg| *arg == "-I");
    assert!(
        include_at.is_some_and(|at| arguments.get(at + 1) == Some(&"/opt/include")),
        "CPATH must fold into explicit include flags: {arguments:?}"
    );
    assert!(
        !arguments.iter().any(|arg| arg.contains('>') || *arg == "/dev/null" || *arg == "2>&1"),
        "redirection words must not reach the entry: {arguments:?}"
    );

    Ok(())
}

// Requirements: input-shell-text, cli-exit-codes
//
// An assignment-only line sets shell state but executes nothing, so it is
// neither a command nor a skip; input made only of such lines is the empty
// case, not the all-skipped failure.
#[test]
fn parse_sh_assignment_only_input_exits_zero_as_no_commands() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_assignment_only")?;

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"FOO=bar\n")?;

    result.assert_success()?;
    assert!(
        result.stderr().contains("no commands found"),
        "stderr must carry the empty-input notice: {}",
        result.stderr()
    );
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(0)?;

    Ok(())
}

// Requirements: input-log-parsing
#[test]
fn parse_sh_non_utf8_input_is_read_lossily() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_non_utf8")?;

    let result = env.run_bear_with_stdin(&["parse", "sh", "--no-local-lookups"], b"gcc -c \xff.c\n")?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("\u{fffd}.c".to_string()))?;

    Ok(())
}

// Requirements: input-log-parsing
#[test]
fn parse_sh_crlf_input_gives_the_same_entries_as_lf() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_crlf")?;

    let result =
        env.run_bear_with_stdin(&["parse", "sh", "--no-local-lookups"], b"gcc -c a.c\r\ngcc -c b.c\r\n")?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("a.c".to_string()))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("b.c".to_string()))?;

    Ok(())
}

// Requirements: input-shell-text, cli-exit-codes
#[test]
fn parse_sh_missing_input_file_fails() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_missing_input")?;

    let result = env.run_bear(&["parse", "sh", "--input", "missing.sh"])?;

    result.assert_failure()?;
    assert!(
        result.stderr().contains("cannot read missing.sh: "),
        "stderr must name the missing input file: {}",
        result.stderr()
    );

    Ok(())
}

// Requirements: input-shell-text, cli-exit-codes
#[test]
fn parse_sh_unwritable_output_file_fails() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_unwritable_output")?;

    let result =
        env.run_bear_with_stdin(&["parse", "sh", "--output", "no_such_dir/db.json"], b"gcc -c foo.c\n")?;

    result.assert_failure()?;
    assert!(
        !result.stderr().trim().is_empty(),
        "the unwritable output destination must be reported on stderr, not silent"
    );

    Ok(())
}

// Requirements: input-shell-text, cli-exit-codes
#[test]
fn parse_sh_empty_input_exits_zero_with_warning() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_empty_input")?;

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"")?;
    result.assert_success()?;
    assert!(
        result.stderr().contains("no commands found"),
        "stderr must warn that no commands were found: {}",
        result.stderr()
    );
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(0)?;

    Ok(())
}

// Requirements: input-shell-text
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_directory_flag_sets_entry_directory() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_directory_flag")?;
    let config_path = env.create_config(KEEP_MISSING_SOURCES_CONFIG)?;
    let config_path = config_path.to_str().context("config path is not valid UTF-8")?;

    // The default path format records paths as-is without touching the
    // filesystem, but the missing-source filter does look at it, so a log
    // captured elsewhere needs that filter off.
    let result = env.run_bear_with_stdin(
        &["-c", config_path, "parse", "sh", "--directory", "/custom/build"],
        b"gcc -c foo.c\n",
    )?;
    result.assert_success()?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    assert_eq!(db.entries()[0]["directory"], "/custom/build");

    Ok(())
}

// Requirements: input-shell-text, output-missing-source-filter
//
// With the filter on (the default), a log whose sources are absent gives an
// empty database, and the run says why instead of staying silent.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_log_with_absent_sources_reports_empty_database() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_absent_sources")?;
    env.create_source_files(&[("build.log", "gcc -c a.c\n")])?;

    let result = env.run_bear(&["parse", "sh", "-i", "build.log", "-C", "/home/you/project"])?;

    result.assert_success()?;
    env.load_compilation_database("compile_commands.json")?.assert_count(0)?;
    let stderr = result.stderr();
    assert!(
        stderr.contains("source file missing: 1") && stderr.contains("filter.missing_sources"),
        "expected the ERROR line naming the key; got:\n{stderr}"
    );

    Ok(())
}

// Requirements: input-shell-text, output-missing-source-filter
//
// The documented way to read a log from another machine: the filter off
// through `--config`, with and without `-C`.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_log_from_another_machine_with_filter_off() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_another_machine")?;
    env.create_source_files(&[("build.log", "gcc -c a.c\n")])?;
    let config = env.create_config("schema: 5\nfilter:\n  missing_sources: keep\n")?;
    let config = config.to_str().context("config path is not valid UTF-8")?;

    let result = env.run_bear(&["--config", config, "parse", "sh", "-i", "build.log"])?;
    result.assert_success()?;
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;

    let result = env.run_bear(&[
        "--config",
        config,
        "parse",
        "sh",
        "--overwrite",
        "-i",
        "build.log",
        "-C",
        "/home/you/project",
    ])?;
    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    assert_eq!(db.entries()[0]["directory"], "/home/you/project");

    Ok(())
}

/// The 17 distinct source files the zlib fixture compiles, in the order
/// `make -n` first mentions them (the default duplicate key collapses each
/// source's plain and `-fPIC` compile into one entry, keeping the first
/// occurrence).
const ZLIB_EXPECTED_FILES: [&str; 17] = [
    "../zlib-1.3.1/test/example.c",
    "../zlib-1.3.1/adler32.c",
    "../zlib-1.3.1/crc32.c",
    "../zlib-1.3.1/deflate.c",
    "../zlib-1.3.1/infback.c",
    "../zlib-1.3.1/inffast.c",
    "../zlib-1.3.1/inflate.c",
    "../zlib-1.3.1/inftrees.c",
    "../zlib-1.3.1/trees.c",
    "../zlib-1.3.1/zutil.c",
    "../zlib-1.3.1/compress.c",
    "../zlib-1.3.1/uncompr.c",
    "../zlib-1.3.1/gzclose.c",
    "../zlib-1.3.1/gzlib.c",
    "../zlib-1.3.1/gzread.c",
    "../zlib-1.3.1/gzwrite.c",
    "../zlib-1.3.1/test/minigzip.c",
];

/// Asserts that every entry in `db` records the fixture's bare `gcc` token
/// verbatim in `arguments[0]`: semantic analysis never rewrites the
/// executable, so the spelling from the `make -n` capture survives as-is.
fn assert_all_entries_use_gcc(db: &CompilationDatabase) -> Result<()> {
    for entry in db.entries() {
        let arg0 =
            entry["arguments"][0].as_str().with_context(|| format!("entry missing arguments[0]: {entry}"))?;
        assert_eq!(arg0, "gcc", "arguments[0] must be the observed bare gcc (entry: {entry})");
    }
    Ok(())
}

// Requirements: input-shell-text
//
// End-to-end coverage over a REAL `make -n` capture (zlib 1.3.1), in one
// step. The default duplicate key (directory+file) collapses each source's
// plain and `-fPIC` compile into one entry (first occurrence - the plain
// compile - wins), so 34 compile commands over 17 distinct sources yield
// 17 database entries; the ar/mv/mkdir/ln noise contributes nothing, and
// the unsupported lines are reported as skips without failing the run.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_zlib_capture_writes_default_deduped_database() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_zlib_default")?;
    let config_path = env.create_config(KEEP_MISSING_SOURCES_CONFIG)?;
    let config_path = config_path.to_str().context("config path is not valid UTF-8")?;

    let result = env.run_bear_with_stdin(&["-c", config_path, "parse", "sh"], ZLIB_SH.as_bytes())?;
    result.assert_success()?;
    let stderr = result.stderr();
    assert!(stderr.contains("skipped"), "stderr must report the skip: {stderr}");
    assert!(stderr.contains("line 18"), "stderr must cite the skipped line number: {stderr}");
    assert!(stderr.contains("subshell"), "stderr must name the subshell as the skip reason: {stderr}");

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(17)?;
    for file in ZLIB_EXPECTED_FILES {
        db.assert_contains(&CompilationEntryMatcher::new().file(file.to_string()))
            .with_context(|| format!("missing expected file entry: {file}"))?;
    }
    assert_all_entries_use_gcc(&db)?;

    Ok(())
}

// Requirements: input-shell-text
//
// Same real zlib capture as above, but recorded with `make -n -w`, which
// wraps it in a top-level `make: Entering directory '/tmp/build'` /
// `Leaving directory '/tmp/build'` pair. Proves real GNU make `-w` directory
// markers drive the recorded `directory` end to end, on a real capture: the
// markers add no entries of their own (still 17, via the default dedup), but
// every entry's `directory` must come from the announced `/tmp/build`.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_zlib_make_n_w_capture_records_marker_directory() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_zlib_make_n_w")?;
    let config_path = env.create_config(KEEP_MISSING_SOURCES_CONFIG)?;
    let config_path = config_path.to_str().context("config path is not valid UTF-8")?;

    let result = env.run_bear_with_stdin(&["-c", config_path, "parse", "sh"], ZLIB_SH_W.as_bytes())?;
    result.assert_success()?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(17)?;
    for entry in db.entries() {
        assert_eq!(
            entry["directory"], "/tmp/build",
            "entry directory must come from the 'Entering directory' marker: {entry}"
        );
    }
    assert_all_entries_use_gcc(&db)?;

    Ok(())
}

// Requirements: input-shell-text
//
// Synthetic recursive-make directory tracking, end to end: `make[1]:
// Entering directory` / `Leaving directory` markers must drive the working
// directory, and that working directory must reach each entry's recorded
// `directory`. `a.c` is compiled inside the announced subdirectory; `b.c`
// is compiled after the matching `Leaving directory`, back in parse sh's
// own cwd (the test dir).
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_recursive_make_markers_drive_entry_directory() -> Result<()> {
    const SCRIPT: &str = "\
make[1]: Entering directory '/build/sub'
gcc -c a.c
make[1]: Leaving directory '/build/sub'
gcc -c b.c
";

    let env = TestEnvironment::new("parse_sh_recursive_make_directory")?;
    let config_path = env.create_config(KEEP_MISSING_SOURCES_CONFIG)?;
    let config_path = config_path.to_str().context("config path is not valid UTF-8")?;

    let result = env.run_bear_with_stdin(&["-c", config_path, "parse", "sh"], SCRIPT.as_bytes())?;
    result.assert_success()?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;

    let a_entry =
        db.entries().iter().find(|entry| entry["file"] == "a.c").context("expected an entry for a.c")?;
    assert_eq!(a_entry["directory"], "/build/sub");

    let b_entry =
        db.entries().iter().find(|entry| entry["file"] == "b.c").context("expected an entry for b.c")?;
    assert_ne!(
        b_entry["directory"], "/build/sub",
        "b.c must be recorded in parse sh's own cwd, not the entered subdirectory"
    );

    Ok(())
}

/// A log from another machine: the sources and the build directory exist
/// only there.
const OTHER_MACHINE_LOG: &str = "gcc -c /nowhere/a.c\ngcc -c /nowhere/b.c\n";

fn arguments_of(entry: &Value) -> Result<Vec<&str>> {
    Ok(entry["arguments"]
        .as_array()
        .context("arguments must be an array")?
        .iter()
        .filter_map(Value::as_str)
        .collect())
}

// Requirements: cli-input-from-another-machine, output-missing-source-filter
#[test]
fn parse_sh_no_local_lookups_keeps_entries_for_missing_sources() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_no_local_lookups")?;
    env.create_source_files(&[("build.log", OTHER_MACHINE_LOG)])?;

    let without = env.run_bear(&["parse", "sh", "-i", "build.log", "-o", "without.json"])?;
    without.assert_success()?;
    let result = env.run_bear(&["parse", "sh", "--no-local-lookups", "-i", "build.log"])?;

    result.assert_success()?;
    env.load_compilation_database("without.json")?.assert_count(0)?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("/nowhere/a.c".to_string()))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("/nowhere/b.c".to_string()))?;

    Ok(())
}

// Requirements: cli-input-from-another-machine
//
// An explicit `missing_sources: drop` does not bring the filter back,
// and nothing in the output names it.
#[test]
fn parse_sh_no_local_lookups_overrides_explicit_filter_setting() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_no_local_lookups_explicit")?;
    env.create_source_files(&[("build.log", OTHER_MACHINE_LOG)])?;
    let config = env.create_config("schema: 5\nfilter:\n  missing_sources: drop\n")?;
    let config = config.to_str().context("config path is not valid UTF-8")?;

    let result =
        env.run_bear(&["--config", config, "parse", "sh", "--no-local-lookups", "-i", "build.log"])?;

    result.assert_success()?;
    env.load_compilation_database("compile_commands.json")?.assert_count(2)?;
    let stderr = result.stderr();
    assert!(!stderr.contains("ERROR") && !stderr.contains("WARN"), "no diagnostic expected:\n{stderr}");

    Ok(())
}

// Requirements: cli-input-from-another-machine
#[test]
fn parse_sh_no_local_lookups_rejects_settings_that_need_local_files() -> Result<()> {
    let cases = [
        ("entry.paths.directory", "entry:\n  paths:\n    directory: canonical\n"),
        ("entry.paths.file", "entry:\n  paths:\n    file: canonical\n"),
        ("headers", "headers:\n  from: siblings\n"),
        (
            "entry.fields.arguments.from_response_files",
            "entry:\n  fields:\n    arguments:\n      from_response_files: true\n",
        ),
    ];

    for (key, yaml) in cases {
        let env = TestEnvironment::new("parse_sh_no_local_lookups_rejects")?;
        env.create_source_files(&[("build.log", OTHER_MACHINE_LOG)])?;
        let config = env.create_config(&format!("schema: 5\n{yaml}"))?;
        let config = config.to_str().context("config path is not valid UTF-8")?;

        let result =
            env.run_bear(&["--config", config, "parse", "sh", "--no-local-lookups", "-i", "build.log"])?;

        result.assert_failure()?;
        let stderr = result.stderr();
        assert!(stderr.contains(key), "case {key}: stderr must name the key:\n{stderr}");
        assert!(stderr.contains(config), "case {key}: stderr must name the config file:\n{stderr}");
        assert!(!env.file_exists("compile_commands.json"), "case {key}: no database may be written");
    }

    Ok(())
}

// Requirements: cli-input-from-another-machine, output-env-derived-flags
//
// Bear's own `CPATH` is not part of a log from another machine. Without the
// option it folds into the entry as `-I`.
#[test]
fn parse_sh_no_local_lookups_ignores_bears_own_environment() -> Result<()> {
    let cases = [(false, true), (true, false)];

    for (no_local_lookups, expect_include) in cases {
        let env = TestEnvironment::new("parse_sh_no_local_lookups_env")?;
        env.create_source_files(&[("build.log", "gcc -c a.c\n"), ("a.c", "")])?;
        let mut args = vec!["parse", "sh", "-i", "build.log"];
        if no_local_lookups {
            args.push("--no-local-lookups");
        }
        // `run_bear` cannot set the environment of the child.
        let mut cmd = env.command_bear();
        cmd.current_dir(env.test_dir()).env("RUST_LOG", "info").env("CPATH", "/opt/envinc").args(&args);

        let result = cmd.output()?;

        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let db = env.load_compilation_database("compile_commands.json")?;
        db.assert_count(1)?;
        let arguments = arguments_of(&db.entries()[0])?;
        let has_include = arguments.windows(2).any(|pair| pair == ["-I", "/opt/envinc"]);
        assert_eq!(has_include, expect_include, "no_local_lookups={no_local_lookups}: {arguments:?}");
    }

    Ok(())
}

// Requirements: cli-input-from-another-machine
//
// A leading `VAR=value` word still applies to its own command.
#[test]
fn parse_sh_no_local_lookups_keeps_leading_assignment() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_no_local_lookups_assignment")?;

    let result = env.run_bear_with_stdin(
        &["parse", "sh", "--no-local-lookups"],
        b"CPATH=/opt/include gcc -c /nowhere/a.c\n",
    )?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    let arguments = arguments_of(&db.entries()[0])?;
    assert!(arguments.windows(2).any(|pair| pair == ["-I", "/opt/include"]), "{arguments:?}");

    Ok(())
}

// Requirements: cli-input-from-another-machine, output-append
#[test]
fn parse_sh_no_local_lookups_append_keeps_entry_with_missing_source() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_no_local_lookups_append")?;

    let first = env.run_bear_with_stdin(&["parse", "sh", "--no-local-lookups"], b"gcc -c /nowhere/a.c\n")?;
    first.assert_success()?;
    let result = env
        .run_bear_with_stdin(&["parse", "sh", "--no-local-lookups", "--append"], b"gcc -c /nowhere/b.c\n")?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("/nowhere/a.c".to_string()))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("/nowhere/b.c".to_string()))?;

    Ok(())
}

// Requirements: input-log-parsing, input-shell-text
//
// The verb form: the format word follows `parse`, and the defaults are the
// same as the older name had.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_format_reads_stdin_and_writes_the_default_database() -> Result<()> {
    let env = TestEnvironment::new("parse_verb_sh_default")?;
    env.create_source_files(&[("foo.c", "")])?;

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"gcc -c foo.c\n")?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("foo.c".to_string()))?;
    Ok(())
}

// Requirements: input-log-parsing, cli-exit-codes
#[test]
fn parse_without_a_format_is_a_usage_error_that_lists_the_formats() -> Result<()> {
    let env = TestEnvironment::new("parse_verb_no_format")?;

    let result = env.run_bear_with_stdin(&["parse"], b"gcc -c foo.c\n")?;

    assert_eq!(result.exit_code(), Some(2), "{}", result.stderr());
    let text = format!("{}{}", result.stdout(), result.stderr());
    assert!(
        text.lines().any(|line| line.trim_start().starts_with("sh ")),
        "the message lists the formats: {text}"
    );
    assert!(!env.file_exists("compile_commands.json"));
    Ok(())
}

// Requirements: input-log-parsing, cli-exit-codes
#[test]
fn parse_with_an_unknown_format_is_a_usage_error() -> Result<()> {
    let env = TestEnvironment::new("parse_verb_unknown_format")?;

    let result = env.run_bear_with_stdin(&["parse", "nonsense"], b"gcc -c foo.c\n")?;

    assert_eq!(result.exit_code(), Some(2), "{}", result.stderr());
    assert!(!env.file_exists("compile_commands.json"));
    Ok(())
}

// Requirements: input-log-parsing, cli-exit-codes
#[test]
fn parse_sh_format_fails_when_every_line_is_skipped() -> Result<()> {
    let env = TestEnvironment::new("parse_verb_all_skipped")?;

    let result =
        env.run_bear_with_stdin_default_log(&["parse", "sh"], b"(ranlib libz.a || true) >/dev/null 2>&1\n")?;

    result.assert_failure()?;
    assert!(result.stderr().contains("skipped"), "{}", result.stderr());
    Ok(())
}

// Requirements: input-shell-text
//
// A name set earlier in the text resolves in a later command. A name that
// was never set would skip the command.
#[test]
#[cfg(has_executable_compiler_c)]
fn parse_sh_resolves_a_variable_set_earlier() -> Result<()> {
    let env = TestEnvironment::new("parse_sh_variable")?;
    env.create_source_files(&[("a.c", "")])?;
    let temp_dir = env.test_dir().to_str().unwrap();

    let result = env.run_bear_with_stdin(&["parse", "sh"], b"CC=gcc\n$CC -c a.c\n")?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&compilation_entry!(
        file: "a.c".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec!["gcc".to_string(), "-c".to_string(), "a.c".to_string()]
    ))?;

    Ok(())
}
