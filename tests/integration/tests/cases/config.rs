// SPDX-License-Identifier: GPL-3.0-or-later

//! Configuration tests for Bear integration
//!
//! These tests verify that Bear correctly handles configuration files
//! and applies filtering rules, adapted to Bear's actual configuration format.

use crate::fixtures::constants::*;
use crate::fixtures::infrastructure::*;
use anyhow::Result;

/// Test basic configuration file loading
/// Verifies Bear can load a valid configuration file
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn basic_config_loading() -> Result<()> {
    let env = TestEnvironment::new("basic_config")?;

    // Create source file
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let build_commands = format!("{} -c test.c", COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Create basic valid config
    let config = r#"
schema: 5

intercept:
  mode: preload

filter:
  missing_sources: drop

entry:
  paths:
    directory: as-is
    file: as-is
"#;

    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    // Run bear with config
    let _output = env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Verify the compilation database was created
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    // Verify the entry contains the expected compilation command
    let expected_args = vec![COMPILER_C_PATH.to_string(), "-c".to_string(), "test.c".to_string()];

    let matcher = CompilationEntryMatcher::new()
        .file("test.c")
        .directory(env.test_dir().to_str().unwrap())
        .arguments(expected_args);

    db.assert_contains(&matcher)?;

    Ok(())
}

/// Test tool exclusion
/// Verifies that tools listed in filter.tools.exclude are dropped
// Requirements: output-tool-filter
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_compiler_cxx, has_executable_shell))]
fn tool_exclude_drops_the_excluded_compiler() -> Result<()> {
    let env = TestEnvironment::new("tool_exclude_compiler")?;

    // Create source files for both C and C++
    env.create_source_files(&[
        ("source.c", "int main() { return 0; }"),
        ("source.cpp", "int main() { return 0; }"),
    ])?;

    let build_commands = format!("{} -c source.c\n{} -c source.cpp", COMPILER_C_PATH, COMPILER_CXX_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Exclude the C++ compiler by name: a path item matches only that path,
    // and a compiler wrapper (as in a Nix sandbox) records the real
    // compiler's path, not the wrapper's.
    let cxx = std::path::Path::new(COMPILER_CXX_PATH).file_name().unwrap().to_str().unwrap();
    let config = format!(
        r#"
schema: 5

intercept:
  mode: preload

filter:
  tools:
    exclude: ["{cxx}"]
  missing_sources: drop
"#
    );

    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    // Run bear with config
    let _output = env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Should only capture C compiler invocation, not C++
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    // Verify the entry contains the expected C compilation command
    let expected_args = vec![COMPILER_C_PATH.to_string(), "-c".to_string(), "source.c".to_string()];

    let matcher = CompilationEntryMatcher::new()
        .file("source.c")
        .directory(env.test_dir().to_str().unwrap())
        .arguments(expected_args);

    db.assert_contains(&matcher)?;

    Ok(())
}

/// Writes `events.json` with one compile event per `(executable, arguments)` pair,
/// run from the test directory.
fn write_tool_events(env: &TestEnvironment, calls: &[(&str, &[&str])]) -> Result<()> {
    use serde_json::json;

    let directory = env.test_dir().to_str().unwrap().to_string();
    let events: Vec<String> = calls
        .iter()
        .map(|(executable, arguments)| {
            json!({
                "executable": executable,
                "arguments": arguments,
                "working_dir": directory,
                "environment": {}
            })
            .to_string()
        })
        .collect();
    env.create_source_files(&[("events.json", &(events.join("\n") + "\n"))])
}

fn replay_with_excluded_tool(env: &TestEnvironment, extra: &[&str]) -> Result<()> {
    let config_path = env.create_config("schema: 5\n\nfilter:\n  tools:\n    exclude: [nvcc]\n")?;
    let mut args = vec!["--config", config_path.to_str().unwrap()];
    args.extend(["semantic", "--input", "events.json", "--output", "compile_commands.json"]);
    args.extend(extra);
    env.run_bear_success(&args)?;
    Ok(())
}

/// An excluded tool loses its entries, whatever the directory it ran from.
// Requirements: output-tool-filter
#[test]
fn tool_exclude_drops_the_entries_of_the_named_tool() -> Result<()> {
    let env = TestEnvironment::new("tool_exclude_named")?;
    env.create_source_files(&[("a.c", ""), ("k.cu", "")])?;
    write_tool_events(
        &env,
        &[
            ("/usr/bin/gcc", &["gcc", "-c", "a.c"]),
            ("/usr/local/cuda/bin/nvcc", &["/usr/local/cuda/bin/nvcc", "-c", "k.cu"]),
        ],
    )?;

    replay_with_excluded_tool(&env, &[])?;

    let result = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(files_in(&result), ["a.c"]);
    Ok(())
}

/// The tool of `ccache nvcc -c k.cu` is the compiler after the launcher.
// Requirements: output-tool-filter
#[test]
fn tool_exclude_drops_the_compiler_behind_a_launcher() -> Result<()> {
    let env = TestEnvironment::new("tool_exclude_launcher")?;
    env.create_source_files(&[("a.c", ""), ("k.cu", "")])?;
    write_tool_events(
        &env,
        &[("/usr/bin/gcc", &["gcc", "-c", "a.c"]), ("/usr/bin/ccache", &["ccache", "nvcc", "-c", "k.cu"])],
    )?;

    replay_with_excluded_tool(&env, &[])?;

    let result = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(files_in(&result), ["a.c"]);
    Ok(())
}

/// An entry already in the database passes the list like a new one.
// Requirements: output-tool-filter, output-append
#[test]
fn tool_exclude_drops_an_appended_entry_of_the_excluded_tool() -> Result<()> {
    let env = TestEnvironment::new("tool_exclude_append")?;
    env.create_source_files(&[("a.c", ""), ("old.c", ""), ("old.cu", "")])?;
    write_tool_events(&env, &[("/usr/bin/gcc", &["gcc", "-c", "a.c"])])?;
    let directory = env.test_dir().to_str().unwrap().to_string();
    let existing = serde_json::json!([
        {"directory": directory, "file": "old.c", "arguments": ["gcc", "-c", "old.c"]},
        {"directory": directory, "file": "old.cu", "arguments": ["/opt/cuda/bin/nvcc", "-c", "old.cu"]},
    ]);
    env.create_source_files(&[("compile_commands.json", &existing.to_string())])?;

    replay_with_excluded_tool(&env, &["--append"])?;

    let result = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(files_in(&result), ["a.c", "old.c"]);
    Ok(())
}

/// Test source file filtering
/// Verifies filter.missing_sources configuration option
// Requirements: output-missing-source-filter
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn source_file_filtering() -> Result<()> {
    let env = TestEnvironment::new("source_filtering")?;

    // Create only one source file (the other will be missing)
    env.create_source_files(&[("existing.c", "int main() { return 0; }")])?;

    let build_commands = format!(
        "{} -c existing.c\n{} -c nonexistent.c 2>/dev/null || true",
        COMPILER_C_PATH, COMPILER_C_PATH
    );
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Config to include only existing source files
    let config = r#"
schema: 5

intercept:
  mode: preload

filter:
  missing_sources: drop
"#;

    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let _output = env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Only existing.c should be in the output
    let db = env.load_compilation_database("compile_commands.json")?;

    let expected_args = vec![COMPILER_C_PATH.to_string(), "-c".to_string(), "existing.c".to_string()];

    let matcher = CompilationEntryMatcher::new()
        .file("existing.c")
        .directory(env.test_dir().to_str().unwrap())
        .arguments(expected_args);

    db.assert_contains(&matcher)?;
    db.assert_count(1)?;
    assert!(
        !db.entries().iter().any(|entry| entry["file"] == "nonexistent.c"),
        "nonexistent.c must be dropped: {:?}",
        db.entries()
    );

    Ok(())
}

/// Writes `events.json` with one compile event per source, run from the test directory.
#[cfg(target_family = "unix")]
fn write_compile_events(env: &TestEnvironment, sources: &[&str]) -> Result<()> {
    use serde_json::json;

    let directory = env.test_dir().to_str().unwrap().to_string();
    let events: Vec<String> = sources
        .iter()
        .map(|source| {
            json!({
                "executable": "gcc",
                "arguments": ["gcc", "-c", source],
                "working_dir": directory,
                "environment": {}
            })
            .to_string()
        })
        .collect();
    env.create_source_files(&[("events.json", &(events.join("\n") + "\n"))])
}

fn files_in(db: &CompilationDatabase) -> Vec<String> {
    let mut files: Vec<String> =
        db.entries().iter().filter_map(|entry| entry["file"].as_str().map(String::from)).collect();
    files.sort();
    files
}

/// With no setting, the option is on: the entry for the missing file is dropped.
/// With the option off, both entries stay.
// Requirements: output-missing-source-filter
#[test]
#[cfg(target_family = "unix")]
fn missing_source_filter_default_on_and_switchable() -> Result<()> {
    let cases: Vec<(&str, Option<&str>, Vec<&str>)> = vec![
        ("no setting", None, vec!["existing.c"]),
        ("option on", Some("drop"), vec!["existing.c"]),
        ("option off", Some("keep"), vec!["existing.c", "missing.c"]),
    ];

    for (name, setting, expected) in cases {
        let env = TestEnvironment::new("missing_source_switch")?;
        env.create_source_files(&[("existing.c", "int main(void) { return 0; }")])?;
        write_compile_events(&env, &["existing.c", "missing.c"])?;
        let mut args = vec!["semantic", "--input", "events.json", "--output", "compile_commands.json"];
        let config_path;
        if let Some(value) = setting {
            let config = format!("schema: 5\n\nfilter:\n  missing_sources: {value}\n");
            config_path = env.create_config(&config)?;
            args.splice(0..0, ["--config", config_path.to_str().unwrap()]);
        }

        env.run_bear_success(&args)?;

        let result = env.load_compilation_database("compile_commands.json")?;
        assert_eq!(files_in(&result), expected, "case: {name}");
    }

    Ok(())
}

/// A relative `file` is checked against the entry's directory, not Bear's own directory.
// Requirements: output-missing-source-filter
#[test]
#[cfg(target_family = "unix")]
fn missing_source_filter_resolves_relative_file_against_directory() -> Result<()> {
    let env = TestEnvironment::new("missing_source_relative")?;
    // The file exists only under `project/`, and Bear runs in the parent.
    env.create_source_files(&[("project/inside.c", "int main(void) { return 0; }")])?;
    let directory = env.test_dir().join("project");
    let event = serde_json::json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", "inside.c"],
        "working_dir": directory.to_str().unwrap(),
        "environment": {}
    });
    env.create_source_files(&[("events.json", &event.to_string())])?;

    env.run_bear_success(&["semantic", "--input", "events.json", "--output", "compile_commands.json"])?;

    let result = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(files_in(&result), ["inside.c"]);

    Ok(())
}

/// When invalid and missing-source drops empty the database, one ERROR says so
/// and names both causes. The invalid entry also has its own ERROR.
// Requirements: output-missing-source-filter, output-json-compilation-database
#[test]
#[cfg(target_family = "unix")]
fn empty_database_from_invalid_and_missing_entries_reports_one_error() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("empty_invalid_and_missing")?;
    let invalid = json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", "bogus.c"],
        "working_dir": "",
        "environment": {}
    });
    let missing = json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", "missing.c"],
        "working_dir": env.test_dir().to_str().unwrap(),
        "environment": {}
    });
    // The invalid entry's source exists, so the source filter keeps it for validation to drop.
    env.create_source_files(&[("events.json", &format!("{invalid}\n{missing}\n")), ("bogus.c", "")])?;

    let output =
        env.run_bear_success(&["semantic", "--input", "events.json", "--output", "compile_commands.json"])?;

    env.load_compilation_database("compile_commands.json")?.assert_count(0)?;
    let errors: Vec<String> = output
        .stderr()
        .lines()
        .filter(|l| l.contains("ERROR") && l.contains("Compilation database is empty"))
        .map(String::from)
        .collect();
    assert_eq!(errors.len(), 1, "expected exactly one empty-database ERROR line; got: {errors:?}");
    assert!(
        output.stderr().lines().any(|l| l.contains("ERROR") && l.contains("bogus.c")),
        "the invalid entry must have its own ERROR:\n{}",
        output.stderr()
    );
    assert!(
        errors[0].contains("invalid: 1")
            && errors[0].contains("source file missing: 1")
            && errors[0].contains("filter.missing_sources"),
        "the ERROR must name both causes and the key: {}",
        errors[0]
    );

    Ok(())
}

/// Entries read from an existing database are checked like new ones.
// Requirements: output-missing-source-filter, output-append
#[test]
#[cfg(target_family = "unix")]
fn missing_source_filter_applies_to_appended_entries() -> Result<()> {
    let env = TestEnvironment::new("missing_source_append")?;
    env.create_source_files(&[("kept.c", ""), ("new.c", "")])?;
    write_compile_events(&env, &["new.c"])?;
    let directory = env.test_dir().to_str().unwrap().to_string();
    let existing = serde_json::json!([
        {"directory": directory, "file": "kept.c", "arguments": ["gcc", "-c", "kept.c"]},
        {"directory": directory, "file": "removed.c", "arguments": ["gcc", "-c", "removed.c"]},
    ]);
    env.create_source_files(&[("compile_commands.json", &existing.to_string())])?;

    env.run_bear_success(&[
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
        "--append",
    ])?;

    let result = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(files_in(&result), ["kept.c", "new.c"]);

    Ok(())
}

/// The trim run: a build that runs no compiler, with `--append`, drops stale entries
/// and keeps the valid ones.
// Requirements: output-missing-source-filter, output-append
#[test]
#[cfg(has_executable_true)]
fn trim_run_drops_stale_entries_and_keeps_valid_ones() -> Result<()> {
    let env = TestEnvironment::new("missing_source_trim")?;
    env.create_source_files(&[("valid.c", "")])?;
    let directory = env.test_dir().to_str().unwrap().to_string();
    let existing = serde_json::json!([
        {"directory": directory, "file": "valid.c", "arguments": ["gcc", "-c", "valid.c"]},
        {"directory": directory, "file": "stale.c", "arguments": ["gcc", "-c", "stale.c"]},
    ]);
    env.create_source_files(&[("compile_commands.json", &existing.to_string())])?;

    env.run_bear_success(&["--append", "--output", "compile_commands.json", "--", TRUE_PATH])?;

    let result = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(files_in(&result), ["valid.c"]);

    Ok(())
}

/// Test source directory filter with include/exclude rules.
/// Verifies the deepest-rule-wins semantics and the include-list default end-to-end
/// through the YAML config -> output pipeline path.
// Requirements: output-source-filter
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn source_directory_filter_config() -> Result<()> {
    let env = TestEnvironment::new("source_directory_filter")?;

    // Four files across three directories: one top-level matched by `include src`,
    // one excluded by `exclude src/test`, one re-included by a deeper
    // `include src/test/integration`, and one outside every path rule (dropped,
    // because the include list is not empty).
    env.create_source_files(&[
        ("src/main.c", "int main() { return 0; }"),
        ("src/test/unit.c", "int unit() { return 0; }"),
        ("src/test/integration/api.c", "int api() { return 0; }"),
        ("lib/util.c", "int util() { return 0; }"),
    ])?;

    let build_commands = [
        format!("{} -c src/main.c -o src/main.o", COMPILER_C_PATH),
        format!("{} -c src/test/unit.c -o src/test/unit.o", COMPILER_C_PATH),
        format!("{} -c src/test/integration/api.c -o src/test/integration/api.o", COMPILER_C_PATH),
        format!("{} -c lib/util.c -o lib/util.o", COMPILER_C_PATH),
    ]
    .join("\n");
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let root = std::fs::canonicalize(env.test_dir())?;
    let root = root.to_str().unwrap();
    let config = format!(
        r#"
schema: 5

intercept:
  mode: preload

filter:
  sources:
    include: ["{root}/src", "{root}/src/test/integration"]
    exclude: ["{root}/src/test"]

entry:
  paths:
    directory: as-is
    file: as-is
"#
    );
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;

    // Should contain: src/main.c (include), src/test/integration/api.c (re-included
    // by the deeper rule). lib/util.c is outside every path rule, so it is dropped.
    db.assert_contains(&CompilationEntryMatcher::new().file("src/main.c"))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("src/test/integration/api.c"))?;
    let outside =
        db.entries().iter().any(|entry| entry.get("file").and_then(|v| v.as_str()) == Some("lib/util.c"));
    assert!(!outside, "lib/util.c should have been dropped: no path rule contains it");

    // Must NOT contain src/test/unit.c - excluded by `exclude src/test`.
    let excluded = db
        .entries()
        .iter()
        .any(|entry| entry.get("file").and_then(|v| v.as_str()) == Some("src/test/unit.c"));
    assert!(!excluded, "src/test/unit.c should have been excluded by `exclude src/test` rule");

    Ok(())
}

/// Test source filename-pattern filter excluding a generated file by basename glob.
/// Verifies that a `filter.sources.exclude` pattern drops the matching file while keeping
/// hand-written sources, through the YAML config -> output pipeline path.
// Requirements: output-source-filter
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn source_file_pattern_filter_config() -> Result<()> {
    let env = TestEnvironment::new("source_file_pattern_filter")?;

    // A hand-written source and a Qt-moc-style generated source.
    env.create_source_files(&[
        ("main.cpp", "int main() { return 0; }"),
        ("moc_window.cpp", "int moc_window() { return 0; }"),
    ])?;

    let build_commands = [
        format!("{} -c main.cpp -o main.o", COMPILER_C_PATH),
        format!("{} -c moc_window.cpp -o moc_window.o", COMPILER_C_PATH),
    ]
    .join("\n");
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

filter:
  sources:
    exclude: ["moc_*.cpp"]

entry:
  paths:
    directory: as-is
    file: as-is
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;

    db.assert_contains(&CompilationEntryMatcher::new().file("main.cpp"))?;

    let excluded =
        db.entries().iter().any(|entry| entry.get("file").and_then(|v| v.as_str()) == Some("moc_window.cpp"));
    assert!(!excluded, "moc_window.cpp should have been excluded by the `moc_*.cpp` pattern rule");

    Ok(())
}

/// Test that the source rules apply to the entries read back when appending, not
/// only to the new ones.
// Requirements: output-source-filter
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn source_filter_applies_to_appended_entries() -> Result<()> {
    let env = TestEnvironment::new("source_filter_appended_entries")?;
    env.create_source_files(&[
        ("a.c", "int a() { return 0; }"),
        ("b.c", "int b() { return 0; }"),
        ("c.c", "int c() { return 0; }"),
    ])?;
    let first = format!("{COMPILER_C_PATH} -c a.c -o a.o\n{COMPILER_C_PATH} -c b.c -o b.o");
    let first_script = env.create_shell_script("first.sh", &first)?;
    let second_script = env.create_shell_script("second.sh", &format!("{COMPILER_C_PATH} -c c.c -o c.o"))?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        first_script.to_str().unwrap(),
    ])?;
    env.load_compilation_database("compile_commands.json")?.assert_count(2)?;

    let root = std::fs::canonicalize(env.test_dir())?;
    let config = format!(
        r#"
schema: 5

filter:
  sources:
    exclude: ["{}"]

entry:
  paths:
    directory: as-is
    file: as-is
"#,
        root.join("a.c").to_str().unwrap()
    );
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;
    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--append",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        second_script.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("b.c"))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("c.c"))?;

    Ok(())
}

/// Test that with no `filter.sources` configuration, generated-looking sources are not
/// filtered: behaviour is unchanged from before the file-pattern filter existed.
// Requirements: output-source-filter
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn source_file_pattern_filter_default_off() -> Result<()> {
    let env = TestEnvironment::new("source_file_pattern_filter_default_off")?;

    env.create_source_files(&[
        ("main.cpp", "int main() { return 0; }"),
        ("moc_window.cpp", "int moc_window() { return 0; }"),
    ])?;

    let build_commands = [
        format!("{} -c main.cpp -o main.o", COMPILER_C_PATH),
        format!("{} -c moc_window.cpp -o moc_window.o", COMPILER_C_PATH),
    ]
    .join("\n");
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

entry:
  paths:
    directory: as-is
    file: as-is
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;

    db.assert_contains(&CompilationEntryMatcher::new().file("main.cpp"))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("moc_window.cpp"))?;

    Ok(())
}

/// Test header-entry synthesis with the `siblings` strategy.
/// Verifies that a header file sharing a directory with a compiled source
/// receives a synthesized entry cloning that source's arguments, through the
/// YAML config -> output pipeline path.
// Requirements: output-header-entries
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn header_entries_siblings_config() -> Result<()> {
    let env = TestEnvironment::new("header_entries_siblings")?;

    // A compiled source and a sibling header that is never compiled itself.
    env.create_source_files(&[("main.c", "int main() { return 0; }"), ("util.h", "int util(void);")])?;

    let build_commands = format!("{} -c main.c -o main.o", COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

headers:
  from: siblings

entry:
  paths:
    directory: as-is
    file: as-is
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;

    db.assert_contains(&CompilationEntryMatcher::new().file("main.c"))?;

    let synthesized_args = vec![COMPILER_C_PATH.to_string(), "-c".to_string(), "util.h".to_string()];

    let synthesized_matcher = CompilationEntryMatcher::new()
        .file("util.h")
        .directory(env.test_dir().to_str().unwrap())
        .arguments(synthesized_args);

    db.assert_contains(&synthesized_matcher)?;

    Ok(())
}

/// Test header-entry synthesis with the `dependency-files` strategy.
/// Verifies that headers listed as prerequisites in the make-style
/// dependency file a build emits (via `-MMD -MF`) receive synthesized
/// entries, cloning the donor's arguments with the source swapped and the
/// output-file flag removed.
// Requirements: output-header-entries
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn header_entries_dependency_files_config() -> Result<()> {
    let env = TestEnvironment::new("header_entries_dependency_files")?;

    // main.c actually includes util.h, so the compiler's dependency file
    // lists it as a prerequisite.
    env.create_source_files(&[
        ("main.c", "#include \"util.h\"\nint main() { return 0; }"),
        ("util.h", "int util(void);"),
    ])?;

    let build_commands = format!("{} -c main.c -MMD -MF main.d -o main.o", COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

headers:
  from: dependency-files

entry:
  paths:
    directory: as-is
    file: as-is
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;

    db.assert_contains(&CompilationEntryMatcher::new().file("main.c"))?;

    let synthesized_args = vec![
        COMPILER_C_PATH.to_string(),
        "-c".to_string(),
        "util.h".to_string(),
        "-MMD".to_string(),
        "-MF".to_string(),
        "main.d".to_string(),
    ];

    let synthesized_matcher = CompilationEntryMatcher::new()
        .file("util.h")
        .directory(env.test_dir().to_str().unwrap())
        .arguments(synthesized_args);

    db.assert_contains(&synthesized_matcher)?;

    Ok(())
}

/// A header that is BOTH compiled directly by the build and discoverable by
/// the siblings strategy gets exactly one entry: the real compile streams
/// first, and the synthesized clone is collapsed by the default duplicate
/// filter (directory + file).
// Requirements: output-header-entries
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn header_entries_direct_header_compile_yields_one_entry() -> Result<()> {
    let env = TestEnvironment::new("header_entries_direct_compile")?;

    env.create_source_files(&[("main.c", "int main() { return 0; }"), ("util.h", "int util(void);")])?;

    // util.h is compiled directly (a precompiled-header build step), then
    // main.c beside it -- the siblings strategy would synthesize a second
    // util.h entry from main.c's arguments. The -DDIRECT_COMPILE marker
    // distinguishes the real compile from the synthesized clone (whose
    // arguments derive from main.c's and lack the marker), so the assertion
    // below proves the real entry existed and won first-seen dedup.
    let build_commands =
        format!("{cc} -DDIRECT_COMPILE -c util.h\n{cc} -c main.c -o main.o", cc = COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

headers:
  from: siblings

entry:
  paths:
    directory: as-is
    file: as-is
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("main.c"))?;

    let header_entries: Vec<_> = db
        .entries()
        .iter()
        .filter(|entry| entry.get("file").and_then(|v| v.as_str()) == Some("util.h"))
        .collect();
    assert_eq!(
        header_entries.len(),
        1,
        "exactly one util.h entry expected (real compile + synthesized clone must dedup): {header_entries:?}"
    );
    let survivor_args: Vec<&str> = header_entries[0]
        .get("arguments")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    assert!(
        survivor_args.contains(&"-DDIRECT_COMPILE"),
        "the surviving util.h entry must be the real compile (first seen), not the synthesized clone: {survivor_args:?}"
    );

    Ok(())
}

/// Test that with no `headers` configuration, no synthesized header entries
/// appear in the output: behaviour is unchanged from before header-entry
/// synthesis existed.
// Requirements: output-header-entries
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn header_entries_default_off() -> Result<()> {
    let env = TestEnvironment::new("header_entries_default_off")?;

    env.create_source_files(&[("main.c", "int main() { return 0; }"), ("util.h", "int util(void);")])?;

    let build_commands = format!("{} -c main.c -o main.o", COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

entry:
  paths:
    directory: as-is
    file: as-is
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    db.assert_contains(&CompilationEntryMatcher::new().file("main.c"))?;

    let has_header_entry =
        db.entries().iter().any(|entry| entry.get("file").and_then(|v| v.as_str()) == Some("util.h"));
    assert!(!has_header_entry, "util.h should not have a synthesized entry when headers are not enabled");

    Ok(())
}

/// Test path format configuration
/// Verifies different path formatting options
// Requirements: output-path-format
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn path_format_config() -> Result<()> {
    let env = TestEnvironment::new("path_format")?;

    env.create_source_files(&[("src/main.c", "int main() { return 0; }")])?;

    let build_commands = format!("cd src && {} -c main.c", COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Test absolute path format
    let config = r#"
schema: 5

intercept:
  mode: preload

entry:
  paths:
    directory: absolute
    file: absolute

filter:
  missing_sources: drop
"#;

    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let _output = env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        "sh",
        script_path.to_str().unwrap(),
    ])?;

    // Verify the format is applied
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    // Verify the entry contains the expected compilation command
    // When absolute path format is used, the source file argument is also absolute
    let src_dir = env.test_dir().join("src");
    let absolute_src_dir = src_dir.canonicalize().unwrap_or_else(|_| src_dir.clone());
    let absolute_file_path = absolute_src_dir.join("main.c");

    let expected_args =
        vec![COMPILER_C_PATH.to_string(), "-c".to_string(), absolute_file_path.to_str().unwrap().to_string()];

    // For absolute path format, we expect the file and directory to be absolute paths

    let matcher = CompilationEntryMatcher::new()
        .file(absolute_file_path.to_str().unwrap())
        .directory(absolute_src_dir.to_str().unwrap())
        .arguments(expected_args);

    db.assert_contains(&matcher)?;

    Ok(())
}

/// With `file: canonical`, symlinked source paths are written as the resolved
/// real path (symlinks followed).
// Requirements: output-path-format
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn canonical_path_format_resolves_symlinks() -> Result<()> {
    use std::os::unix::fs::symlink;

    let env = TestEnvironment::new("canonical_symlinks")?;

    // Real source under real/; src/ is a symlink pointing at real/. Compiling
    // via src/main.c records "src/main.c" in the event, which canonical must
    // resolve back to .../real/main.c.
    env.create_source_files(&[("real/main.c", "int main() { return 0; }")])?;
    symlink(env.test_dir().join("real"), env.test_dir().join("src"))?;

    let build = format!("{} -c src/main.c -o src/main.o", COMPILER_C_PATH);
    let script = env.create_shell_script("build.sh", &build)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

entry:
  paths:
    directory: canonical
    file: canonical
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    let file = db
        .entries()
        .first()
        .and_then(|e| e.get("file").and_then(|v| v.as_str()))
        .expect("expected at least one entry")
        .to_string();

    assert!(
        file.ends_with("/real/main.c"),
        "canonical file field must resolve symlinks; got {file}, expected path ending with /real/main.c"
    );
    assert!(
        !file.contains("/src/"),
        "canonical file field must not contain the symlink segment /src/; got {file}"
    );

    Ok(())
}

/// With `directory: absolute` and `file: relative`, an absolute source path
/// observed at interception is rewritten relative to the (formatted) directory.
// Requirements: output-path-format
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn relative_file_format_is_relative_to_directory() -> Result<()> {
    let env = TestEnvironment::new("relative_file_format")?;

    env.create_source_files(&[("src/main.c", "int main() { return 0; }")])?;

    // Compile using an absolute source path so the intercepted event records
    // the absolute form; `file: relative` must then rewrite it to src/main.c.
    let build = format!(r#"{} -c "$(pwd)/src/main.c" -o src/main.o"#, COMPILER_C_PATH);
    let script = env.create_shell_script("build.sh", &build)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

entry:
  paths:
    directory: absolute
    file: relative
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    let entry = db.entries().first().expect("expected at least one entry");
    let file = entry.get("file").and_then(|v| v.as_str()).unwrap_or("");
    let directory = entry.get("directory").and_then(|v| v.as_str()).unwrap_or("");

    assert_eq!(file, "src/main.c", "file must be relative to directory, got {file:?}");
    assert!(std::path::Path::new(directory).is_absolute(), "directory must be absolute, got {directory:?}");

    Ok(())
}

/// With the output field enabled and `file: relative`, the `output` field is
/// formatted with the same resolver as `file`: an absolute `-o` path observed
/// at interception is rewritten relative to the directory. Exercised via the
/// `semantic` subcommand with a hand-crafted event so the observed paths are
/// exactly known.
// Requirements: output-path-format
#[test]
#[cfg(target_family = "unix")]
fn output_field_follows_file_path_format() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("output_field_path_format")?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();

    let abs_source = format!("{temp_dir}/src/main.c");
    let abs_output = format!("{temp_dir}/build/main.o");
    let event = json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", abs_source, "-o", abs_output],
        "working_dir": temp_dir,
        "environment": {}
    });
    env.create_source_files(&[
        ("events.json", &event.to_string()),
        ("src/main.c", "int main() { return 0; }"),
    ])?;

    let config = r#"
schema: 5

entry:
  paths:
    directory: absolute
    file: relative
  fields:
    arguments:
      write_as: arguments
    output: true
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    let entry = db.entries().first().expect("expected one entry");
    assert_eq!(
        entry.get("file").and_then(|v| v.as_str()),
        Some("src/main.c"),
        "file must be rewritten relative to the directory"
    );
    assert_eq!(
        entry.get("output").and_then(|v| v.as_str()),
        Some("build/main.o"),
        "output must be formatted like file (relative to the directory)"
    );

    Ok(())
}

/// With `file: canonical` and a source that does not exist at output-write
/// time, Bear must not drop the entry: it falls back to the unformatted path
/// (and logs a warning). Exercised via the `semantic` subcommand so we can
/// feed a hand-crafted event referencing a ghost source.
// Requirements: output-path-format
#[test]
#[cfg(target_family = "unix")]
fn canonical_file_format_falls_back_for_missing_source() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("canonical_missing_fallback")?;

    // Working dir exists (so directory canonicalization succeeds and the entry
    // is kept); the source file does not exist, so file canonicalization must
    // fall back to the unformatted path.
    let temp_dir = env.test_dir().to_str().unwrap().to_string();
    let event = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "ghost.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    env.create_source_files(&[("events.json", &event.to_string())])?;

    let config = r#"
schema: 5

entry:
  paths:
    directory: canonical
    file: canonical

filter:
  missing_sources: keep
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    let file = db
        .entries()
        .first()
        .and_then(|e| e.get("file").and_then(|v| v.as_str()))
        .expect("entry must survive the canonical-file fallback");
    assert_eq!(file, "ghost.c", "file field must fall back to the unformatted path; got {file:?}");

    Ok(())
}

// Requirements: output-path-format
#[test]
#[cfg(unix)]
fn absolute_directory_format_resolves_a_relative_working_directory_once() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("absolute_directory_relative_working_dir")?;
    let event = json!({
        "executable": "gcc",
        "arguments": ["gcc", "-c", "main.c"],
        "working_dir": "build",
        "environment": {}
    });
    env.create_source_files(&[
        ("events.json", &event.to_string()),
        ("build/main.c", "int main() { return 0; }"),
    ])?;
    let config = r#"
schema: 5

entry:
  paths:
    directory: absolute
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    // Bear runs in the test directory; its working directory as the OS
    // reports it has symlinks resolved.
    let expected = env.test_dir().canonicalize()?.join("build");
    let expected = expected.to_string_lossy();
    let expected = expected.strip_prefix(r"\\?\").unwrap_or(&expected);
    let result = env.load_compilation_database("compile_commands.json")?;
    result.assert_count(1)?;
    let directory = result.entries()[0].get("directory").and_then(|v| v.as_str()).unwrap_or("").to_string();
    assert_eq!(directory, expected);

    Ok(())
}

/// The relative format is not offered for `directory`: released clang
/// tools ignore an entry whose `directory` and `file` are both relative.
// Requirements: output-path-format
#[test]
#[cfg(target_family = "unix")]
fn relative_directory_format_is_rejected() -> Result<()> {
    use serde_json::json;

    let cases = [("relative file", "relative"), ("as-is file", "as-is")];

    for (case, file_format) in cases {
        let env = TestEnvironment::new("relative_directory_rejected")?;
        let temp_dir = env.test_dir().to_str().unwrap().to_string();
        let event = json!({
            "executable": COMPILER_C_PATH,
            "arguments": [COMPILER_C_PATH, "-c", "main.c"],
            "working_dir": temp_dir,
            "environment": {}
        });
        env.create_source_files(&[
            ("events.json", &event.to_string()),
            ("main.c", "int main() { return 0; }"),
        ])?;
        let config =
            format!("schema: 5\n\nentry:\n  paths:\n    directory: relative\n    file: {file_format}\n");
        let config_path = env.test_dir().join("config.yaml");
        std::fs::write(&config_path, config)?;

        let result = env.run_bear_failure(&[
            "--config",
            config_path.to_str().unwrap(),
            "semantic",
            "--input",
            "events.json",
            "--output",
            "compile_commands.json",
        ])?;

        let stderr = result.stderr();
        assert!(stderr.contains("entry.paths.directory"), "{case}: stderr was: {stderr}");
        assert!(stderr.contains("absolute"), "{case}: stderr was: {stderr}");
        assert!(!env.file_exists("compile_commands.json"), "{case}: a database was written");
    }

    Ok(())
}

/// A single invalid entry must not prevent valid ones from being written.
/// Feeds two events: one with an empty working_dir (produces an entry with
/// an empty directory field, which fails validation) and one with a valid
/// working_dir. Expects the valid entry to survive, exit code 0, an ERROR
/// naming the dropped entry, and one WARN at the end that counts it.
// Requirements: output-json-compilation-database
#[test]
#[cfg(target_family = "unix")]
fn invalid_entry_is_dropped_with_error_not_fatal() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("invalid_entry_drop")?;
    let valid_dir = env.test_dir().to_str().unwrap().to_string();

    let event_invalid = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "bogus.c"],
        "working_dir": "",
        "environment": {}
    });
    let event_valid = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "main.c"],
        "working_dir": valid_dir,
        "environment": {}
    });
    let events_content = format!("{}\n{}", event_invalid, event_valid);
    env.create_source_files(&[
        ("events.json", &events_content),
        ("main.c", "int main() { return 0; }"),
        ("bogus.c", ""),
    ])?;

    let output =
        env.run_bear_success(&["semantic", "--input", "events.json", "--output", "compile_commands.json"])?;

    // Valid entry survives; invalid one is dropped.
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("main.c"))?;

    let stderr = output.stderr();
    assert!(
        stderr.lines().any(|line| line.contains("ERROR") && line.contains("bogus.c")),
        "expected an ERROR naming the dropped entry; got:\n{stderr}"
    );
    let summary: Vec<&str> = stderr
        .lines()
        .filter(|line| line.contains("WARN") && line.contains("invalid entry was dropped"))
        .collect();
    assert_eq!(summary.len(), 1, "expected one WARN at the end counting the drop; got:\n{stderr}");
    assert!(
        stderr.contains("dropped entries (invalid): 1"),
        "expected pipeline summary to report 1 dropped entry; got:\n{stderr}"
    );

    Ok(())
}

/// When every candidate entry fails validation, the pipeline still exits 0
/// and produces an empty compilation database, but emits a single
/// ERROR-level summary line so the empty result is not silent.
// Requirements: output-json-compilation-database
#[test]
#[cfg(target_family = "unix")]
fn all_entries_dropped_emits_error_summary() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("all_entries_dropped")?;

    let event = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "main.c"],
        "working_dir": "",
        "environment": {}
    });
    env.create_source_files(&[("events.json", &event.to_string()), ("main.c", "")])?;

    let output =
        env.run_bear_success(&["semantic", "--input", "events.json", "--output", "compile_commands.json"])?;

    // Empty DB is still valid JSON.
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(0)?;

    let stderr = output.stderr();
    assert!(
        stderr.contains("Compilation database is empty"),
        "expected ERROR summary line when every entry is dropped; got:\n{stderr}"
    );

    Ok(())
}

#[cfg(target_family = "unix")]
fn canonical_directory_config(env: &TestEnvironment) -> Result<std::path::PathBuf> {
    let config = r#"
schema: 5

entry:
  paths:
    directory: canonical
    file: as-is
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;
    Ok(config_path)
}

/// With `directory: canonical`, an entry whose working directory no longer
/// exists is dropped quietly: an INFO names the file, the run summary
/// counts the drop, and no WARN mentions it. Other entries survive.
// Requirements: output-path-format, output-json-compilation-database
#[test]
#[cfg(target_family = "unix")]
fn canonical_directory_failure_drops_entry_quietly() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("canonical_directory_drop")?;
    let valid_dir = env.test_dir().to_str().unwrap().to_string();
    let missing_dir = env.test_dir().join("removed").to_str().unwrap().to_string();

    let event_missing = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "orphan.c"],
        "working_dir": missing_dir,
        "environment": {}
    });
    let event_valid = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "main.c"],
        "working_dir": valid_dir,
        "environment": {}
    });
    let events_content = format!("{}\n{}", event_missing, event_valid);
    env.create_source_files(&[("events.json", &events_content), ("main.c", "int main() { return 0; }")])?;
    let config_path = canonical_directory_config(&env)?;

    let output = env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("main.c"))?;

    let stderr = output.stderr();
    let info = stderr
        .lines()
        .find(|line| line.contains("INFO") && line.contains("orphan.c"))
        .unwrap_or_else(|| panic!("expected an INFO naming orphan.c; got:\n{stderr}"));
    assert_eq!(info.matches("orphan.c").count(), 1, "the line must name the file once; got: {info}");
    assert!(
        !stderr
            .lines()
            .any(|line| line.contains("WARN") && (line.contains("orphan.c") || line.contains("invalid"))),
        "a missing working directory must not warn; got:\n{stderr}"
    );
    assert!(
        stderr.contains("dropped entries (missing working directory): 1"),
        "expected pipeline summary to report 1 dropped entry; got:\n{stderr}"
    );

    Ok(())
}

/// With `directory: canonical`, when every entry is dropped because its
/// working directory cannot be resolved, the all-dropped ERROR fires.
// Requirements: output-path-format, output-json-compilation-database
#[test]
#[cfg(target_family = "unix")]
fn canonical_directory_failure_for_all_entries_emits_error_summary() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("canonical_directory_all_dropped")?;
    let missing_dir = env.test_dir().join("removed").to_str().unwrap().to_string();

    let event = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "orphan.c"],
        "working_dir": missing_dir,
        "environment": {}
    });
    env.create_source_files(&[("events.json", &event.to_string())])?;
    let config_path = canonical_directory_config(&env)?;

    let output = env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(0)?;

    let stderr = output.stderr();
    assert!(
        stderr.contains("Compilation database is empty"),
        "expected ERROR summary line when every entry is dropped; got:\n{stderr}"
    );

    Ok(())
}

/// Test invalid configuration handling
/// Verifies Bear handles invalid config gracefully
// Requirements: cli-configuration-file, cli-exit-codes
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn invalid_config_handling() -> Result<()> {
    let env = TestEnvironment::new("invalid_config")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Create invalid YAML config
    let invalid_config = "{ invalid yaml content }";
    let config_path = env.test_dir().join("invalid_config.yaml");
    std::fs::write(&config_path, invalid_config)?;

    let build_commands = format!("{} -c test.c", COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Bear should handle invalid config gracefully (likely with error)
    let output = env.run_bear(&[
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Should fail with non-zero exit code
    assert!(output.exit_code() != Some(0));

    Ok(())
}

/// Test unsupported schema version
/// Verifies Bear rejects unsupported schema versions
// Requirements: cli-configuration-file, cli-exit-codes
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn unsupported_schema_version() -> Result<()> {
    let env = TestEnvironment::new("unsupported_schema")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Create config with unsupported schema version
    let config = r#"
schema: "3.0"

intercept:
  mode: preload

filter:
  missing_sources: drop
"#;

    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let build_commands = format!("{} -c test.c", COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Bear should reject unsupported schema version
    let output = env.run_bear(&[
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Should fail with non-zero exit code and mention schema
    assert!(output.exit_code() != Some(0));

    // Error message should mention schema version issue
    assert!(output.stderr().contains("schema"));
    assert!(output.stderr().contains("schema: 5"), "{}", output.stderr());

    Ok(())
}

/// Test duplicate filter configuration
/// Verifies duplicate filtering options work
// Requirements: output-duplicate-detection
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn duplicate_filter_config() -> Result<()> {
    let env = TestEnvironment::new("duplicate_filter")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Build script that might generate duplicate entries
    let build_commands = format!("{} -c test.c\n{} -c test.c", COMPILER_C_PATH, COMPILER_C_PATH);
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Config with duplicate filtering
    let config = r#"
schema: 5

intercept:
  mode: preload

filter:
  duplicates: [file, directory]
  missing_sources: drop
"#;

    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let _output = env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        "sh",
        script_path.to_str().unwrap(),
    ])?;

    // Verify duplicate filtering worked
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    Ok(())
}

/// Accepted entries appear in the output in the order they were received:
/// three sources compiled as a.c, b.c, c.c (with a duplicate of a.c in
/// between, dropped by the default filter) come out in exactly that order.
/// The bare `gcc` executable with an empty environment keeps the events
/// host-independent.
// Requirements: output-duplicate-detection
#[test]
fn duplicate_filter_preserves_input_order() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("dup_output_order")?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();

    let mut events: Vec<String> = ["a.c", "b.c", "c.c"]
        .iter()
        .map(|source| {
            json!({
                "executable": "gcc",
                "arguments": ["gcc", "-c", source],
                "working_dir": temp_dir,
                "environment": {}
            })
            .to_string()
        })
        .collect();
    // A duplicate of a.c between b.c and c.c: it must be dropped without
    // disturbing the order of the survivors.
    events.insert(2, events[0].clone());
    let events_content = events.join("\n") + "\n";
    env.create_source_files(&[("events.json", &events_content), ("a.c", ""), ("b.c", ""), ("c.c", "")])?;

    env.run_bear_success(&["semantic", "--input", "events.json", "--output", "compile_commands.json"])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(3)?;
    let files: Vec<&str> =
        db.entries().iter().filter_map(|entry| entry.get("file").and_then(|v| v.as_str())).collect();
    assert_eq!(files, ["a.c", "b.c", "c.c"], "entries must appear in the order they were received");

    Ok(())
}

/// With `filter.duplicates: [file]`, two entries for the same file with different flags
/// collapse to one (the first).
// Requirements: output-duplicate-detection
#[test]
#[cfg(target_family = "unix")]
fn duplicates_file_alone_collapses_flag_variants() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("dup_match_file")?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();

    let event1 = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "-O2", "test.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    let event2 = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "-O3", "test.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    let events_content = format!("{}\n{}", event1, event2);
    env.create_source_files(&[("events.json", &events_content), ("test.c", "int main() { return 0; }")])?;

    let config = r#"
schema: 5

filter:
  duplicates: [file]
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    // First-occurrence wins: -O2 is kept, -O3 is dropped.
    let entry = db.entries().first().expect("one entry expected");
    let args: Vec<String> = entry
        .get("arguments")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .map(String::from)
        .collect();
    assert!(args.iter().any(|a| a == "-O2"), "first-occurrence entry must carry -O2, got {:?}", args);
    assert!(!args.iter().any(|a| a == "-O3"), "second-occurrence -O3 entry must be dropped, got {:?}", args);

    Ok(())
}

/// With `filter.duplicates: [file, output]`, the same source compiled to different
/// output paths yields two entries (different output means not a duplicate).
// Requirements: output-duplicate-detection
#[test]
#[cfg(target_family = "unix")]
fn duplicates_file_and_output_preserves_differing_outputs() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("dup_match_file_output")?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();

    let event1 = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "test.c", "-o", "debug/test.o"],
        "working_dir": temp_dir,
        "environment": {}
    });
    let event2 = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "test.c", "-o", "release/test.o"],
        "working_dir": temp_dir,
        "environment": {}
    });
    let events_content = format!("{}\n{}", event1, event2);
    env.create_source_files(&[("events.json", &events_content), ("test.c", "int main() { return 0; }")])?;

    let config = r#"
schema: 5

filter:
  duplicates: [file, output]

entry:
  fields:
    arguments:
      write_as: arguments
    output: true
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;

    Ok(())
}

/// Configuration validation must reject `filter.duplicates` that contains both
/// `command` and `arguments` (they are alternative representations of the
/// same data).
// Requirements: output-duplicate-detection
#[test]
fn duplicates_command_and_arguments_is_rejected() -> Result<()> {
    let env = TestEnvironment::new("dup_match_conflict")?;

    let config = r#"
schema: 5

filter:
  duplicates: [command, arguments]
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let output = env.run_bear(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;
    assert!(output.exit_code() != Some(0), "config with conflicting filter.duplicates must be rejected");

    Ok(())
}

/// Configuration validation must reject an empty `filter.duplicates` list.
// Requirements: output-duplicate-detection
#[test]
fn duplicates_empty_is_rejected() -> Result<()> {
    let env = TestEnvironment::new("dup_match_empty")?;

    let config = r#"
schema: 5

filter:
  duplicates: []
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let output = env.run_bear(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;
    assert!(output.exit_code() != Some(0), "config with empty filter.duplicates must be rejected");

    Ok(())
}

/// In append mode, a new entry that matches an existing one on the configured
/// fields wins over the entry from the existing compilation database: the new
/// arguments survive, the stale ones are dropped. New entries are emitted
/// before existing ones, so first-occurrence filtering keeps the new entry.
// Requirements: output-duplicate-detection
#[test]
#[cfg(target_family = "unix")]
fn duplicate_append_mode_newest_entry_wins() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("dup_append_priority")?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();

    // First run builds the existing database with -O2.
    let first_event = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "-O2", "test.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    env.create_source_files(&[
        ("events1.json", &first_event.to_string()),
        ("test.c", "int main() { return 0; }"),
    ])?;

    // filter.duplicates deliberately excludes arguments: same file+directory = duplicate.
    let config = r#"
schema: 5

filter:
  duplicates: [file, directory]
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events1.json",
        "--output",
        "compile_commands.json",
    ])?;

    // Second run adds a new entry for the same file with -O3. The append-mode
    // guarantee: the new -O3 entry wins and replaces the stale -O2 entry.
    let second_event = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "-O3", "test.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    std::fs::write(env.test_dir().join("events2.json"), second_event.to_string())?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--append",
        "--input",
        "events2.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    let args: Vec<String> = db
        .entries()
        .first()
        .and_then(|e| e.get("arguments"))
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .map(String::from)
        .collect();
    assert!(args.iter().any(|a| a == "-O3"), "new -O3 entry must win, got {:?}", args);
    assert!(!args.iter().any(|a| a == "-O2"), "stale -O2 entry must be dropped, got {:?}", args);

    Ok(())
}

/// The scenario from GitHub discussion #712, exercised through the DEFAULT
/// duplicate config (no `duplicates:` section): an `--append` run that
/// recompiles a file with different flags must replace the stale entry rather
/// than accumulate a second one. This depends on the default `filter.duplicates` being
/// `[directory, file]` (arguments excluded) together with append emitting new
/// entries first, so it would fail under the old `[directory, file, arguments]`
/// default (which kept both entries).
// Requirements: output-duplicate-detection
#[test]
#[cfg(target_family = "unix")]
fn default_config_append_replaces_stale_entry_on_flag_change() -> Result<()> {
    use serde_json::json;

    // arrange: an existing database built with -O2, and a new build with -O3.
    let env = TestEnvironment::new("dup_append_default")?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();

    let first_event = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "-O2", "test.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    env.create_source_files(&[
        ("events1.json", &first_event.to_string()),
        ("test.c", "int main() { return 0; }"),
    ])?;

    // No --config: this run uses the default duplicate config.
    env.run_bear_success(&["semantic", "--input", "events1.json", "--output", "compile_commands.json"])?;

    let second_event = json!({
        "executable": COMPILER_C_PATH,
        "arguments": [COMPILER_C_PATH, "-c", "-O3", "test.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    std::fs::write(env.test_dir().join("events2.json"), second_event.to_string())?;

    // act: append the -O3 build to the existing -O2 database, default config.
    env.run_bear_success(&[
        "semantic",
        "--append",
        "--input",
        "events2.json",
        "--output",
        "compile_commands.json",
    ])?;

    // assert: one entry, recording the newest (-O3) flags.
    let result = env.load_compilation_database("compile_commands.json")?;
    result.assert_count(1)?;

    let args: Vec<String> = result
        .entries()
        .first()
        .and_then(|e| e.get("arguments"))
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .map(String::from)
        .collect();
    assert!(args.iter().any(|a| a == "-O3"), "new -O3 entry must win, got {:?}", args);
    assert!(!args.iter().any(|a| a == "-O2"), "stale -O2 entry must be dropped, got {:?}", args);

    Ok(())
}

/// A `recognize` hint must reach invocations that spell only the
/// compiler's name: the config names a concrete path, the build writes
/// plain `my-quirky-cc`, and the entry is
/// produced with the recorded compiler kept as observed. The name is
/// outside the ambiguous set and matches no recognition regex, so the run
/// WITHOUT the config proves nothing else classifies it -- the entry in the
/// second run can only come from the filename-matched hint. (The hint-vs-
/// probe interplay for the ambiguous `cc` itself is pinned hermetically by
/// the recognizer's unit tests.)
// Requirements: recognition-ambiguous-name-probe
#[test]
fn config_compiler_hint_matches_bare_spelled_name() -> Result<()> {
    use serde_json::json;

    let env = TestEnvironment::new("config_hint_bare_name")?;
    let temp_dir = env.test_dir().to_str().unwrap().to_string();

    env.create_source_files(&[("toolchain/my-quirky-cc", ""), ("hello.c", "int main(void) { return 0; }")])?;
    let event = json!({
        "executable": "my-quirky-cc",
        "arguments": ["my-quirky-cc", "-c", "hello.c"],
        "working_dir": temp_dir,
        "environment": {}
    });
    env.create_source_files(&[("events.json", &event.to_string())])?;
    // YAML single quotes: a double-quoted scalar treats the backslashes of a
    // Windows temp path as escape sequences and fails to parse.
    let config = format!(
        r#"
schema: 5

recognize:
  - match: '{dir}/toolchain/my-quirky-cc'
    as: gcc
"#,
        dir = temp_dir
    );
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    // Without the config nothing recognizes the name; this is what makes the
    // second phase conclusive.
    env.run_bear_success(&["semantic", "--input", "events.json", "--output", "without_config.json"])?;
    env.load_compilation_database("without_config.json")?.assert_count(0)?;

    env.run_bear_success(&[
        "--config",
        config_path.to_str().unwrap(),
        "semantic",
        "--input",
        "events.json",
        "--output",
        "compile_commands.json",
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&compilation_entry!(
        file: "hello.c".to_string(),
        directory: temp_dir.clone(),
        arguments: vec!["my-quirky-cc".to_string(), "-c".to_string(), "hello.c".to_string()]
    ))?;

    Ok(())
}

/// Runs `bear parse-sh -i build.log` with a configuration made of `recognize`
/// items, `(match, as)`, and the given build log.
fn parse_with_hints(env: &TestEnvironment, hints: &[(&str, &str)], log: &str) -> Result<BearOutput> {
    let mut yaml = String::from("schema: 5\nrecognize:\n");
    for (text, family) in hints {
        yaml.push_str(&format!("  - match: '{text}'\n    as: {family}\n"));
    }
    let config = env.create_config(&yaml)?;
    env.create_source_files(&[("build.log", log)])?;
    env.run_bear(&["--config", config.to_str().unwrap(), "parse-sh", "-i", "build.log"])
}

// Requirements: recognition-compiler-names
#[test]
fn name_hint_matches_the_file_name_in_any_directory() -> Result<()> {
    let env = TestEnvironment::new("config_hint_name_any_directory")?;
    env.create_source_files(&[("a.c", ""), ("b.c", ""), ("c.c", "")])?;
    let log = "my-gcc.sh -c a.c\n./my-gcc.sh -c b.c\n/any/dir/my-gcc.sh -c c.c\n";

    let result = parse_with_hints(&env, &[("my-gcc.sh", "gcc")], log)?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(3)?;
    Ok(())
}

// Requirements: recognition-compiler-names
#[test]
fn name_pattern_hint_matches_the_file_name() -> Result<()> {
    let env = TestEnvironment::new("config_hint_name_pattern")?;
    env.create_source_files(&[("a.c", ""), ("b.c", ""), ("c.c", ""), ("z.c", "")])?;
    // As Clang, `-Xclang` takes `z.c`; as GCC, `z.c` would be a source too.
    let log = "xtensa-esp32-elf-gcc -Xclang z.c -c a.c\n/opt/esp/bin/xtensa-esp32s3-elf-gcc -Xclang z.c -c b.c\nxtensa-esp32-elf-gcc.sh -c c.c\n";

    let result = parse_with_hints(&env, &[("xtensa-*-elf-gcc", "clang")], log)?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("a.c".to_string()))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("b.c".to_string()))?;
    Ok(())
}

// Requirements: recognition-compiler-names
//
// `-Xclang` takes the next argument in Clang and not in GCC. With `x.c` after
// it, GCC sees a second source file and Clang does not (`z.c`, `x.c`, `y.c`).
#[test]
fn the_most_specific_hint_decides_the_family() -> Result<()> {
    let env = TestEnvironment::new("config_hint_rank")?;
    env.create_source_files(&[("a.c", ""), ("b.c", ""), ("c.c", ""), ("x.c", ""), ("y.c", ""), ("z.c", "")])?;
    let log = "/opt/a/gcc -Xclang z.c -c a.c\n/usr/bin/gcc -Xclang x.c -c b.c\ngcc -Xclang y.c -c c.c\n";

    let result = parse_with_hints(&env, &[("/opt/a/gcc", "clang"), ("gcc", "gcc")], log)?;

    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(5)?;
    let files: Vec<&str> = db.entries().iter().filter_map(|entry| entry["file"].as_str()).collect();
    for (name, expected) in
        [("a.c", true), ("b.c", true), ("c.c", true), ("x.c", true), ("y.c", true), ("z.c", false)]
    {
        assert_eq!(files.iter().any(|file| file.ends_with(name)), expected, "{name}: {files:?}");
    }
    Ok(())
}

// Requirements: recognition-compiler-names, recognition-ambiguous-name-probe
#[test]
fn two_path_hints_with_one_file_name_warn_and_the_first_classifies_the_bare_name() -> Result<()> {
    let env = TestEnvironment::new("config_hint_shared_file_name")?;
    env.create_source_files(&[("a.c", ""), ("b.c", "")])?;
    let log = "cc -Xclang b.c -c a.c\n";

    let result = parse_with_hints(&env, &[("/opt/a/cc", "clang"), ("/opt/b/cc", "gcc")], log)?;

    result.assert_success()?;
    let stderr = result.stderr();
    assert!(stderr.contains("shares the filename 'cc'"), "{stderr}");
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("a.c".to_string()))?;
    Ok(())
}

// Requirements: recognition-compiler-names
#[test]
fn a_broken_name_pattern_stops_the_run_and_names_the_file() -> Result<()> {
    let env = TestEnvironment::new("config_hint_bad_pattern")?;

    let result = parse_with_hints(&env, &[("[abc", "gcc")], "gcc -c a.c\n")?;

    result.assert_failure()?;
    let stderr = result.stderr();
    assert!(stderr.contains("[abc"), "{stderr}");
    assert!(stderr.contains("config.yml"), "{stderr}");
    Ok(())
}

// Requirements: cli-input-from-another-machine, recognition-compiler-names
//
// A hint path need not exist, with the option or without it. With the
// option the entry is recognized by the file name and its source is not
// checked, so the entry is written.
#[test]
fn hint_path_missing_here_is_accepted_with_no_local_lookups() -> Result<()> {
    let env = TestEnvironment::new("config_no_local_lookups_compiler_path")?;
    let config =
        env.create_config("schema: 5\nrecognize:\n  - match: /opt/other/bin/my-quirky-cc\n    as: gcc\n")?;
    let config = config.to_str().unwrap();
    env.create_source_files(&[("build.log", "my-quirky-cc -c /nowhere/a.c\n")])?;

    let without = env.run_bear(&["--config", config, "parse-sh", "-i", "build.log"])?;
    let result = env.run_bear(&["--config", config, "parse-sh", "--no-local-lookups", "-i", "build.log"])?;

    without.assert_success()?;
    result.assert_success()?;
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("/nowhere/a.c".to_string()))?;

    Ok(())
}

// Requirements: cli-input-from-another-machine, recognition-compiler-names
#[test]
fn hint_listed_twice_is_rejected_with_no_local_lookups() -> Result<()> {
    let env = TestEnvironment::new("config_no_local_lookups_duplicate")?;
    let config = env.create_config(
        "schema: 5\nrecognize:\n  - match: /opt/other/cc\n    as: gcc\n  - match: /opt/other/cc\n    as: gcc\n",
    )?;
    env.create_source_files(&[("build.log", "gcc -c /nowhere/a.c\n")])?;

    let result = env.run_bear(&[
        "--config",
        config.to_str().unwrap(),
        "parse-sh",
        "--no-local-lookups",
        "-i",
        "build.log",
    ])?;

    result.assert_failure()?;
    assert!(result.stderr().contains("listed twice"), "{}", result.stderr());

    Ok(())
}

// Requirements: recognition-compiler-names
//
// A launcher is never a family. The entry fails before the build runs.
#[test]
#[cfg(all(has_executable_shell, target_family = "unix"))]
fn configured_family_that_is_a_launcher_is_rejected_before_the_build() -> Result<()> {
    let cases = ["wrapper", "ccache", "distcc", "sccache", "icecc"];

    for spelling in cases {
        let env = TestEnvironment::new("config_launcher_family")?;
        env.create_source_files(&[("toolchain/my-launcher", "")])?;
        let launcher = env.test_dir().join("toolchain/my-launcher");
        let config = env.create_config(&format!(
            "schema: 5\nrecognize:\n  - match: '{}'\n    as: {}\n",
            launcher.display(),
            spelling
        ))?;
        let script = env.create_shell_script("build.sh", "touch build-ran")?;

        let result = env.run_bear(&[
            "--config",
            config.to_str().unwrap(),
            "--",
            SHELL_PATH,
            script.to_str().unwrap(),
        ])?;

        let case = format!("as: {spelling}");
        result.assert_failure()?;
        let stderr = result.stderr();
        assert!(stderr.contains(&launcher.display().to_string()), "{case}: {stderr}");
        assert!(stderr.contains("family must be a compiler"), "{case}: {stderr}");
        assert!(stderr.contains("remove the entry"), "{case}: {stderr}");
        assert!(!env.test_dir().join("build-ran").exists(), "{case}: the build ran");
    }

    Ok(())
}

const KEEP_MISSING: &str = "schema: 5\nfilter:\n  missing_sources: keep\n";
const DROP_MISSING: &str = "schema: 5\nfilter:\n  missing_sources: drop\n";

/// Runs `bear parse-sh` on a build log naming a missing source, with the user
/// configuration directories pointed inside the test directory.
///
/// The entry for `missing.c` survives only when the configuration read sets
/// `filter.missing_sources: keep`, so the database shows which file won.
fn run_parse_sh_isolated(
    env: &TestEnvironment,
    extra_args: &[&str],
    xdg: Option<&str>,
) -> Result<std::process::Output> {
    run_parse_sh_on(env, "gcc -c missing.c\n", extra_args, xdg)
}

fn run_parse_sh_on(
    env: &TestEnvironment,
    log: &str,
    extra_args: &[&str],
    xdg: Option<&str>,
) -> Result<std::process::Output> {
    let home = env.test_dir().join("home");
    std::fs::create_dir_all(&home)?;
    env.create_source_files(&[("build.log", log)])?;

    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir())
        .env("RUST_LOG", "info")
        .env("HOME", &home)
        .env("LOCALAPPDATA", home.join("local"))
        .env("APPDATA", home.join("roaming"));
    match xdg {
        Some(value) => cmd.env("XDG_CONFIG_HOME", value),
        None => cmd.env_remove("XDG_CONFIG_HOME"),
    };
    cmd.args(extra_args).args(["parse-sh", "-i", "build.log"]);
    Ok(cmd.output()?)
}

fn write_at(path: &std::path::Path, content: &str) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, content)?;
    Ok(())
}

fn entries_kept(env: &TestEnvironment) -> Result<usize> {
    Ok(env.load_compilation_database("compile_commands.json")?.entries().len())
}

/// The harness points Bear's user configuration directory inside the test
/// directory, so a developer's own `bear.yml` cannot change test results.
#[test]
#[cfg(unix)]
fn harness_isolates_the_user_configuration_directory() -> Result<()> {
    let env = TestEnvironment::new("harness_user_config_isolated")?;
    write_at(&env.user_config_dir().join("bear.yml"), KEEP_MISSING)?;

    let result = env.run_bear_with_stdin(&["parse-sh"], b"gcc -c missing.c\n")?;

    result.assert_success()?;
    assert_eq!(entries_kept(&env)?, 1);
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn named_config_file_is_read_and_search_is_skipped() -> Result<()> {
    let env = TestEnvironment::new("config_named_file_wins")?;
    write_at(&env.test_dir().join("bear.yml"), DROP_MISSING)?;
    write_at(&env.test_dir().join("named.yml"), KEEP_MISSING)?;

    let result = run_parse_sh_isolated(&env, &["--config", "named.yml"], None)?;

    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(entries_kept(&env)?, 1);
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(unix)]
fn working_directory_config_wins_over_xdg_and_is_not_merged() -> Result<()> {
    let env = TestEnvironment::new("config_cwd_over_xdg")?;
    let xdg = env.test_dir().join("xdg");
    write_at(&env.test_dir().join("bear.yml"), KEEP_MISSING)?;
    // Only the XDG file asks for the array-less `command` form.
    write_at(
        &xdg.join("bear.yml"),
        "schema: 5\nentry:\n  fields:\n    arguments:\n      write_as: command\n",
    )?;

    let result = run_parse_sh_isolated(&env, &[], Some(xdg.to_str().unwrap()))?;

    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let db = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(db.entries().len(), 1);
    assert!(db.entries()[0].get("arguments").is_some(), "the XDG file must not be merged in");
    assert!(db.entries()[0].get("command").is_none());
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(unix)]
fn xdg_config_locations_are_searched() -> Result<()> {
    let cases = [("direct file", "xdg/bear.yml", 1), ("Bear subdirectory", "xdg/Bear/bear.yml", 1)];

    for (case, relative, expected) in cases {
        let env = TestEnvironment::new("config_xdg_search")?;
        let xdg = env.test_dir().join("xdg");
        write_at(&env.test_dir().join(relative), KEEP_MISSING)?;

        let result = run_parse_sh_isolated(&env, &[], Some(xdg.to_str().unwrap()))?;

        assert!(result.status.success(), "{case}: {}", String::from_utf8_lossy(&result.stderr));
        assert_eq!(entries_kept(&env)?, expected, "{case}");
    }
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(unix)]
fn direct_xdg_file_wins_over_bear_subdirectory() -> Result<()> {
    let env = TestEnvironment::new("config_xdg_direct_over_subdir")?;
    let xdg = env.test_dir().join("xdg");
    write_at(
        &xdg.join("bear.yml"),
        "schema: 5\nfilter:\n  missing_sources: keep\nentry:\n  fields:\n    arguments:\n      write_as: command\n",
    )?;
    write_at(&xdg.join("Bear").join("bear.yml"), KEEP_MISSING)?;

    let result = run_parse_sh_isolated(&env, &[], Some(xdg.to_str().unwrap()))?;

    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let db = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(db.entries().len(), 1);
    assert!(db.entries()[0].get("command").is_some(), "the direct file must be the one read");
    assert!(db.entries()[0].get("arguments").is_none());
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(unix)]
fn empty_xdg_config_home_counts_as_unset() -> Result<()> {
    let env = TestEnvironment::new("config_empty_xdg")?;
    write_at(&env.test_dir().join("home/.config/bear.yml"), KEEP_MISSING)?;

    let result = run_parse_sh_isolated(&env, &[], Some(""))?;

    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(entries_kept(&env)?, 1);
    Ok(())
}

/// A configuration that keeps missing sources and writes `command`, so the
/// database shows which of two files was read.
#[cfg(windows)]
const KEEP_AS_COMMAND: &str = "schema: 5\nfilter:\n  missing_sources: keep\nentry:\n  fields:\n    arguments:\n      write_as: command\n";

// Requirements: cli-configuration-file
#[test]
#[cfg(windows)]
fn windows_application_data_locations_are_searched() -> Result<()> {
    // The helper points `LOCALAPPDATA` at `home/local` and `APPDATA` at
    // `home/roaming` inside the test directory. The real ones are never read.
    let cases = [
        ("local, direct", "local/bear.yml"),
        ("local, Bear subdirectory", "local/Bear/bear.yml"),
        ("roaming, direct", "roaming/bear.yml"),
        ("roaming, Bear subdirectory", "roaming/Bear/bear.yml"),
    ];

    for (case, relative) in cases {
        let env = TestEnvironment::new("config_windows_search")?;
        write_at(&env.test_dir().join("home").join(relative), KEEP_MISSING)?;

        let result = run_parse_sh_isolated(&env, &[], None)?;

        assert!(result.status.success(), "{case}: {}", String::from_utf8_lossy(&result.stderr));
        assert_eq!(entries_kept(&env)?, 1, "{case}");
    }
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(windows)]
fn windows_search_order_is_local_direct_local_subdirectory_roaming() -> Result<()> {
    // Each case lists the files that exist, earlier in the search first.
    // The first one is the file that must be read: it is the one in the
    // `command` form, and the others keep the `arguments` form.
    let cases = [
        ("local direct over local Bear", ["local/bear.yml", "local/Bear/bear.yml"]),
        ("local Bear over roaming direct", ["local/Bear/bear.yml", "roaming/bear.yml"]),
        ("roaming direct over roaming Bear", ["roaming/bear.yml", "roaming/Bear/bear.yml"]),
    ];

    for (case, files) in cases {
        let env = TestEnvironment::new("config_windows_order")?;
        let home = env.test_dir().join("home");
        for (index, file) in files.iter().enumerate() {
            let content = if index == 0 { KEEP_AS_COMMAND } else { KEEP_MISSING };
            write_at(&home.join(file), content)?;
        }

        let result = run_parse_sh_isolated(&env, &[], None)?;

        assert!(result.status.success(), "{case}: {}", String::from_utf8_lossy(&result.stderr));
        let db = env.load_compilation_database("compile_commands.json")?;
        assert_eq!(db.entries().len(), 1, "{case}");
        assert!(db.entries()[0].get("command").is_some(), "{case}: the earlier file must be read");
    }
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(unix)]
fn no_config_file_uses_defaults_without_a_diagnostic() -> Result<()> {
    let env = TestEnvironment::new("config_none_found")?;
    env.create_source_files(&[("existing.c", "int main(void) { return 0; }")])?;
    let xdg = env.test_dir().join("xdg");
    std::fs::create_dir_all(&xdg)?;

    let result =
        run_parse_sh_on(&env, "gcc -c existing.c\ngcc -c missing.c\n", &[], Some(xdg.to_str().unwrap()))?;

    assert!(result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    let loud: Vec<&str> = stderr.lines().filter(|l| l.contains("WARN") || l.contains("ERROR")).collect();
    assert!(loud.is_empty(), "no warning or error expected: {loud:?}");
    let db = env.load_compilation_database("compile_commands.json")?;
    assert_eq!(files_in(&db).len(), 1, "defaults drop the entry for the missing source");
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn named_config_file_that_does_not_exist_stops_the_run() -> Result<()> {
    let env = TestEnvironment::new("config_named_missing")?;

    let result = run_parse_sh_isolated(&env, &["--config", "nowhere.yml"], None)?;

    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("nowhere.yml"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!env.file_exists("compile_commands.json"));
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
#[cfg(unix)]
fn broken_searched_config_is_not_skipped_for_the_next_location() -> Result<()> {
    let env = TestEnvironment::new("config_broken_not_skipped")?;
    let xdg = env.test_dir().join("xdg");
    write_at(&env.test_dir().join("bear.yml"), "format:\n  paths: [unclosed\n")?;
    write_at(&xdg.join("bear.yml"), KEEP_MISSING)?;

    let result = run_parse_sh_isolated(&env, &[], Some(xdg.to_str().unwrap()))?;

    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("bear.yml") && !stderr.contains("xdg"), "{stderr}");
    assert!(!env.file_exists("compile_commands.json"));
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn listing_compilers_reads_no_configuration_file() -> Result<()> {
    let env = TestEnvironment::new("config_not_read_by_print_compilers")?;
    write_at(&env.test_dir().join("bear.yml"), "format:\n  paths: [unclosed\n")?;

    let result = env.run_bear(&["semantic", "--print-compilers"])?;

    result.assert_success()?;
    Ok(())
}

// bear-7lb.6: discovery walk-up and relative paths.

const BUILD_LOG: &str =
    "gcc -c ../src/main.c\ngcc -c ../src/test/u.c\ngcc -c ../gen/x.c\ngcc -c ../other/src/test/o.c\n";

/// Runs `bear parse-sh` in `<test dir>/build` on `BUILD_LOG`. The user
/// configuration directories point inside the test directory. No source
/// exists, so a configuration must set `missing_sources: keep` to keep entries.
fn run_in_build_dir(
    env: &TestEnvironment,
    extra_args: &[&str],
    xdg: Option<&str>,
) -> Result<std::process::Output> {
    run_in_build_dir_after(env, extra_args, &[], xdg)
}

/// Like `run_in_build_dir`, with more arguments after the run mode.
fn run_in_build_dir_after(
    env: &TestEnvironment,
    extra_args: &[&str],
    after_args: &[&str],
    xdg: Option<&str>,
) -> Result<std::process::Output> {
    let build = env.test_dir().join("build");
    std::fs::create_dir_all(&build)?;
    std::fs::write(build.join("build.log"), BUILD_LOG)?;
    let home = env.test_dir().join("home");
    std::fs::create_dir_all(&home)?;

    let mut cmd = env.command_bear();
    cmd.current_dir(&build)
        .env("RUST_LOG", "info")
        .env("HOME", &home)
        .env("LOCALAPPDATA", home.join("local"))
        .env("APPDATA", home.join("roaming"));
    match xdg {
        Some(value) => cmd.env("XDG_CONFIG_HOME", value),
        None => cmd.env_remove("XDG_CONFIG_HOME"),
    };
    cmd.args(extra_args).args(["parse-sh", "-i", "build.log"]).args(after_args);
    Ok(cmd.output()?)
}

fn build_files(env: &TestEnvironment) -> Result<Vec<String>> {
    let path = env.test_dir().join("build").join("compile_commands.json");
    let db: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let mut files: Vec<String> = db
        .as_array()
        .map(|entries| entries.iter().filter_map(|e| e["file"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    files.sort();
    Ok(files)
}

fn stderr_of(result: &std::process::Output) -> String {
    String::from_utf8_lossy(&result.stderr).into_owned()
}

const EXCLUDE_TEST_AND_GEN: &str =
    "schema: 5\nfilter:\n  missing_sources: keep\n  sources:\n    exclude: [./src/test, 'gen/*.c']\n";

// Requirements: cli-configuration-file, output-source-filter
#[test]
fn config_in_a_parent_is_found_and_relative_rules_start_there() -> Result<()> {
    let env = TestEnvironment::new("config_parent_found")?;
    write_at(&env.test_dir().join("bear.yml"), EXCLUDE_TEST_AND_GEN)?;

    let result = run_in_build_dir(&env, &[], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, vec!["../other/src/test/o.c", "../src/main.c"]);
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn nearest_config_wins_over_a_parent() -> Result<()> {
    let env = TestEnvironment::new("config_nearest_wins")?;
    write_at(&env.test_dir().join("bear.yml"), EXCLUDE_TEST_AND_GEN)?;
    write_at(&env.test_dir().join("build/bear.yml"), KEEP_MISSING)?;

    let result = run_in_build_dir(&env, &[], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?.len(), 4, "the parent file must not be merged in");
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(unix)]
fn config_found_walking_up_wins_over_the_user_directory() -> Result<()> {
    let env = TestEnvironment::new("config_parent_over_xdg")?;
    let xdg = env.test_dir().join("xdg");
    write_at(&env.test_dir().join("bear.yml"), KEEP_MISSING)?;
    write_at(&xdg.join("bear.yml"), DROP_MISSING)?;

    let result = run_in_build_dir(&env, &[], Some(xdg.to_str().unwrap()))?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?.len(), 4);
    Ok(())
}

// Requirements: cli-configuration-file, output-source-filter
#[test]
fn named_config_starts_relative_rules_at_its_own_directory() -> Result<()> {
    let env = TestEnvironment::new("config_named_anchor")?;
    // From the build directory this would be `../../src/test`, outside the test directory.
    write_at(
        &env.test_dir().join("build/conf/bear.yml"),
        "schema: 5\nfilter:\n  missing_sources: keep\n  sources:\n    exclude: [../../src/test]\n",
    )?;

    let result = run_in_build_dir(&env, &["--config", "conf/bear.yml"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, vec!["../gen/x.c", "../other/src/test/o.c", "../src/main.c"]);
    Ok(())
}

// Requirements: cli-configuration-file, output-source-filter
#[test]
fn base_replaces_the_directory_of_the_file() -> Result<()> {
    let env = TestEnvironment::new("config_base_anchor")?;
    // Canonical for the macOS /var symlink. Not on Windows: canonicalize there
    // expands 8.3 names (RUNNER~1) that the build's paths keep.
    let root =
        if cfg!(windows) { env.test_dir().to_path_buf() } else { std::fs::canonicalize(env.test_dir())? };
    let other = root.join("other");
    write_at(
        &env.test_dir().join("bear.yml"),
        &format!(
            "schema: 5\nbase: '{}'\nfilter:\n  missing_sources: keep\n  sources:\n    exclude: [./src/test]\n",
            other.display()
        ),
    )?;

    let result = run_in_build_dir(&env, &[], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, vec!["../gen/x.c", "../src/main.c", "../src/test/u.c"]);
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(unix)]
fn user_directory_file_with_a_relative_rule_needs_a_base() -> Result<()> {
    let env = TestEnvironment::new("config_user_dir_relative")?;
    let xdg = env.test_dir().join("xdg");
    write_at(&xdg.join("bear.yml"), EXCLUDE_TEST_AND_GEN)?;

    let result = run_in_build_dir(&env, &[], Some(xdg.to_str().unwrap()))?;

    assert!(!result.status.success());
    let stderr = stderr_of(&result);
    assert!(stderr.contains("xdg/bear.yml"), "{stderr}");
    assert!(stderr.contains("filter.sources.exclude[0]") && stderr.contains("base"), "{stderr}");
    assert!(!env.file_exists("build/compile_commands.json"));
    Ok(())
}

// Requirements: cli-configuration-file, output-source-filter
#[test]
#[cfg(unix)]
fn user_directory_file_with_a_base_starts_relative_rules_there() -> Result<()> {
    let env = TestEnvironment::new("config_user_dir_base")?;
    let xdg = env.test_dir().join("xdg");
    write_at(
        &xdg.join("bear.yml"),
        &format!(
            "schema: 5\nbase: '{}'\nfilter:\n  missing_sources: keep\n  sources:\n    exclude: [./src/test]\n",
            std::fs::canonicalize(env.test_dir())?.display()
        ),
    )?;

    let result = run_in_build_dir(&env, &[], Some(xdg.to_str().unwrap()))?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, vec!["../gen/x.c", "../other/src/test/o.c", "../src/main.c"]);
    Ok(())
}

// bear-7lb.4: schema 5 diagnostics.

// Requirements: cli-configuration-file
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn schema_4_file_points_to_the_migration_guide() -> Result<()> {
    let env = TestEnvironment::new("schema_4_guide")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;
    let script_path = env.create_shell_script("build.sh", &format!("{} -c test.c", COMPILER_C_PATH))?;
    let config_path = env.test_dir().join("old.yml");
    std::fs::write(&config_path, "schema: \"4.2\"\n")?;

    let output = env.run_bear_failure(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let stderr = output.stderr();
    assert!(stderr.contains("old.yml"), "{stderr}");
    assert!(stderr.contains("Bear 4"), "{stderr}");
    assert!(stderr.contains("https://rizsotto.github.io/Bear/guides/migrate-to-schema-5.html"), "{stderr}");
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn unknown_key_names_file_path_and_suggestion() -> Result<()> {
    let env = TestEnvironment::new("unknown_key_suggestion")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;
    let script_path = env.create_shell_script("build.sh", &format!("{} -c test.c", COMPILER_C_PATH))?;
    let config_path = env.test_dir().join("typo.yml");
    std::fs::write(&config_path, "schema: 5\nfilter:\n  source:\n    exclude: [a]\n")?;

    let output = env.run_bear_failure(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    let stderr = output.stderr();
    assert!(stderr.contains("typo.yml"), "{stderr}");
    assert!(stderr.contains("filter.source"), "{stderr}");
    assert!(stderr.contains("did you mean") && stderr.contains("sources"), "{stderr}");
    Ok(())
}

// bear-7lb.2: one-off overrides.

/// The test directory in the form the build's own paths use.
fn root_of(env: &TestEnvironment) -> Result<std::path::PathBuf> {
    // Canonical for the macOS /var symlink. Not on Windows: canonicalize there
    // expands 8.3 names (RUNNER~1) that the build's paths keep.
    Ok(if cfg!(windows) { env.test_dir().to_path_buf() } else { std::fs::canonicalize(env.test_dir())? })
}

fn all_four() -> Vec<&'static str> {
    vec!["../gen/x.c", "../other/src/test/o.c", "../src/main.c", "../src/test/u.c"]
}

// Requirements: cli-configuration-file, output-source-filter
#[test]
fn override_paths_start_at_the_current_directory() -> Result<()> {
    let env = TestEnvironment::new("set_paths_from_cwd")?;
    write_at(&env.test_dir().join("bear.yml"), KEEP_MISSING)?;

    let result = run_in_build_dir(&env, &["--set", "filter.sources.exclude=[../src/test]"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, vec!["../gen/x.c", "../other/src/test/o.c", "../src/main.c"]);
    Ok(())
}

// Requirements: cli-configuration-file, output-source-filter
#[test]
fn override_of_base_moves_the_start_of_the_file_rules() -> Result<()> {
    let env = TestEnvironment::new("set_base_moves_file_rules")?;
    write_at(
        &env.test_dir().join("bear.yml"),
        "schema: 5\nfilter:\n  missing_sources: keep\n  sources:\n    exclude: [./src/test]\n",
    )?;
    let other = root_of(&env)?.join("other");

    let result = run_in_build_dir(&env, &["--set", &format!("base={}", other.display())], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, vec!["../gen/x.c", "../src/main.c", "../src/test/u.c"]);
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn override_of_a_list_replaces_the_whole_list() -> Result<()> {
    let env = TestEnvironment::new("set_list_replaces")?;
    write_at(&env.test_dir().join("bear.yml"), EXCLUDE_TEST_AND_GEN)?;

    let result = run_in_build_dir(&env, &["--set", "filter.sources.exclude=[../other]"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, vec!["../gen/x.c", "../src/main.c", "../src/test/u.c"]);
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn override_of_a_section_replaces_the_whole_section() -> Result<()> {
    let env = TestEnvironment::new("set_section_replaces")?;
    write_at(&env.test_dir().join("bear.yml"), EXCLUDE_TEST_AND_GEN)?;

    let result = run_in_build_dir(&env, &["--set", "filter={missing_sources: keep}"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, all_four());
    Ok(())
}

// Requirements: cli-configuration-file, output-source-filter
#[test]
fn override_with_null_turns_the_rule_list_off() -> Result<()> {
    let env = TestEnvironment::new("set_null_rules_off")?;
    write_at(&env.test_dir().join("bear.yml"), EXCLUDE_TEST_AND_GEN)?;

    let result = run_in_build_dir(&env, &["--set", "filter.sources=null"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, all_four());
    Ok(())
}

// Requirements: cli-configuration-file, output-missing-source-filter
#[test]
fn override_with_null_gives_a_setting_its_default() -> Result<()> {
    let env = TestEnvironment::new("set_null_default")?;
    write_at(&env.test_dir().join("bear.yml"), KEEP_MISSING)?;

    let result = run_in_build_dir(&env, &["--set", "filter.missing_sources=null"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert!(build_files(&env)?.is_empty(), "the default drops entries for missing sources");
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn the_last_of_two_overrides_wins() -> Result<()> {
    let env = TestEnvironment::new("set_last_wins")?;
    write_at(&env.test_dir().join("bear.yml"), DROP_MISSING)?;
    let both = ["--set", "filter.missing_sources=drop", "--set", "filter.missing_sources=keep"];

    let result = run_in_build_dir(&env, &both, None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, all_four());
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn override_works_with_no_file_and_after_the_run_mode() -> Result<()> {
    let env = TestEnvironment::new("set_no_file_after_mode")?;

    let result = run_in_build_dir_after(&env, &[], &["--set", "filter.missing_sources=keep"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, all_four());
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn override_applies_on_top_of_a_named_file() -> Result<()> {
    let env = TestEnvironment::new("set_over_named_file")?;
    write_at(&env.test_dir().join("build/conf.yml"), DROP_MISSING)?;

    let result =
        run_in_build_dir(&env, &["--config", "conf.yml", "--set", "filter.missing_sources=keep"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, all_four());
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn a_relative_base_override_is_rejected_and_named() -> Result<()> {
    let env = TestEnvironment::new("set_relative_base")?;

    let result = run_in_build_dir(&env, &["--set", "base=."], None)?;

    assert!(!result.status.success());
    let stderr = stderr_of(&result);
    assert!(stderr.contains("--set base"), "{stderr}");
    assert!(!env.file_exists("build/compile_commands.json"));
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn an_unknown_override_key_is_named_with_a_suggestion() -> Result<()> {
    let env = TestEnvironment::new("set_unknown_key")?;

    let result = run_in_build_dir(&env, &["--set", "filter.sourcez.exclude=[a]"], None)?;

    assert!(!result.status.success());
    let stderr = stderr_of(&result);
    assert!(stderr.contains("--set filter.sourcez.exclude"), "{stderr}");
    assert!(stderr.contains("did you mean") && stderr.contains("sources"), "{stderr}");
    assert!(!stderr.contains("bear.yml"), "{stderr}");
    assert!(!env.file_exists("build/compile_commands.json"));
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn an_override_that_names_a_list_position_is_an_unknown_key() -> Result<()> {
    let env = TestEnvironment::new("set_list_index")?;

    let result = run_in_build_dir(&env, &["--set", "recognize[0].as=gcc"], None)?;

    assert!(!result.status.success());
    let stderr = stderr_of(&result);
    assert!(stderr.contains("--set recognize[0].as"), "{stderr}");
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn a_bad_override_value_names_the_override_and_the_allowed_values() -> Result<()> {
    let env = TestEnvironment::new("set_bad_enum")?;

    let result = run_in_build_dir(&env, &["--set", "filter.missing_sources=maybe"], None)?;

    assert!(!result.status.success());
    let stderr = stderr_of(&result);
    assert!(stderr.contains("--set filter.missing_sources"), "{stderr}");
    assert!(stderr.contains("drop") && stderr.contains("keep"), "{stderr}");
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn an_override_that_is_not_yaml_names_the_override() -> Result<()> {
    let env = TestEnvironment::new("set_bad_yaml")?;

    let result = run_in_build_dir(&env, &["--set", "filter.duplicates=[file"], None)?;

    assert!(!result.status.success());
    let stderr = stderr_of(&result);
    assert!(stderr.contains("--set filter.duplicates"), "{stderr}");
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn an_override_with_no_separator_is_a_usage_error() -> Result<()> {
    let env = TestEnvironment::new("set_no_separator")?;

    let result = run_in_build_dir(&env, &["--set", "filter.missing_sources"], None)?;

    assert_eq!(result.status.code(), Some(2), "{}", stderr_of(&result));
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn listing_compilers_rejects_an_override() -> Result<()> {
    let env = TestEnvironment::new("set_print_compilers")?;

    let result = env.run_bear(&["semantic", "--print-compilers", "--set", "filter.missing_sources=keep"])?;

    assert_eq!(result.exit_code(), Some(2));
    Ok(())
}

// Requirements: cli-configuration-file
#[test]
fn named_file_is_read_when_given_after_the_run_mode() -> Result<()> {
    let env = TestEnvironment::new("config_after_run_mode")?;
    write_at(&env.test_dir().join("build/conf.yml"), KEEP_MISSING)?;

    let result = run_in_build_dir_after(&env, &[], &["--config", "conf.yml"], None)?;

    assert!(result.status.success(), "{}", stderr_of(&result));
    assert_eq!(build_files(&env)?, all_four());
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn naming_the_file_before_and_after_the_run_mode_is_a_usage_error() -> Result<()> {
    let env = TestEnvironment::new("config_twice")?;
    write_at(&env.test_dir().join("build/conf.yml"), KEEP_MISSING)?;

    let result = run_in_build_dir_after(&env, &["--config", "conf.yml"], &["--config", "conf.yml"], None)?;

    assert_eq!(result.status.code(), Some(2), "{}", stderr_of(&result));
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn listing_compilers_rejects_a_named_file_as_a_usage_error() -> Result<()> {
    let env = TestEnvironment::new("config_print_compilers_named_file")?;
    write_at(&env.test_dir().join("bear.yml"), KEEP_MISSING)?;

    let result = env.run_bear(&["--config", "bear.yml", "semantic", "--print-compilers"])?;

    assert_eq!(result.exit_code(), Some(2));
    Ok(())
}

// Requirements: cli-configuration-file, cli-exit-codes
#[test]
fn bad_interception_setting_stops_a_run_that_does_not_run_the_build() -> Result<()> {
    let env = TestEnvironment::new("config_bad_intercept_in_parse_sh")?;
    write_at(&env.test_dir().join("bear.yml"), "schema: 5\nintercept:\n  mode: magic\n")?;

    let result = run_in_build_dir(&env, &[], None)?;

    assert!(!result.status.success());
    let stderr = stderr_of(&result);
    assert!(stderr.contains("intercept.mode") && stderr.contains("preload"), "{stderr}");
    assert!(!env.file_exists("build/compile_commands.json"));
    Ok(())
}
