// SPDX-License-Identifier: GPL-3.0-or-later

//! `bear check`: would a rewrite change this database?
//!
//! The sources are created where a test needs them present. The compilers
//! are named `gcc`, `ccache` and `iccarm`, which need no lookup on this
//! machine. Bear runs without `RUST_LOG`, so the lines are the user view.

use crate::fixtures::*;
use anyhow::Result;
use serde_json::{Value, json};

const VERB: &str = "check";
const DEFAULT_INPUT: &str = "compile_commands.json";

fn directory(env: &TestEnvironment) -> &str {
    env.test_dir().to_str().unwrap()
}

fn compile(env: &TestEnvironment, file: &str) -> Value {
    json!({ "directory": directory(env), "file": file, "arguments": ["gcc", "-c", file] })
}

fn write_database(env: &TestEnvironment, name: &str, entries: &[Value]) -> Result<()> {
    env.create_source_files(&[(name, &Value::Array(entries.to_vec()).to_string())])
}

fn check(env: &TestEnvironment, arguments: &[&str]) -> Result<BearOutput> {
    let mut line = vec![VERB];
    line.extend_from_slice(arguments);
    env.run_bear_with_stdin_default_log(&line, b"")
}

fn warnings(result: &BearOutput) -> Vec<String> {
    result.stderr().lines().filter(|line| line.starts_with("bear: warning: ")).map(String::from).collect()
}

fn last_line(result: &BearOutput) -> String {
    result.stderr().lines().last().unwrap_or_default().to_string()
}

fn assert_finding(result: &BearOutput, expected: &str) {
    let expected = format!("bear: warning: {expected}");
    assert!(warnings(result).contains(&expected), "missing {expected:?} in:\n{}", result.stderr());
}

fn files_in(env: &TestEnvironment) -> Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(env.test_dir())?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    names.sort();
    Ok(names)
}

// Requirements: cli-check-database, cli-exit-codes, cli-diagnostic-format
#[test]
fn a_database_that_a_rewrite_would_leave_alone_prints_nothing() -> Result<()> {
    let env = TestEnvironment::new("check_clean")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "a.c"), compile(&env, "b.c")])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    assert_eq!(result.stdout(), "");
    assert_eq!(result.stderr(), "");
    Ok(())
}

// Requirements: input-compilation-database, cli-check-database
#[test]
fn fragments_are_checked_like_a_database() -> Result<()> {
    let env = TestEnvironment::new("check_fragments")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let text: String =
        [compile(&env, "a.c"), compile(&env, "b.c")].iter().map(|e| format!("{e},\n")).collect();
    env.create_source_files(&[("frags.txt", &text)])?;

    let result = check(&env, &["-i", "frags.txt"])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    assert_eq!(result.stderr(), "");
    Ok(())
}

// Requirements: input-compilation-database, cli-check-database
#[test]
fn fragments_with_a_flaw_are_an_input_error_in_check() -> Result<()> {
    let env = TestEnvironment::new("check_fragments_flaw")?;
    env.create_source_files(&[("a.c", "")])?;
    let text = format!("{0},\n{0}\n{0},\n", compile(&env, "a.c"));
    env.create_source_files(&[("frags.txt", &text)])?;

    let result = check(&env, &["-i", "frags.txt"])?;

    assert_eq!(result.exit_code(), Some(1), "{}", result.stderr());
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn a_cmake_style_database_with_command_strings_is_clean() -> Result<()> {
    let env = TestEnvironment::new("check_cmake_style")?;
    env.create_source_files(&[("a.c", "")])?;
    let source = env.test_dir().join("a.c");
    let source = source.to_str().unwrap();
    let entry = json!({
        "directory": directory(&env),
        "command": format!("gcc -DNAME=1 -o a.o -c {source}"),
        "file": source
    });
    write_database(&env, DEFAULT_INPUT, &[entry])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    assert_eq!(result.stdout(), "");
    assert_eq!(result.stderr(), "");
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes, cli-diagnostic-format
#[test]
fn an_entry_whose_source_is_gone_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_missing_source")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "a.c"), compile(&env, "gone.c")])?;
    let before = env.read_file(DEFAULT_INPUT)?;
    let files_before = files_in(&env)?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(result.stdout(), "");
    assert_eq!(warnings(&result).len(), 1, "{}", result.stderr());
    assert_finding(&result, "gone.c: dropped by filter.missing_sources (source gone)");
    assert_eq!(
        last_line(&result),
        "bear: 1 problem in 2 entries; fix with: bear rewrite -i compile_commands.json"
    );
    assert_eq!(env.read_file(DEFAULT_INPUT)?, before);
    assert_eq!(files_in(&env)?, files_before);
    Ok(())
}

// Requirements: cli-check-database, cli-diagnostic-format
#[test]
fn a_source_rule_names_its_key_and_value() -> Result<()> {
    let env = TestEnvironment::new("check_source_rule")?;
    env.create_source_files(&[("src/vendor/x.c", ""), ("src/a.c", "")])?;
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "src/vendor/x.c"), compile(&env, "src/a.c")])?;
    let config = env.create_config("schema: 5\n\nfilter:\n  sources:\n    exclude: [\"./src/vendor\"]\n")?;

    let result = check(&env, &["-c", config.to_str().unwrap()])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(warnings(&result).len(), 1, "{}", result.stderr());
    assert_finding(&result, "src/vendor/x.c: dropped by filter.sources.exclude \"./src/vendor\"");
    Ok(())
}

// Requirements: cli-check-database, cli-diagnostic-format
#[test]
fn a_tool_rule_names_its_key_and_value() -> Result<()> {
    let env = TestEnvironment::new("check_tool_rule")?;
    env.create_source_files(&[("k.cu", ""), ("a.c", "")])?;
    let nvcc = json!({
        "directory": directory(&env), "file": "k.cu", "arguments": ["nvcc", "-c", "k.cu"]
    });
    write_database(&env, DEFAULT_INPUT, &[nvcc, compile(&env, "a.c")])?;
    let config = env.create_config("schema: 5\n\nfilter:\n  tools:\n    exclude: [nvcc]\n")?;

    let result = check(&env, &["-c", config.to_str().unwrap()])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_finding(&result, "k.cu: dropped by filter.tools.exclude \"nvcc\"");
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn the_second_of_two_duplicates_is_the_finding() -> Result<()> {
    let env = TestEnvironment::new("check_duplicate")?;
    env.create_source_files(&[("a.c", "")])?;
    let other = json!({
        "directory": directory(&env), "file": "a.c", "arguments": ["gcc", "-c", "-O2", "a.c"]
    });
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "a.c"), other])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(warnings(&result).len(), 1, "{}", result.stderr());
    assert_finding(&result, "a.c: dropped by filter.duplicates (same directory, file)");
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn a_launcher_is_a_finding_and_is_named() -> Result<()> {
    let env = TestEnvironment::new("check_launcher")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({
        "directory": directory(&env), "file": "a.c", "arguments": ["ccache", "gcc", "-c", "a.c"]
    });
    write_database(&env, DEFAULT_INPUT, &[entry])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_finding(&result, "a.c: launcher 'ccache' would be dropped");
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn a_path_in_another_format_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_path_format")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "a.c")])?;
    let config = env.create_config(
        "schema: 5\n\nentry:\n  directory:\n    path: absolute\n  file:\n    path: absolute\n",
    )?;

    let result = check(&env, &["-c", config.to_str().unwrap()])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    let absolute = env.test_dir().join("a.c");
    assert_finding(&result, &format!("a.c: file would be written as {}", absolute.display()));
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn a_header_entry_that_would_be_added_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_header_entries")?;
    env.create_source_files(&[("a.c", ""), ("a.h", "")])?;
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "a.c")])?;
    let config = env.create_config("schema: 5\n\nheaders:\n  from: siblings\n")?;

    let result = check(&env, &["-c", config.to_str().unwrap()])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_finding(&result, "a.h: header entry would be added");
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn an_entry_with_no_command_to_run_is_reported_at_its_position() -> Result<()> {
    let env = TestEnvironment::new("check_no_command")?;
    env.create_source_files(&[("a.c", "")])?;
    let blank = json!({ "directory": directory(&env), "file": "a.c", "command": "  " });
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "a.c"), blank])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_finding(&result, "compile_commands.json: entry 2: invalid (no command to run)");
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn a_call_that_compiles_nothing_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_compiles_nothing")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({ "directory": directory(&env), "file": "a.c", "arguments": ["gcc", "-E", "a.c"] });
    write_database(&env, DEFAULT_INPUT, &[entry])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_finding(&result, "a.c: dropped (the call compiles nothing)");
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn a_call_that_is_not_a_compiler_call_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_not_a_compiler")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({ "directory": directory(&env), "file": "a.c", "arguments": ["ls", "a.c"] });
    write_database(&env, DEFAULT_INPUT, &[entry])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(warnings(&result).len(), 1, "{}", result.stderr());
    assert!(warnings(&result)[0].starts_with("bear: warning: a.c: dropped ("), "{}", result.stderr());
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn a_path_in_the_arguments_in_another_format_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_argument_paths")?;
    env.create_source_files(&[("a.c", "")])?;
    let source = env.test_dir().join("a.c");
    let source = source.to_str().unwrap();
    let entry = json!({
        "directory": directory(&env), "file": source, "arguments": ["gcc", "-c", source, "-o", "a.o"]
    });
    write_database(&env, DEFAULT_INPUT, &[entry])?;
    let config = env.create_config(
        "schema: 5\n\nentry:\n  directory:\n    path: absolute\n  file:\n    path: absolute\n",
    )?;

    let result = check(&env, &["-c", config.to_str().unwrap()])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_finding(
        &result,
        &format!("{source}: paths in the arguments would be written in the configured format"),
    );
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn an_invalid_entry_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_invalid_entry")?;
    env.create_source_files(&[("a.c", "")])?;
    let invalid = json!({ "directory": directory(&env), "arguments": ["gcc", "-c", "a.c"] });
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "a.c"), invalid])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(warnings(&result).len(), 1, "{}", result.stderr());
    assert!(warnings(&result)[0].starts_with("bear: warning: compile_commands.json: entry 2: invalid"));
    Ok(())
}

fn iccarm(env: &TestEnvironment, file: &str) -> Value {
    json!({ "directory": directory(env), "file": file, "arguments": ["iccarm", "-c", file] })
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn unrecognized_compilers_are_findings_that_share_one_warning() -> Result<()> {
    let env = TestEnvironment::new("check_unrecognized")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    write_database(&env, DEFAULT_INPUT, &[iccarm(&env, "a.c"), iccarm(&env, "b.c")])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(result.stdout(), "");
    assert_eq!(
        result.stderr().lines().collect::<Vec<_>>(),
        vec![
            "bear: warning: 2 entries of unrecognized compilers would be dropped; \
             name one in recognize to keep it",
            "bear: 2 problems in 2 entries; fix with: a recognize item for the compiler",
        ]
    );
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn unrecognized_compilers_add_to_the_other_findings() -> Result<()> {
    let env = TestEnvironment::new("check_unrecognized_and_missing")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, DEFAULT_INPUT, &[iccarm(&env, "a.c"), compile(&env, "gone.c")])?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(warnings(&result).len(), 2, "{}", result.stderr());
    assert_eq!(
        last_line(&result),
        "bear: 2 problems in 2 entries; fix with: bear rewrite -i compile_commands.json"
    );
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn a_hint_for_the_compiler_removes_the_finding() -> Result<()> {
    let env = TestEnvironment::new("check_unrecognized_hint")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, DEFAULT_INPUT, &[iccarm(&env, "a.c")])?;

    let result = check(&env, &["--set", "recognize=[{match: iccarm, as: gcc}]"])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    assert_eq!(result.stderr(), "");
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn inputs_without_an_entry_leave_nothing_to_check() -> Result<()> {
    // (case, the content of each input, the line)
    let cases: [(&str, &[&str], &str); 3] = [
        ("empty array", &["[]"], "bear: error: nothing to check: db0.json has no entries"),
        ("empty file", &[""], "bear: error: nothing to check: db0.json has no entries"),
        ("two inputs", &["[]", "[]"], "bear: error: nothing to check: db0.json, db1.json have no entries"),
    ];
    for (case, contents, expected) in cases {
        let env = TestEnvironment::new("check_empty")?;
        let mut arguments = Vec::new();
        let names: Vec<String> = (0..contents.len()).map(|index| format!("db{index}.json")).collect();
        for (name, content) in names.iter().zip(contents) {
            env.create_source_files(&[(name, content)])?;
            arguments.extend(["-i", name]);
        }

        let result = check(&env, &arguments)?;

        assert_eq!(result.exit_code(), Some(1), "{case}: {}", result.stderr());
        assert_eq!(result.stdout(), "", "{case}");
        assert_eq!(result.stderr().lines().collect::<Vec<_>>(), vec![expected], "{case}");
    }
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn an_empty_input_next_to_one_with_entries_is_no_finding() -> Result<()> {
    let env = TestEnvironment::new("check_empty_among_inputs")?;
    env.create_source_files(&[("a.c", ""), ("empty.json", "[]")])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;

    let result = check(&env, &["-i", "empty.json", "-i", "db.json"])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    assert!(!result.stderr().contains("bear: error:"), "{}", result.stderr());
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn a_change_of_shape_only_is_no_finding() -> Result<()> {
    let env = TestEnvironment::new("check_shape_only")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({
        "directory": directory(&env), "file": "a.c", "command": "gcc -c a.c"
    });
    write_database(&env, DEFAULT_INPUT, &[entry])?;
    let config = env.create_config("schema: 5\n\nentry:\n  arguments:\n    write_as: arguments\n")?;

    let result = check(&env, &["-c", config.to_str().unwrap()])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    assert_eq!(result.stderr(), "");
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn one_input_that_is_not_the_default_is_rewritten_in_place() -> Result<()> {
    let env = TestEnvironment::new("check_fix_one_input")?;
    write_database(&env, "build.json", &[compile(&env, "gone.c")])?;

    let result = check(&env, &["-i", "build.json"])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(
        last_line(&result),
        "bear: 1 problem in 1 entry; fix with: bear rewrite -i build.json -o build.json"
    );
    Ok(())
}

// Requirements: cli-check-database
#[test]
fn several_inputs_are_echoed_back_in_the_fix() -> Result<()> {
    let env = TestEnvironment::new("check_fix_several_inputs")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "one.json", &[compile(&env, "a.c")])?;
    write_database(&env, "two.json", &[compile(&env, "gone.c")])?;

    let result = check(&env, &["-i", "one.json", "-i", "two.json"])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_finding(&result, "gone.c: dropped by filter.missing_sources (source gone)");
    assert_eq!(
        last_line(&result),
        "bear: 1 problem in 2 entries; fix with: bear rewrite -i one.json -i two.json"
    );
    Ok(())
}

// Requirements: cli-check-database, cli-input-from-another-machine
#[test]
fn input_from_another_machine_gives_no_missing_source_finding() -> Result<()> {
    let env = TestEnvironment::new("check_no_local_lookups")?;
    write_database(&env, DEFAULT_INPUT, &[compile(&env, "gone.c")])?;

    let result = check(&env, &["--no-local-lookups"])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    assert_eq!(result.stderr(), "");
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn an_events_file_is_a_malformed_command_line() -> Result<()> {
    let env = TestEnvironment::new("check_events_input")?;
    let event = json!({
        "executable": "gcc", "arguments": ["gcc", "-c", "a.c"],
        "working_dir": directory(&env), "environment": {}
    });
    env.create_source_files(&[("events.json", &event.to_string())])?;

    let result = check(&env, &["-i", "events.json"])?;

    assert_eq!(result.exit_code(), Some(2), "{}", result.stderr());
    assert_eq!(result.stdout(), "");
    Ok(())
}

// Requirements: cli-check-database, cli-exit-codes
#[test]
fn events_on_standard_input_are_a_malformed_command_line() -> Result<()> {
    let env = TestEnvironment::new("check_events_stdin")?;
    let event = json!({
        "executable": "gcc", "arguments": ["gcc", "-c", "a.c"],
        "working_dir": directory(&env), "environment": {}
    });

    let result = env.run_bear_with_stdin_default_log(&[VERB, "-i", "-"], event.to_string().as_bytes())?;

    assert_eq!(result.exit_code(), Some(2), "{}", result.stderr());
    assert_eq!(result.stdout(), "");
    Ok(())
}

// Requirements: cli-exit-codes
#[test]
fn a_missing_default_input_is_an_error_of_bears_own() -> Result<()> {
    let env = TestEnvironment::new("check_no_input")?;

    let result = check(&env, &[])?;

    assert_eq!(result.exit_code(), Some(1), "{}", result.stderr());
    assert!(
        result.stderr().contains("bear: error: cannot read compile_commands.json"),
        "{}",
        result.stderr()
    );
    Ok(())
}

// Requirements: cli-exit-codes
#[test]
fn an_unknown_option_is_a_malformed_command_line() -> Result<()> {
    let env = TestEnvironment::new("check_unknown_option")?;

    let result = check(&env, &["--no-such-option"])?;

    assert_eq!(result.exit_code(), Some(2), "{}", result.stderr());
    Ok(())
}

// Requirements: cli-check-database, output-path-format
#[test]
fn a_path_that_would_be_remapped_is_a_finding() -> Result<()> {
    let env = TestEnvironment::new("check_remap")?;
    let container = env.test_dir().join("container");
    let source = container.join("a.c");
    let source = source.to_str().unwrap();
    let entry = json!({
        "directory": container.to_str().unwrap(), "file": source, "arguments": ["gcc", "-c", source]
    });
    write_database(&env, DEFAULT_INPUT, &[entry])?;
    let rule = format!(
        "entry.paths.remap=[{{from: {}, to: {}}}]",
        serde_json::to_string(container.to_str().unwrap())?,
        serde_json::to_string(directory(&env))?
    );

    let result = check(&env, &["--set", &rule, "--no-local-lookups"])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    let moved = env.test_dir().join("a.c");
    assert_finding(&result, &format!("{source}: directory would be written as {}", directory(&env)));
    assert_finding(&result, &format!("{source}: file would be written as {}", moved.display()));
    Ok(())
}

// Requirements: cli-check-database, output-path-format
#[test]
fn an_entry_that_a_remap_makes_a_duplicate_is_dropped() -> Result<()> {
    let env = TestEnvironment::new("check_remap_duplicate")?;
    let container = env.test_dir().join("container");
    let source = container.join("a.c");
    let source = source.to_str().unwrap();
    let recorded = json!({
        "directory": container.to_str().unwrap(), "file": source, "arguments": ["gcc", "-c", source]
    });
    let host = env.test_dir().join("a.c");
    let on_host = json!({
        "directory": directory(&env), "file": host.to_str().unwrap(), "arguments": ["gcc", "-c", host.to_str().unwrap()]
    });
    write_database(&env, DEFAULT_INPUT, &[on_host, recorded])?;
    let rule = format!(
        "entry.paths.remap=[{{from: {}, to: {}}}]",
        serde_json::to_string(container.to_str().unwrap())?,
        serde_json::to_string(directory(&env))?
    );

    let result = check(&env, &["--set", &rule, "--no-local-lookups"])?;

    assert_eq!(result.exit_code(), Some(3), "{}", result.stderr());
    assert_eq!(warnings(&result).len(), 1, "{}", result.stderr());
    assert_finding(&result, &format!("{source}: dropped by filter.duplicates (same directory, file)"));
    Ok(())
}
