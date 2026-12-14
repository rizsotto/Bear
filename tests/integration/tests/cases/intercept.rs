// SPDX-License-Identifier: GPL-3.0-or-later

//! Intercept functionality tests for Bear integration
//!
//! These tests verify that Bear's command interception works correctly
//! across different scenarios, ported from the Python/lit test suite.

use crate::fixtures::constants::*;
use crate::fixtures::infrastructure::*;
use anyhow::Result;

/// Test basic command interception with preload mechanism
// Requirements: interception-preload-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_executable_compiler_c)]
fn basic_command_interception() -> Result<()> {
    let env = TestEnvironment::new("basic_intercept")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Run intercept mode to capture commands
    env.run_bear_success(&["intercept", "--output", "events.json", "--", COMPILER_C_PATH, "-c", "test.c"])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should have at least one event
    assert!(!events.events().is_empty());

    // Should contain compiler execution event
    let compiler_matcher = event_matcher!(executable_path: COMPILER_C_PATH.to_string());
    events.assert_contains(&compiler_matcher)?;

    Ok(())
}

/// Test shell command interception. Running without any interception
/// configuration on a Unix host also exercises the default mode
/// selection: only the preload mechanism can observe the shell process.
// Requirements: interception-preload-mechanism, interception-mechanism-selection
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_compiler_c, has_executable_echo, has_executable_shell))]
fn shell_command_interception() -> Result<()> {
    let env = TestEnvironment::new("shell_intercept")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Create shell script that runs compiler
    let build_commands = [
        format!("{} \"Starting build...\"", ECHO_PATH),
        format!("{} -c test.c -o test.o", COMPILER_C_PATH),
        format!("{} \"Build complete\"", ECHO_PATH),
    ]
    .join("\n");

    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Intercept shell script execution
    env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should have captured events
    assert!(!events.events().is_empty());

    // Should capture shell execution
    let shell_matcher = event_matcher!(executable_name: "sh".to_string());
    events.assert_contains(&shell_matcher)?;

    // Should capture compiler execution
    let compiler_matcher = event_matcher!(executable_path: COMPILER_C_PATH.to_string());
    events.assert_contains(&compiler_matcher)?;

    Ok(())
}

/// Test shell commands without shebang
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_echo, has_executable_shell))]
fn shell_commands_without_shebang() -> Result<()> {
    let env = TestEnvironment::new("shell_no_shebang")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Create shell script WITHOUT shebang
    let shell_script = [
        format!("{} \"Building without shebang...\"", ECHO_PATH),
        format!("{} -c test.c", COMPILER_C_PATH),
        format!("{} \"Done\"", ECHO_PATH),
    ]
    .join("\n");
    let script_path = env.create_build_script("build_no_shebang.sh", &shell_script)?;

    let _output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should still capture commands even without shebang
    events.assert_min_count(1)?;

    Ok(())
}

/// Test parallel command interception
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn parallel_command_interception() -> Result<()> {
    let env = TestEnvironment::new("parallel_intercept")?;

    // Create multiple source files
    for i in 1..=4 {
        env.create_source_files(&[(
            &format!("test_{}.c", i),
            &format!("int func_{}() {{ return {}; }}", i, i),
        )])?;
    }

    // Create parallel build script
    let build_commands = [
        format!("{} -c test_1.c &", filename_of(COMPILER_C_PATH)),
        format!("{} -c test_2.c &", filename_of(COMPILER_C_PATH)),
        format!("{} -c test_3.c &", filename_of(COMPILER_C_PATH)),
        format!("{} -c test_4.c &", filename_of(COMPILER_C_PATH)),
        "wait".to_string(),
    ]
    .join("\n");
    let script_path = env.create_shell_script("parallel_build.sh", &build_commands)?;

    env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Each of the 4 parallel compiler invocations must be captured exactly
    // once. Match the full argument vector rather than the executable name:
    // where `gcc` is a compiler wrapper script (nixpkgs) or a ccache masquerade
    // link, its exec of the real compiler shows up under the same name and
    // doubles a name-only count.
    for i in 1..=4 {
        let specific_compiler_matcher =
            EventMatcher::new().executable_name(filename_of(COMPILER_C_PATH)).arguments(vec![
                filename_of(COMPILER_C_PATH).to_string(),
                "-c".to_string(),
                format!("test_{}.c", i),
            ]);
        events.assert_count_matching(&specific_compiler_matcher, 1)?;
    }

    Ok(())
}

/// Test build stdout capture during interception
#[test]
#[cfg(all(has_executable_shell, has_executable_echo, has_executable_true))]
fn build_stdout_capture() -> Result<()> {
    let env = TestEnvironment::new("stdout_capture")?;

    // Create script that outputs to stdout
    let script_commands = [
        format!("\"{}\" \"This goes to stdout\"", ECHO_PATH),
        format!("\"{}\" \"This also goes to stdout\"", ECHO_PATH),
        format!("\"{}\"", TRUE_PATH),
    ]
    .join("\n");

    let script_path = env.create_shell_script("stdout_test.sh", &script_commands)?;

    let output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Stdout should be preserved
    assert!(output.stdout().contains("This goes to stdout"));
    assert!(output.stdout().contains("This also goes to stdout"));

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Events should still be captured
    events.assert_min_count(1)?;

    Ok(())
}

/// Test build stderr capture during interception
#[test]
#[cfg(all(has_executable_shell, has_executable_echo, has_executable_true))]
fn build_stderr_capture() -> Result<()> {
    let env = TestEnvironment::new("stderr_capture")?;

    // Create script that outputs to stderr
    let script_commands = [
        format!("\"{}\" \"This goes to stderr\" >&2", ECHO_PATH),
        format!("\"{}\" \"This also goes to stderr\" >&2", ECHO_PATH),
        format!("\"{}\"", TRUE_PATH),
    ]
    .join("\n");

    let script_path = env.create_shell_script("stderr_test.sh", &script_commands)?;

    let output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Stderr should be preserved in the stderr stream
    assert!(output.stderr().contains("This goes to stderr"));
    assert!(output.stderr().contains("This also goes to stderr"));

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Events should still be captured
    events.assert_min_count(1)?;

    Ok(())
}

/// Test interception with empty environment
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_env))]
fn intercept_empty_environment() -> Result<()> {
    let env = TestEnvironment::new("empty_env_intercept")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Run with minimal environment
    let _output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        ENV_PATH,
        "-i",
        "PATH=/usr/bin:/bin",
        COMPILER_C_PATH,
        "-c",
        "test.c",
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should still capture execution even with empty environment
    events.assert_min_count(1)?;

    Ok(())
}

/// Test libtool command interception
///
/// Note: This test might be fragile test, because libtool versions are different.
/// eg.: MacOS CI was failing to complain about "unknown option character `-' in: --mode=compile".
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_libtool, has_executable_compiler_c))]
fn libtool_command_interception() -> Result<()> {
    let env = TestEnvironment::new("libtool_intercept")?;

    env.create_source_files(&[("lib.c", "int lib_func() { return 42; }")])?;

    // Use libtool to compile a library
    let _output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        LIBTOOL_PATH,
        "--mode=compile",
        "--tag=CC",
        COMPILER_C_PATH,
        "-c",
        "lib.c",
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should capture libtool and compiler invocations
    events.assert_min_count(1)?;

    // Should have captured libtool execution
    let libtool_matcher = EventMatcher::new().executable_name("libtool".to_string());
    events.assert_contains(&libtool_matcher)?;

    Ok(())
}

/// In wrapper mode, Bear creates a deterministic `.bear/` directory in the
/// working directory during the build and removes it automatically on exit.
/// Verify both: the build observes `.bear/` while it runs, and after Bear
/// returns the directory is gone. The config forces wrapper mode on a host
/// whose default is preload, so the observed `.bear/` directory is also
/// evidence that the configuration override selected the wrapper mechanism.
// Requirements: interception-wrapper-mechanism, interception-mechanism-selection
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_creates_and_cleans_up_bear_directory() -> Result<()> {
    let env = TestEnvironment::new("wrapper_bear_dir_cleanup")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Build script records whether `.bear/` was present during the build,
    // then invokes the compiler via $CC so the wrapper is exercised.
    let build = r#"if [ -d .bear ]; then echo present > bear_dir_status.txt; else echo missing > bear_dir_status.txt; fi
$CC -c test.c -o test.o
"#;
    let script = env.create_shell_script("build.sh", build)?;

    // Config forces wrapper mode and does not list compilers: Bear discovers
    // them via the CC env var and PATH scan (masquerade-aware, see
    // `interception-wrapper-masquerade`).
    let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir()).env("CC", filename_of(COMPILER_C_PATH)).args([
        "--config",
        config_path.to_str().unwrap(),
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ]);
    let output = cmd.output()?;
    assert!(
        output.status.success(),
        "bear failed: stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let status = env.read_file("bear_dir_status.txt")?;
    assert_eq!(status.trim(), "present", "expected .bear/ to exist during the build, got {status:?}");

    let bear_dir = env.test_dir().join(".bear");
    assert!(
        !bear_dir.exists(),
        ".bear/ must be cleaned up after Bear exits but still present at {bear_dir:?}"
    );

    Ok(())
}

/// Two back-to-back wrapper-mode runs in the same working directory must each
/// create `.bear/` (deterministic name, not a random temp dir) and clean it
/// up. This matches the "deterministic directory" guarantee so that paths
/// recorded during `./configure` survive when a follow-on step re-runs Bear.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_bear_directory_is_deterministic_across_runs() -> Result<()> {
    let env = TestEnvironment::new("wrapper_bear_dir_deterministic")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let build = r#"ls -d .bear >> bear_dir_observed.txt 2>/dev/null || echo missing >> bear_dir_observed.txt
$CC -c test.c -o test.o
"#;
    let script = env.create_shell_script("build.sh", build)?;

    let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    for _ in 0..2 {
        let mut cmd = env.command_bear();
        cmd.current_dir(env.test_dir()).env("CC", filename_of(COMPILER_C_PATH)).args([
            "--config",
            config_path.to_str().unwrap(),
            "--output",
            "compile_commands.json",
            "--",
            SHELL_PATH,
            script.to_str().unwrap(),
        ]);
        let output = cmd.output()?;
        assert!(
            output.status.success(),
            "bear failed on iteration: stdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!env.test_dir().join(".bear").exists(), ".bear/ must be cleaned up after each Bear run");
    }

    // Each run logged a line with the observed directory. Both lines must be
    // the deterministic `.bear/` form (no random temp dir), confirming the
    // name is stable across invocations.
    let observed = env.read_file("bear_dir_observed.txt")?;
    let lines: Vec<&str> = observed.lines().collect();
    assert_eq!(lines.len(), 2, "expected two observation lines, got {observed:?}");
    for line in &lines {
        assert_eq!(*line, ".bear", "wrapper directory must be the deterministic `.bear`, got {line:?}");
    }

    Ok(())
}

// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_leaves_cargo_variables_alone() -> Result<()> {
    let env = TestEnvironment::new("wrapper_cargo_vars_untouched")?;
    // A compiler name as the value: were RUSTC rewritten, it would turn into
    // the wrapper path.
    let value = filename_of(COMPILER_C_PATH);
    let script = env.create_shell_script("build.sh", "printf '%s' \"$RUSTC\" > rustc_seen.txt\n")?;
    let config = "schema: 5\n\nintercept:\n  mode: wrapper\n";
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir()).env("RUSTC", &value).args([
        "--config",
        config_path.to_str().unwrap(),
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ]);
    let output = cmd.output()?;
    assert!(
        output.status.success(),
        "bear failed: stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let result = env.read_file("rustc_seen.txt")?;
    assert_eq!(result, value, "RUSTC must reach the build unchanged");
    Ok(())
}

/// A hint for an unusual compiler does not turn the PATH scan off (issue
/// #460): the build runs `cc` by its bare name, and that call still has an
/// entry, with and without the hint.
///
/// The build must call the compiler by its bare name, resolved through PATH.
/// Compilers named in the compiler environment variables are registered in
/// both cases, so a `$CC`-based script would be intercepted in the second run
/// too; those variables are stripped from both children for the same reason.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_hint_for_an_unusual_compiler_keeps_path_discovery() -> Result<()> {
    // Every `program_env` key. Bear registers a wrapper for these regardless
    // of the configuration, so one left set by the host would wrap the
    // compiler in both runs and hide a scan that was switched off.
    const COMPILER_ENV_VARS: [&str; 27] = [
        "CC",
        "CXX",
        "CPP",
        "FC",
        "AR",
        "AS",
        "M2C",
        "PC",
        "LEX",
        "YACC",
        "LINT",
        "CUDACXX",
        "CUDAHOSTCXX",
        "HIPCXX",
        "HIPHOSTCXX",
        "ISPC",
        "OBJC",
        "OBJCXX",
        "RC",
        "SWIFTC",
        "SYCLCXX",
        "ASM",
        "ASM_NASM",
        "ASM_MASM",
        "ASM_MARMASM",
        "ASM_POASM",
        "ASM-ATT",
    ];

    let env = TestEnvironment::new("wrapper_hint_keeps_path_discovery")?;
    env.create_source_files(&[
        ("test.c", "int main() { return 0; }"),
        ("hinted.c", "int main() { return 0; }"),
    ])?;

    // A compiler stand-in that only the hint can make an entry for.
    let decoy = env.create_shell_script("decoy-cc", "exit 0")?;

    // Both run by bare name, resolved through PATH, the only shape the wrapper
    // can see. The decoy is not on PATH: only its wrapper makes it findable,
    // so without the hint the first call fails and the build goes on.
    let build =
        format!("decoy-cc -c hinted.c -o hinted.o\n{} -c test.c -o test.o\n", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;

    let control_config = r#"
schema: 5

intercept:
  mode: wrapper
"#
    .to_string();
    let configured_config = format!(
        r#"
schema: 5

intercept:
  mode: wrapper

recognize:
  - match: '{decoy}'
    as: gcc
"#,
        decoy = decoy.display()
    );

    let cases = [
        ("control: no hint", control_config, "control.json", false),
        ("a hint for an unusual compiler", configured_config, "configured.json", true),
    ];

    for (case, config, output, hinted) in cases {
        let config_path = env.test_dir().join(format!("{output}.config.yaml"));
        std::fs::write(&config_path, &config)?;

        let mut cmd = env.command_bear();
        cmd.current_dir(env.test_dir()).args([
            "--config",
            config_path.to_str().unwrap(),
            "--output",
            output,
            "--",
            SHELL_PATH,
            script.to_str().unwrap(),
        ]);
        for key in COMPILER_ENV_VARS {
            cmd.env_remove(key);
        }
        let run = cmd.output()?;
        assert!(
            run.status.success(),
            "[{case}] bear failed, so neither outcome can be trusted:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );

        let result = env.load_compilation_database(output)?;
        let intercepted = result
            .entries()
            .iter()
            .any(|entry| entry.get("file").and_then(|v| v.as_str()).is_some_and(|f| f.ends_with("test.c")));
        assert!(intercepted, "[{case}] expected test.c in the database, got: {:#?}", result.entries());
        let hinted_seen = result
            .entries()
            .iter()
            .any(|entry| entry.get("file").and_then(|v| v.as_str()).is_some_and(|f| f.ends_with("hinted.c")));
        assert_eq!(hinted_seen, hinted, "[{case}] hinted.c in the database: {:#?}", result.entries());
    }

    Ok(())
}

/// Runs Bear in wrapper mode with `config`, the build script and extra
/// environment variables. The output goes to `db.json`.
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn run_wrapper_build(
    env: &TestEnvironment,
    config: &str,
    script: &std::path::Path,
    vars: &[(&str, &str)],
) -> Result<std::process::Output> {
    let config_path = env.create_config(config)?;
    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir()).env("RUST_LOG", "info");
    for (key, value) in vars {
        cmd.env(key, value);
    }
    cmd.args([
        "--config",
        config_path.to_str().unwrap(),
        "--output",
        "db.json",
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ]);
    Ok(cmd.output()?)
}

/// `PATH` with `dir` in front of the host's value.
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn path_with_first(dir: &std::path::Path) -> String {
    format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default())
}

/// `PATH` is `tools/` and the host's value, and the build runs `my-gcc.sh`
/// by its bare name. Nothing recognizes that script by its name, so only a
/// hint that matches its name can make an entry, and only the extra list
/// can make Bear wrap it (the pattern wraps nothing).
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn wrapper_mode_extra_list_wraps_a_name_the_scan_misses() -> Result<()> {
    let env = TestEnvironment::new("wrapper_extra_name")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;
    std::fs::create_dir(env.test_dir().join("tools"))?;
    env.create_build_script("tools/my-gcc.sh", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    let script = env.create_shell_script("build.sh", "my-gcc.sh -c test.c\n")?;
    let path = path_with_first(&env.test_dir().join("tools"));
    let hint = "recognize:\n  - match: 'my-gcc.*'\n    as: gcc\n";
    let cases = [
        ("pattern hint only", format!("schema: 5\nintercept:\n  mode: wrapper\n{hint}"), 0),
        (
            "name in the extra list",
            format!("schema: 5\nintercept:\n  mode: wrapper\n  wrap: [my-gcc.sh]\n{hint}"),
            1,
        ),
    ];

    for (case, config, expected) in cases {
        let run = run_wrapper_build(&env, &config, &script, &[("PATH", &path)])?;

        assert!(run.status.success(), "[{case}] {}", String::from_utf8_lossy(&run.stderr));
        env.load_compilation_database("db.json")?.assert_count(expected)?;
    }
    Ok(())
}

/// The build puts `late/` on PATH itself, after Bear started, so only an
/// absolute path in the extra list can wrap `late-cc`.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn wrapper_mode_extra_list_wraps_a_program_the_build_adds_to_path() -> Result<()> {
    let env = TestEnvironment::new("wrapper_extra_absolute")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;
    std::fs::create_dir(env.test_dir().join("late"))?;
    let late = env.create_build_script("late/late-cc", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    let build = format!("PATH=\"$PATH:{}\"\nlate-cc -c test.c\n", env.test_dir().join("late").display());
    let script = env.create_shell_script("build.sh", &build)?;
    let config = format!(
        "schema: 5\nintercept:\n  mode: wrapper\n  wrap: ['{}']\nrecognize:\n  - match: late-cc\n    as: gcc\n",
        late.display()
    );

    let run = run_wrapper_build(&env, &config, &script, &[])?;

    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    env.load_compilation_database("db.json")?.assert_count(1)?;
    Ok(())
}

/// A hint that matches every name must not wrap the shell: the wrap set
/// comes from the built-in names, not from the hints.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_match_everything_hint_does_not_wrap_the_shell() -> Result<()> {
    let env = TestEnvironment::new("wrapper_match_everything")?;
    let script =
        env.create_shell_script("build.sh", "for f in .bear/*; do echo \"${f##*/}\"; done > wrapped.txt\n")?;
    let config = "schema: 5\nintercept:\n  mode: wrapper\nrecognize:\n  - match: '*'\n    as: gcc\n";

    let run = run_wrapper_build(&env, config, &script, &[])?;

    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let wrapped = env.read_file("wrapped.txt")?;
    let names: Vec<&str> = wrapped.lines().collect();
    let compiler = filename_of(COMPILER_C_PATH);
    let shell = filename_of(SHELL_PATH);
    assert!(names.contains(&compiler.as_str()), "the scan must still wrap {compiler}: {names:?}");
    assert!(!names.contains(&shell.as_str()), "the shell must not be wrapped: {names:?}");
    Ok(())
}

/// A plain name hint wraps the first program with that name on PATH, and the
/// call that the build makes through PATH is recorded with that program.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn wrapper_mode_name_hint_wraps_the_first_program_on_path() -> Result<()> {
    let env = TestEnvironment::new("wrapper_name_hint_first")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;
    for dir in ["first", "second"] {
        std::fs::create_dir(env.test_dir().join(dir))?;
    }
    let first = env.create_build_script("first/my-cc.sh", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    env.create_build_script("second/my-cc.sh", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    let script = env.create_shell_script("build.sh", "my-cc.sh -c test.c\n")?;
    let path = format!(
        "{}:{}",
        env.test_dir().join("first").display(),
        path_with_first(&env.test_dir().join("second"))
    );
    let config = "schema: 5\nintercept:\n  mode: wrapper\nrecognize:\n  - match: my-cc.sh\n    as: gcc\n";

    let run = run_wrapper_build(&env, config, &script, &[("PATH", &path)])?;

    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let db = env.load_compilation_database("db.json")?;
    db.assert_count(1)?;
    let entry = &db.entries()[0];
    let text = entry.to_string();
    assert!(text.contains(&first.display().to_string()), "expected the first program: {text}");
    Ok(())
}

/// A name item that a variable already wrapped under that name is satisfied,
/// so a normal run says nothing.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn wrapper_mode_name_item_satisfied_by_a_variable_is_silent() -> Result<()> {
    let env = TestEnvironment::new("wrapper_name_silent")?;
    std::fs::create_dir(env.test_dir().join("a"))?;
    std::fs::create_dir(env.test_dir().join("b"))?;
    let winner = env.create_build_script("a/dup-cc", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    env.create_build_script("b/dup-cc", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    let script = env.create_shell_script("build.sh", "exit 0\n")?;
    let path = path_with_first(&env.test_dir().join("b"));
    let config = "schema: 5\nintercept:\n  mode: wrapper\n  wrap: [dup-cc]\nrecognize:\n  - match: dup-cc\n    as: gcc\n";

    let run = run_wrapper_build(&env, config, &script, &[("CC", winner.to_str().unwrap()), ("PATH", &path)])?;

    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!stderr.contains("not wrapping"), "{stderr}");
    Ok(())
}

/// An extra item that is not found is skipped, and a normal run says nothing.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn wrapper_mode_extra_item_that_is_not_found_is_skipped_quietly() -> Result<()> {
    let env = TestEnvironment::new("wrapper_extra_missing")?;
    let script = env.create_shell_script("build.sh", "exit 0\n")?;
    let config =
        "schema: 5\nintercept:\n  mode: wrapper\n  wrap: [/nonexistent/sdk/bin/cc, no-such-tool-xyz]\n";

    let run = run_wrapper_build(&env, config, &script, &[("RUST_LOG", "warn")])?;

    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!stderr.contains("no-such-tool-xyz") && !stderr.contains("/nonexistent"), "{stderr}");
    Ok(())
}

/// A compiler variable wins a clash on the file name with an extra item,
/// and Bear says the item was not wrapped.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(has_executable_shell)]
fn wrapper_mode_compiler_variable_wins_a_clash_and_the_loser_is_reported() -> Result<()> {
    let env = TestEnvironment::new("wrapper_clash")?;
    for dir in ["a", "b"] {
        std::fs::create_dir(env.test_dir().join(dir))?;
    }
    let winner = env.create_build_script("a/dup-cc", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    let loser = env.create_build_script("b/dup-cc", &format!("#!{SHELL_PATH}\nexit 0\n"))?;
    let script = env.create_shell_script("build.sh", "exit 0\n")?;
    let config = format!("schema: 5\nintercept:\n  mode: wrapper\n  wrap: ['{}']\n", loser.display());

    let run = run_wrapper_build(&env, &config, &script, &[("CC", winner.to_str().unwrap())])?;

    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("not wrapping") && stderr.contains(&loser.display().to_string()), "{stderr}");
    assert!(stderr.contains(&format!("dup-cc -> {}", winner.display())), "{stderr}");
    Ok(())
}

/// A hint path that does not exist is not wrapped, and does not break the
/// build: the PATH scan still runs.
// Requirements: recognition-compiler-names, interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_missing_hint_path_does_not_break_the_build() -> Result<()> {
    let env = TestEnvironment::new("wrapper_missing_hint_path")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;
    let build = format!("{} -c test.c -o test.o\n", filename_of(COMPILER_C_PATH));
    let script = env.create_shell_script("build.sh", &build)?;
    let config = env.create_config(
        "schema: 5\nintercept:\n  mode: wrapper\nrecognize:\n  - match: /nonexistent/sdk/bin/cc\n    as: gcc\n",
    )?;

    let result = env.run_bear(&[
        "--config",
        config.to_str().unwrap(),
        "--output",
        "db.json",
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ])?;

    result.assert_success()?;
    env.load_compilation_database("db.json")?.assert_count(1)?;
    Ok(())
}

/// Test wrapper-based interception
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_echo))]
fn wrapper_based_interception() -> Result<()> {
    let env = TestEnvironment::new("wrapper_intercept")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Create a compiler wrapper script
    let wrapper_commands = format!(
        r#"{} "Wrapper called with: $@"
exec {} "$@""#,
        ECHO_PATH, COMPILER_C_PATH
    );

    let wrapper_path = env.create_shell_script("cc-wrapper", &wrapper_commands)?;

    // Test with wrapper-based interception (when preload isn't available)
    let _output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        wrapper_path.to_str().unwrap(),
        "-c",
        "test.c",
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should capture wrapper execution
    events.assert_min_count(1)?;

    // Should contain wrapper execution
    let wrapper_matcher = EventMatcher::new().executable_name("cc-wrapper".to_string());
    events.assert_contains(&wrapper_matcher)?;

    Ok(())
}

/// Test Unicode handling in shell commands
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_shell, has_executable_echo, has_executable_true))]
fn unicode_shell_commands() -> Result<()> {
    let env = TestEnvironment::new("unicode_intercept")?;

    // Create script with Unicode content
    let unicode_commands = [
        format!("\"{}\" \"Testing Unicode: αβγδε 中文 🚀\"", ECHO_PATH),
        format!("\"{}\" \"Файл с русскими именами\"", ECHO_PATH),
        format!("\"{}\"", TRUE_PATH),
    ]
    .join("\n");

    let script_path = env.create_shell_script("unicode_test.sh", &unicode_commands)?;

    let output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Should handle Unicode properly
    assert!(output.stdout().contains("αβγδε"));
    assert!(output.stdout().contains("中文"));
    assert!(output.stdout().contains("🚀"));

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Events should be captured properly despite Unicode content
    events.assert_min_count(2)?;

    Ok(())
}

/// Test interception with ISO-8859-2 encoding
///
/// This test verifies that Bear can properly intercept commands from shell scripts
/// that are encoded in ISO-8859-2 (Latin-2) character encoding, which is commonly
/// used in Central and Eastern European languages.
///
/// The test:
/// 1. Creates a shell script with Polish characters (ąęłńóśźż) that exist in ISO-8859-2
/// 2. Ensures the script file is actually written with ISO-8859-2 encoding (not UTF-8)
/// 3. Verifies that Bear can intercept commands from such encoded scripts
/// 4. Confirms that the encoding doesn't interfere with event capture
///
/// This addresses real-world scenarios where legacy build systems or scripts
/// may use non-UTF-8 encodings, particularly in European development environments.
#[test]
#[cfg(has_preload_library)]
#[cfg(all(has_executable_shell, has_executable_echo, has_executable_true))]
fn iso8859_2_encoding() -> Result<()> {
    let env = TestEnvironment::new("iso8859_2")?;

    // Create script with ISO-8859-2 characters (Polish characters that exist in ISO-8859-2)
    // These specific characters (ąęłńóśźż) are chosen because they:
    // - Are valid in ISO-8859-2 encoding
    // - Would be encoded differently in UTF-8
    // - Represent common characters in Polish and other Central European languages
    let script_commands =
        [format!("\"{}\" 'Testing ISO-8859-2: ąęłńóśźż'", ECHO_PATH), format!("\"{}\"", TRUE_PATH)]
            .join("\n");

    // Create the script with ISO-8859-2 encoding (not UTF-8)
    let script_path =
        env.create_shell_script_with_encoding("iso_test.sh", &script_commands, encoding_rs::ISO_8859_2)?;

    // Verify the script file is actually encoded in ISO-8859-2
    // This is the key improvement: we now actually verify the encoding is correct
    assert!(
        env.verify_file_encoding(&script_path, encoding_rs::ISO_8859_2)?,
        "Script file should be encoded in ISO-8859-2"
    );

    let _output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should handle encoding properly - Bear should intercept commands successfully
    // regardless of the script's character encoding
    events.assert_min_count(2)?;

    Ok(())
}

/// Test Valgrind integration
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_valgrind, has_executable_compiler_c))]
fn valgrind_integration() -> Result<()> {
    let env = TestEnvironment::new("valgrind_intercept")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let _output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        VALGRIND_PATH,
        "--tool=memcheck",
        COMPILER_C_PATH,
        "-c",
        "test.c",
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should capture valgrind execution
    events.assert_min_count(1)?;

    // Should contain valgrind execution
    let valgrind_matcher = EventMatcher::new().executable_name("valgrind".to_string());
    events.assert_contains(&valgrind_matcher)?;

    Ok(())
}

/// Test fakeroot integration
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_fakeroot, has_executable_compiler_c))]
fn fakeroot_integration() -> Result<()> {
    let env = TestEnvironment::new("fakeroot_intercept")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let _output = env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        FAKEROOT_PATH,
        COMPILER_C_PATH,
        "-c",
        "test.c",
    ])?;

    // Load and verify events
    let events = env.load_events_file("events.json")?;

    // Should capture fakeroot execution
    events.assert_min_count(1)?;

    // Should contain fakeroot execution
    let fakeroot_matcher = EventMatcher::new().executable_name("fakeroot".to_string());
    events.assert_contains(&fakeroot_matcher)?;

    Ok(())
}

/// Test that wrapper mode resolves bare compiler names from CC env var via PATH.
///
/// Covers the PATH resolution part of issue #686: when CC is set to a bare name
/// (e.g. "gcc" instead of "/usr/bin/gcc"), Bear's wrapper mode must resolve it
/// through PATH before registering wrapper targets. On ccache-equipped hosts
/// the bare-name resolution also exercises `interception-wrapper-masquerade`,
/// since Bear must step past the ccache masquerade directory to reach the
/// real compiler.
// Requirements: interception-wrapper-mechanism, interception-wrapper-masquerade
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_resolves_cc_bare_name_via_path() -> Result<()> {
    let env = TestEnvironment::new("wrapper_cc_bare_name")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let compiler_filename = filename_of(COMPILER_C_PATH);

    // Build script uses $CC so the wrapper intercepts the call.
    let build_commands = "$CC -c test.c".to_string();
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    // Config forces wrapper mode. No `recognize:` entry -- Bear discovers the
    // compiler via CC (masquerade-aware resolution).
    let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    // Run the full bear pipeline with CC set to the bare compiler name (no path).
    // Bear must resolve "gcc" via PATH before creating wrapper symlinks.
    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir())
        .env("RUST_LOG", "debug")
        .env("RUST_BACKTRACE", "1")
        .env("CC", &compiler_filename)
        .args([
            "--config",
            config_path.to_str().unwrap(),
            "--output",
            "compile_commands.json",
            "--",
            SHELL_PATH,
            script_path.to_str().unwrap(),
        ]);

    let output = cmd.output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);

    // Verify Bear resolved the bare CC name: the CC env var should be
    // overridden to point to a wrapper in the .bear directory. Without
    // PATH resolution, this would fail with "Executable not found".
    assert!(
        !stderr.contains("Skipping compiler env var CC="),
        "Bear should resolve CC={} via PATH, but it was skipped:\n{}",
        compiler_filename,
        stderr,
    );

    // Build should succeed and produce a compilation database entry.
    assert!(output.status.success(), "bear failed:\n{}", stderr);

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    Ok(())
}

/// Reporting failures must not affect the build. In wrapper mode the
/// collector address reaches the agents through the wrapper configuration
/// file (`.bear/wrappers.cfg`), which every wrapper invocation re-reads.
/// So the build script can repoint it at an endpoint nothing listens on
/// (port 1 refuses connections, and a missing socket path does too)
/// before invoking the compiler. The wrapper's report then
/// fails, yet the real compiler still runs and produces its object file,
/// and Bear's exit code reflects the build alone.
///
/// The preload mechanism carries the same contract, but its endpoint cannot
/// be made unreachable end-to-end here. The collector lives inside the Bear
/// process, and the preload library restores the session state in child
/// environments. See the restoration policy in
/// `crates/intercept-preload/src/session.rs`.
// Requirements: interception-wrapper-mechanism
#[test]
#[cfg(target_family = "unix")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_reporting_failure_does_not_affect_build() -> Result<()> {
    let env = TestEnvironment::new("wrapper_reporting_failure")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Rewrite the collector address to a port nothing listens on, then
    // compile via $CC so the wrapper is exercised with the dead endpoint.
    // The rewrite handles the UNIX socket form and both loopback forms
    // (the TCP fallback can still happen).
    let build = r#"sed -e 's|unix:[^"]*|unix:/nonexistent/bear/sock|' -e 's/127\.0\.0\.1:[0-9]*/127.0.0.1:1/' -e 's/::1\]:[0-9]*/::1]:1/' .bear/wrappers.cfg > .bear/wrappers.cfg.tmp
mv .bear/wrappers.cfg.tmp .bear/wrappers.cfg
$CC -c test.c -o test.o
"#;
    let script = env.create_shell_script("build.sh", build)?;

    let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir()).env("CC", filename_of(COMPILER_C_PATH)).args([
        "--config",
        config_path.to_str().unwrap(),
        "--output",
        "compile_commands.json",
        "--",
        SHELL_PATH,
        script.to_str().unwrap(),
    ]);
    let output = cmd.output()?;

    // The build must succeed end-to-end despite the reporting failure.
    assert!(
        output.status.success(),
        "bear must exit with the build's success despite the unreachable endpoint:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(env.file_exists("test.o"), "the real compiler must have run and produced its object file");

    // The dead endpoint was really in effect: the compile was never
    // reported, so the database holds no entry for it.
    let db = env.load_compilation_database("compile_commands.json")?;
    let has_entry =
        db.entries().iter().any(|entry| entry.get("file").and_then(|v| v.as_str()) == Some("test.c"));
    assert!(!has_entry, "the compile must not have reached the collector through the dead endpoint");

    Ok(())
}

/// Test that wrapper mode handles a compiler env var that carries trailing
/// flags (e.g. `CC="gcc -std=c11"`). Bear must extract the program token,
/// register a wrapper for it, and rewrite the env var so the build command
/// still receives the flags.
// Requirements: interception-cc-command-line
#[test]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_handles_cc_with_trailing_flags() -> Result<()> {
    let env = TestEnvironment::new("wrapper_cc_with_flags")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let compiler_filename = filename_of(COMPILER_C_PATH);

    // Build script uses `$CC` so the shell word-splits the env var value
    // into compiler + flags when invoking the wrapper, which is the shape
    // this test is about.
    let build_commands = "$CC -c test.c".to_string();
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    let cc_value = format!("{} -DBEAR_TEST_FLAG=1", compiler_filename);

    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir())
        .env("RUST_LOG", "debug")
        .env("RUST_BACKTRACE", "1")
        .env("CC", &cc_value)
        .args([
            "--config",
            config_path.to_str().unwrap(),
            "--output",
            "compile_commands.json",
            "--",
            SHELL_PATH,
            script_path.to_str().unwrap(),
        ]);

    let output = cmd.output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);

    // Bear must not skip CC: the whole point of this requirement is that
    // values with trailing flags reach wrapper registration.
    assert!(
        !stderr.contains("Skipping compiler env var CC="),
        "Bear should accept CC={:?}, but it was skipped:\n{}",
        cc_value,
        stderr,
    );

    assert!(output.status.success(), "bear failed:\n{}", stderr);

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    // The -D flag from the env var must survive interception and appear in
    // the recorded arguments.
    let entry = db.entries().first().expect("exactly one entry");
    let arguments =
        entry.get("arguments").and_then(|v| v.as_array()).expect("entry must have arguments array");
    let found = arguments.iter().any(|v| v.as_str() == Some("-DBEAR_TEST_FLAG=1"));
    assert!(found, "arguments must contain the -D flag from CC, got: {:?}", arguments,);

    Ok(())
}

/// An empty and a whitespace-only `CC` are treated the same way: Bear
/// warns and leaves the variable alone.
// Requirements: interception-cc-command-line
#[test]
#[cfg(has_executable_shell)]
fn wrapper_mode_warns_on_empty_or_whitespace_only_cc() -> Result<()> {
    for (name, cc_value) in [("wrapper_cc_empty", ""), ("wrapper_cc_whitespace", "   ")] {
        let env = TestEnvironment::new(name)?;

        let script_path = env.create_shell_script("build.sh", "true")?;

        let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
        let config_path = env.test_dir().join("config.yaml");
        std::fs::write(&config_path, config)?;

        let mut cmd = env.command_bear();
        cmd.current_dir(env.test_dir()).env("RUST_LOG", "warn").env("CC", cc_value).args([
            "--config",
            config_path.to_str().unwrap(),
            "--output",
            "compile_commands.json",
            "--",
            SHELL_PATH,
            script_path.to_str().unwrap(),
        ]);

        let output = cmd.output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert!(output.status.success(), "bear failed for CC={:?}:\n{}", cc_value, stderr);
        assert!(
            stderr.contains("Skipping compiler env var CC="),
            "Bear should warn about CC={:?}, got:\n{}",
            cc_value,
            stderr,
        );
    }

    Ok(())
}

/// When a ccache masquerade directory is first on PATH (the default on
/// Fedora/Arch/Gentoo and on the CI Ubuntu job after `apt-get install
/// ccache`), wrapper mode must resolve past it to the real compiler. Before
/// the fix for `interception-wrapper-masquerade`, Bear's wrapper config held
/// the ccache symlink as the "real compiler"; ccache's PATH search then
/// picked up Bear's hard-linked wrapper in `.bear/` and the two looped
/// forever.
///
/// The test prepends the masquerade dir into its own child PATH so the
/// scenario runs regardless of the host's default PATH. Other integration
/// tests keep the host's PATH so ccache does not leak into their event
/// counts.
// Requirements: interception-wrapper-masquerade
#[test]
#[cfg(target_family = "unix")]
#[cfg(host_has_ccache_masquerade)]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_survives_masquerade_wrapper_in_path() -> Result<()> {
    let env = TestEnvironment::new("wrapper_ccache_masquerade")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let compiler_filename = filename_of(COMPILER_C_PATH);

    let build = "$CC -c test.c -o test.o\n".to_string();
    let script = env.create_shell_script("build.sh", &build)?;

    let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    // Prepend the ccache masquerade directory to the child's PATH so the
    // recursion scenario is exercised. Without the masquerade fix the
    // build hangs and the test harness timeout will surface it.
    let masquerade_dir = env!("CCACHE_MASQUERADE_DIR");
    let host_path = std::env::var("PATH").unwrap_or_default();
    let child_path = std::env::join_paths(
        std::iter::once(std::path::PathBuf::from(masquerade_dir)).chain(std::env::split_paths(&host_path)),
    )
    .expect("join PATH failed");

    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir())
        .env("RUST_LOG", "debug")
        .env("RUST_BACKTRACE", "1")
        .env("CC", &compiler_filename)
        .env("PATH", &child_path)
        .args([
            "--config",
            config_path.to_str().unwrap(),
            "--output",
            "compile_commands.json",
            "--",
            SHELL_PATH,
            script.to_str().unwrap(),
        ]);

    let output = cmd.output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "bear failed: {stderr}");

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    // Recorded compiler must be (a) an absolute path, (b) not the ccache
    // symlink, and (c) not Bear's own wrapper in `.bear/`. `starts_with` on
    // the exact wrapper dir is the tight check -- a substring match would
    // false-positive on any path that happens to contain `.bear`.
    let wrapper_dir = env.test_dir().join(".bear");
    for entry in db.entries() {
        let argv = entry.get("arguments").and_then(|v| v.as_array());
        let compiler = argv
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
            .expect("compilation db entry must have argv[0]");
        let compiler_path = std::path::Path::new(compiler);
        assert!(compiler_path.is_absolute(), "compilation db compiler path must be absolute: {compiler}",);
        assert!(!compiler.contains("ccache"), "compilation db must not reference ccache: {compiler}");
        assert!(
            !compiler_path.starts_with(&wrapper_dir),
            "compilation db must not reference Bear wrapper at {}: {compiler}",
            wrapper_dir.display(),
        );
    }

    Ok(())
}

/// Test that wrapper mode handles CC without .exe extension on Windows.
///
/// Reproduces the exact user scenario from issue #686: CC=cl (no extension,
/// no path) when cl.exe exists on PATH. On Windows, the OS may resolve the
/// wrapper executable name with different casing (e.g. "cl.EXE"), so the
/// wrapper config lookup must be case-insensitive and extension-agnostic.
#[test]
#[cfg(target_family = "windows")]
#[cfg(all(has_executable_compiler_c, has_executable_shell))]
fn wrapper_mode_resolves_cc_without_exe_extension_on_windows() -> Result<()> {
    let env = TestEnvironment::new("wrapper_cc_no_exe_ext")?;

    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    let compiler_filename = filename_of(COMPILER_C_PATH);
    // Strip .exe extension to mimic CC=cl (the exact user scenario)
    let bare_name = compiler_filename
        .strip_suffix(".exe")
        .or_else(|| compiler_filename.strip_suffix(".EXE"))
        .unwrap_or(&compiler_filename);

    // Build script uses %CC% on Windows
    let build_commands = "%CC% -c test.c".to_string();
    let script_path = env.test_dir().join("build.bat");
    std::fs::write(&script_path, &build_commands)?;

    let config = r#"
schema: 5

intercept:
  mode: wrapper
"#;
    let config_path = env.test_dir().join("config.yaml");
    std::fs::write(&config_path, config)?;

    // CC is set to bare name WITHOUT .exe (e.g. "cl" or "gcc")
    let mut cmd = env.command_bear();
    cmd.current_dir(env.test_dir())
        .env("RUST_LOG", "debug")
        .env("RUST_BACKTRACE", "1")
        .env("CC", bare_name)
        .args([
            "--config",
            config_path.to_str().unwrap(),
            "--output",
            "compile_commands.json",
            "--",
            "cmd",
            "/c",
            script_path.to_str().unwrap(),
        ]);

    let output = cmd.output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "bear failed:\n{}", stderr);

    let db = env.load_compilation_database("compile_commands.json")?;
    db.assert_count(1)?;

    Ok(())
}

/// Regression guard for #506: 3.x serialized argv via protobuf, which rejected
/// non-UTF-8 bytes and crashed the supervisor. 4.x replaced the wire format
/// with JSON; `as_string` in the preload library rejects non-UTF-8 argv and
/// silently drops only the offending event (see
/// `intercept-preload/src/implementation.rs::report`). This test locks in
/// "no crash + the rest of the build is still captured + events file remains
/// valid JSON Lines" so a future change cannot reintroduce the pipeline-break.
///
/// Gated on `has_preload_library`: the test exercises the preload library's
/// UTF-8 fallback path. On macOS the integration build disables preload
/// (`is_preload_supported_at_runtime` in `integration-tests/build.rs`),
/// and Windows has no preload mechanism at all; both fall back to wrapper
/// mode, where argv handling lives in a different code path with its own
/// behaviour that is not the contract under test here.
// Requirements: interception-preload-mechanism
#[test]
#[cfg(all(has_preload_library, has_executable_compiler_c, has_executable_shell, has_executable_true))]
fn non_utf8_argv_does_not_break_interception() -> Result<()> {
    let env = TestEnvironment::new("non_utf8_argv")?;
    env.create_source_files(&[("test.c", "int main() { return 0; }")])?;

    // Two commands in one build:
    // 1. /bin/true invoked with an argv slot containing raw non-UTF-8 bytes
    //    (0xC3 0x28 -- a malformed UTF-8 lead-byte sequence). The shell's
    //    command substitution preserves raw bytes verbatim. Whether bear
    //    records this event is an implementation choice; the contract is
    //    that bear must not crash and must not corrupt the events file.
    // 2. A normal C compile. This event MUST survive: the regression
    //    scenario is a non-UTF-8 byte breaking the whole capture pipeline.
    let build_commands = [
        format!("{} \"$(printf '\\xc3\\x28')\"", TRUE_PATH),
        format!("{} -c test.c -o test.o", COMPILER_C_PATH),
    ]
    .join("\n");
    let script_path = env.create_shell_script("build.sh", &build_commands)?;

    env.run_bear_success(&[
        "intercept",
        "--output",
        "events.json",
        "--",
        SHELL_PATH,
        script_path.to_str().unwrap(),
    ])?;

    // Events file must parse cleanly. `load_events_file` reads via
    // `read_to_string`, which fails on any non-UTF-8 byte in the file --
    // so the parse itself is the regression assertion for "no corrupted
    // output".
    let events = env.load_events_file("events.json")?;

    // The normal compile must still be in the events file. A regression
    // that crashes the collector on the first non-UTF-8 event would drop
    // every subsequent event too.
    let compiler_matcher = event_matcher!(executable_path: COMPILER_C_PATH.to_string());
    events.assert_contains(&compiler_matcher)?;

    Ok(())
}

/// `bear intercept` runs the build, so its own stdout shares the stream with
/// the events output: `--output -` must be rejected with a clear error
/// instead of silently creating a file literally named `-`.
// Requirements: input-events-format
#[test]
#[cfg(has_executable_true)]
fn intercept_output_dash_is_rejected() -> Result<()> {
    let env = TestEnvironment::new("intercept_output_dash_is_rejected")?;

    let result = env.run_bear(&["intercept", "--output", "-", "--", TRUE_PATH])?;
    result.assert_failure()?;
    assert!(
        result.stderr().contains("cannot write events to stdout"),
        "stderr did not explain the rejection: {}",
        result.stderr()
    );
    assert!(!env.file_exists("-"), "must not create a file literally named `-`");

    Ok(())
}
