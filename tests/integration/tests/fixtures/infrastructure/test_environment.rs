// SPDX-License-Identifier: GPL-3.0-or-later

use super::{BearOutput, CompilationDatabase, InstallEnvironment, InterceptEvents};
use crate::fixtures::constants::*;
use anyhow::{Context, Result};
use assert_cmd::Command;
use assert_fs::{TempDir, prelude::*};
use predicates::prelude::*;
use serde_json::{self, Value};

use std::fs;
use std::path::{Path, PathBuf};

/// Test environment for Bear integration tests
///
/// Manages temporary directories, file setup, and cleanup with
/// debugging preservation on test failure.
pub struct TestEnvironment {
    install: InstallEnvironment,
    test_dir: tempfile::TempDir,
    test_name: String,
    preserve_on_failure: bool,
    last_bear_output: std::cell::RefCell<Option<BearOutput>>,
}

impl TestEnvironment {
    /// Create a new test environment
    pub fn new(test_name: &str) -> Result<Self> {
        Self::with_install(test_name, InstallEnvironment::new()?)
    }

    /// Create a test environment that runs Bear from the given installation
    pub fn with_install(test_name: &str, install: InstallEnvironment) -> Result<Self> {
        let test_dir = tempfile::TempDir::new()
            .with_context(|| format!("Failed to create temp dir for test: {}", test_name))?;

        // Bear searches the parents of its working directory for `bear.yml`,
        // so a stray file above the test directory would change every result.
        if let Some(stray) =
            test_dir.path().ancestors().map(|dir| dir.join("bear.yml")).find(|file| file.is_file())
        {
            anyhow::bail!(
                "{} would be read by every test of {}; remove it or move the temporary directory",
                stray.display(),
                test_name
            );
        }

        let preserve_on_failure = std::env::var("BEAR_TEST_PRESERVE_FAILURES")
            .map(|v| v == "1" || v.to_lowercase() == "true")
            .unwrap_or(false);

        Ok(Self {
            install,
            test_dir,
            test_name: test_name.to_string(),
            preserve_on_failure,
            last_bear_output: std::cell::RefCell::new(None),
        })
    }

    /// Get the temporary directory path
    pub fn test_dir(&self) -> &Path {
        self.test_dir.path()
    }

    /// Path of the installed bear binary, for tests that must drive the
    /// process manually (for example a partial stdout read to break the
    /// pipe) instead of through the buffering `run_bear_*` helpers.
    pub fn bear_path(&self) -> &Path {
        self.install.path()
    }

    /// Create source files in the test directory
    pub fn create_source_files(&self, files: &[(&str, &str)]) -> Result<()> {
        for (path, content) in files {
            let file_path = self.test_dir().join(path);
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("Failed to create directory: {:?}", parent))?;
            }
            fs::write(&file_path, content).with_context(|| format!("Failed to write file: {}", path))?;
        }
        Ok(())
    }

    /// Create a build script in the test directory
    pub fn create_build_script(&self, script_name: &str, content: &str) -> Result<PathBuf> {
        let script_path = self.test_dir().join(script_name);
        fs::write(&script_path, content)?;

        // Make executable on Unix systems
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&script_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script_path, perms)?;
        }

        Ok(script_path)
    }

    /// Create a shell script with proper shebang and shell detection
    #[cfg(has_executable_shell)]
    pub fn create_shell_script(&self, script_name: &str, commands: &str) -> Result<PathBuf> {
        let content = format!("#!{}\n{}", SHELL_PATH, commands);
        self.create_build_script(script_name, &content)
    }

    /// Create shell script with specific encoding
    #[cfg(has_executable_shell)]
    pub fn create_shell_script_with_encoding(
        &self,
        script_name: &str,
        commands: &str,
        encoding: &'static encoding_rs::Encoding,
    ) -> Result<PathBuf> {
        let content = format!("#!{}\n{}", SHELL_PATH, commands);
        self.create_build_script_with_encoding(script_name, &content, encoding)
    }

    /// Create build script with specific encoding
    pub fn create_build_script_with_encoding(
        &self,
        script_name: &str,
        content: &str,
        encoding: &'static encoding_rs::Encoding,
    ) -> Result<PathBuf> {
        let script_path = self.test_dir().join(script_name);

        // Encode content using the specified encoding
        let (encoded_bytes, _, had_errors) = encoding.encode(content);
        if had_errors {
            return Err(anyhow::anyhow!("Failed to encode content with {:?}", encoding.name()));
        }

        // Write the encoded bytes to file
        fs::write(&script_path, &*encoded_bytes)?;

        // Make executable on Unix systems
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&script_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script_path, perms)?;
        }

        Ok(script_path)
    }

    /// Verify that a file is encoded with the specified encoding
    pub fn verify_file_encoding(
        &self,
        file_path: &Path,
        expected_encoding: &'static encoding_rs::Encoding,
    ) -> Result<bool> {
        let bytes = fs::read(file_path)?;

        // Try to decode with the expected encoding
        let (decoded_string, encoding_used, had_errors) = expected_encoding.decode(&bytes);

        // Check if decoding was successful and used the expected encoding
        Ok(!had_errors && encoding_used == expected_encoding && !decoded_string.is_empty())
    }

    /// Create a Makefile in the test directory
    pub fn create_makefile(&self, makefile_name: &str, content: &str) -> Result<PathBuf> {
        let makefile_path = self.test_dir().join(makefile_name);
        fs::write(&makefile_path, content)?;
        Ok(makefile_path)
    }

    /// Create a configuration file (YAML format)
    pub fn create_config(&self, config_yaml: &str) -> Result<PathBuf> {
        let config_path = self.test_dir().join("config.yml");
        fs::write(&config_path, config_yaml)?;
        Ok(config_path)
    }

    /// The user configuration directory Bear sees. It is inside the test
    /// directory and does not exist unless a test creates it, so a
    /// developer's own `bear.yml` never changes a test's result.
    pub fn user_config_dir(&self) -> PathBuf {
        self.test_dir().join(".user-config")
    }

    pub fn command_bear(&self) -> std::process::Command {
        let mut cmd = std::process::Command::new(self.install.path());
        cmd.env("XDG_CONFIG_HOME", self.user_config_dir());
        #[cfg(unix)]
        reset_signals(&mut cmd);
        cmd
    }

    /// Start bear in its own process group with stdin from `/dev/null`, so a
    /// signal sent to the group cannot reach the test runner.
    #[cfg(unix)]
    pub fn spawn_bear_in_group(&self, args: &[&str]) -> Result<std::process::Child> {
        self.spawn_bear_in_group_with_stderr(args, std::process::Stdio::inherit())
    }

    /// Like `spawn_bear_in_group`, with the given stderr. `RUST_LOG` is
    /// removed, so the log format does not depend on the caller's setting.
    #[cfg(unix)]
    pub fn spawn_bear_in_group_with_stderr(
        &self,
        args: &[&str],
        stderr: std::process::Stdio,
    ) -> Result<std::process::Child> {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;

        self.command_bear()
            .current_dir(self.test_dir())
            .env_remove("RUST_LOG")
            .args(args)
            .process_group(0)
            .stdin(Stdio::null())
            .stderr(stderr)
            .spawn()
            .context("Failed to spawn bear")
    }

    fn assert_command(&self) -> Command {
        #[cfg(unix)]
        {
            let mut cmd = std::process::Command::new(self.install.path());
            reset_signals(&mut cmd);
            Command::from_std(cmd)
        }
        #[cfg(not(unix))]
        Command::new(self.install.path())
    }

    /// Run bear with the given arguments.
    ///
    /// `RUST_LOG` is inherited when set in the test process; otherwise it
    /// defaults to `info`. The default keeps warn/info/error log lines in
    /// captured stderr (so tests that assert on them work) without pulling
    /// in the noisy per-event `debug` traces from the preload library. CI
    /// sets `RUST_LOG=debug` explicitly to get the full diagnostic stream.
    /// `RUST_BACKTRACE=1` is always forced so panics in bear surface
    /// readable backtraces.
    pub fn run_bear(&self, args: &[&str]) -> Result<BearOutput> {
        let mut cmd = self.assert_command();
        cmd.current_dir(self.test_dir())
            .env("RUST_BACKTRACE", "1")
            .env("XDG_CONFIG_HOME", self.user_config_dir())
            .args(args);
        if std::env::var_os("RUST_LOG").is_none() {
            cmd.env("RUST_LOG", "info");
        }

        let output = cmd.output()?;

        let bear_output = BearOutput { output, temp_dir: self.test_dir().to_path_buf() };

        // Store the output for potential later display
        *self.last_bear_output.borrow_mut() = Some(bear_output.clone());

        Ok(bear_output)
    }

    /// Run bear with the given arguments, feeding `stdin_bytes` to its
    /// standard input. Used to exercise `bear semantic --input -`, which
    /// reads the event stream from stdin instead of a file.
    ///
    /// See `run_bear` for the `RUST_LOG`/`RUST_BACKTRACE` defaults; this
    /// mirrors that behaviour and only adds the stdin payload.
    pub fn run_bear_with_stdin(&self, args: &[&str], stdin_bytes: &[u8]) -> Result<BearOutput> {
        let mut cmd = self.assert_command();
        cmd.current_dir(self.test_dir())
            .env("RUST_BACKTRACE", "1")
            .env("XDG_CONFIG_HOME", self.user_config_dir())
            .args(args)
            .write_stdin(stdin_bytes.to_vec());
        if std::env::var_os("RUST_LOG").is_none() {
            cmd.env("RUST_LOG", "info");
        }

        let output = cmd.output()?;

        let bear_output = BearOutput { output, temp_dir: self.test_dir().to_path_buf() };

        // Store the output for potential later display
        *self.last_bear_output.borrow_mut() = Some(bear_output.clone());

        Ok(bear_output)
    }

    /// Run bear with the given arguments, feeding `stdin_bytes` to its
    /// standard input, with `RUST_LOG` explicitly removed from the child
    /// environment (rather than defaulted to `info` like
    /// `run_bear_with_stdin`). Exercises the binary's *built-in* default log
    /// level (`env_logger`'s `default_filter_or` in `bear-driver`) instead
    /// of the harness's own `info` default, which would otherwise mask a
    /// regression in that built-in default. `RUST_BACKTRACE=1` is still
    /// forced so panics in bear surface readable backtraces.
    pub fn run_bear_with_stdin_default_log(&self, args: &[&str], stdin_bytes: &[u8]) -> Result<BearOutput> {
        let mut cmd = self.assert_command();
        cmd.current_dir(self.test_dir())
            .env("RUST_BACKTRACE", "1")
            .env("XDG_CONFIG_HOME", self.user_config_dir())
            .env_remove("RUST_LOG")
            .args(args)
            .write_stdin(stdin_bytes.to_vec());

        let output = cmd.output()?;

        let bear_output = BearOutput { output, temp_dir: self.test_dir().to_path_buf() };

        // Store the output for potential later display
        *self.last_bear_output.borrow_mut() = Some(bear_output.clone());

        Ok(bear_output)
    }

    /// Run bear with the given arguments and standard input, with extra
    /// variables in Bear's own environment.
    pub fn run_bear_with_stdin_and_env(
        &self,
        args: &[&str],
        stdin_bytes: &[u8],
        variables: &[(&str, &str)],
    ) -> Result<BearOutput> {
        let mut cmd = self.assert_command();
        cmd.current_dir(self.test_dir())
            .env("RUST_BACKTRACE", "1")
            .env("XDG_CONFIG_HOME", self.user_config_dir())
            .envs(variables.iter().copied())
            .args(args)
            .write_stdin(stdin_bytes.to_vec());
        if std::env::var_os("RUST_LOG").is_none() {
            cmd.env("RUST_LOG", "info");
        }

        let output = cmd.output()?;

        let bear_output = BearOutput { output, temp_dir: self.test_dir().to_path_buf() };
        *self.last_bear_output.borrow_mut() = Some(bear_output.clone());

        Ok(bear_output)
    }

    /// Run bear and expect success
    pub fn run_bear_success(&self, args: &[&str]) -> Result<BearOutput> {
        let result = self.run_bear(args)?;
        result.assert_success()?;
        Ok(result)
    }

    /// Run bear and expect failure
    pub fn run_bear_failure(&self, args: &[&str]) -> Result<BearOutput> {
        let result = self.run_bear(args)?;
        result.assert_failure()?;
        Ok(result)
    }

    /// Run C compiler directly (without Bear) to compile test programs
    ///
    /// This method provides semantic separation between compilation and Bear interception.
    /// Use this for compiling test programs that will later be executed under Bear's
    /// intercept mode, rather than using `run_bear` which would run the compiler through Bear.
    ///
    /// # Arguments
    /// * `output_name` - Name of the executable to produce
    /// * `source_files` - Array of source file paths to compile
    ///
    /// # Example
    /// ```ignore
    /// env.create_source_files(&[("test.c", "int main() { return 0; }")])?;
    /// let executable_path = env.run_c_compiler("test_program", &["test.c"])?;
    /// env.run_bear(&["intercept", "--output", "events.json", "--", "./test_program"])?;
    /// ```
    #[cfg(has_executable_compiler_c)]
    pub fn run_c_compiler(&self, output_name: &str, source_files: &[&str]) -> Result<PathBuf> {
        let mut cmd = std::process::Command::new(COMPILER_C_PATH);
        cmd.current_dir(self.test_dir());

        // Add output flag
        cmd.arg("-o").arg(output_name);

        // Add source files
        for source in source_files {
            cmd.arg(source);
        }

        let output =
            cmd.output().with_context(|| format!("Failed to run C compiler: {}", COMPILER_C_PATH))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            anyhow::bail!(
                "C compiler failed with exit code {:?}:\nstdout: {}\nstderr: {}",
                output.status.code(),
                stdout,
                stderr
            );
        }

        // On Windows, executables have .exe extension
        let executable_name =
            if cfg!(windows) { format!("{}.exe", output_name) } else { output_name.to_string() };

        let executable_path = self.test_dir().join(executable_name);
        Ok(executable_path)
    }

    /// Check if a file exists in the test directory
    pub fn file_exists(&self, path: &str) -> bool {
        self.test_dir().join(path).exists()
    }

    /// Read file content from test directory
    pub fn read_file(&self, path: &str) -> Result<String> {
        let file_path = self.test_dir().join(path);
        fs::read_to_string(&file_path).with_context(|| format!("Failed to read file: {}", path))
    }

    /// Load compilation database from file
    pub fn load_compilation_database(&self, path: &str) -> Result<CompilationDatabase> {
        let db_path = self.test_dir().join(path);
        let content = fs::read_to_string(&db_path)
            .with_context(|| format!("Failed to read compilation database: {:?}", db_path))?;

        let entries: Vec<Value> =
            serde_json::from_str(&content).with_context(|| "Failed to parse compilation database JSON")?;

        Ok(CompilationDatabase { entries })
    }

    /// Load intercept events file
    pub fn load_events_file(&self, path: &str) -> Result<InterceptEvents> {
        let events_path = self.test_dir().join(path);
        let content = fs::read_to_string(&events_path)
            .with_context(|| format!("Failed to read events file: {:?}", events_path))?;

        let events: Vec<Value> = content
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<Vec<_>, _>>()
            .with_context(|| "Failed to parse events JSON lines")?;

        Ok(InterceptEvents { events })
    }

    /// Dump the last captured bear output unconditionally; cargo's per-test
    /// capture discards it for passing tests and surfaces it for failing
    /// ones (both `Err` returns and panics). Optionally preserve the temp
    /// dir, but only on actual panic; `BEAR_TEST_PRESERVE_FAILURES` has
    /// always been panic-gated.
    fn preserve_on_panic(&self) {
        if let Some(ref output) = *self.last_bear_output.borrow() {
            eprintln!("\n=== Bear output (test: {}) ===", self.test_name);
            output.show_output();
            eprintln!("=== end ===\n");
        }

        if self.preserve_on_failure && std::thread::panicking() {
            let preserve_dir = format!("/tmp/bear-test-{}-{}", self.test_name, std::process::id());
            if let Err(e) = fs::rename(self.test_dir(), &preserve_dir) {
                eprintln!("Failed to preserve test directory: {}", e);
            } else {
                eprintln!("Test failed. Directory preserved at: {}", preserve_dir);
            }
        }
    }
}

impl Drop for TestEnvironment {
    fn drop(&mut self) {
        self.preserve_on_panic();
    }
}

/// Resets the termination signals to their default action in the child, so a
/// signal ignored by the test runner (`cargo test &`) does not leak into
/// bear and change what the test sees.
#[cfg(unix)]
pub fn reset_signals(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    // SAFETY: runs in the child between fork and exec, and calls only
    // `signal`, which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            for signal in [libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
}

/// Calls `kill(2)` directly: busybox `kill` (Alpine) rejects `--` before a
/// negative process group id.
#[cfg(unix)]
fn send_signal(name: &str, target: libc::pid_t) {
    let signal = match name {
        "HUP" => libc::SIGHUP,
        "INT" => libc::SIGINT,
        "QUIT" => libc::SIGQUIT,
        "TERM" => libc::SIGTERM,
        "KILL" => libc::SIGKILL,
        _ => panic!("unknown signal name: {name}"),
    };
    // SAFETY: `kill` takes plain integers and has no memory effects.
    let rc = unsafe { libc::kill(target, signal) };
    assert_eq!(rc, 0, "kill -{name} {target} failed: {}", std::io::Error::last_os_error());
}

/// Send the named signal (`"TERM"`, `"INT"`, ...) to the child process.
#[cfg(unix)]
pub fn signal_process(child: &std::process::Child, name: &str) {
    send_signal(name, child.id() as libc::pid_t);
}

/// Send the named signal to the child's process group. The child must have
/// been started with `spawn_bear_in_group`.
#[cfg(unix)]
pub fn signal_group(child: &std::process::Child, name: &str) {
    send_signal(name, -(child.id() as libc::pid_t));
}
