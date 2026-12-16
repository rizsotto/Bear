// SPDX-License-Identifier: GPL-3.0-or-later

//! `bear rewrite` reading a compilation database.
//!
//! The sources are created, so the missing-source check keeps the entries.
//! Paths are built from `Path::join`, and the compilers are named `gcc` and
//! `iccarm`, which need no lookup on this machine.

use crate::fixtures::*;
use anyhow::Result;
use serde_json::{Value, json};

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

fn fragments(entries: &[Value]) -> String {
    entries.iter().map(|entry| format!("{entry},\n")).collect()
}

// Requirements: input-compilation-database
#[test]
fn fragments_on_standard_input_are_read_and_the_trailing_comma_is_fine() -> Result<()> {
    let env = TestEnvironment::new("rewrite_fragments_stdin")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let input = fragments(&[compile(&env, "a.c"), compile(&env, "b.c")]);

    env.run_bear_with_stdin(&[VERB, "-o", "out.json"], input.as_bytes())?.assert_success()?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c"), compile(&env, "b.c")]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn fragments_in_a_file_are_read_by_content() -> Result<()> {
    let env = TestEnvironment::new("rewrite_fragments_file")?;
    // The layout clang -MJ writes: one line, a space after the brace, a comma at the end.
    let fragment = format!(
        "{{ \"directory\": {}, \"file\": \"a.c\", \"output\": \"a.o\", \"arguments\": [\"gcc\", \"-c\", \"a.c\"]}},\n",
        Value::String(directory(&env).to_string())
    );
    env.create_source_files(&[("a.c", ""), ("frags.txt", &fragment)])?;

    env.run_bear_success(&[VERB, "-i", "frags.txt", "-o", "out.json"])?;

    let db = env.load_compilation_database("out.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("a.c").directory(directory(&env)))?;
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_empty_fragment_file_among_the_fragments_adds_nothing() -> Result<()> {
    let env = TestEnvironment::new("rewrite_fragments_empty_one")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let input = format!("{}{}{}", fragments(&[compile(&env, "a.c")]), "", fragments(&[compile(&env, "b.c")]));

    env.run_bear_with_stdin(&[VERB, "-o", "out.json"], input.as_bytes())?.assert_success()?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c"), compile(&env, "b.c")]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_fragment_is_an_entry_with_a_relative_directory_and_all() -> Result<()> {
    let env = TestEnvironment::new("rewrite_fragments_entry_rules")?;
    env.create_source_files(&[("build/a.c", "")])?;
    let relative = json!({ "directory": "build", "file": "a.c", "arguments": ["gcc", "-c", "a.c"] });
    let invalid = json!({ "file": "b.c", "arguments": ["gcc", "-c", "b.c"] });
    let input = fragments(&[invalid, relative]);

    let result = env.run_bear_with_stdin(&[VERB, "-o", "out.json"], input.as_bytes())?;

    result.assert_success()?;
    let db = env.load_compilation_database("out.json")?;
    db.assert_count(1)?;
    db.assert_contains(
        &CompilationEntryMatcher::new().file("a.c").directory(joined(&env, &["build"])).arguments(vec![
            "gcc".to_string(),
            "-c".to_string(),
            "a.c".to_string(),
        ]),
    )?;
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn fragments_with_a_flaw_are_an_input_error_and_write_nothing() -> Result<()> {
    let env = TestEnvironment::new("rewrite_fragments_flaw")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let first = compile(&env, "a.c");
    let second = compile(&env, "b.c");
    let event = json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", "b.c"],
        "working_dir": directory(&env),
        "environment": {}
    });
    // (case, input)
    let cases = [
        ("no comma after the first", format!("{first}\n{second},\n")),
        ("event line before a fragment", format!("{event}\n{second},\n")),
        ("event line after a fragment", format!("{first},\n{event}\n")),
    ];

    for (case, input) in cases {
        let result = env.run_bear_with_stdin(&[VERB, "-o", "out.json"], input.as_bytes())?;

        assert_eq!(result.exit_code(), Some(1), "case: {case}: {}", result.stderr());
        assert!(!env.test_dir().join("out.json").exists(), "case: {case}");
    }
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
    let mut other = compile(&env, "b.c");
    other["extra"] = json!({ "nested": true });
    write_database(&env, "db.json", &[recognized, other])?;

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

// Requirements: output-json-compilation-database, input-compilation-database
#[test]
fn a_written_command_is_read_back_as_the_same_arguments() -> Result<()> {
    let env = TestEnvironment::new("rewrite_command_round_trip")?;
    env.create_source_files(&[("a.c", "")])?;
    let arguments = ["gcc", r"-IC:\my dir\inc\", r#"-DNAME="a b""#, "-c", "a.c"];
    let entry = json!({ "directory": directory(&env), "file": "a.c", "arguments": arguments });
    write_database(&env, "db.json", std::slice::from_ref(&entry))?;
    let config =
        env.create_config("schema: 5\nentry:\n  fields:\n    arguments:\n      write_as: command\n")?;
    let config = config.to_str().unwrap();

    env.run_bear_success(&["--config", config, VERB, "-i", "db.json", "-o", "command.json"])?;
    let written = entries_of(&env, "command.json")?;
    env.run_bear_success(&[VERB, "-i", "command.json", "-o", "back.json"])?;

    assert!(written[0].get("command").is_some() && written[0].get("arguments").is_none());
    assert_eq!(entries_of(&env, "back.json")?, vec![entry]);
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

const WARNING: &str = "entries of unrecognized compilers were dropped";

fn hint(env: &TestEnvironment) -> Result<String> {
    let config = env.create_config("schema: 5\nrecognize:\n  - match: iccarm\n    as: gcc\n")?;
    Ok(config.to_str().unwrap().to_string())
}

fn iccarm_variants(env: &TestEnvironment) -> Vec<Value> {
    let with_command = json!({
        "directory": directory(env),
        "file": "a.c",
        "command": "iccarm --cpu 'Cortex M4' a.c -o a.o",
        "output": "a.o"
    });
    let mut with_launcher = iccarm_entry(env);
    with_launcher["arguments"] = json!(["ccache", "iccarm", "--cpu", "Cortex-M4", "a.c", "-o", "a.o"]);
    vec![iccarm_entry(env), with_command, with_launcher]
}

// Requirements: input-compilation-database
#[test]
fn an_unrecognized_compiler_gives_no_entry() -> Result<()> {
    let env = TestEnvironment::new("rewrite_unrecognized")?;
    env.create_source_files(&[("a.c", "")])?;
    for (index, entry) in iccarm_variants(&env).into_iter().enumerate() {
        let (db, out) = (format!("db{index}.json"), format!("out{index}.json"));
        write_database(&env, &db, &[entry])?;

        env.run_bear_success(&[VERB, "-i", &db, "-o", &out])?;

        assert!(entries_of(&env, &out)?.is_empty(), "variant {index}");
    }
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_hint_makes_the_compiler_recognized() -> Result<()> {
    let env = TestEnvironment::new("rewrite_hint")?;
    env.create_source_files(&[("a.c", "")])?;
    let mut entry = iccarm_entry(&env);
    entry["arguments"] = json!(["ccache", "iccarm", "-c", "a.c", "-o", "a.o"]);
    entry.as_object_mut().unwrap().remove("output");
    write_database(&env, "db.json", &[entry])?;
    let config = hint(&env)?;

    env.run_bear_success(&["--config", &config, VERB, "-i", "db.json", "-o", "out.json"])?;

    let expected = json!({
        "directory": directory(&env),
        "file": "a.c",
        "arguments": ["iccarm", "-c", "a.c", "-o", "a.o"],
        "output": "a.o"
    });
    assert_eq!(entries_of(&env, "out.json")?, vec![expected]);
    Ok(())
}

// Requirements: input-compilation-database, output-tool-filter
#[test]
fn the_tool_exclude_list_drops_a_hinted_compiler() -> Result<()> {
    let env = TestEnvironment::new("rewrite_hinted_excluded")?;
    env.create_source_files(&[("a.c", "")])?;
    let mut hinted = iccarm_entry(&env);
    hinted["arguments"] = json!(["iccarm", "-c", "a.c"]);
    write_database(&env, "db.json", &[hinted, compile(&env, "a.c")])?;
    let config = env.create_config(
        "schema: 5\nrecognize:\n  - match: iccarm\n    as: gcc\nfilter:\n  tools:\n    exclude: [iccarm]\n",
    )?;

    env.run_bear_success(&["--config", config.to_str().unwrap(), VERB, "-i", "db.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn dropped_unrecognized_entries_are_counted_in_one_warning() -> Result<()> {
    let env = TestEnvironment::new("rewrite_unrecognized_warning")?;
    env.create_source_files(&[("a.c", "")])?;
    let mut entries = iccarm_variants(&env);
    entries.push(compile(&env, "a.c"));
    write_database(&env, "db.json", &entries)?;

    let result = env.run_bear(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    result.assert_success()?;
    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c")]);
    let stderr = result.stderr();
    assert_eq!(stderr.matches(WARNING).count(), 1, "{stderr}");
    assert!(stderr.contains("3 entries of unrecognized compilers"), "{stderr}");
    assert!(stderr.contains("recognize"), "{stderr}");
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn no_warning_when_no_unrecognized_entry_was_dropped() -> Result<()> {
    let env = TestEnvironment::new("rewrite_no_unrecognized_warning")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;

    let result = env.run_bear(&[VERB, "-i", "db.json", "-o", "out.json"])?;

    result.assert_success()?;
    assert!(!result.stderr().contains(WARNING), "{}", result.stderr());
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn an_unrecognized_compiler_in_an_events_file_gives_no_entry_and_no_warning() -> Result<()> {
    let env = TestEnvironment::new("rewrite_events_unrecognized")?;
    let event = json!({
        "executable": "iccarm",
        "arguments": ["iccarm", "-c", "a.c"],
        "working_dir": directory(&env),
        "environment": {}
    });
    env.create_source_files(&[("a.c", ""), ("events.json", &event.to_string())])?;

    let result = env.run_bear(&[VERB, "-i", "events.json", "-o", "out.json"])?;

    result.assert_success()?;
    assert!(entries_of(&env, "out.json")?.is_empty());
    assert!(!result.stderr().contains(WARNING), "{}", result.stderr());
    Ok(())
}

// Requirements: input-compilation-database
#[test]
fn a_capture_prints_no_warning_for_a_program_that_is_not_a_compiler() -> Result<()> {
    let env = TestEnvironment::new("capture_no_unrecognized_warning")?;

    let result = env.run_bear(&["--output", "out.json", "--", "true"])?;

    assert!(!result.stderr().contains(WARNING), "{}", result.stderr());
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

// Requirements: cli-command-aliases
#[test]
fn semantic_gives_the_result_and_exit_code_of_rewrite_without_a_warning() -> Result<()> {
    let env = TestEnvironment::new("rewrite_semantic_same_result")?;
    env.create_source_files(&[("a.c", "")])?;
    write_database(&env, "db.json", &[compile(&env, "a.c")])?;

    let by_rewrite =
        env.run_bear_with_stdin_default_log(&["rewrite", "-i", "db.json", "-o", "new.json"], b"")?;
    let by_semantic =
        env.run_bear_with_stdin_default_log(&["semantic", "-i", "db.json", "-o", "old.json"], b"")?;

    assert_eq!(by_semantic.exit_code(), by_rewrite.exit_code());
    assert_eq!(entries_of(&env, "old.json")?, entries_of(&env, "new.json")?);
    assert_eq!(by_semantic.stderr(), by_rewrite.stderr());
    Ok(())
}

// Requirements: cli-command-aliases
#[test]
fn semantic_fails_as_rewrite_fails() -> Result<()> {
    let env = TestEnvironment::new("rewrite_semantic_same_failure")?;

    let by_rewrite = env.run_bear(&["rewrite", "-i", "nothing.json", "-o", "out.json"])?;
    let by_semantic = env.run_bear(&["semantic", "-i", "nothing.json", "-o", "out.json"])?;

    assert_ne!(by_rewrite.exit_code(), Some(0));
    assert_eq!(by_semantic.exit_code(), by_rewrite.exit_code());
    Ok(())
}

// Requirements: cli-command-aliases
#[test]
fn semantic_prints_the_compilers_as_explain_does() -> Result<()> {
    let env = TestEnvironment::new("rewrite_semantic_print_compilers")?;

    let by_explain = env.run_bear(&["explain", "--compilers"])?;
    let by_semantic = env.run_bear(&["semantic", "--print-compilers"])?;

    by_explain.assert_success()?;
    by_semantic.assert_success()?;
    assert_eq!(by_semantic.stdout(), by_explain.stdout());
    assert!(!by_semantic.stdout().is_empty());
    assert!(!by_semantic.stderr().contains("WARN"), "{}", by_semantic.stderr());
    Ok(())
}

// Requirements: cli-command-aliases
#[test]
fn help_lists_semantic_as_the_older_name_of_rewrite() -> Result<()> {
    let env = TestEnvironment::new("rewrite_semantic_help")?;

    let overview = env.run_bear(&["--help"])?;
    let own = env.run_bear(&["semantic", "--help"])?;

    overview.assert_success()?;
    own.assert_success()?;
    let line = overview
        .stdout()
        .lines()
        .find(|line| line.trim_start().starts_with("semantic"))
        .map(str::to_string)
        .expect("the overview lists semantic");
    assert!(line.contains("rewrite"), "{line}");
    assert!(own.stdout().contains("rewrite"), "{}", own.stdout());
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

// Requirements: output-append
#[test]
fn the_output_is_appended_to_by_default_and_replaced_on_request() -> Result<()> {
    // The flags of the second run, and the files the output holds after it.
    let cases: [(&str, &[&str], &[&str]); 3] = [
        ("rewrite_append_default", &[], &["b.c", "a.c"]),
        ("rewrite_append_flag", &["--append"], &["b.c", "a.c"]),
        ("rewrite_overwrite_flag", &["--overwrite"], &["b.c"]),
    ];

    for (case, flags, expected) in cases {
        let env = TestEnvironment::new(case)?;
        env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
        write_database(&env, "in1.json", &[compile(&env, "a.c")])?;
        write_database(&env, "in2.json", &[compile(&env, "b.c")])?;
        env.run_bear_success(&[VERB, "-i", "in1.json", "-o", "out.json"])?;
        let mut arguments = vec![VERB, "-i", "in2.json", "-o", "out.json"];
        arguments.extend_from_slice(flags);

        env.run_bear_success(&arguments)?;

        let files: Vec<_> = entries_of(&env, "out.json")?
            .iter()
            .filter_map(|entry| entry["file"].as_str().map(String::from))
            .collect();
        assert_eq!(files, expected, "case {case}");
    }
    Ok(())
}

fn in_place_database(env: &TestEnvironment, name: &str) -> Result<()> {
    env.create_source_files(&[("a.c", ""), ("b.c", ""), ("c.c", "")])?;
    let unrecognized = json!({ "directory": directory(env), "file": "c.c", "arguments": ["iccarm", "c.c"] });
    write_database(env, name, &[compile(env, "a.c"), unrecognized, compile(env, "b.c")])
}

fn assert_rewritten_in_place(env: &TestEnvironment, name: &str) -> Result<()> {
    let entries = entries_of(env, name)?;
    assert_eq!(entries, vec![compile(env, "a.c"), compile(env, "b.c")], "{entries:?}");
    Ok(())
}

// Requirements: output-append, input-compilation-database
#[test]
fn rewriting_the_default_output_in_place_does_not_merge_it_back() -> Result<()> {
    let env = TestEnvironment::new("rewrite_in_place_default")?;
    in_place_database(&env, "compile_commands.json")?;

    env.run_bear_success(&[VERB, "-i", "compile_commands.json"])?;

    assert_rewritten_in_place(&env, "compile_commands.json")
}

// Requirements: output-append, input-compilation-database
#[test]
fn rewriting_a_named_output_in_place_does_not_merge_it_back() -> Result<()> {
    let env = TestEnvironment::new("rewrite_in_place_named")?;
    in_place_database(&env, "db.json")?;

    env.run_bear_success(&[VERB, "-i", "./db.json", "-o", "db.json"])?;

    assert_rewritten_in_place(&env, "db.json")
}

// Requirements: output-append, input-compilation-database
#[test]
fn rewriting_in_place_with_overwrite_gives_the_same_result() -> Result<()> {
    let env = TestEnvironment::new("rewrite_in_place_overwrite")?;
    in_place_database(&env, "compile_commands.json")?;

    env.run_bear_success(&[VERB, "-i", "compile_commands.json", "--overwrite"])?;

    assert_rewritten_in_place(&env, "compile_commands.json")
}

// Requirements: output-append
#[test]
fn rewriting_into_another_file_still_merges_its_existing_content() -> Result<()> {
    let env = TestEnvironment::new("rewrite_other_output_merges")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    write_database(&env, "in.json", &[compile(&env, "a.c")])?;
    write_database(&env, "out.json", &[compile(&env, "b.c")])?;

    env.run_bear_success(&[VERB, "-i", "in.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![compile(&env, "a.c"), compile(&env, "b.c")]);
    Ok(())
}

fn cmake_entry(env: &TestEnvironment, file: &str, extra: &[&str]) -> Value {
    let mut arguments = vec!["gcc", "-c", file];
    arguments.extend_from_slice(extra);
    json!({ "directory": directory(env), "file": file, "arguments": arguments })
}

fn rewrite_with(env: &TestEnvironment, config: &str) -> Result<Vec<String>> {
    let config = env.create_config(config)?;
    env.run_bear_success(&["--config", config.to_str().unwrap(), VERB, "-i", "db.json", "-o", "out.json"])?;
    let mut files: Vec<String> = entries_of(env, "out.json")?
        .iter()
        .map(|entry| entry["file"].as_str().unwrap().to_string())
        .collect();
    files.sort();
    Ok(files)
}

fn vendored_database(env: &TestEnvironment) -> Result<()> {
    env.create_source_files(&[
        ("src/main.c", ""),
        ("src/gen_a.c", ""),
        ("third_party/zlib/inflate.c", ""),
        ("third_party/dep.c", ""),
    ])?;
    write_database(
        env,
        "db.json",
        &[
            cmake_entry(env, "src/main.c", &[]),
            cmake_entry(env, "src/gen_a.c", &[]),
            cmake_entry(env, "third_party/zlib/inflate.c", &[]),
            cmake_entry(env, "third_party/dep.c", &[]),
        ],
    )
}

// Requirements: output-header-entries, input-compilation-database
#[test]
fn siblings_synthesis_runs_on_a_database_bear_did_not_write() -> Result<()> {
    let env = TestEnvironment::new("rewrite_headers_siblings")?;
    env.create_source_files(&[("src/main.c", ""), ("src/util.h", "")])?;
    let donor = cmake_entry(&env, "src/main.c", &["-Wall"]);
    write_database(&env, "db.json", &[donor])?;

    let files = rewrite_with(&env, "schema: 5\nheaders:\n  from: siblings\n")?;

    assert_eq!(files, vec!["src/main.c", "src/util.h"]);
    let db = env.load_compilation_database("out.json")?;
    db.assert_contains(
        &CompilationEntryMatcher::new()
            .file("src/util.h")
            .directory(directory(&env))
            .arguments(["gcc", "-c", "src/util.h", "-Wall"].map(String::from).to_vec()),
    )?;
    Ok(())
}

// Requirements: output-header-entries, input-compilation-database
#[test]
fn dependency_file_synthesis_runs_on_a_database_bear_did_not_write() -> Result<()> {
    let env = TestEnvironment::new("rewrite_headers_dep_files")?;
    env.create_source_files(&[
        ("src/main.c", ""),
        ("src/util.h", ""),
        ("include/api.h", ""),
        ("src/other.h", ""),
        ("main.d", "main.o: src/main.c src/util.h include/api.h /usr/include/stdio.h\n"),
    ])?;
    let donor = cmake_entry(&env, "src/main.c", &["-MD", "-MF", "main.d", "-o", "main.o"]);
    write_database(&env, "db.json", &[donor])?;

    let files = rewrite_with(&env, "schema: 5\nheaders:\n  from: dependency-files\n")?;

    assert_eq!(files, vec!["include/api.h", "src/main.c", "src/util.h"]);
    let db = env.load_compilation_database("out.json")?;
    db.assert_contains(
        &CompilationEntryMatcher::new()
            .file("include/api.h")
            .directory(directory(&env))
            .arguments(["gcc", "-c", "include/api.h", "-MD", "-MF", "main.d"].map(String::from).to_vec()),
    )?;
    Ok(())
}

// Requirements: output-header-entries, input-compilation-database
#[test]
fn dependency_file_synthesis_reads_a_command_form_database_as_donors() -> Result<()> {
    let env = TestEnvironment::new("rewrite_headers_dep_files_command")?;
    env.create_source_files(&[
        ("src/main.c", ""),
        ("src/util.h", ""),
        ("main.d", "main.o: src/main.c src/util.h\n"),
    ])?;
    let donor = json!({
        "directory": directory(&env),
        "file": "src/main.c",
        "command": "gcc -c src/main.c -MD -MF main.d -o main.o"
    });
    write_database(&env, "db.json", &[donor])?;

    let files = rewrite_with(&env, "schema: 5\nheaders:\n  from: dependency-files\n")?;

    assert_eq!(files, vec!["src/main.c", "src/util.h"]);
    Ok(())
}

// Requirements: output-source-filter, input-compilation-database
#[test]
fn relative_include_and_exclude_rules_are_anchored_at_the_config_file() -> Result<()> {
    let env = TestEnvironment::new("rewrite_filter_relative_paths")?;
    vendored_database(&env)?;

    let files = rewrite_with(
        &env,
        "schema: 5\nfilter:\n  sources:\n    include: [./src]\n    exclude: [./third_party]\n",
    )?;

    assert_eq!(files, vec!["src/gen_a.c", "src/main.c"]);
    Ok(())
}

// Requirements: output-source-filter, input-compilation-database
#[test]
fn a_relative_exclude_alone_drops_the_vendored_tree() -> Result<()> {
    let env = TestEnvironment::new("rewrite_filter_relative_exclude")?;
    vendored_database(&env)?;

    let files = rewrite_with(&env, "schema: 5\nfilter:\n  sources:\n    exclude: [./third_party]\n")?;

    assert_eq!(files, vec!["src/gen_a.c", "src/main.c"]);
    Ok(())
}

// Requirements: output-source-filter, input-compilation-database
#[test]
fn a_bare_name_exclude_matches_at_any_depth() -> Result<()> {
    let env = TestEnvironment::new("rewrite_filter_bare_name")?;
    vendored_database(&env)?;

    let files = rewrite_with(&env, "schema: 5\nfilter:\n  sources:\n    exclude: [third_party]\n")?;

    assert_eq!(files, vec!["src/gen_a.c", "src/main.c"]);
    Ok(())
}

// Requirements: output-source-filter, input-compilation-database
#[test]
fn a_pattern_exclude_drops_the_matching_sources() -> Result<()> {
    let env = TestEnvironment::new("rewrite_filter_pattern")?;
    vendored_database(&env)?;

    let files = rewrite_with(&env, "schema: 5\nfilter:\n  sources:\n    exclude: ['gen_*.c']\n")?;

    assert_eq!(files, vec!["src/main.c", "third_party/dep.c", "third_party/zlib/inflate.c"]);
    Ok(())
}

// Requirements: output-source-filter, output-header-entries, input-compilation-database
#[test]
fn an_excluded_source_donates_no_header_entry() -> Result<()> {
    let env = TestEnvironment::new("rewrite_filter_and_siblings")?;
    env.create_source_files(&[
        ("src/main.c", ""),
        ("src/util.h", ""),
        ("third_party/zlib.c", ""),
        ("third_party/zlib.h", ""),
    ])?;
    write_database(
        &env,
        "db.json",
        &[cmake_entry(&env, "src/main.c", &[]), cmake_entry(&env, "third_party/zlib.c", &[])],
    )?;
    let config = "schema: 5\nheaders:\n  from: siblings\nfilter:\n  sources:\n    exclude: [./third_party]\n";

    let files = rewrite_with(&env, config)?;

    assert_eq!(files, vec!["src/main.c", "src/util.h"]);
    Ok(())
}

// Requirements: output-source-filter, output-header-entries, input-compilation-database
#[test]
fn an_excluded_source_donates_no_dependency_file_header() -> Result<()> {
    let env = TestEnvironment::new("rewrite_filter_and_dep_files")?;
    env.create_source_files(&[
        ("src/main.c", ""),
        ("src/util.h", ""),
        ("third_party/zlib.c", ""),
        ("third_party/zlib.h", ""),
        ("main.d", "main.o: src/main.c src/util.h\n"),
        ("zlib.d", "zlib.o: third_party/zlib.c third_party/zlib.h\n"),
    ])?;
    write_database(
        &env,
        "db.json",
        &[
            cmake_entry(&env, "src/main.c", &["-MF", "main.d"]),
            cmake_entry(&env, "third_party/zlib.c", &["-MF", "zlib.d"]),
        ],
    )?;
    let config =
        "schema: 5\nheaders:\n  from: dependency-files\nfilter:\n  sources:\n    exclude: [third_party]\n";

    let files = rewrite_with(&env, config)?;

    assert_eq!(files, vec!["src/main.c", "src/util.h"]);
    Ok(())
}
