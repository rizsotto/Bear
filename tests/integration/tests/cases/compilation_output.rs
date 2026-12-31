// SPDX-License-Identifier: GPL-3.0-or-later

//! Compilation database output tests for Bear integration
//!
//! These tests verify that Bear generates correct compilation databases
//! for various build scenarios, ported from the Python/lit test suite.

use crate::fixtures::constants::*;
use crate::fixtures::infrastructure::{
    CompilationEntryMatcher, TestEnvironment, compilation_entry, filename_of,
};
use anyhow::{Context, Result};
#[cfg(target_family = "unix")]
use serde_json::Value;

/// Test compilation with build script that calls compiler
/// This generates events that the semantic analyzer can process
// Requirements: output-json-compilation-database, output-compilation-entries, output-atomic-write, output-path-format
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn simple_single_file_compilation() -> Result<()> {
    let env = TestEnvironment::new("simple_single_file_compilation")?;

    // Create a simple source file
    env.create_source_files(&[("simple.c", "int main() { return 0; }")])?;

    // Create a shell script that calls the compiler
    let build_commands = format!("{} -c simple.c -o simple.o", filename_of(COMPILER_C_PATH));
    let build_script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Step 1: Run intercept command to capture events from the build script
    let result = env.run_bear(&[
        "intercept",
        "-o",
        "events.json",
        "--",
        SHELL_PATH,
        build_script_path.to_str().unwrap(),
    ])?;
    result.assert_success()?;

    // Check if events file was created
    assert!(env.file_exists("events.json"));

    // Step 2: Run rewrite command to convert events to compilation database
    let result = env.run_bear(&["rewrite", "-i", "events.json", "-o", "compile_commands.json"])?;
    result.assert_success()?;

    // Verify compilation database was created
    assert!(env.file_exists("compile_commands.json"));

    // Load and verify the compilation database
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    // Verify the entry contains expected information
    db.assert_contains(&compilation_entry!(
        file: "simple.c".to_string(),
        directory: env.test_dir().to_str().unwrap().to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "simple.c".to_string(),
            "-o".to_string(),
            "simple.o".to_string(),
        ]
    ))?;

    Ok(())
}

/// Test successful build with multiple sources (C and C++)
/// Verifies Bear handles mixed compilation units
// Requirements: output-json-compilation-database, output-compilation-entries
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_compiler_cxx, has_executable_shell))]
fn successful_build_multiple_sources() -> Result<()> {
    let env = TestEnvironment::new("successful_build_multiple_sources")?;

    // Create multiple source files
    env.create_source_files(&[
        ("test1.c", "int func1() { return 1; }"),
        ("test2.c", "int func2() { return 2; }"),
        ("test3.cpp", "extern \"C\" int func3() { return 3; }"),
        ("test4.cpp", "extern \"C\" int func4() { return 4; }"),
    ])?;

    // Create build script that compiles all files
    let build_commands = [
        format!("{} -c -o test1.o test1.c", filename_of(COMPILER_C_PATH)),
        format!("{} -c -o test2.o test2.c", filename_of(COMPILER_C_PATH)),
        format!("{} -c -o test3.o test3.cpp", filename_of(COMPILER_CXX_PATH)),
        format!("{} -c -o test4.o test4.cpp", filename_of(COMPILER_CXX_PATH)),
    ]
    .join("\n");
    let build_script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Run bear
    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        build_script_path.to_str().unwrap(),
    ])?;

    // Verify compilation database
    assert!(env.file_exists("compile_commands.json"));
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(4)?;

    // Verify entries for each source file
    let temp_dir = env.test_dir().to_str().unwrap();

    db.assert_contains(&compilation_entry!(
        file: "test1.c".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "-o".to_string(),
            "test1.o".to_string(),
            "test1.c".to_string(),
        ]
    ))?;

    db.assert_contains(&compilation_entry!(
        file: "test2.c".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "-o".to_string(),
            "test2.o".to_string(),
            "test2.c".to_string(),
        ]
    ))?;

    db.assert_contains(&compilation_entry!(
        file: "test3.cpp".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec![
            COMPILER_CXX_PATH.to_string(),
            "-c".to_string(),
            "-o".to_string(),
            "test3.o".to_string(),
            "test3.cpp".to_string(),
        ]
    ))?;

    db.assert_contains(&compilation_entry!(
        file: "test4.cpp".to_string(),
        directory: temp_dir.to_string(),
        arguments: vec![
            COMPILER_CXX_PATH.to_string(),
            "-c".to_string(),
            "-o".to_string(),
            "test4.o".to_string(),
            "test4.cpp".to_string(),
        ]
    ))?;

    Ok(())
}

/// Regression guard for #601: pre-4.x versions of Bear dropped
/// `-xc++-header` precompiled-header invocations from the database
/// because the source-file heuristic did not recognize `.hpp` as a
/// source. 4.x added `.hpp`/`.h`/`.hxx`/`.tcc` to SOURCE_EXTENSIONS
/// (semantic/src/interpreters/matchers/source.rs); no test
/// asserts this for the -xc++-header flow. Lock it in so a future
/// reshuffle of the extension table cannot silently drop PCH builds.
// Requirements: output-json-compilation-database, output-compilation-entries
#[test]
#[cfg(all(has_executable_compiler_cxx, has_executable_shell))]
fn precompiled_header_invocation_is_captured() -> Result<()> {
    let env = TestEnvironment::new("precompiled_header")?;
    env.create_source_files(&[("header.hpp", "#pragma once\nint pch_value();\n")])?;

    let cmd = format!("{} -xc++-header -c header.hpp -o header.hpp.gch", filename_of(COMPILER_CXX_PATH),);
    let script_path = env.create_shell_script("build.sh", &cmd)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // The original bug was an empty database. Assert "at least one entry"
    // plus "an entry for header.hpp", which both pins the regression
    // (empty database) and tolerates host-dependent multi-event captures
    // (e.g., ccache masquerade).
    let db = env.load_compilation_database("compile_commands.json")?;
    assert!(
        !db.entries().is_empty(),
        "expected at least one compilation entry for a -xc++-header invocation"
    );
    db.assert_contains(&CompilationEntryMatcher::new().file("header.hpp"))?;

    Ok(())
}

/// Test the second run over an existing database, named or not
///
/// Appending is the default, so the bare row and `--append` accumulate and
/// only `--overwrite` leaves the second run's entry alone.
// Requirements: output-append
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn second_run_appends_unless_overwriting() -> Result<()> {
    // The flags the second run adds on top of `--output`, and the files the
    // database holds afterwards, in order.
    let cases: [(&str, &[&str], &[&str]); 3] = [
        ("without_flags_output_is_appended", &[], &["test2.c", "test1.c"]),
        ("append_flag_output_is_appended", &["--append"], &["test2.c", "test1.c"]),
        ("overwrite_flag_overwrites_output", &["--overwrite"], &["test2.c"]),
    ];

    for (case, extra_flags, expected) in cases {
        let env = TestEnvironment::new(case)?;
        env.create_source_files(&[
            ("test1.c", "int func1() { return 1; }"),
            ("test2.c", "int func2() { return 2; }"),
        ])?;
        let build_command1 = format!("{} -c -o test1.o test1.c", filename_of(COMPILER_C_PATH));
        let build_script1_path = env.create_shell_script("build1.sh", &build_command1)?;
        let build_command2 = format!("{} -c -o test2.o test2.c", filename_of(COMPILER_C_PATH));
        let build_script2_path = env.create_shell_script("build2.sh", &build_command2)?;

        let first = env.run_bear_success(&[
            "--output",
            "compile_commands.json",
            "--",
            SHELL_PATH,
            build_script1_path.to_str().unwrap(),
        ])?;
        assert!(
            !first.stderr().contains("does not exist"),
            "case {case}: a missing database is not worth a message:\n{}",
            first.stderr()
        );
        let db = env.load_compilation_database("compile_commands.json")?;
        db.assert_count(1).with_context(|| format!("case {case} first run"))?;

        let mut arguments = vec!["--output", "compile_commands.json"];
        arguments.extend_from_slice(extra_flags);
        arguments.extend_from_slice(&["--", SHELL_PATH, build_script2_path.to_str().unwrap()]);
        env.run_bear_success(&arguments)?;

        let db = env.load_compilation_database("compile_commands.json")?;
        let files: Vec<_> = db.entries().iter().filter_map(|entry| entry["file"].as_str()).collect();
        assert_eq!(files, expected, "case {case}");
    }

    Ok(())
}

/// A run that overwrites and compiles nothing leaves an empty list.
// Requirements: output-append
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn overwriting_run_without_compiler_calls_empties_the_database() -> Result<()> {
    let env = TestEnvironment::new("overwrite_empty_run")?;
    env.create_source_files(&[("test1.c", "int func1() { return 1; }")])?;
    let build = format!("{} -c -o test1.o test1.c", filename_of(COMPILER_C_PATH));
    let build_script = env.create_shell_script("build.sh", &build)?;
    let idle_script = env.create_shell_script("idle.sh", "echo nothing")?;
    env.run_bear_success(&["--", SHELL_PATH, build_script.to_str().unwrap()])?;

    env.run_bear_success(&["--overwrite", "--", SHELL_PATH, idle_script.to_str().unwrap()])?;

    env.load_compilation_database("compile_commands.json")?.assert_count(0)?;
    Ok(())
}

/// An appending run over an existing database that adds nothing says so in
/// one info line, and says nothing at the default log level.
// Requirements: output-append
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn appending_run_that_adds_nothing_logs_one_info_line() -> Result<()> {
    let env = TestEnvironment::new("append_adds_nothing")?;
    env.create_source_files(&[("test1.c", "int func1() { return 1; }")])?;
    let build = format!("{} -c -o test1.o test1.c", filename_of(COMPILER_C_PATH));
    let build_script = env.create_shell_script("build.sh", &build)?;
    let idle_script = env.create_shell_script("idle.sh", "echo nothing")?;
    env.run_bear_success(&["--", SHELL_PATH, build_script.to_str().unwrap()])?;

    let result = env.run_bear_success(&["--", SHELL_PATH, idle_script.to_str().unwrap()])?;

    let stderr = result.stderr();
    let lines: Vec<_> = stderr.lines().filter(|line| line.contains("nothing was added")).collect();
    assert_eq!(lines.len(), 1, "stderr:\n{stderr}");
    let line = lines[0];
    assert!(line.contains("compile_commands.json"), "{line}");
    assert!(line.contains("the build ran no compiler"), "{line}");
    assert!(line.contains("kept 1 entry"), "{line}");

    let mut quiet = env.command_bear();
    let output = quiet
        .current_dir(env.test_dir())
        .env_remove("RUST_LOG")
        .args(["--", SHELL_PATH, idle_script.to_str().unwrap()])
        .output()?;
    assert!(output.status.success());
    assert!(output.stderr.is_empty(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
    env.load_compilation_database("compile_commands.json")?.assert_count(1)?;
    Ok(())
}

/// Test append functionality
// Requirements: output-append
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn append_works_as_expected() -> Result<()> {
    let env = TestEnvironment::new("append_works_as_expected")?;

    // Create multiple source files
    env.create_source_files(&[
        ("test1.c", "int func1() { return 1; }"),
        ("test2.c", "int func2() { return 2; }"),
    ])?;

    // Create build script that compiles all files
    let build_command1 = format!("{} -c -o test1.o test1.c", filename_of(COMPILER_C_PATH));
    let build_script1_path = env.create_shell_script("build1.sh", &build_command1)?;

    let build_command2 = format!("{} -c -o test2.o test2.c", filename_of(COMPILER_C_PATH));
    let build_script2_path = env.create_shell_script("build2.sh", &build_command2)?;

    // Run bear once
    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        build_script1_path.to_str().unwrap(),
    ])?;

    // Verify compilation database
    assert!(env.file_exists("compile_commands.json"));
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    // Run bear again with append
    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--append",
        "--",
        SHELL_PATH,
        build_script2_path.to_str().unwrap(),
    ])?;

    // Verify compilation database
    assert!(env.file_exists("compile_commands.json"));
    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(2)?;

    Ok(())
}

/// Test build with compilation failures - should still generate partial database
/// Verifies Bear can handle partial build failures
// Requirements: output-json-compilation-database
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn broken_build_partial_success() -> Result<()> {
    let env = TestEnvironment::new("broken_build_partial_success")?;

    // Create one valid and one invalid source file
    env.create_source_files(&[
        ("valid.c", "int main() { return 0; }"),
        ("invalid.c", "this is not valid C code #@!%"),
    ])?;

    // Create build script that tries to compile both (one will fail)
    let build_commands = [
        format!("{} -c -o valid.o valid.c", filename_of(COMPILER_C_PATH)),
        format!("{} -c -o invalid.o invalid.c", filename_of(COMPILER_C_PATH)),
    ]
    .join("\n");
    let build_script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Run bear - should fail due to compilation error but generate partial DB
    let result = env.run_bear(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        build_script_path.to_str().unwrap(),
    ])?;
    result.assert_failure()?; // Build should fail

    // Compilation database should still be created with successful entries
    assert!(env.file_exists("compile_commands.json"));
    let db = env.load_compilation_database("compile_commands.json")?;

    // Should have entries for both attempted compilations
    // NOTE: commented out because of compiler wrappers produces extra entries for
    //  the failed one. probably re-running the command with `-fdiagnostics-color`.
    // db.assert_count(2)?;

    // Should contain entry for valid compilation
    db.assert_contains(&compilation_entry!(
        file: "valid.c".to_string(),
        directory: env.test_dir().to_str().unwrap().to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "-o".to_string(),
            "valid.o".to_string(),
            "valid.c".to_string(),
        ]
    ))?;

    // Should also contain entry for failed compilation attempt
    db.assert_contains(&compilation_entry!(
        file: "invalid.c".to_string(),
        directory: env.test_dir().to_str().unwrap().to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "-o".to_string(),
            "invalid.o".to_string(),
            "invalid.c".to_string(),
        ]
    ))?;

    Ok(())
}

/// Test empty build - should generate empty compilation database
/// Verifies Bear handles builds with no compilation commands
// Requirements: output-json-compilation-database
#[test]
#[cfg(all(has_executable_true, has_executable_shell, has_executable_echo))]
fn empty_build_generates_empty_database() -> Result<()> {
    let env = TestEnvironment::new("empty_build_generates_empty_database")?;

    // Create shell script that doesn't compile anything
    let build_commands = format!("\"{}\" && \"{}\" 'Build completed'", TRUE_PATH, ECHO_PATH);
    let build_script_path = env.create_shell_script("build.sh", &build_commands)?;

    let result = env.run_bear(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        build_script_path.to_str().unwrap(),
    ])?;
    result.assert_success()?;

    // Should create empty compilation database
    assert!(env.file_exists("compile_commands.json"));
    let content = env.read_file("compile_commands.json")?;
    assert_eq!(content.trim(), "[]");

    Ok(())
}

/// Test compilation with multiple source files using single command
/// Verifies Bear handles batch compilation commands
// Requirements: output-json-compilation-database, output-compilation-entries
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn multiple_sources_single_command() -> Result<()> {
    let env = TestEnvironment::new("multiple_sources_single_command")?;

    // Create multiple source files
    env.create_source_files(&[
        ("src1.c", "int func1() { return 1; }"),
        ("src2.c", "int func2() { return 2; }"),
        ("src3.c", "int func3() { return 3; }"),
    ])?;

    // Create build script with single command compiling multiple files
    let build_commands = format!("{} -c src1.c src2.c src3.c", filename_of(COMPILER_C_PATH));
    let build_script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Run bear with build script
    let result = env.run_bear(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        build_script_path.to_str().unwrap(),
    ])?;
    result.assert_success()?;

    // Verify compilation database was created
    assert!(env.file_exists("compile_commands.json"));
    let db = env.load_compilation_database("compile_commands.json")?;

    // Verify entries exist for each source file
    // NOTE: exact count not asserted because ccache may split multi-file
    // commands and produce additional entries via the underlying compiler.
    db.assert_contains(&compilation_entry!(
        file: "src1.c".to_string(),
        directory: env.test_dir().to_str().unwrap().to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "src1.c".to_string(),
        ]
    ))?;
    db.assert_contains(&compilation_entry!(
        file: "src2.c".to_string(),
        directory: env.test_dir().to_str().unwrap().to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "src2.c".to_string(),
        ]
    ))?;
    db.assert_contains(&compilation_entry!(
        file: "src3.c".to_string(),
        directory: env.test_dir().to_str().unwrap().to_string(),
        arguments: vec![
            COMPILER_C_PATH.to_string(),
            "-c".to_string(),
            "src3.c".to_string(),
        ]
    ))?;

    Ok(())
}

/// Helper to extract the arguments array from a compilation database entry.
#[cfg(target_family = "unix")]
fn get_arguments(entry: &Value) -> Vec<String> {
    entry
        .get("arguments")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

/// Verifies that CPATH environment variable survives interception and appears
/// as -I flags in the compilation database.
///
/// This exercises the full pipeline: shell sets CPATH, compiler is intercepted,
/// environment is trimmed (must keep CPATH), event is sent over TCP, semantic
/// analyzer converts CPATH to -I flags, and the compilation database is written.
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn env_cpath_produces_include_flags() -> Result<()> {
    let env = TestEnvironment::new("env_cpath_produces_include_flags")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let build_commands = format!(
        "export CPATH=/test/include_a:/test/include_b\n{} -c test.c -o test.o",
        filename_of(COMPILER_C_PATH)
    );
    let build_script = env.create_shell_script("build.sh", &build_commands)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        build_script.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;

    // Find the entry for test.c (ccache may produce extra entries)
    let entry = db
        .entries()
        .iter()
        .find(|e| e.get("file").and_then(Value::as_str) == Some("test.c"))
        .expect("Expected a compilation entry for test.c");

    let args = get_arguments(entry);
    assert!(
        args.windows(2).any(|w| w[0] == "-I" && w[1] == "/test/include_a"),
        "Expected '-I /test/include_a' from CPATH in: {:?}",
        args
    );
    assert!(
        args.windows(2).any(|w| w[0] == "-I" && w[1] == "/test/include_b"),
        "Expected '-I /test/include_b' from CPATH in: {:?}",
        args
    );

    Ok(())
}

/// Verifies that C_INCLUDE_PATH environment variable survives interception
/// and appears as -isystem flags in the compilation database.
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn env_c_include_path_produces_isystem_flags() -> Result<()> {
    let env = TestEnvironment::new("env_c_include_path_produces_isystem_flags")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let build_commands = format!(
        "export C_INCLUDE_PATH=/test/sys_include\n{} -c test.c -o test.o",
        filename_of(COMPILER_C_PATH)
    );
    let build_script = env.create_shell_script("build.sh", &build_commands)?;

    env.run_bear_success(&[
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        build_script.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;

    let entry = db
        .entries()
        .iter()
        .find(|e| e.get("file").and_then(Value::as_str) == Some("test.c"))
        .expect("Expected a compilation entry for test.c");

    let args = get_arguments(entry);
    assert!(
        args.windows(2).any(|w| w[0] == "-isystem" && w[1] == "/test/sys_include"),
        "Expected '-isystem /test/sys_include' from C_INCLUDE_PATH in: {:?}",
        args
    );

    Ok(())
}

/// Given cc -o a.out src1.c src2.c src3.c (compile-and-link in one invocation),
/// one compile entry is produced per source and no entry describes the link
/// output a.out.
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn compile_and_link_split_produces_compile_entries() -> Result<()> {
    let env = TestEnvironment::new("compile_and_link_split")?;

    env.create_source_files(&[
        ("src1.c", "int f1(void) { return 1; }"),
        ("src2.c", "int f2(void) { return 2; }"),
        ("src3.c", "int main(void) { return 0; }"),
    ])?;

    let build = format!("{} -o a.out src1.c src2.c src3.c", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_contains(&CompilationEntryMatcher::new().file("src1.c"))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("src2.c"))?;
    db.assert_contains(&CompilationEntryMatcher::new().file("src3.c"))?;

    let has_linker_output =
        db.entries().iter().any(|e| e.get("file").and_then(Value::as_str) == Some("a.out"));
    assert!(!has_linker_output, "link output a.out must not appear as a source entry");

    Ok(())
}

/// Given cc -o a.out src.o (pure link of a pre-built object file), no entry
/// is produced for this invocation.
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn pure_link_invocation_produces_no_entries() -> Result<()> {
    let env = TestEnvironment::new("pure_link_no_entries")?;

    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    // Pre-build src.o outside of Bear so only the link step is captured.
    let prep = format!("{} -c src.c -o src.o", filename_of(COMPILER_C_PATH));
    let prep_script = env.create_shell_script("prep.sh", &prep)?;
    let status = std::process::Command::new(SHELL_PATH)
        .arg(prep_script.to_str().unwrap())
        .current_dir(env.test_dir())
        .status()?;
    assert!(status.success(), "setup compile step failed");

    // Now capture only the pure-link invocation.
    let link = format!("{} -o a.out src.o", filename_of(COMPILER_C_PATH));
    let link_script = env.create_shell_script("link.sh", &link)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, link_script.to_str().unwrap()])?;

    let content = env.read_file("compile_commands.json")?;
    assert_eq!(content.trim(), "[]", "pure-link invocation must produce zero entries");

    Ok(())
}

/// Given cc -E src.c, cc -M src.c, and cc -MM src.c (preprocess-only or
/// dependency-generation-only invocations that stop before compiling), no
/// entries are produced. Guards the -M/-MM stops_at_preprocessing
/// classification in gcc.yaml.
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn preprocess_and_dependency_only_invocations_produce_no_entries() -> Result<()> {
    let env = TestEnvironment::new("preprocess_dependency_only_no_entries")?;

    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    let cc = filename_of(COMPILER_C_PATH);
    let build = format!("{cc} -E src.c > /dev/null\n{cc} -M src.c > /dev/null\n{cc} -MM src.c > /dev/null");
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    let content = env.read_file("compile_commands.json")?;
    assert_eq!(content.trim(), "[]", "preprocess- and dependency-only invocations must produce zero entries");

    Ok(())
}

/// Given cc -MD -c src.c (a dependency file emitted as a side effect of a
/// real compile), exactly one entry is produced for src.c.
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn dependency_side_effect_compile_produces_entry() -> Result<()> {
    let env = TestEnvironment::new("dependency_side_effect_compile")?;

    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    let build = format!("{} -MD -c src.c", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;
    db.assert_contains(&CompilationEntryMatcher::new().file("src.c"))?;

    Ok(())
}

/// Given cc -o a.out -lm -O2 src.c, the resulting compile entry preserves -O2
/// but drops the link-only -lm flag.
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn link_only_flags_are_stripped_from_entries() -> Result<()> {
    let env = TestEnvironment::new("link_only_flags_stripped")?;

    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    let build = format!("{} -o a.out -lm -O2 src.c", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    let entry = db
        .entries()
        .iter()
        .find(|e| e.get("file").and_then(Value::as_str) == Some("src.c"))
        .expect("expected a compile entry for src.c");
    let args = get_arguments(entry);

    assert!(args.iter().any(|a| a == "-O2"), "compile flag -O2 must be preserved, got {:?}", args);
    assert!(!args.iter().any(|a| a == "-lm"), "link-only flag -lm must be stripped, got {:?}", args);

    Ok(())
}

/// Given cc -I first -I second -DFOO -DBAR -c src.c, the entry preserves the
/// original relative order of flags (consumers depend on it for include search
/// order and macro overrides).
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn argument_order_is_preserved_in_entries() -> Result<()> {
    let env = TestEnvironment::new("argument_order_preserved")?;

    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;
    std::fs::create_dir_all(env.test_dir().join("first"))?;
    std::fs::create_dir_all(env.test_dir().join("second"))?;

    let build = format!("{} -I first -I second -DFOO -DBAR -c src.c", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    let db = env.load_compilation_database("compile_commands.json")?;
    let entry = db
        .entries()
        .iter()
        .find(|e| e.get("file").and_then(Value::as_str) == Some("src.c"))
        .expect("expected a compile entry for src.c");
    let args = get_arguments(entry);

    let pos = |needle: &str| args.iter().position(|a| a == needle);
    let first = pos("first").expect("missing include path 'first'");
    let second = pos("second").expect("missing include path 'second'");
    let foo = pos("-DFOO").expect("missing -DFOO");
    let bar = pos("-DBAR").expect("missing -DBAR");

    assert!(first < second, "'-I first' must precede '-I second', got {:?}", args);
    assert!(foo < bar, "'-DFOO' must precede '-DBAR', got {:?}", args);

    Ok(())
}

/// Given cc --version (info-only invocation), no entry is produced.
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn info_only_invocation_produces_no_entries() -> Result<()> {
    let env = TestEnvironment::new("info_only_no_entries")?;

    let build = format!("{} --version", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    let content = env.read_file("compile_commands.json")?;
    assert_eq!(content.trim(), "[]", "info-only invocation must produce zero entries");

    Ok(())
}

/// Given cc -### -c src.c (prints the commands, runs nothing), no entry is produced.
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn print_commands_invocation_produces_no_entries() -> Result<()> {
    let env = TestEnvironment::new("print_commands_no_entries")?;
    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    let build = format!("{} -### -c src.c", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    let content = env.read_file("compile_commands.json")?;
    assert_eq!(content.trim(), "[]", "-### must produce zero entries");

    Ok(())
}

/// Given a successful build, Bear's atomic-write step removes the deterministic
/// temp file (a hidden, randomly named file next to it) so only the final
/// compile_commands.json remains in the output directory.
// Requirements: output-atomic-write
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn atomic_write_cleans_up_temp_file_on_success() -> Result<()> {
    let env = TestEnvironment::new("atomic_write_temp_cleanup")?;
    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    let build = format!("{} -c src.c -o src.o", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    env.run_bear_success(&["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()])?;

    assert!(env.file_exists("compile_commands.json"));
    assert_no_temp_files(&env)?;

    Ok(())
}

/// When the build command cannot start, the run ends in Bear's own error:
/// neither the compilation database nor the events file may be published,
/// an existing one must stay as it was, and no temp file may remain (#718).
// Requirements: output-atomic-write, input-events-format
#[test]
fn atomic_write_publishes_nothing_when_build_cannot_start() -> Result<()> {
    let cases: [(&[&str], &str); 2] = [
        (&["--output", "compile_commands.json", "--", "nosuchcmd"], "compile_commands.json"),
        (&["intercept", "--output", "events.json", "--", "nosuchcmd"], "events.json"),
    ];

    for (args, output) in cases {
        let env = TestEnvironment::new("atomic_write_no_publish_on_start_failure")?;

        env.run_bear(args)?.assert_failure()?;
        assert!(!env.file_exists(output), "{output}: must not be created");
        assert_no_temp_files(&env)?;

        env.create_source_files(&[(output, "previous content")])?;
        env.run_bear(args)?.assert_failure()?;
        assert_eq!(env.read_file(output)?, "previous content", "{output}: must stay unchanged");
        assert_no_temp_files(&env)?;
    }

    Ok(())
}

/// The events file is staged like the compilation database: written to a
/// temp file during the build and renamed into place at the end.
// Requirements: output-atomic-write, input-events-format
#[test]
#[cfg(has_executable_true)]
fn atomic_write_publishes_events_file_on_success() -> Result<()> {
    let env = TestEnvironment::new("atomic_write_events_on_success")?;

    env.run_bear_success(&["intercept", "--output", "events.json", "--", TRUE_PATH])?;

    assert!(env.file_exists("events.json"));
    assert_no_temp_files(&env)?;

    Ok(())
}

/// A replay whose input is rejected entirely ends in Bear's own error, so
/// it must not replace an existing compilation database.
// Requirements: output-atomic-write
#[test]
fn atomic_write_keeps_database_when_replay_fails() -> Result<()> {
    let env = TestEnvironment::new("atomic_write_keeps_db_on_replay_failure")?;
    env.create_source_files(&[
        ("compile_commands.json", "previous content"),
        ("events.json", "this is not an event\n"),
    ])?;

    env.run_bear(&["rewrite", "--input", "events.json", "--output", "compile_commands.json"])?
        .assert_failure()?;

    assert_eq!(env.read_file("compile_commands.json")?, "previous content");
    assert_no_temp_files(&env)?;

    Ok(())
}

/// Given an output path that exists as a non-empty directory, Bear fails
/// before the build runs (the destination cannot be written), exits non-zero,
/// and leaves the pre-existing filesystem object untouched.
// Requirements: output-atomic-write, cli-exit-codes
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn atomic_write_preserves_existing_object_on_failure() -> Result<()> {
    use std::fs;

    let env = TestEnvironment::new("atomic_write_preserves_on_failure")?;
    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    // Make the output path a non-empty directory. Bear cannot write a
    // directory, and that holds even for root, so this is stable across
    // test environments.
    let out_path = env.test_dir().join("compile_commands.json");
    fs::create_dir(&out_path)?;
    let sentinel = out_path.join("sentinel.txt");
    fs::write(&sentinel, "untouched")?;

    let build = format!("{} -c src.c -o src.o", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    // The database cannot be written (the output path is a directory), so
    // Bear must exit non-zero, and the pre-existing object must survive.
    let result =
        env.run_bear(&["--output", out_path.to_str().unwrap(), "--", SHELL_PATH, script.to_str().unwrap()])?;
    result.assert_failure()?;

    assert!(out_path.is_dir(), "output path must still be a directory after failed write");
    assert_eq!(
        fs::read_to_string(&sentinel)?,
        "untouched",
        "pre-existing content inside output path must not be modified on write failure"
    );

    Ok(())
}

/// Given a destination that becomes unwritable during the build (the build
/// itself makes a non-empty directory at the output path), the final rename
/// fails: Bear exits non-zero although the build succeeded, the destination
/// is untouched, and the temporary file is kept for debugging and named on
/// stderr.
// Requirements: output-atomic-write, cli-exit-codes
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell, has_executable_mkdir))]
fn atomic_write_keeps_temp_file_when_final_rename_fails() -> Result<()> {
    use std::fs;

    let env = TestEnvironment::new("atomic_write_rename_fails")?;
    env.create_source_files(&[("src.c", "int main(void) { return 0; }")])?;

    let out_path = env.test_dir().join("compile_commands.json");
    let sentinel = out_path.join("sentinel.txt");
    let build = format!(
        "{} -c src.c -o src.o\n{} '{}'\necho untouched > '{}'",
        filename_of(COMPILER_C_PATH),
        MKDIR_PATH,
        out_path.display(),
        sentinel.display()
    );
    let script = env.create_shell_script("build.sh", &build)?;

    let result =
        env.run_bear(&["--output", out_path.to_str().unwrap(), "--", SHELL_PATH, script.to_str().unwrap()])?;
    result.assert_failure()?;

    assert!(env.file_exists("src.o"), "the build must have compiled the source");
    assert!(out_path.is_dir(), "output path must still be the directory the build made");
    assert_eq!(fs::read_to_string(&sentinel)?, "untouched\n");
    assert!(
        result.stderr().contains(out_path.to_str().unwrap()),
        "the error must name the output path: {}",
        result.stderr()
    );
    let mut kept = Vec::new();
    for entry in fs::read_dir(env.test_dir())? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with(".compile_commands.json.") && name.ends_with(".tmp") {
            kept.push(name);
        }
    }
    assert_eq!(kept.len(), 1, "the temporary file must be kept next to the output: {kept:?}");
    assert!(
        result.stderr().contains(&kept[0]),
        "a warning must name the kept temporary file: {}",
        result.stderr()
    );

    Ok(())
}

/// Given cc -o a.out src1.c src2.c with the output field enabled via
/// configuration, every resulting entry records output = a.out (the known
/// limitation: the single -o value is copied verbatim, not inferred per
/// source).
// Requirements: output-compilation-entries
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn output_field_is_recorded_when_enabled() -> Result<()> {
    let env = TestEnvironment::new("output_field_enabled")?;

    env.create_source_files(&[
        ("src1.c", "int f1(void) { return 1; }"),
        ("src2.c", "int main(void) { return 0; }"),
    ])?;

    let build = format!("{} -o a.out src1.c src2.c", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    let config = r#"
schema: 5

intercept:
  mode: preload

entry:
  directory:
    path: as-is
  file:
    path: as-is
  arguments:
    write_as: arguments
  output:
    include: true
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    env.run_bear(&[
        "--output",
        "compile_commands.json",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ])?;

    let db = env.load_compilation_database("compile_commands.json")?;

    // Every entry from this invocation must record output = a.out.
    let compile_entries: Vec<_> = db
        .entries()
        .iter()
        .filter(|e| {
            let file = e.get("file").and_then(Value::as_str).unwrap_or("");
            file == "src1.c" || file == "src2.c"
        })
        .collect();
    assert!(!compile_entries.is_empty(), "expected compile entries for src1.c / src2.c");
    for entry in compile_entries {
        let output = entry.get("output").and_then(Value::as_str);
        assert_eq!(
            output,
            Some("a.out"),
            "entry {:?} must have output = a.out, got {:?}",
            entry.get("file"),
            output
        );
    }

    Ok(())
}

/// A fake `cc` binary whose basename is the ambiguous name `cc` and whose
/// `--version` output advertises Clang. Bear must probe the binary, classify
/// it as Clang (not GCC, which is what the regex would say), and dispatch
/// to the Clang interpreter. Verified by:
///   1. an entry for `hello.c` in the compilation database (recognition +
///      end-to-end pipeline succeeded);
///   2. a `Clang` debug log line for the cc execution AND no `GCC` log line
///      (proves dispatch went through the Clang interpreter, not the regex
///      fallback to GCC).
// Requirements: recognition-ambiguous-name-probe
#[cfg(target_family = "unix")]
#[cfg(has_preload_library)]
#[cfg(has_executable_shell)]
#[test]
fn probe_dispatches_cc_to_clang_when_version_advertises_clang() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnvironment::new("probe_dispatches_cc_to_clang")?;

    env.create_source_files(&[("hello.c", "int main(void) { return 0; }")])?;

    // Fake `cc`: a shell script that prints a Clang version banner on
    // --version and otherwise exits 0 without touching the source file.
    // The probe only cares about --version output; the build itself does
    // not need to produce object code for the recognizer to record an entry.
    let fake_cc_dir = env.test_dir().join("fake-cc");
    std::fs::create_dir(&fake_cc_dir)?;
    let fake_cc = fake_cc_dir.join("cc");
    std::fs::write(
        &fake_cc,
        "#!/bin/sh\n\
         if [ \"$1\" = \"--version\" ]; then\n\
             echo 'clang version 17.0.0 (probe-test)'\n\
             exit 0\n\
         fi\n\
         exit 0\n",
    )?;
    std::fs::set_permissions(&fake_cc, std::fs::Permissions::from_mode(0o755))?;

    // Build script prepends the fake-cc dir to PATH so the bare name `cc`
    // resolves to our script. The preload then records the absolute path
    // of the fake cc as the execution's executable, basename `cc`, which
    // is what triggers the probe.
    let build_commands =
        format!("PATH=\"{}:$PATH\" cc -c hello.c\n", fake_cc_dir.to_str().expect("test dir is valid UTF-8"),);
    let script = env.create_shell_script("build.sh", &build_commands)?;

    // Use command_bear() directly so we can force RUST_LOG=debug without
    // touching the test process env (which would race with parallel tests).
    //
    // `CPATH` carries a value that names GCC, to reproduce #716: the debug
    // log dumps the intercepted execution's environment, so a build
    // environment that merely mentions GCC (as a Gentoo package build does)
    // must not read as "the GCC interpreter recognized this command".
    //
    // It has to be a compiler-read variable rather than `CC`, which is how
    // the reported build spelled it. `CC` is a program variable: in wrapper
    // mode the runner resolves its value on PATH, so a Gentoo triplet name
    // would log a resolution warning on every other distro. `CPATH` reaches
    // the log through the same env filter (`intercept::environment`) without
    // ever being resolved, so the reproduction costs nothing on hosts that
    // have no such compiler.
    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir())
        .env("RUST_LOG", "debug")
        .env("RUST_BACKTRACE", "1")
        .env("CPATH", "/nonexistent/x86_64-pc-linux-gnu-gcc")
        .args(["--output", "compile_commands.json", "--", SHELL_PATH, script.to_str().unwrap()]);
    let output = cmd.output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "bear failed:\n{}", stderr);

    // The repro only works while the debug log carries the GCC-naming value.
    assert!(
        stderr.contains("x86_64-pc-linux-gnu-gcc"),
        "the debug log no longer shows the GCC-naming environment value.\nstderr:\n{}",
        stderr
    );

    // (1) Entry for hello.c must exist.
    let db = env.load_compilation_database("compile_commands.json")?;
    let hello_entries: Vec<_> =
        db.entries().iter().filter(|e| e.get("file").and_then(Value::as_str) == Some("hello.c")).collect();
    assert!(!hello_entries.is_empty(), "expected an entry for hello.c, got entries: {:#?}", db.entries());

    // (2) Dispatch must have gone through the Clang interpreter. The
    // OutputLogger combinator labels each line with the compiler id, so it
    // emits `clang               : Recognized(...)` when the Clang flag table
    // parses the command, and `gcc                 : Recognized(...)` if the
    // GCC flag table did. We assert the former is present and the latter is
    // absent for this run.
    let recognized = interpreters_that_recognized(&stderr);

    assert!(
        recognized.contains(&"clang"),
        "expected a `clang ... Recognized(` log line proving probe dispatched to Clang.\nstderr:\n{}",
        stderr
    );
    assert!(
        !recognized.contains(&"gcc"),
        "did not expect a `gcc ... Recognized(` log line; that would mean the probe was bypassed and the regex fell back to GCC.\nstderr:\n{}",
        stderr
    );

    Ok(())
}

/// Collect the interpreter ids that reported a `Recognized` verdict in a
/// debug log, as emitted by the `OutputLogger` combinator:
///
/// ```text
/// [...  semantic::interpreters::combinators] clang               : Recognized(Recognized { ... })
/// ```
///
/// The id and the verdict are matched positionally, not by substring: both
/// the `Execution` dump of a `NotRecognized(...)` verdict and the build
/// environment it carries can mention a compiler id in passing (a Gentoo
/// build sets `CC=x86_64-pc-linux-gnu-gcc` and `CFLAGS=-frecord-gcc-switches`,
/// for instance), and `NotRecognized(` itself ends in `Recognized(`.
fn interpreters_that_recognized(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter_map(|line| line.split_once("combinators] "))
        .filter_map(|(_, entry)| entry.split_once(": "))
        .filter(|(_, verdict)| verdict.starts_with("Recognized("))
        .map(|(id, _)| id.trim_end())
        .collect()
}

/// Regression guard for #716: the probe test above read the debug log with
/// plain `contains` checks, so a `NotRecognized` line whose environment dump
/// mentioned GCC (the Gentoo package build sets `CC=x86_64-pc-linux-gnu-gcc`)
/// read as "the probe fell back to GCC" and failed the test on a run where
/// the probe had in fact dispatched to Clang. The lines below are taken from
/// that build log.
// Requirements: recognition-ambiguous-name-probe
#[test]
fn recognized_ids_come_from_the_verdict_not_the_execution_dump() {
    let log = concat!(
        "[21:17:10.137 DEBUG bear[2649] semantic::interpreters::combinators] coreutils_to_ignore : ",
        "NotRecognized(Execution { executable: \"/tmp/fake-cc/cc\", arguments: [\"cc\", \"-c\", ",
        "\"hello.c\"], environment: {\"CC\": \"x86_64-pc-linux-gnu-gcc\", \"CFLAGS\": ",
        "\"-O2 -ggdb3 -frecord-gcc-switches\"} })\n",
        "[21:17:10.142 DEBUG bear[2649] semantic::interpreters::combinators] clang               : ",
        "Recognized(Recognized { execution: Execution { executable: \"/tmp/fake-cc/cc\", arguments: ",
        "[\"cc\", \"-c\", \"hello.c\"], environment: {} }, interpretation: Interpretation { arguments: [] }, ",
        "tool: Tool { id: \"clang\", kind: Compiler, source_mode: PerSourceStripped } })\n",
    );

    let result = interpreters_that_recognized(log);

    assert_eq!(result, vec!["clang"], "only the Recognized verdict's own id counts, got {result:?}");
}

/// Regression guard for #532: --append was unusable on large projects in the
/// 3.x C++ implementation. output-append states no time bound, so this test
/// guards the linear scaling. It synthesizes a large existing database and
/// asserts the append completes well inside a linear time budget. An O(N^2)
/// regression in the read/merge path would blow past the budget.
// Requirements: output-append
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn append_to_large_database_stays_within_budget() -> Result<()> {
    let env = TestEnvironment::new("append_to_large_database")?;

    // Synthesize an existing compile_commands.json with N entries. N is
    // large enough that a quadratic regression takes much longer than the
    // budget, but small enough that linear behaviour stays well under it.
    let n: usize = 5_000;
    let dir = env.test_dir().to_str().unwrap().to_string();
    let entries: Vec<_> = (0..n)
        .map(|i| {
            let file = format!("file_{i}.c");
            let out = format!("file_{i}.o");
            serde_json::json!({
                "directory": dir,
                "arguments": [COMPILER_C_PATH, "-c", file, "-o", out],
                "file": file,
            })
        })
        .collect();
    let existing = serde_json::to_string(&entries)?;
    std::fs::write(env.test_dir().join("compile_commands.json"), existing)?;

    env.create_source_files(&[("new.c", "int main() { return 0; }")])?;
    for i in 0..n {
        std::fs::write(env.test_dir().join(format!("file_{i}.c")), "")?;
    }
    let cmd = format!("{} -c new.c -o new.o", filename_of(COMPILER_C_PATH));
    let script_path = env.create_shell_script("build.sh", &cmd)?;

    let started = std::time::Instant::now();
    env.run_bear_success(&[
        "--append",
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;
    let elapsed = started.elapsed();

    // Soft upper bound: linear append of N+1 entries fits inside a second
    // on any modern machine. 60s gives huge headroom for slow CI runners
    // doing linear work, while still failing loudly on a quadratic
    // regression (5_000^2 = 25M ops vs 5_000 ops).
    assert!(
        elapsed < std::time::Duration::from_secs(60),
        "append of one entry into a {n}-entry database took {elapsed:?}; \
         expected linear-time behaviour"
    );

    // The N synthesized entries must survive plus at least one new entry
    // for new.c. Some hosts (e.g. ccache masquerade in PATH) capture
    // multiple events for a single compile; the exact count is host-
    // dependent, but the lower bound is invariant.
    let db = env.load_compilation_database("compile_commands.json")?;
    assert!(
        db.entries().len() > n,
        "expected more than {n} entries after appending one compile to a \
         {n}-entry database, got {}",
        db.entries().len()
    );
    db.assert_contains(&CompilationEntryMatcher::new().file("new.c"))?;

    Ok(())
}

/// Fails when a temporary output file (hidden, `.tmp` suffix) is left in the
/// test directory.
fn assert_no_temp_files(env: &TestEnvironment) -> Result<()> {
    let mut leftovers = Vec::new();
    for entry in std::fs::read_dir(env.test_dir())? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name.ends_with(".tmp") {
            leftovers.push(name);
        }
    }
    assert!(leftovers.is_empty(), "temp files must not be left behind: {leftovers:?}");
    Ok(())
}
