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

    let result = env.run_bear(&["semantic", "-i", "events.json", "-o", "db.json"])?;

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
