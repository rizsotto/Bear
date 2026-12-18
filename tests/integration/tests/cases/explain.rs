// SPDX-License-Identifier: GPL-3.0-or-later

//! `bear explain` reading events and compilation databases.
//!
//! The sources are not created unless a test needs them: explain does not
//! run the missing-source check. The compilers are named `gcc`, `ls` and the
//! like, which need no lookup on this machine.

use crate::fixtures::*;
use anyhow::{Context, Result};
use serde_json::{Value, json};

const VERB: &str = "explain";

fn directory(env: &TestEnvironment) -> &str {
    env.test_dir().to_str().unwrap()
}

fn event(env: &TestEnvironment, executable: &str, arguments: &[&str], variables: Value) -> Value {
    json!({
        "executable": executable,
        "arguments": arguments,
        "working_dir": directory(env),
        "environment": variables,
    })
}

fn write_events(env: &TestEnvironment, name: &str, events: &[Value]) -> Result<()> {
    let lines: Vec<String> = events.iter().map(Value::to_string).collect();
    env.create_source_files(&[(name, &lines.join("\n"))])
}

fn gcc_event(env: &TestEnvironment, arguments: &[&str]) -> Value {
    event(env, "gcc", arguments, json!({}))
}

fn explain(env: &TestEnvironment, input: &str, extra: &[&str]) -> Result<String> {
    let mut arguments = vec![VERB, "-i", input];
    arguments.extend_from_slice(extra);
    let result = env.run_bear(&arguments)?;
    result.assert_success()?;
    Ok(result.stdout())
}

// Requirements: cli-explain-executions, cli-exit-codes
#[test]
fn a_compile_call_shows_the_family_the_arguments_and_the_entry() -> Result<()> {
    let env = TestEnvironment::new("explain_compile_call")?;
    write_events(&env, "events.json", &[gcc_event(&env, &["gcc", "-c", "src/a.c", "-o", "a.o"])])?;

    let result = explain(&env, "events.json", &[])?;

    assert!(result.contains("as gcc (by name)"), "{result}");
    assert!(result.contains("preprocessing..assembling"), "{result}");
    assert!(result.contains("stops at assembling"), "{result}");
    assert!(result.contains("yes: file src/a.c, output a.o"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn the_output_says_which_stages_did_not_run() -> Result<()> {
    let env = TestEnvironment::new("explain_stages_not_run")?;
    write_events(&env, "events.json", &[gcc_event(&env, &["gcc", "-c", "a.c"])])?;

    let result = explain(&env, "events.json", &[])?;

    assert!(result.contains("not run"), "{result}");
    assert!(result.contains("duplicate detection"), "{result}");
    assert!(result.contains("missing-source check"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn a_missing_source_is_still_an_entry() -> Result<()> {
    let env = TestEnvironment::new("explain_missing_source")?;
    write_events(&env, "events.json", &[gcc_event(&env, &["gcc", "-c", "not/here.c"])])?;

    let result = explain(&env, "events.json", &[])?;

    assert!(result.contains("yes: file not/here.c"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, recognition-ambiguous-name-probe
#[test]
#[cfg(unix)]
fn a_probe_names_how_an_ambiguous_compiler_was_recognized() -> Result<()> {
    let env = TestEnvironment::new("explain_probe")?;
    let script =
        "#!/bin/sh\necho 'cc (GCC) 12.2.0'\necho 'Copyright (C) 2022 Free Software Foundation, Inc.'\n";
    let cc = env.create_build_script("cc", script)?;
    let cc = cc.to_str().unwrap();
    write_events(&env, "events.json", &[event(&env, cc, &[cc, "-c", "src/a.c"], json!({}))])?;

    let result = explain(&env, "events.json", &[])?;

    assert!(result.contains("as gcc (probe: --version)"), "{result}");
    assert!(!result.contains("PATH of this run"), "{result}");
    assert!(result.contains("yes: file src/a.c"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, recognition-ambiguous-name-probe
#[test]
#[cfg(unix)]
fn a_probe_of_a_bare_name_says_the_path_is_the_one_of_this_run() -> Result<()> {
    let env = TestEnvironment::new("explain_probe_bare")?;
    let script =
        "#!/bin/sh\necho 'cc (GCC) 12.2.0'\necho 'Copyright (C) 2022 Free Software Foundation, Inc.'\n";
    env.create_build_script("cc", script)?;
    write_events(&env, "events.json", &[event(&env, "cc", &["cc", "-c", "a.c"], json!({}))])?;
    let path = format!("{}:{}", directory(&env), std::env::var("PATH")?);
    let mut command = env.command_bear();
    command.current_dir(env.test_dir()).env("PATH", path).args([VERB, "-i", "events.json"]);

    let result = command.output()?;

    let out = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success(), "{out}");
    assert!(out.contains("as gcc (probe: --version; PATH of this run)"), "{out}");
    Ok(())
}

// Requirements: cli-explain-executions, cli-input-from-another-machine
#[test]
fn an_ambiguous_name_is_assumed_without_local_lookups() -> Result<()> {
    let env = TestEnvironment::new("explain_no_local_lookups")?;
    write_events(&env, "events.json", &[event(&env, "cc", &["cc", "-c", "a.c"], json!({}))])?;

    let result = explain(&env, "events.json", &["--no-local-lookups"])?;

    assert!(result.contains("as clang (assumed, no local lookups)"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, cli-configuration-file
#[test]
fn a_configured_hint_is_named_as_the_reason() -> Result<()> {
    let env = TestEnvironment::new("explain_hint")?;
    let config = env.create_config("schema: 5\nrecognize:\n  - match: my-gcc.sh\n    as: gcc\n")?;
    write_events(&env, "events.json", &[event(&env, "my-gcc.sh", &["my-gcc.sh", "-c", "a.c"], json!({}))])?;

    let result = explain(&env, "events.json", &["--config", config.to_str().unwrap()])?;

    assert!(result.contains("as gcc (hint \"my-gcc.sh\")"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn a_flag_from_the_environment_names_its_variable() -> Result<()> {
    let env = TestEnvironment::new("explain_environment_flag")?;
    let call = event(&env, "gcc", &["gcc", "-c", "a.c"], json!({ "CPATH": "/opt/inc" }));
    write_events(&env, "events.json", &[call])?;

    let result = explain(&env, "events.json", &[])?;

    assert!(result.contains("/opt/inc"), "{result}");
    assert!(result.contains("from environment variable CPATH"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, output-source-filter
#[test]
fn a_source_exclude_rule_is_named_by_key_and_value() -> Result<()> {
    let env = TestEnvironment::new("explain_source_exclude")?;
    let config = env.create_config("schema: 5\nfilter:\n  sources:\n    exclude: [vendor]\n")?;
    write_events(&env, "events.json", &[gcc_event(&env, &["gcc", "-c", "vendor/v.c"])])?;

    let result = explain(&env, "events.json", &["--config", config.to_str().unwrap()])?;

    assert!(result.contains("dropped by filter.sources.exclude \"vendor\""), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, output-tool-filter
#[test]
fn a_tool_exclude_rule_is_named_by_key_and_value() -> Result<()> {
    let env = TestEnvironment::new("explain_tool_exclude")?;
    let config = env.create_config("schema: 5\nfilter:\n  tools:\n    exclude: [gcc]\n")?;
    write_events(&env, "events.json", &[gcc_event(&env, &["gcc", "-c", "a.c"])])?;

    let result = explain(&env, "events.json", &["--config", config.to_str().unwrap()])?;

    assert!(result.contains("dropped by filter.tools.exclude \"gcc\""), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn a_program_that_is_not_a_compiler_says_so() -> Result<()> {
    let env = TestEnvironment::new("explain_not_a_compiler")?;
    write_events(&env, "events.json", &[event(&env, "/bin/ls", &["ls", "-l"], json!({}))])?;

    let result = explain(&env, "events.json", &[])?;

    assert!(result.contains("not a compiler call"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, input-compilation-database
#[test]
fn a_database_entry_says_the_environment_is_not_recorded() -> Result<()> {
    let env = TestEnvironment::new("explain_database_entry")?;
    let entry = json!({ "directory": directory(&env), "file": "a.c", "arguments": ["gcc", "-c", "a.c"] });
    env.create_source_files(&[("db.json", &Value::Array(vec![entry]).to_string())])?;

    let result = explain(&env, "db.json", &[])?;

    assert!(result.contains("environment  not recorded"), "{result}");
    assert!(result.contains("yes: file a.c"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, input-compilation-database, recognition-compiler-launchers
#[test]
fn a_launcher_in_a_database_entry_is_named_as_dropped() -> Result<()> {
    let env = TestEnvironment::new("explain_launcher")?;
    let entry = json!({
        "directory": directory(&env),
        "file": "a.c",
        "arguments": ["ccache", "gcc", "-c", "a.c"],
    });
    env.create_source_files(&[("db.json", &Value::Array(vec![entry]).to_string())])?;

    let result = explain(&env, "db.json", &[])?;

    assert!(result.contains("launcher     ccache"), "{result}");
    assert!(result.contains("compiler     gcc as gcc"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn two_sources_give_two_entries() -> Result<()> {
    let env = TestEnvironment::new("explain_two_sources")?;
    write_events(&env, "events.json", &[gcc_event(&env, &["gcc", "-c", "a.c", "b.c"])])?;

    let result = explain(&env, "events.json", &[])?;

    assert!(result.contains("yes: file a.c"), "{result}");
    assert!(result.contains("yes: file b.c"), "{result}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn each_execution_gets_a_block_in_input_order() -> Result<()> {
    let env = TestEnvironment::new("explain_block_order")?;
    write_events(
        &env,
        "events.json",
        &[gcc_event(&env, &["gcc", "-c", "first.c"]), gcc_event(&env, &["gcc", "-c", "second.c"])],
    )?;

    let result = explain(&env, "events.json", &[])?;

    let first = result.find("file first.c").expect("first block");
    let second = result.find("file second.c").expect("second block");
    assert!(first < second, "{result}");
    assert_eq!(result.matches("execution ").count(), 2, "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, input-events-format
#[test]
fn events_on_standard_input_are_read() -> Result<()> {
    let env = TestEnvironment::new("explain_stdin")?;
    let input = gcc_event(&env, &["gcc", "-c", "a.c"]).to_string();

    let result = env.run_bear_with_stdin(&[VERB], input.as_bytes())?;

    result.assert_success()?;
    assert!(result.stdout().contains("yes: file a.c"), "{}", result.stdout());
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn a_command_after_the_separator_is_explained_in_the_current_directory() -> Result<()> {
    let env = TestEnvironment::new("explain_command")?;

    let result = env.run_bear(&[VERB, "--", "gcc", "-c", "a.c"])?;

    result.assert_success()?;
    let out = result.stdout();
    assert!(out.contains("as gcc (by name)"), "{out}");
    assert!(out.contains("yes: file a.c"), "{out}");
    // The tempdir may be reached through a symlink (/var -> /private/var on macOS).
    let line = out.lines().find(|line| line.starts_with("directory")).expect("a directory line");
    let shown = line.trim_start_matches("directory").trim();
    let (shown, expected) =
        (shown.trim_start_matches("/private"), directory(&env).trim_start_matches("/private"));
    assert_eq!(shown, expected, "{out}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn json_output_is_one_array_with_a_block_per_execution() -> Result<()> {
    let env = TestEnvironment::new("explain_json")?;
    write_events(
        &env,
        "events.json",
        &[gcc_event(&env, &["gcc", "-c", "a.c"]), event(&env, "/bin/ls", &["ls"], json!({}))],
    )?;

    let result = explain(&env, "events.json", &["--json"])?;

    let blocks: Value = serde_json::from_str(&result)?;
    let blocks = blocks.as_array().expect("an array");
    assert_eq!(blocks.len(), 2, "{result}");
    assert_eq!(blocks[0]["compiler"]["family"], "gcc", "{result}");
    assert_eq!(blocks[0]["outcome"]["entries"][0]["file"], "a.c", "{result}");
    assert_eq!(blocks[1]["outcome"]["kind"], "not-a-compiler-call", "{result}");
    Ok(())
}

// Requirements: cli-explain-executions, cli-exit-codes
#[test]
fn an_unreadable_input_is_an_error_not_an_explanation() -> Result<()> {
    let env = TestEnvironment::new("explain_missing_input")?;

    let result = env.run_bear(&[VERB, "-i", "nope.json"])?;

    result.assert_failure()?;
    assert!(result.stderr().contains("cannot read nope.json"), "{}", result.stderr());
    Ok(())
}

// Requirements: cli-explain-executions, cli-exit-codes
#[test]
fn the_exit_code_is_zero_whatever_happens_to_the_executions() -> Result<()> {
    let env = TestEnvironment::new("explain_exit_zero")?;
    let config = env.create_config("schema: 5\nfilter:\n  sources:\n    exclude: [vendor]\n")?;
    write_events(
        &env,
        "events.json",
        &[gcc_event(&env, &["gcc", "-c", "vendor/v.c"]), event(&env, "/bin/ls", &["ls"], json!({}))],
    )?;

    let result = env.run_bear(&[VERB, "-c", config.to_str().unwrap(), "-i", "events.json"])?;

    assert_eq!(result.exit_code(), Some(0), "{}", result.stderr());
    Ok(())
}

// Requirements: cli-explain-executions, cli-input-from-another-machine
#[test]
fn a_command_keeps_bears_environment_with_no_local_lookups() -> Result<()> {
    let env = TestEnvironment::new("explain_command_environment")?;
    let mut command = env.command_bear();
    command.current_dir(env.test_dir()).env("CPATH", "/opt/inc").args([
        VERB,
        "--no-local-lookups",
        "--",
        "gcc",
        "-c",
        "a.c",
    ]);

    let result = command.output()?;

    let out = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success(), "{out}");
    assert!(out.contains("from environment variable CPATH"), "{out}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn the_compiler_list_names_each_family() -> Result<()> {
    let env = TestEnvironment::new("explain_compilers")?;

    let result = env.run_bear(&[VERB, "--compilers"])?;

    result.assert_success()?;
    let out = result.stdout();
    assert!(out.contains("recognizes the following compilers"), "{out}");
    assert!(out.contains("GCC"), "{out}");
    assert!(out.contains("as gcc"), "{out}");
    Ok(())
}

// Requirements: cli-explain-executions
#[test]
fn the_compiler_list_reads_no_configuration_file() -> Result<()> {
    let env = TestEnvironment::new("explain_compilers_no_config")?;
    env.create_source_files(&[("bear.yml", "format:\n  paths: [unclosed\n")])?;

    let result = env.run_bear(&[VERB, "--compilers"])?;

    result.assert_success()?;
    Ok(())
}

// Requirements: cli-explain-executions, cli-configuration-file, cli-exit-codes
#[test]
fn the_compiler_list_rejects_a_named_file_and_an_override() -> Result<()> {
    let env = TestEnvironment::new("explain_compilers_rejects_config")?;
    env.create_source_files(&[("bear.yml", "schema: 5\n")])?;

    for arguments in [
        vec!["--config", "bear.yml", VERB, "--compilers"],
        vec![VERB, "--compilers", "--config", "bear.yml"],
        vec!["--set", "filter.missing_sources=keep", VERB, "--compilers"],
        vec![VERB, "--compilers", "--set", "filter.missing_sources=keep"],
    ] {
        let result = env.run_bear(&arguments)?;

        assert_eq!(result.exit_code(), Some(2), "case {arguments:?}: {}", result.stderr());
    }
    Ok(())
}

// Requirements: recognition-compiler-names
//
// `--compilers` is a pure static dump of the built-in recognition tables:
// dispatch happens before any input stream is opened, so the command must
// exit promptly even with stdin left open and undrained. Spawned directly
// (rather than through `run_bear`, whose `Command::output` already closes
// stdin) so an accidental stdin read on this path would show up here as a
// hang, not as a false pass.
#[test]
fn the_compiler_list_does_not_block_on_stdin() -> Result<()> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let env = TestEnvironment::new("explain_compilers_stdin")?;

    let mut child = Command::new(env.bear_path())
        .current_dir(env.test_dir())
        .args([VERB, "--compilers"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    // Keep the write end of stdin open for the whole wait: never written
    // to, never dropped. If the dispatcher read from it, this test would
    // hang instead of the process exiting on its own.
    let _stdin = child.stdin.take().context("stdin is piped")?;

    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("bear explain --compilers did not exit within 5s; it must not block on stdin");
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    assert!(status.success(), "bear explain --compilers must exit successfully");

    let mut stdout = String::new();
    child.stdout.take().context("stdout is piped")?.read_to_string(&mut stdout)?;

    assert!(stdout.contains("recognizes the following compilers"), "missing banner in stdout: {stdout}");
    assert!(stdout.contains("GCC"), "missing GCC entry in stdout: {stdout}");
    assert!(stdout.contains("as gcc"), "missing gcc alias in stdout: {stdout}");

    Ok(())
}
