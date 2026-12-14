// SPDX-License-Identifier: GPL-3.0-or-later

//! `bear rewrite` reading a compilation database.
//!
//! The sources are created, so the missing-source check keeps the entries.
//! Paths are built from `Path::join`, and the compilers are named `gcc` and
//! `iccarm`, which need no lookup on this machine.

use crate::fixtures::*;
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

const VERB: &str = "rewrite";

fn directory(env: &TestEnvironment) -> &str {
    env.test_dir().to_str().unwrap()
}

fn joined(env: &TestEnvironment, parts: &[&str]) -> String {
    let path = parts.iter().fold(env.test_dir().to_path_buf(), |path, part| path.join(part));
    path.to_str().unwrap().to_string()
}

fn compile(env: &TestEnvironment, file: &str) -> Value {
    json!({ "directory": directory(env), "file": file, "arguments": ["gcc", "-c", file] })
}

fn write_database(env: &TestEnvironment, name: &str, entries: &[Value]) -> Result<()> {
    env.create_source_files(&[(name, &Value::Array(entries.to_vec()).to_string())])
}

fn entries_of(env: &TestEnvironment, name: &str) -> Result<Vec<Value>> {
    Ok(env.load_compilation_database(name)?.entries().to_vec())
}

fn iccarm_entry(env: &TestEnvironment) -> Value {
    json!({
        "directory": directory(env),
        "file": "a.c",
        "arguments": ["iccarm", "--cpu", "Cortex-M4", "a.c", "-o", "a.o"],
        "output": "a.o"
    })
}

// Requirements: input-compilation-database
#[test]
fn a_database_in_a_file_named_events_json_is_read_as_a_database() -> Result<()> {
    let env = TestEnvironment::new("rewrite_db_named_events")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "events.json", &[compile(&env, "a.c")])?;

    env.run_bear_success(&[VERB, "-i", "events.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    Ok(())
}

// Requirements: input-compilation-database, input-events-format
#[test]
fn events_in_a_file_named_compile_commands_json_are_read_as_events() -> Result<()> {
    let env = TestEnvironment::new("rewrite_events_named_db")?;
    let event = json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", "a.c"],
        "working_dir": directory(&env),
        "environment": {}
    });
    env.create_source_files(&[
        ("a.c", ""),
        ("compile_commands.json", &event.to_string()),
        ("other.json", &event.to_string()),
    ])?;

    env.run_bear_success(&[VERB, "-i", "compile_commands.json", "-o", "first.json"])?;
    env.run_bear_success(&[VERB, "-i", "other.json", "-o", "second.json"])?;

    assert_eq!(entries_of(&env, "first.json")?, vec![compile(&env, "a.c")]);
    assert_eq!(entries_of(&env, "first.json")?, entries_of(&env, "second.json")?);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_database_on_standard_input_is_read() -> Result<()> {
    let env = TestEnvironment::new("rewrite_db_stdin")?;
    env.create_source_files(&[("a.c", "")])?;
    let input = format!("\n  {}", Value::Array(vec![compile(&env, "a.c")]));

    env.run_bear_with_stdin(&[VERB, "-o", "out.json"], input.as_bytes())?.assert_success()?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    Ok(())
}

// Requirements: input-compilation-database, cli-exit-codes
#[test]
fn an_empty_array_writes_an_empty_database_and_warns() -> Result<()> {
    let env = TestEnvironment::new("rewrite_empty_array")?;
    env.create_source_files(&[("empty.json", "[]")])?;

    let result = env.run_bear(&[VERB, "-i", "empty.json", "-o", "out.json"])?;

    result.assert_success()?;
    assert!(result.stderr().contains("no entries"), "{}", result.stderr());
    assert!(entries_of(&env, "out.json")?.is_empty());
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_relative_directory_is_taken_against_the_folder_of_the_file() -> Result<()> {
    let env = TestEnvironment::new("rewrite_relative_directory")?;
    env.create_source_files(&[("sub/build/a.c", "")])?;
    let relative = json!({ "directory": "build", "file": "a.c", "arguments": ["gcc", "-c", "a.c"] });
    write_database(&env, "sub/db.json", &[relative])?;

    env.run_bear_success(&[VERB, "-i", "sub/db.json", "-o", "out.json"])?;

    let db = env.load_compilation_database("out.json")?;
    db.assert_count(1)?;
    db.assert_contains(
        &CompilationEntryMatcher::new()
            .file("a.c")
            .directory(joined(&env, &["sub", "build"]))
            .arguments(vec!["gcc".to_string(), "-c".to_string(), "a.c".to_string()]),
    )?;
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_relative_directory_on_standard_input_is_taken_against_the_current_directory() -> Result<()> {
    let env = TestEnvironment::new("rewrite_relative_directory_stdin")?;
    env.create_source_files(&[("build/a.c", "")])?;
    let relative = json!({ "directory": "build", "file": "a.c", "arguments": ["gcc", "-c", "a.c"] });

    env.run_bear_with_stdin(&[VERB, "-o", "out.json"], Value::Array(vec![relative]).to_string().as_bytes())?
        .assert_success()?;

    let db = env.load_compilation_database("out.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("a.c").directory(joined(&env, &["build"])))?;
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_dot_directory_is_written_as_the_folder_itself() -> Result<()> {
    let env = TestEnvironment::new("rewrite_dot_directory")?;
    env.create_source_files(&[("a.c", "")])?;
    let relative = json!({ "directory": ".", "file": "a.c", "arguments": ["gcc", "-c", "a.c"] });

    env.run_bear_with_stdin(&[VERB, "-o", "out.json"], Value::Array(vec![relative]).to_string().as_bytes())?
        .assert_success()?;

    let written = entries_of(&env, "out.json")?[0]["directory"].as_str().unwrap().to_string();
    assert!(!written.ends_with('.'), "{written}");
    let db = env.load_compilation_database("out.json")?;
    db.assert_contains(&CompilationEntryMatcher::new().file("a.c").directory(directory(&env)))?;
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn other_keys_are_ignored_and_no_output_entry_carries_them() -> Result<()> {
    let env = TestEnvironment::new("rewrite_other_keys")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let mut recognized = compile(&env, "a.c");
    recognized["extra"] = json!("x");
    let mut kept = iccarm_entry(&env);
    kept["file"] = json!("b.c");
    kept["extra"] = json!({ "nested": true });
    write_database(&env, "db.json", &[recognized, kept])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    let entries = entries_of(&env, "out.json")?;
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry.get("extra").is_none()), "{entries:?}");
    Ok(())
}

// Requirements: cli-exit-codes
#[test]
fn a_missing_input_is_the_only_complaint_and_leaves_no_file() -> Result<()> {
    let env = TestEnvironment::new("rewrite_missing_input_append")?;

    let result = env.run_bear_failure(&[VERB, "-i", "nope.json", "-o", "new.json", "-a"])?;

    assert!(!result.stderr().contains("does not exist"), "{}", result.stderr());
    assert!(!env.file_exists("new.json"));
    let leftovers: Vec<_> = std::fs::read_dir(env.test_dir())?.filter_map(|e| e.ok()).collect();
    assert!(leftovers.iter().all(|e| !e.file_name().to_string_lossy().contains("new.json")));
    Ok(())
}

// Requirements: cli-exit-codes
#[test]
fn a_database_with_no_valid_entry_reports_one_error() -> Result<()> {
    let env = TestEnvironment::new("rewrite_one_error")?;
    let invalid = json!({ "file": "b.c", "arguments": ["gcc", "-c", "b.c"] });
    write_database(&env, "db.json", &[invalid])?;

    let result = env.run_bear_failure(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    let errors = result.stderr().lines().filter(|line| line.contains("ERROR")).count();
    assert_eq!(errors, 1, "{}", result.stderr());
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_entry_with_a_file_outside_its_directory_comes_out_the_same() -> Result<()> {
    let env = TestEnvironment::new("rewrite_dotdot_file")?;
    env.create_source_files(&[("src/a.c", ""), ("build/keep", "")])?;
    let entry = json!({
        "directory": joined(&env, &["build"]),
        "file": "../src/a.c",
        "arguments": ["gcc", "-c", "../src/a.c", "-o", "a.o"],
        "output": "a.o"
    });
    write_database(&env, "db.json", std::slice::from_ref(&entry))?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![entry]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_command_is_split_into_arguments() -> Result<()> {
    let env = TestEnvironment::new("rewrite_command_split")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({
        "directory": directory(&env),
        "file": "a.c",
        "command": "gcc -DNAME=\"a b\" -c a.c"
    });
    write_database(&env, "db.json", &[entry])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    let expected = json!({
        "directory": directory(&env),
        "file": "a.c",
        "arguments": ["gcc", "-DNAME=a b", "-c", "a.c"]
    });
    assert_eq!(entries_of(&env, "out.json")?, vec![expected]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_launcher_is_dropped() -> Result<()> {
    let env = TestEnvironment::new("rewrite_launcher")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({
        "directory": directory(&env),
        "file": "a.c",
        "arguments": ["ccache", "gcc", "-c", "a.c"]
    });
    write_database(&env, "db.json", &[entry])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_entry_that_compiles_nothing_gives_no_entry() -> Result<()> {
    let env = TestEnvironment::new("rewrite_preprocess_only")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({ "directory": directory(&env), "file": "a.c", "arguments": ["gcc", "-E", "a.c"] });
    write_database(&env, "db.json", &[entry])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert!(entries_of(&env, "out.json")?.is_empty());
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_entry_with_two_sources_gives_two_entries() -> Result<()> {
    let env = TestEnvironment::new("rewrite_two_sources")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let entry =
        json!({ "directory": directory(&env), "file": "a.c", "arguments": ["gcc", "-c", "a.c", "b.c"] });
    write_database(&env, "db.json", &[entry])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    let files: Vec<Value> = entries_of(&env, "out.json")?.iter().map(|entry| entry["file"].clone()).collect();
    assert_eq!(files.len(), 2, "{files:?}");
    assert!(files.contains(&json!("a.c")) && files.contains(&json!("b.c")), "{files:?}");
    Ok(())
}

// Requirements: input-compilation-database, output-json-compilation-database
#[test]
fn a_database_that_bear_wrote_reads_back_the_same() -> Result<()> {
    let env = TestEnvironment::new("rewrite_round_trip")?;
    let event = |file: &str| {
        json!({
            "executable": "gcc",
            "arguments": ["gcc", "-c", file, "-o", "x.o"],
            "working_dir": directory(&env),
            "environment": {}
        })
    };
    let events = format!("{}\n{}", event("a.c"), event("b.c"));
    env.create_source_files(&[("a.c", ""), ("b.c", ""), ("events.json", &events)])?;
    env.run_bear_success(&[VERB, "-i", "events.json", "-o", "first.json"])?;

    env.run_bear_success(&[VERB, "-i", "first.json", "-o", "second.json"])?;

    assert_eq!(entries_of(&env, "first.json")?.len(), 2);
    assert_eq!(entries_of(&env, "first.json")?, entries_of(&env, "second.json")?);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_unrecognized_compiler_is_kept_as_written() -> Result<()> {
    let env = TestEnvironment::new("rewrite_kept_arguments")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "db.json", &[iccarm_entry(&env)])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![iccarm_entry(&env)]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_unrecognized_compiler_with_a_command_is_written_in_the_configured_form() -> Result<()> {
    let env = TestEnvironment::new("rewrite_kept_command")?;
    env.create_source_files(&[("a.c", "")])?;
    let entry = json!({
        "directory": directory(&env),
        "file": "a.c",
        "command": "iccarm --cpu 'Cortex M4' a.c -o a.o",
        "output": "a.o"
    });
    write_database(&env, "db.json", &[entry])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    let expected = json!({
        "directory": directory(&env),
        "file": "a.c",
        "arguments": ["iccarm", "--cpu", "Cortex M4", "a.c", "-o", "a.o"],
        "output": "a.o"
    });
    assert_eq!(entries_of(&env, "out.json")?, vec![expected]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_launcher_before_an_unrecognized_compiler_is_dropped() -> Result<()> {
    let env = TestEnvironment::new("rewrite_kept_launcher")?;
    env.create_source_files(&[("a.c", "")])?;
    let mut entry = iccarm_entry(&env);
    entry["arguments"] = json!(["ccache", "iccarm", "--cpu", "Cortex-M4", "a.c", "-o", "a.o"]);
    write_database(&env, "db.json", &[entry])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![iccarm_entry(&env)]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_hint_makes_the_compiler_recognized() -> Result<()> {
    let env = TestEnvironment::new("rewrite_hint")?;
    env.create_source_files(&[("a.c", "")])?;
    // The entry has no `output`: only a parsed `-o` gives the entry one.
    let mut entry = iccarm_entry(&env);
    entry["arguments"] = json!(["iccarm", "-c", "a.c", "-o", "a.o"]);
    entry.as_object_mut().unwrap().remove("output");
    write_database(&env, "db.json", &[entry])?;
    let config = env.create_config("schema: 5\nrecognize:\n  - match: iccarm\n    as: gcc\n")?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "kept.json"])?;
    env.run_bear_success(&["--config", config.to_str().unwrap(), VERB, "-i", "db.json", "-o", "hint.json"])?;

    assert!(entries_of(&env, "kept.json")?[0].get("output").is_none());
    assert_eq!(entries_of(&env, "hint.json")?[0]["output"], json!("a.o"));
    Ok(())
}

// Requirements: input-compilation-database, output-tool-filter
#[test]
fn the_tool_exclude_list_drops_an_unrecognized_compiler() -> Result<()> {
    let env = TestEnvironment::new("rewrite_kept_excluded")?;
    env.create_source_files(&[("a.c", "")])?;
    let mut ccached = iccarm_entry(&env);
    ccached["arguments"] = json!(["ccache", "iccarm", "a.c"]);
    write_database(&env, "db.json", &[iccarm_entry(&env), ccached, compile(&env, "a.c")])?;
    let config = env.create_config("schema: 5\nfilter:\n  tools:\n    exclude: [iccarm]\n")?;

    env.run_bear_success(&["--config", config.to_str().unwrap(), VERB, "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_unrecognized_compiler_is_dropped_when_its_source_is_missing() -> Result<()> {
    let env = TestEnvironment::new("rewrite_kept_missing_source")?;
    write_database(&env, "db.json", &[iccarm_entry(&env)])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert!(entries_of(&env, "out.json")?.is_empty());
    Ok(())
}

// Requirements: input-compilation-database, output-header-entries
#[test]
fn an_unrecognized_compiler_gives_no_arguments_to_a_header_entry() -> Result<()> {
    let env = TestEnvironment::new("rewrite_kept_header_donor")?;
    env.create_source_files(&[("a.c", ""), ("a.h", ""), ("lib/b.c", ""), ("lib/b.h", "")])?;
    let kept = iccarm_entry(&env);
    let recognized = json!({
        "directory": directory(&env),
        "file": "lib/b.c",
        "arguments": ["gcc", "-c", "lib/b.c"]
    });
    write_database(&env, "db.json", &[kept, recognized])?;
    let config = env.create_config("schema: 5\nheaders:\n  from: siblings\n")?;

    env.run_bear_success(&["--config", config.to_str().unwrap(), VERB, "-i", "db.json", "-o", "out.json"])?;

    let files: Vec<Value> = entries_of(&env, "out.json")?.iter().map(|entry| entry["file"].clone()).collect();
    assert!(files.contains(&json!("lib/b.h")), "{files:?}");
    assert!(!files.iter().any(|file| Path::new(file.as_str().unwrap()).ends_with("a.h")), "{files:?}");
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_unrecognized_compiler_in_an_events_file_gives_no_entry() -> Result<()> {
    let env = TestEnvironment::new("rewrite_events_unrecognized")?;
    let event = json!({
        "executable": "iccarm",
        "arguments": ["iccarm", "-c", "a.c"],
        "working_dir": directory(&env),
        "environment": {}
    });
    env.create_source_files(&[("a.c", ""), ("events.json", &event.to_string())])?;

    env.run_bear_success(&[VERB, "-i", "events.json", "-o", "out.json"])?;

    assert!(entries_of(&env, "out.json")?.is_empty());
    Ok(())
}

// Requirements: input-compilation-database, output-json-compilation-database
#[test]
fn invalid_entries_are_skipped_and_counted_in_a_warning() -> Result<()> {
    let env = TestEnvironment::new("rewrite_invalid_entries")?;
    env.create_source_files(&[("a.c", "")])?;
    let invalid = json!({ "file": "b.c", "arguments": ["gcc", "-c", "b.c"] });
    write_database(&env, "db.json", &[invalid, compile(&env, "a.c")])?;

    let result = env.run_bear(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    result.assert_success()?;
    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    assert!(result.stderr().contains("1 invalid entry was dropped"), "{}", result.stderr());
    Ok(())
}

// Requirements: input-compilation-database, cli-exit-codes
#[test]
fn a_database_with_no_valid_entry_fails() -> Result<()> {
    let env = TestEnvironment::new("rewrite_all_invalid")?;
    let invalid = json!({ "file": "b.c", "arguments": ["gcc", "-c", "b.c"] });
    write_database(&env, "db.json", &[invalid])?;
    env.create_source_files(&[("out.json", "[]")])?;

    env.run_bear_failure(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(env.read_file("out.json")?, "[]");
    Ok(())
}

// Requirements: input-compilation-database, cli-exit-codes
#[test]
fn a_database_that_breaks_before_its_first_entry_fails() -> Result<()> {
    let env = TestEnvironment::new("rewrite_broken_database")?;
    env.create_source_files(&[("db.json", "[ {\"directory\": \"/p\", \"fi")])?;

    env.run_bear_failure(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    assert!(!env.file_exists("out.json"));
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_database_that_breaks_later_keeps_the_entries_before_the_break() -> Result<()> {
    let env = TestEnvironment::new("rewrite_broken_later")?;
    env.create_source_files(&[("a.c", "")])?;
    let text = format!("[{}, {{\"directory\": \"/p\", \"fi", compile(&env, "a.c"));
    env.create_source_files(&[("db.json", &text)])?;

    let result = env.run_bear(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    result.assert_success()?;
    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    assert!(result.stderr().contains("WARN"), "{}", result.stderr());
    Ok(())
}

// Requirements: cli-exit-codes
#[test]
fn a_named_input_that_does_not_exist_fails() -> Result<()> {
    let env = TestEnvironment::new("rewrite_missing_input")?;

    env.run_bear_failure(&[VERB, "-i", "nothing.json", "-o", "out.json"])?;

    assert!(!env.file_exists("out.json"));
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn semantic_reads_a_database_too() -> Result<()> {
    let env = TestEnvironment::new("rewrite_semantic_alias")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;

    env.run_bear_success(&["semantic", "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    Ok(())
}

fn event_of(env: &TestEnvironment, file: &str) -> Value {
    json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", file],
        "working_dir": directory(env),
        "environment": {}
    })
}

fn compile_with(env: &TestEnvironment, file: &str, flag: &str) -> Value {
    json!({ "directory": directory(env), "file": file, "arguments": ["gcc", flag, "-c", file] })
}

fn files_of(env: &TestEnvironment, name: &str) -> Result<Vec<Value>> {
    Ok(entries_of(env, name)?.iter().map(|entry| entry["file"].clone()).collect())
}

// Requirements: input-compilation-database
#[test]
fn a_database_and_an_events_file_mix() -> Result<()> {
    let env = TestEnvironment::new("rewrite_several_mixed")?;
    env.create_source_files(&[
        ("a.c", ""),
        ("b.c", ""),
        ("events.json", &event_of(&env, "b.c").to_string()),
    ])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;

    env.run_bear_success(&[VERB, "-i", "db.json", "-i", "events.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c"), compile(&env, "b.c")]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_earlier_input_comes_before_a_later_one() -> Result<()> {
    let env = TestEnvironment::new("rewrite_several_order")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    write_database(&env, "one.json", &[compile(&env, "b.c")])?;
    write_database(&env, "two.json", &[compile(&env, "a.c")])?;

    env.run_bear_success(&[VERB, "-i", "one.json", "-i", "two.json", "-o", "first.json"])?;
    env.run_bear_success(&[VERB, "-i", "two.json", "-i", "one.json", "-o", "second.json"])?;

    assert_eq!(files_of(&env, "first.json")?, vec![json!("b.c"), json!("a.c")]);
    assert_eq!(files_of(&env, "second.json")?, vec![json!("a.c"), json!("b.c")]);
    Ok(())
}

// Requirements: input-compilation-database, output-duplicate-detection
#[test]
fn on_an_overlap_the_entry_of_the_earlier_input_survives() -> Result<()> {
    let env = TestEnvironment::new("rewrite_several_overlap")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "one.json", &[compile_with(&env, "a.c", "-O1")])?;
    write_database(&env, "two.json", &[compile_with(&env, "a.c", "-O2")])?;

    env.run_bear_success(&[VERB, "-i", "one.json", "-i", "two.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile_with(&env, "a.c", "-O1")]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn standard_input_is_one_of_several_inputs() -> Result<()> {
    let env = TestEnvironment::new("rewrite_several_stdin")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;
    let piped = Value::Array(vec![compile(&env, "b.c")]).to_string();

    env.run_bear_with_stdin(&[VERB, "-i", "db.json", "-i", "-", "-o", "out.json"], piped.as_bytes())?
        .assert_success()?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c"), compile(&env, "b.c")]);
    Ok(())
}

// Requirements: input-compilation-database, output-atomic-write
#[test]
fn one_unreadable_input_among_several_writes_nothing() -> Result<()> {
    let env = TestEnvironment::new("rewrite_several_missing")?;
    env.create_source_files(&[("a.c", ""), ("out.json", "[]")])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;

    let result = env.run_bear_failure(&[VERB, "-i", "db.json", "-i", "nope.json", "-o", "out.json"])?;

    assert!(result.stderr().contains("nope.json"), "{}", result.stderr());
    assert_eq!(env.read_file("out.json")?, "[]");
    Ok(())
}

// Requirements: input-compilation-database, output-atomic-write
#[test]
fn a_missing_input_leaves_no_new_output() -> Result<()> {
    let env = TestEnvironment::new("rewrite_several_missing_new")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;

    env.run_bear_failure(&[VERB, "-i", "nope.json", "-i", "db.json", "-o", "out.json"])?;

    assert!(!env.file_exists("out.json"));
    Ok(())
}

// Requirements: input-compilation-database, cli-exit-codes
#[test]
fn standard_input_named_twice_is_a_usage_error() -> Result<()> {
    let env = TestEnvironment::new("rewrite_several_two_stdin")?;
    env.create_source_files(&[("out.json", "[]")])?;

    let result = env.run_bear_with_stdin(&[VERB, "-i", "-", "-i", "-", "-o", "out.json"], b"[]")?;

    assert_eq!(result.exit_code(), Some(2), "{}", result.stderr());
    assert_eq!(env.read_file("out.json")?, "[]");
    Ok(())
}
