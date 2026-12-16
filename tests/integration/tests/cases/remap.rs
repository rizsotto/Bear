// SPDX-License-Identifier: GPL-3.0-or-later

//! Path remapping: a database recorded in one place, used in another.
//!
//! The "container" is a folder in the test directory. A config file in the
//! test directory maps it to `.`, which is the test directory itself. The
//! compilers are named `gcc`, which needs no lookup on this machine.

use crate::fixtures::*;
use anyhow::Result;
use serde_json::{Value, json};
use std::path::PathBuf;

const VERB: &str = "rewrite";

fn container(env: &TestEnvironment) -> PathBuf {
    env.test_dir().join("container")
}

fn text(path: PathBuf) -> String {
    path.to_str().unwrap().to_string()
}

fn recorded(env: &TestEnvironment, name: &str) -> Value {
    let (directory, file, output) =
        (container(env).join("build"), container(env).join(name), container(env).join("build").join("a.o"));
    let (file, output) = (text(file), text(output));
    json!({
        "directory": text(directory),
        "file": file,
        "arguments": ["gcc", "-I/src/include", "-c", file, "-o", output],
        "output": output
    })
}

fn relocated(env: &TestEnvironment, name: &str) -> Value {
    let (directory, file, output) =
        (env.test_dir().join("build"), env.test_dir().join(name), env.test_dir().join("build").join("a.o"));
    let (file, output) = (text(file), text(output));
    json!({
        "directory": text(directory),
        "file": file,
        "arguments": ["gcc", "-I/src/include", "-c", file, "-o", output],
        "output": output
    })
}

fn write_database(env: &TestEnvironment, name: &str, entries: &[Value]) -> Result<()> {
    env.create_source_files(&[(name, &Value::Array(entries.to_vec()).to_string())])
}

fn entries_of(env: &TestEnvironment, name: &str) -> Result<Vec<Value>> {
    Ok(env.load_compilation_database(name)?.entries().to_vec())
}

/// A committed configuration: the container folder becomes the folder of the file.
fn committed(env: &TestEnvironment) -> Result<String> {
    let from = serde_json::to_string(container(env).to_str().unwrap())?;
    let config = env.create_config(&format!(
        "schema: 5\nentry:\n  paths:\n    remap:\n      - from: {from}\n        to: .\n"
    ))?;
    Ok(text(config))
}

// Requirements: output-path-format
#[test]
fn rewriting_on_the_host_moves_directory_file_output_and_the_paths_in_arguments() -> Result<()> {
    let env = TestEnvironment::new("remap_two_step")?;
    write_database(&env, "raw.json", &[recorded(&env, "a.c")])?;
    let config = committed(&env)?;

    env.run_bear_success(&["-c", &config, VERB, "--no-local-lookups", "-i", "raw.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![relocated(&env, "a.c")]);
    Ok(())
}

// Requirements: output-path-format
#[test]
fn a_path_outside_the_rule_is_unchanged() -> Result<()> {
    let env = TestEnvironment::new("remap_outside")?;
    let mut entry = recorded(&env, "a.c");
    let elsewhere = text(env.test_dir().join("elsewhere"));
    entry["directory"] = json!(elsewhere);
    write_database(&env, "raw.json", &[entry])?;
    let config = committed(&env)?;

    env.run_bear_success(&["-c", &config, VERB, "--no-local-lookups", "-i", "raw.json", "-o", "out.json"])?;

    let result = entries_of(&env, "out.json")?;
    assert_eq!(result[0]["directory"], json!(elsewhere));
    Ok(())
}

// Requirements: output-path-format
#[test]
fn the_host_step_merges_into_an_existing_database() -> Result<()> {
    let env = TestEnvironment::new("remap_two_step_append")?;
    write_database(&env, "raw.json", &[recorded(&env, "a.c"), recorded(&env, "b.c")])?;
    write_database(&env, "out.json", &[relocated(&env, "a.c"), relocated(&env, "old.c")])?;
    let config = committed(&env)?;

    env.run_bear_success(&["-c", &config, VERB, "--no-local-lookups", "-i", "raw.json", "-o", "out.json"])?;

    let files: Vec<_> = entries_of(&env, "out.json")?.iter().map(|e| e["file"].clone()).collect();
    let expected: Vec<_> =
        ["a.c", "b.c", "old.c"].iter().map(|n| json!(text(env.test_dir().join(n)))).collect();
    assert_eq!(files.len(), 3, "{files:?}");
    for file in expected {
        assert!(files.contains(&file), "{file} not in {files:?}");
    }
    Ok(())
}

// Requirements: output-path-format, output-source-filter
#[test]
fn the_missing_source_check_sees_the_paths_before_remapping() -> Result<()> {
    let env = TestEnvironment::new("remap_after_existence_check")?;
    env.create_source_files(&[("container/a.c", "")])?;
    write_database(&env, "raw.json", &[recorded(&env, "a.c"), recorded(&env, "gone.c")])?;
    let config = committed(&env)?;

    env.run_bear_success(&["-c", &config, VERB, "-i", "raw.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![relocated(&env, "a.c")]);
    Ok(())
}

// Requirements: output-path-format, cli-effective-configuration
#[test]
fn a_one_off_rule_with_an_absolute_replacement_works_in_one_step() -> Result<()> {
    let env = TestEnvironment::new("remap_set")?;
    env.create_source_files(&[("container/a.c", "")])?;
    write_database(&env, "raw.json", &[recorded(&env, "a.c")])?;
    let rule = format!(
        "entry.paths.remap=[{{from: {}, to: {}}}]",
        serde_json::to_string(container(&env).to_str().unwrap())?,
        serde_json::to_string(env.test_dir().to_str().unwrap())?
    );

    env.run_bear_success(&["--set", &rule, VERB, "-i", "raw.json", "-o", "out.json"])?;

    assert_eq!(entries_of(&env, "out.json")?, vec![relocated(&env, "a.c")]);
    Ok(())
}

// Requirements: output-path-format
#[test]
fn remap_with_appending_to_a_non_empty_database_fails_before_any_work() -> Result<()> {
    let env = TestEnvironment::new("remap_append_rejected")?;
    env.create_source_files(&[("container/a.c", "")])?;
    write_database(&env, "raw.json", &[recorded(&env, "a.c")])?;
    write_database(&env, "out.json", &[relocated(&env, "old.c")])?;
    let before = std::fs::read_to_string(env.test_dir().join("out.json"))?;
    let config = committed(&env)?;

    let result = env.run_bear_failure(&["-c", &config, VERB, "-i", "raw.json", "-o", "out.json"])?;

    let stderr = result.stderr();
    assert!(stderr.contains("entry.paths.remap"), "{stderr}");
    assert!(stderr.contains("--overwrite") && stderr.contains("--no-local-lookups"), "{stderr}");
    assert_eq!(std::fs::read_to_string(env.test_dir().join("out.json"))?, before);
    Ok(())
}

// Requirements: output-path-format
#[test]
fn remap_with_overwriting_or_an_empty_or_missing_database_is_fine() -> Result<()> {
    let env = TestEnvironment::new("remap_append_allowed")?;
    env.create_source_files(&[("container/a.c", "")])?;
    write_database(&env, "raw.json", &[recorded(&env, "a.c")])?;
    let config = committed(&env)?;
    write_database(&env, "existing.json", &[relocated(&env, "old.c")])?;
    write_database(&env, "empty.json", &[])?;
    // (output, extra flags)
    let cases: [(&str, &[&str]); 3] =
        [("existing.json", &["--overwrite"]), ("empty.json", &[]), ("missing.json", &[])];

    for (output, extra) in cases {
        let mut args = vec!["-c", config.as_str(), VERB, "-i", "raw.json", "-o", output];
        args.extend(extra);

        env.run_bear_success(&args)?;

        assert_eq!(entries_of(&env, output)?, vec![relocated(&env, "a.c")], "case: {output}");
    }
    Ok(())
}

// Requirements: output-path-format
#[test]
fn a_relative_prefix_is_a_configuration_error() -> Result<()> {
    let env = TestEnvironment::new("remap_relative_from")?;
    write_database(&env, "raw.json", &[recorded(&env, "a.c")])?;
    let config =
        env.create_config("schema: 5\nentry:\n  paths:\n    remap:\n      - {from: src, to: /x}\n")?;

    let result =
        env.run_bear_failure(&["-c", config.to_str().unwrap(), VERB, "-i", "raw.json", "-o", "out.json"])?;

    let stderr = result.stderr();
    assert!(stderr.contains("config.yml") && stderr.contains("entry.paths.remap[0]"), "{stderr}");
    assert!(!env.test_dir().join("out.json").exists());
    Ok(())
}
