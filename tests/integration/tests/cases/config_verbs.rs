// SPDX-License-Identifier: GPL-3.0-or-later

//! The `config` verbs. None of them runs a build.

use crate::fixtures::infrastructure::TestEnvironment;
use anyhow::Result;

fn files_in(env: &TestEnvironment) -> Result<Vec<String>> {
    let mut names = std::fs::read_dir(env.test_dir())?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    Ok(names)
}

// Requirements: cli-starter-configuration, cli-exit-codes
#[test]
fn init_prints_the_starter_file_and_writes_nothing() -> Result<()> {
    let env = TestEnvironment::new("config_init_prints")?;
    let before = files_in(&env)?;

    let result = env.run_bear(&["config", "init"])?;

    result.assert_success()?;
    assert!(result.stdout().starts_with("schema: 5\n"), "stdout: {}", result.stdout());
    assert!(result.stdout().contains("# filter:"), "stdout: {}", result.stdout());
    assert_eq!(files_in(&env)?, before);
    Ok(())
}

// Requirements: cli-starter-configuration
#[test]
fn init_output_is_a_usable_configuration_file() -> Result<()> {
    let env = TestEnvironment::new("config_init_usable")?;
    let starter = env.run_bear_success(&["config", "init"])?.stdout();
    std::fs::write(env.test_dir().join("bear.yml"), starter)?;
    std::fs::write(env.test_dir().join("events.json"), "")?;

    let result = env.run_bear(&["rewrite", "-i", "events.json", "-o", "db.json"])?;

    result.assert_success()?;
    Ok(())
}

// Requirements: cli-starter-configuration
#[test]
fn init_reads_no_configuration_file() -> Result<()> {
    let env = TestEnvironment::new("config_init_reads_no_file")?;
    std::fs::write(env.test_dir().join("bear.yml"), "schema: 5\nnot_a_key: 1\n")?;

    let result = env.run_bear(&["config", "init"])?;

    result.assert_success()?;
    assert!(result.stdout().starts_with("schema: 5\n"));
    Ok(())
}

// Requirements: cli-starter-configuration, cli-exit-codes
#[test]
fn init_rejects_a_configuration_file_and_an_override() -> Result<()> {
    let env = TestEnvironment::new("config_init_rejects_options")?;
    let cases: [&[&str]; 4] = [
        &["-c", "x.yml", "config", "init"],
        &["--set", "a=1", "config", "init"],
        &["config", "-c", "x.yml", "init"],
        &["config", "init", "-c", "x.yml"],
    ];

    for arguments in cases {
        let result = env.run_bear(arguments)?;

        result.assert_failure()?;
        assert_eq!(result.exit_code(), Some(2), "case: {arguments:?}");
        assert!(result.stdout().is_empty(), "case: {arguments:?}");
    }
    Ok(())
}

/// Runs `bear` in `dir` with no log setting, so standard error holds only
/// what Bear prints on purpose.
fn run_in(env: &TestEnvironment, dir: &std::path::Path, args: &[&str]) -> Result<std::process::Output> {
    let mut command = env.command_bear();
    Ok(command.current_dir(dir).env_remove("RUST_LOG").args(args).output()?)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

// Requirements: cli-effective-configuration, cli-exit-codes
#[test]
fn show_without_a_file_prints_the_defaults() -> Result<()> {
    let env = TestEnvironment::new("config_show_defaults")?;
    let before = files_in(&env)?;

    let result = run_in(&env, env.test_dir(), &["config", "show"])?;

    assert!(result.status.success());
    assert_eq!(text(&result.stderr), "");
    let stdout = text(&result.stdout);
    assert!(stdout.starts_with("# file: none (built-in defaults)\nschema: 5\n"), "stdout: {stdout}");
    assert!(stdout.contains("  missing_sources: drop"), "stdout: {stdout}");
    assert!(stdout.lines().filter(|line| line.contains("missing_sources")).all(|l| l.ends_with("# default")));
    assert!(stdout.contains("  # tools: none\n"), "stdout: {stdout}");
    assert!(stdout.contains("# headers: off\n"), "stdout: {stdout}");
    assert_eq!(files_in(&env)?, before);
    Ok(())
}

// Requirements: cli-effective-configuration
#[test]
fn show_marks_defaults_and_overrides_and_names_the_file() -> Result<()> {
    let env = TestEnvironment::new("config_show_marks")?;
    std::fs::write(
        env.test_dir().join("bear.yml"),
        "schema: 5\nfilter:\n  sources:\n    exclude: [\"moc_*.cpp\"]\n",
    )?;

    let result = run_in(&env, env.test_dir(), &["--set", "filter.duplicates=[file]", "config", "show"])?;

    assert!(result.status.success());
    assert_eq!(text(&result.stderr), "");
    let stdout = text(&result.stdout);
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("# file: ./bear.yml (found in the current directory)"));
    assert!(lines.next().is_some_and(|line| line.starts_with("# relative paths start from: ")), "{stdout}");
    let has = |expected: &str| {
        stdout.lines().any(|line| line.split_whitespace().collect::<Vec<_>>().join(" ") == expected)
    };
    assert!(has("duplicates: [file] # --set"), "stdout: {stdout}");
    assert!(has("missing_sources: drop # default"), "stdout: {stdout}");
    assert!(has("exclude: [\"moc_*.cpp\"]"), "stdout: {stdout}");
    assert!(!stdout.contains("# sources: none"), "stdout: {stdout}");
    Ok(())
}

// Requirements: cli-effective-configuration
#[test]
fn show_names_a_file_found_in_a_parent_directory() -> Result<()> {
    let env = TestEnvironment::new("config_show_parent")?;
    std::fs::write(env.test_dir().join("bear.yml"), "schema: 5\n")?;
    let child = env.test_dir().join("build");
    std::fs::create_dir(&child)?;

    let result = run_in(&env, &child, &["config", "show"])?;

    assert!(result.status.success());
    let stdout = text(&result.stdout);
    assert!(
        stdout.starts_with("# file: ../bear.yml (found walking up from the current directory)\n"),
        "stdout: {stdout}"
    );
    Ok(())
}

// Requirements: cli-effective-configuration
#[test]
fn show_names_a_file_given_on_the_command_line() -> Result<()> {
    let env = TestEnvironment::new("config_show_named")?;
    std::fs::write(env.test_dir().join("other.yml"), "schema: 5\n")?;

    let after = run_in(&env, env.test_dir(), &["config", "show", "-c", "other.yml"])?;
    let before = run_in(&env, env.test_dir(), &["-c", "other.yml", "config", "show"])?;

    for result in [after, before] {
        assert!(result.status.success());
        let stdout = text(&result.stdout);
        assert!(stdout.starts_with("# file: other.yml (named with --config)\n"), "stdout: {stdout}");
    }
    Ok(())
}

// Requirements: cli-effective-configuration
#[test]
fn show_output_is_a_usable_configuration_file() -> Result<()> {
    let env = TestEnvironment::new("config_show_round_trip")?;
    std::fs::write(
        env.test_dir().join("bear.yml"),
        "schema: 5\nrecognize:\n  - {match: my-gcc.sh, as: gcc}\nfilter:\n  tools: {exclude: [nvcc]}\n  sources:\n    exclude: [\"moc_*.cpp\"]\n",
    )?;
    let first = env.run_bear_success(&["config", "show"])?.stdout();
    std::fs::write(env.test_dir().join("shown.yml"), &first)?;

    let result = env.run_bear_success(&["-c", "shown.yml", "config", "show"])?;

    let body = |text: &str| {
        text.lines()
            .filter(|line| !line.starts_with("# file:") && !line.starts_with("# relative"))
            .map(|line| {
                if line.starts_with('#') { line } else { line.split("  #").next().unwrap_or(line).trim_end() }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(body(&result.stdout()), body(&first));
    Ok(())
}

// Requirements: cli-effective-configuration, cli-exit-codes, cli-diagnostic-format
#[test]
fn show_rejects_a_file_it_cannot_use() -> Result<()> {
    let env = TestEnvironment::new("config_show_broken")?;
    std::fs::write(env.test_dir().join("bear.yml"), "schema: 5\nfilter:\n  missing_source: drop\n")?;

    let result = run_in(&env, env.test_dir(), &["config", "show"])?;

    assert!(!result.status.success());
    assert_eq!(text(&result.stdout), "");
    let stderr = text(&result.stderr);
    assert!(stderr.starts_with("bear: error: "), "stderr: {stderr}");
    assert!(stderr.contains("bear.yml"), "stderr: {stderr}");
    assert!(stderr.contains("filter.missing_source"), "stderr: {stderr}");
    assert!(stderr.contains("did you mean `missing_sources`"), "stderr: {stderr}");
    Ok(())
}

// Requirements: cli-effective-configuration, cli-exit-codes
#[test]
fn show_rejects_a_compiler_spelling_and_a_launcher() -> Result<()> {
    let env = TestEnvironment::new("config_show_spelling")?;
    let cases = [
        ("schema: 5\nrecognize:\n  - {match: my-cc, as: not-a-compiler}\n", "not-a-compiler"),
        ("schema: 5\nfilter:\n  tools: {exclude: [ccache]}\n", "ccache"),
    ];

    for (file, word) in cases {
        std::fs::write(env.test_dir().join("bear.yml"), file)?;

        let result = run_in(&env, env.test_dir(), &["config", "show"])?;

        assert!(!result.status.success(), "case: {file}");
        assert_eq!(text(&result.stdout), "", "case: {file}");
        assert!(text(&result.stderr).contains(word), "case: {file}");
    }
    Ok(())
}

// Requirements: cli-effective-configuration, cli-exit-codes
#[test]
fn show_needs_the_configuration_to_load_before_it_prints() -> Result<()> {
    let env = TestEnvironment::new("config_show_bad_set")?;

    let result = run_in(&env, env.test_dir(), &["--set", "filter.nope=1", "config", "show"])?;

    assert!(!result.status.success());
    assert_eq!(text(&result.stdout), "");
    assert!(text(&result.stderr).contains("filter.nope"));
    Ok(())
}

// Requirements: cli-effective-configuration, output-path-format
#[test]
fn show_prints_the_remap_rules_or_says_there_are_none() -> Result<()> {
    let env = TestEnvironment::new("config_show_remap")?;
    let from = serde_json::to_string(env.test_dir().join("container").to_str().unwrap())?;
    let without = run_in(&env, env.test_dir(), &["config", "show"])?;
    std::fs::write(
        env.test_dir().join("bear.yml"),
        format!("schema: 5\nentry:\n  paths:\n    remap: [{{from: {from}, to: .}}]\n"),
    )?;

    let with = run_in(&env, env.test_dir(), &["config", "show"])?;

    assert!(text(&without.stdout).contains("  # paths: none\n"), "stdout: {}", text(&without.stdout));
    let stdout = text(&with.stdout);
    assert!(with.status.success(), "stderr: {}", text(&with.stderr));
    assert!(stdout.contains("    remap:\n      - {from: "), "stdout: {stdout}");
    assert!(!stdout.contains("# paths: none"), "stdout: {stdout}");
    Ok(())
}

// Requirements: cli-starter-configuration, output-path-format
#[test]
fn init_names_the_remap_key() -> Result<()> {
    let env = TestEnvironment::new("config_init_remap")?;

    let result = env.run_bear_success(&["config", "init"])?;

    assert!(result.stdout().contains("#   paths: {remap: [{from: /src, to: .}]}"), "{}", result.stdout());
    Ok(())
}
