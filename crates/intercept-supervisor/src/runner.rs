// SPDX-License-Identifier: GPL-3.0-or-later

//! Driver-side build environment setup for command interception.
//!
//! This module builds the environment overrides that inject Bear's
//! interception (a wrapper directory placed on `PATH`, or a preload library)
//! and runs the build command under supervision. It works in terms of
//! primitives only (`context`, `&[PathBuf]`, `Address`, an
//! `impl Fn(&Path) -> bool` predicate), so it carries no `config`, `args`, or
//! `clap` dependency. The thin `config`-to-primitive adapter lives in `bear`.

use crate::context;
use crate::installation::InstallationLayout;
use crate::supervise;
use crate::wrapper::{WrapperDirectory, WrapperDirectoryBuilder, WrapperDirectoryError};
#[cfg(not(target_os = "macos"))]
use intercept::environment::KEY_OS_PRELOAD_PATH;
use intercept::environment::{KEY_INTERCEPT_STATE, KEY_OS_PATH, insert_to_path};
#[cfg(target_os = "macos")]
use intercept::environment::{KEY_OS_MACOS_FLAT_NAMESPACE, KEY_OS_MACOS_PRELOAD_PATH};
use intercept::state::PreloadState;
use intercept::wire::Address;
use std::collections::HashMap;
use std::env::JoinPathsError;
#[cfg(windows)]
use std::env::consts::EXE_EXTENSION;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Manages the environment setup for intercepting build commands during compilation.
///
/// `BuildEnvironment` is responsible for configuring the execution environment to enable
/// Bear's command interception capabilities. It supports two main interception modes:
/// - **Wrapper mode**: Creates a new directory with copies of wrapper executables that
///   can intercept compiler executions, and manipulates the environment variables so
///   that these executables have precedence.
/// - **Preload mode**: Changes the environment variables to inject a dynamic library
///   for system call interception.
pub struct BuildEnvironment {
    environment_overrides: HashMap<String, String>,
    _wrapper_directory: Option<WrapperDirectory>,
}

impl BuildEnvironment {
    /// Creates a `BuildEnvironment` configured for wrapper mode interception.
    ///
    /// The wrapper mode is more complicated than preload mode. We create a `.bear/` directory
    /// in the current working directory and insert copies of the wrapper executable. To decide
    /// how to name the executables in the directory, we consider the config file, but also
    /// the current environment variables. Once these are set up, we alter the `PATH` environment
    /// variable to ensure the wrappers are executed instead of the real compilers. To instruct
    /// the wrappers which executables to call, we also create a JSON file.
    ///
    /// The wrapper mode reads the current environment and looks for variables that might
    /// instruct the build process about the compiler locations. Good candidates for such
    /// variables are: `CC`, `CXX`, `LD`, `CPP`, etc.
    ///
    /// An executed wrapper reports the execution and executes the intended process. To
    /// ensure that the wrapper calls the right process, it reads the JSON file from the
    /// wrapper directory, which contains a map of executable names and paths. Using the
    /// arguments (which contain the process name) it looks up the real executable.
    ///
    /// Because this process does not execute the compilers, but the build process does,
    /// we need to alter the build process to use the wrapper executables. This is achieved
    /// by changing the `PATH` variable. But that has limitations; we need to redefine
    /// some of the environment variables mentioned above (`CC`, `CXX`, `LD`, `CPP`, etc.),
    /// allowing the user to use these variables in the build invocations.
    ///
    /// The use of a deterministic `.bear/` directory (instead of a random temp directory)
    /// is essential for autotools-style builds where `./configure` caches compiler paths.
    /// With a random directory, subsequent `make` invocations would fail because the
    /// cached paths would no longer exist.
    ///
    /// # Arguments
    ///
    /// * `path` - Path to the wrapper executable
    /// * `requested` - Names and paths to wrap in addition to the PATH scan, in
    ///   order of precedence
    /// * `address` - Socket address for interceptor communication
    ///
    /// # Returns
    ///
    /// Returns a configured `BuildEnvironment` on success, or a `ConfigurationError`
    /// if validation fails or wrapper setup encounters errors.
    pub fn create_as_wrapper(
        context: &context::Context,
        requested: &[String],
        address: Address,
        is_compiler: impl Fn(&Path) -> bool,
    ) -> Result<Self, ConfigurationError> {
        let layout = InstallationLayout::try_from(context.current_executable.as_path())
            .map_err(ConfigurationError::InstallationLayout)?;
        let wrapper_executable = layout.wrapper_path();
        // Create wrapper directory builder (creates .bear/ in context's working directory)
        let mut wrapper_dir_builder = WrapperDirectoryBuilder::create(
            wrapper_executable.as_path(),
            &context.current_directory,
            address,
        )?;

        // Register executables from environment variables that point to compiler programs
        // and immediately update the final environment with wrapper paths. Values may
        // include trailing flags (e.g. CC="gcc -std=c11"); those are preserved in the
        // rewritten override so the build still receives them.
        let mut environment_overrides = HashMap::new();
        for (key, value) in &context.environment {
            if !intercept::environment::program_env(key) {
                continue;
            }
            let Some((program, flags)) = parse_program_env_value(value) else {
                log::warn!("Skipping compiler env var {}={:?}: could not parse value", key, value);
                continue;
            };
            let Some(program_path) = Self::resolve_program_path(context, &program) else {
                log::warn!(
                    "Skipping compiler env var {}={:?}: could not resolve {:?} to an executable on PATH",
                    key,
                    value,
                    program,
                );
                continue;
            };
            let wrapper_path = wrapper_dir_builder.register_executable(program_path)?;
            let mut override_value = wrapper_path.to_string_lossy().into_owned();
            // Plain space-join, never shell-quoted. Build systems consume
            // compiler env vars by either (a) unquoted variable expansion in
            // the shell (`$CC -c foo.c`), where POSIX quote removal does not
            // apply to the expanded text, or (b) GNU Make recipes passed to
            // `sh -c`, where the literal string is parsed fresh. In both
            // paths, introducing shell quoting on our side yields wrong
            // argv: (a) leaks literal quotes into the argv, (b) adds a layer
            // of quoting the original value did not carry. The user already
            // committed to whitespace-separated tokens when they set the
            // env var; Bear does not add or remove that promise.
            for flag in flags {
                override_value.push(' ');
                override_value.push_str(&flag);
            }
            environment_overrides.insert(key.clone(), override_value);
        }

        // The first program registered under a file name wins, so the order is
        // the precedence: variables above, then the requested items, then the scan.
        for item in requested {
            let Some(program_path) = Self::resolve_requested(context, item) else {
                log::info!("not wrapping {item}: not found");
                continue;
            };
            let name = program_path.file_name().map(|name| name.to_string_lossy().into_owned());
            if let Some(winner) = name.as_deref().and_then(|name| wrapper_dir_builder.registered(name)) {
                // A name only asks for a program of that name, which is there.
                let is_path = Path::new(item).parent().is_some_and(|dir| !dir.as_os_str().is_empty());
                if is_path && *winner != program_path {
                    log::warn!(
                        "not wrapping {}: {} is already wrapped for {}",
                        program_path.display(),
                        name.as_deref().unwrap_or_default(),
                        winner.display(),
                    );
                }
                continue;
            }
            wrapper_dir_builder.register_executable(program_path)?;
        }

        // The scan always runs, with the built-in names only.
        for candidate in Self::compiler_candidates(context, is_compiler) {
            wrapper_dir_builder.register_executable(candidate)?;
        }

        // Finalize wrapper directory (writes config file)
        let wrapper_dir = wrapper_dir_builder.build()?;

        // Update PATH environment variable
        if let Some((path_key, path_value)) = context.path() {
            let path_updated =
                insert_to_path(&path_value, wrapper_dir.path()).map_err(ConfigurationError::Path)?;

            environment_overrides.insert(path_key, path_updated);
        } else {
            environment_overrides
                .insert(KEY_OS_PATH.to_string(), wrapper_dir.path().to_string_lossy().to_string());
        }

        Ok(Self { environment_overrides, _wrapper_directory: Some(wrapper_dir) })
    }

    /// Discovers compiler executables in PATH directories using a predicate function.
    ///
    /// This function scans all directories in the PATH environment variable and applies
    /// the provided predicate to each executable file found. Executables that match
    /// the predicate are returned. Masquerade links (to ccache, distcc, ...) are
    /// filtered out so that the registered compiler is always the real one; the
    /// iteration continues past them to find the next candidate on PATH.
    fn compiler_candidates<P>(context: &context::Context, predicate: P) -> impl Iterator<Item = PathBuf>
    where
        P: Fn(&Path) -> bool,
    {
        context
            .paths()
            .into_iter()
            .filter(|dir| dir.exists())
            .flat_map(|dir| match std::fs::read_dir(dir) {
                Ok(entries) => entries
                    .filter_map(|entry| match entry {
                        Ok(e) => Some(e.path()),
                        Err(_) => None,
                    })
                    .collect::<Vec<_>>()
                    .into_iter(),
                Err(e) => {
                    log::debug!("Failed to read directory: {}", e);
                    Vec::new().into_iter()
                }
            })
            .filter(move |path| is_executable_file(path) && !is_masquerade_link(path) && predicate(path))
    }

    /// Resolves a requested item, a name or a path, to an existing program.
    ///
    /// A name is looked up on PATH. A path must be an existing file. Either
    /// way a masquerade link is stepped past, as for a compiler variable.
    fn resolve_requested(context: &context::Context, item: &str) -> Option<PathBuf> {
        let program = Self::resolve_program_path(context, item)?;
        program.is_file().then_some(program)
    }

    /// Resolves a program env var value to an absolute executable path.
    ///
    /// Handles three cases:
    /// - Absolute path: returned as-is (not canonicalized); if the path is a
    ///   masquerade link, falls back to resolving the basename via PATH.
    /// - Relative path (contains directory component): joined with cwd; same
    ///   masquerade fallback applies.
    /// - Bare name: resolved via PATH, skipping masquerade
    ///   directories (ccache, distcc, icecc, colorgcc, buildcache).
    ///
    /// Returns `None` if the program cannot be found or every resolution
    /// lands on a masquerade link with no real compiler past it.
    fn resolve_program_path(context: &context::Context, value: &str) -> Option<PathBuf> {
        let name = value.trim();
        if name.is_empty() {
            return None;
        }

        let path = PathBuf::from(name);
        let search_path = context.path().map(|(_, p)| p).unwrap_or_else(|| context.confstr_path.clone());

        // Absolute path, or relative path with a directory component. We do
        // not canonicalize here because that resolves symlinks and can change
        // the filename (e.g. /usr/bin/gcc -> /usr/bin/x86_64-linux-gnu-gcc-13),
        // breaking wrapper name matching. If the supplied path IS a masquerade
        // launcher, fall back to resolving the basename via PATH so we do not
        // register a Bear wrapper that loops (see interception-wrapper-masquerade).
        let supplied: Option<PathBuf> = if path.is_absolute() {
            Some(path)
        } else if path.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
            Some(context.current_directory.join(&path))
        } else {
            None
        };

        if let Some(candidate) = supplied {
            if !is_masquerade_link(&candidate) {
                return Some(candidate);
            }
            let basename = candidate.file_name().and_then(|n| n.to_str())?;
            log::info!(
                "resolve: {} is a masquerade link; retrying basename '{}' via PATH",
                candidate.display(),
                basename,
            );
            return resolve_past_masquerade(basename, &search_path, &context.current_directory);
        }

        // Bare name: resolve via PATH, skipping masquerade links.
        resolve_past_masquerade(name, &search_path, &context.current_directory)
    }

    /// Creates a `BuildEnvironment` configured for preload mode interception.
    ///
    /// The preload mode requires altering one of the environment variables that the OS
    /// dynamic linker reads and loads the shared library into the memory of the executed
    /// process. This will result in all dynamically linked executables reporting back, but
    /// post processing will filter the relevant compiler executions.
    ///
    /// The interceptor will report executions over a socket to the specified address,
    /// which is advertised via a specific environment variable.
    ///
    /// # Arguments
    ///
    /// * `path` - Path to the preload library
    /// * `address` - Socket address for interceptor communication
    ///
    /// # Returns
    ///
    /// Returns a configured `BuildEnvironment` on success, or a `ConfigurationError`
    /// if validation fails or the preload library path is invalid.
    pub fn create_as_preload(
        context: &context::Context,
        address: Address,
    ) -> Result<Self, ConfigurationError> {
        // Check if preload is supported on this system
        if !context.preload_supported {
            return Err(ConfigurationError::UnsupportedInterceptMode(
                "Preload-based interception is not supported on this system. \
                 This may be due to platform restrictions (e.g., Windows) or \
                 security features (e.g., macOS System Integrity Protection). \
                 Consider using wrapper mode instead.",
            ));
        }
        let layout = InstallationLayout::try_from(context.current_executable.as_path())
            .map_err(ConfigurationError::InstallationLayout)?;
        let library = layout.preload_path();

        let mut environment_overrides = HashMap::new();

        // Platform-specific preload configuration
        #[cfg(target_os = "macos")]
        {
            // macOS uses DYLD_INSERT_LIBRARIES and DYLD_FORCE_FLAT_NAMESPACE
            let preload_original =
                context.environment.get(KEY_OS_MACOS_PRELOAD_PATH).cloned().unwrap_or_default();
            let preload_updated =
                insert_to_path(&preload_original, library.as_path()).map_err(ConfigurationError::Path)?;

            environment_overrides.insert(KEY_OS_MACOS_PRELOAD_PATH.to_string(), preload_updated);
            environment_overrides.insert(KEY_OS_MACOS_FLAT_NAMESPACE.to_string(), "1".to_string());
        }
        #[cfg(not(target_os = "macos"))]
        {
            // Linux and other Unix-like systems use LD_PRELOAD
            let preload_original = context.environment.get(KEY_OS_PRELOAD_PATH).cloned().unwrap_or_default();
            let preload_updated =
                insert_to_path(&preload_original, library.as_path()).map_err(ConfigurationError::Path)?;

            environment_overrides.insert(KEY_OS_PRELOAD_PATH.to_string(), preload_updated);
        }

        // Make the current state available as a single environment variable
        let state: String = PreloadState { destination: address, library }
            .try_into()
            .map_err(|_| ConfigurationError::PathNotFound)?;
        environment_overrides.insert(KEY_INTERCEPT_STATE.to_string(), state);

        Ok(Self { environment_overrides, _wrapper_directory: None })
    }

    /// Executes a build command within the configured interception environment.
    ///
    /// This is the main entry point for running build commands with Bear's interception
    /// capabilities enabled. The method sets up the command with the proper environment
    /// and delegates execution to the supervision system for monitoring and control.
    ///
    /// # Arguments
    ///
    /// * `arguments` - The build command (executable followed by its arguments) to
    ///   execute with interception enabled
    /// * `signals` - The process's signal source, see [`supervise::signals`]
    ///
    /// # Returns
    ///
    /// Returns `Ok(Outcome)` containing the exit status of the build command and whether Bear was interrupted,
    /// or `Err(SuperviseError)` if the command execution fails or cannot be supervised.
    pub fn run_build(
        &self,
        arguments: &[String],
        signals: impl IntoIterator<Item = supervise::Received>,
    ) -> Result<supervise::Outcome, supervise::SuperviseError> {
        log::info!("Build command to run: {arguments:?}");

        let [executable, args @ ..] = arguments else {
            // Safe to presume that the build command was already checked.
            panic!("BuildCommand arguments cannot be empty");
        };

        let mut command = std::process::Command::new(executable);
        command.args(args);

        // Set only the environment variables we need to override
        for (key, value) in &self.environment_overrides {
            log::info!("Build command environment override: {key}={value}");
            command.env(key, value);
        }

        supervise::supervise(&mut command, signals)
    }
}

/// Error types that can occur during build environment configuration.
///
/// This enum represents the various errors that can happen when setting up
/// the build environment for command interception. Each variant provides
/// specific context about what went wrong during the configuration process.
#[derive(Error, Debug)]
pub enum ConfigurationError {
    #[error("Invalid characters in path to join: {0}")]
    Path(#[from] JoinPathsError),
    #[error("Wrapper directory error: {0}")]
    WrapperDirectory(#[from] WrapperDirectoryError),
    #[error("Could not find PATH variable")]
    PathNotFound,
    #[error("Unsupported intercept mode: {0}")]
    UnsupportedInterceptMode(&'static str),
    #[error("Invalid installation layout: {0}")]
    InstallationLayout(#[from] crate::installation::LayoutError),
}

/// Splits a compiler env var value into `(program, flags)` on whitespace.
/// Returns `None` for empty or whitespace-only values; the caller logs a
/// warning and skips. Anything more elaborate than whitespace-separated
/// tokens (shell quoting, metacharacters, command substitutions) belongs
/// in `CFLAGS`/`CXXFLAGS`, see `interception-cc-command-line`.
fn parse_program_env_value(value: &str) -> Option<(String, Vec<String>)> {
    let mut tokens = value.split_whitespace().map(str::to_string);
    let program = tokens.next()?;
    Some((program, tokens.collect()))
}

/// Programs known to masquerade as a compiler. A directory full of symlinks named after
/// compilers, where each symlink resolves to one of these binaries, is a
/// masquerade directory; Bear skips such directories when resolving the real
/// compiler. See `interception-wrapper-masquerade`.
const MASQUERADE_TOOLS: &[&str] = &["ccache", "distcc", "icecc", "colorgcc", "buildcache"];

/// Checks whether `path` is a symlink whose ultimate target's filename is one
/// of the known masquerade tools.
///
/// Short-circuits on non-symlinks so iterating every executable in a PATH
/// directory stays cheap. For symlinks, uses `canonicalize` to follow the
/// chain because only the basename of the final target is inspected; the
/// canonicalised path itself is discarded. Callers must not use this helper
/// when registering a compiler: canonicalisation would change the name
/// (e.g. `/usr/bin/gcc` -> `/usr/bin/gcc-13`) and break wrapper lookup.
fn is_masquerade_link(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    if !meta.file_type().is_symlink() {
        return false;
    }
    let Ok(target) = std::fs::canonicalize(path) else { return false };
    let Some(name) = target.file_name().and_then(|n| n.to_str()) else { return false };
    let stem = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name);
    MASQUERADE_TOOLS.iter().any(|w| w.eq_ignore_ascii_case(stem))
}

/// Resolves a bare program name via PATH, transparently skipping masquerade
/// directories. If the first match on PATH is a masquerade link
/// (e.g. `/usr/lib64/ccache/gcc` -> `/usr/bin/ccache`), the containing
/// directory is excluded and the search is retried. The process repeats until
/// a non-masquerade compiler is found or PATH is exhausted.
///
/// Returns `None` if no real compiler is reachable past the masquerade
/// directories. In that case the caller must not register a wrapper; doing so
/// would re-create the recursion the filtering is designed to prevent.
fn resolve_past_masquerade(name: &str, search_path: &str, cwd: &Path) -> Option<PathBuf> {
    let mut excluded: Vec<PathBuf> = Vec::new();
    loop {
        let current = filter_out_paths(search_path, &excluded);
        let found = match which::which_in(name, Some(current.as_str()), cwd) {
            Ok(path) => path,
            Err(_) => {
                if !excluded.is_empty() {
                    let dirs =
                        excluded.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
                    log::warn!("resolve: no real '{}' on PATH past masquerade dir(s): {}", name, dirs,);
                }
                return None;
            }
        };

        if !is_masquerade_link(&found) {
            return Some(found);
        }

        let parent = found.parent()?.to_path_buf();
        if excluded.contains(&parent) {
            // Defensive: the excluded dir came back, which would loop forever.
            log::warn!(
                "resolve: masquerade dir {} already excluded but returned again for '{}'",
                parent.display(),
                name,
            );
            return None;
        }
        log::info!(
            "resolve: masquerade link at {}; re-resolving '{}' past {}",
            found.display(),
            name,
            parent.display(),
        );
        excluded.push(parent);
    }
}

/// Joins a path-separated string, removing any entries that match one of the
/// excluded paths. Trailing path separators are stripped on both sides before
/// comparison so that a PATH entry written as `/usr/lib64/ccache/` still
/// matches an excluded dir derived from `PathBuf::parent()` (which has no
/// trailing slash). No further canonicalisation: matching is otherwise by
/// byte-equal path.
fn filter_out_paths(original: &str, excluded: &[PathBuf]) -> String {
    let excluded_normalised: Vec<PathBuf> = excluded.iter().map(|p| normalise_path(p)).collect();
    let kept: Vec<PathBuf> = std::env::split_paths(original)
        .filter(|p| {
            let candidate = normalise_path(p);
            !excluded_normalised.iter().any(|e| e == &candidate)
        })
        .collect();
    std::env::join_paths(kept).map(|os| os.into_string().unwrap_or_default()).unwrap_or_default()
}

/// Strips trailing path separators from a path (except when the path is just
/// a root, e.g. `/` on Unix or `C:\` on Windows). Returns the input unchanged
/// for non-UTF-8 paths.
fn normalise_path(path: &Path) -> PathBuf {
    let Some(s) = path.to_str() else { return path.to_path_buf() };
    let trimmed = s.trim_end_matches(std::path::MAIN_SEPARATOR);
    if trimmed.is_empty() { path.to_path_buf() } else { PathBuf::from(trimmed) }
}

/// Checks if a path represents an executable file.
fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }

    // Check if file is executable
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = path.metadata() { metadata.permissions().mode() & 0o111 != 0 } else { false }
    }

    #[cfg(not(unix))]
    {
        // On Windows, assume .exe files are executable, others might be scripts
        path.extension().is_some_and(|ext| ext == EXE_EXTENSION)
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::path::PathBuf;

    /// Helper function to assert that the first entry in a path-like string equals the expected value.
    /// This can be used to assert PATH, LD_PRELOAD, or any other path-separated environment variable.
    fn assert_first_path_entry(expected: &str, path_like: &str) {
        let path_entries: Vec<String> =
            std::env::split_paths(path_like).map(|p| p.to_string_lossy().to_string()).collect();
        let first_entry = path_entries.first().expect("Path-like string should not be empty");

        assert_eq!(
            first_entry, expected,
            "First path entry should match expected. First entry: {}, expected: {}",
            first_entry, expected
        );
    }

    /// Helper function to get the expected wrapper directory path from a TempDir.
    fn get_wrapper_dir_path(temp_dir: &tempfile::TempDir) -> String {
        temp_dir.path().join(".bear").to_string_lossy().to_string()
    }

    mod fixture {
        //! Shared fixture builder for `BuildEnvironment` wrapper-mode tests.
        //!
        //! Each test needs roughly the same on-disk scaffolding: a
        //! `current_dir` for the `.bear/` directory, an `install_dir`
        //! containing `bin/<WRAPPER_NAME>` that `register_executable`
        //! copies/hard-links, and some number of fake compiler binaries
        //! on PATH or at known locations. Assembling that inline burns
        //! ~20 lines per test and buries the intent. The `Fixture`
        //! builder below owns the backing `TempDir`s, assembles the
        //! `Context`, and exposes just the knobs the tests care about.
        //!
        //! The fixture cannot mock the filesystem away: `create_as_wrapper`
        //! really creates a directory, `register_executable` really copies
        //! files, and `which::which_in` really stats PATH entries. The
        //! fixture minimises the ceremony, not the I/O.
        use super::*;
        use std::collections::HashMap;
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};
        use std::path::{Path, PathBuf};
        use tempfile::TempDir;

        /// Standard test socket address.
        pub fn test_address() -> Address {
            Address::Tcp(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 8080))
        }

        /// Platform-appropriate fake-compiler basename.
        pub fn compiler_basename() -> &'static str {
            if cfg!(windows) { "fake-cc.exe" } else { "fake-cc" }
        }

        /// Writes a file and marks it executable on Unix.
        pub fn write_executable(path: &Path) {
            std::fs::write(path, "#!/usr/bin/true").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        /// Builder-style fixture. Owns every `TempDir` it creates so
        /// paths handed out stay valid for the test's lifetime. Drop
        /// cleans everything up.
        pub struct Fixture {
            current_dir: TempDir,
            install_dir: TempDir,
            tool_dirs: Vec<TempDir>,
            environment: HashMap<String, String>,
            preload_supported: bool,
            confstr_path: String,
        }

        impl Fixture {
            /// Fresh fixture: empty `current_dir`, `install_dir` with a
            /// fake wrapper binary under `bin/<WRAPPER_NAME>`, empty
            /// environment, `preload_supported=false`, `confstr_path=""`.
            pub fn new() -> Self {
                let install_dir = TempDir::new().unwrap();
                let bin_dir = install_dir.path().join("bin");
                std::fs::create_dir(&bin_dir).unwrap();
                write_executable(&bin_dir.join(env!("WRAPPER_NAME")));
                Self {
                    current_dir: TempDir::new().unwrap(),
                    install_dir,
                    tool_dirs: Vec::new(),
                    environment: HashMap::new(),
                    preload_supported: false,
                    confstr_path: String::new(),
                }
            }

            /// Overwrites `PATH` with the string produced by joining
            /// the tool_dirs registered via `add_compiler_on_path` /
            /// `add_compilers_on_path`. Callers normally do not need to
            /// invoke this directly.
            fn refresh_path(&mut self) {
                let joined = std::env::join_paths(self.tool_dirs.iter().map(|d| d.path().to_owned()))
                    .expect("join PATH");
                self.environment.insert(KEY_OS_PATH.to_string(), joined.into_string().expect("utf-8 PATH"));
            }

            /// Creates a new tool directory, writes a fake compiler
            /// named `name`, adds the directory to `PATH`, returns the
            /// compiler's absolute path.
            pub fn add_compiler_on_path(&mut self, name: &str) -> PathBuf {
                let paths = self.add_compilers_on_path(&[name]);
                paths.into_iter().next().unwrap()
            }

            /// Creates one tool directory, writes one fake binary per
            /// name, adds the directory to `PATH`, returns their paths
            /// in the order passed.
            pub fn add_compilers_on_path(&mut self, names: &[&str]) -> Vec<PathBuf> {
                let dir = TempDir::new().unwrap();
                let paths: Vec<PathBuf> = names
                    .iter()
                    .map(|n| {
                        let p = dir.path().join(n);
                        write_executable(&p);
                        p
                    })
                    .collect();
                self.tool_dirs.push(dir);
                self.refresh_path();
                paths
            }

            /// Creates a fake compiler in a new tool directory that is
            /// NOT added to `PATH`. Use for tests that set `CC` to an
            /// absolute path directly.
            pub fn add_compiler_off_path(&mut self, name: &str) -> PathBuf {
                let dir = TempDir::new().unwrap();
                let path = dir.path().join(name);
                write_executable(&path);
                self.tool_dirs.push(dir);
                path
            }

            /// Writes a fake compiler at `current_dir/<subdir>/<name>`.
            /// Used for relative-path tests.
            pub fn add_compiler_in_cwd_subdir(&mut self, subdir: &str, name: &str) -> PathBuf {
                let dir = self.current_dir.path().join(subdir);
                std::fs::create_dir_all(&dir).unwrap();
                let path = dir.join(name);
                write_executable(&path);
                path
            }

            pub fn with_env(mut self, key: &str, value: &str) -> Self {
                self.environment.insert(key.into(), value.into());
                self
            }

            /// Overrides PATH with the given string. Use only for tests
            /// that want a specific, non-tool-dir PATH (e.g. to force
            /// PATH resolution failure).
            pub fn with_path_string(mut self, value: &str) -> Self {
                self.environment.insert(KEY_OS_PATH.to_string(), value.into());
                self
            }

            pub fn with_preload_supported(mut self, v: bool) -> Self {
                self.preload_supported = v;
                self
            }

            #[cfg(unix)]
            pub fn current_dir(&self) -> &Path {
                self.current_dir.path()
            }

            /// The `.bear` directory path that `create_as_wrapper` will
            /// populate.
            pub fn wrapper_dir(&self) -> PathBuf {
                self.current_dir.path().join(".bear")
            }

            /// Full path of a named wrapper inside `.bear/`.
            pub fn wrapper_path_for(&self, name: &str) -> PathBuf {
                self.wrapper_dir().join(name)
            }

            /// Borrows the underlying `current_dir` TempDir, for
            /// compatibility with helpers like `get_wrapper_dir_path`.
            pub fn current_dir_tempdir(&self) -> &TempDir {
                &self.current_dir
            }

            pub fn context(&self) -> context::Context {
                context::Context {
                    current_executable: self.install_dir.path().join("bin").join("bear-driver"),
                    current_directory: self.current_dir.path().to_path_buf(),
                    environment: self.environment.clone(),
                    preload_supported: self.preload_supported,
                    confstr_path: self.confstr_path.clone(),
                    effective_uid: None,
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_build_environment_create_preload() {
        use std::collections::HashMap;
        let result = {
            let context = {
                let environment = {
                    let mut builder = HashMap::new();
                    builder.insert(KEY_OS_PATH.to_string(), "/usr/bin:/bin".to_string());
                    builder.insert("CC".to_string(), "/usr/bin/gcc".to_string());
                    builder.insert("CXX".to_string(), "/usr/bin/g++".to_string());
                    builder
                };

                context::Context {
                    current_executable: PathBuf::from("/usr/bin/bear"),
                    current_directory: PathBuf::from("/tmp"),
                    environment,
                    preload_supported: true,
                    confstr_path: String::from("/usr/bin:/bin"),
                    effective_uid: None,
                }
            };
            let address = fixture::test_address();

            BuildEnvironment::create_as_preload(&context, address).unwrap()
        };

        let libdir = env!("INTERCEPT_LIBDIR");
        let preload_name = env!("PRELOAD_NAME");
        let expected_library = format!("/usr/{libdir}/{preload_name}");
        let expected_state = format!(r#"{{"destination":"127.0.0.1:8080","library":"{expected_library}"}}"#);

        // Check platform-specific preload configuration
        #[cfg(target_os = "macos")]
        {
            assert_eq!(result.environment_overrides.get(KEY_INTERCEPT_STATE), Some(&expected_state));
            let dyld_preload = result.environment_overrides.get(KEY_OS_MACOS_PRELOAD_PATH).unwrap();
            assert_first_path_entry(&expected_library, dyld_preload);

            assert_eq!(result.environment_overrides.get(KEY_OS_MACOS_FLAT_NAMESPACE), Some(&"1".to_string()));
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(result.environment_overrides.get(KEY_INTERCEPT_STATE), Some(&expected_state));
            let ld_preload = result.environment_overrides.get(KEY_OS_PRELOAD_PATH).unwrap();
            assert_first_path_entry(&expected_library, ld_preload);
        }

        assert!(result._wrapper_directory.is_none());
    }

    // Requirements: interception-report-channel
    #[cfg(unix)]
    #[test]
    fn test_create_preload_carries_a_unix_address_in_the_state() {
        let fx = fixture::Fixture::new().with_preload_supported(true);
        let address = Address::Unix(PathBuf::from("/run/user/1000/bear-1a2b3c4d/sock"));

        let result = BuildEnvironment::create_as_preload(&fx.context(), address).unwrap();

        let state = result.environment_overrides.get(KEY_INTERCEPT_STATE).unwrap();
        assert!(state.contains(r#""destination":"unix:/run/user/1000/bear-1a2b3c4d/sock""#), "{state}");
    }

    // Requirements: interception-mechanism-selection
    #[test]
    fn test_create_preload_rejected_when_preload_unsupported() {
        // The fixture defaults to preload_supported=false, modelling a host
        // where library injection is unavailable (Windows, macOS with SIP).
        let fx = fixture::Fixture::new();

        let result = BuildEnvironment::create_as_preload(&fx.context(), fixture::test_address());

        let Err(error) = result else {
            panic!("forced preload must be rejected when unsupported");
        };
        assert!(
            matches!(error, ConfigurationError::UnsupportedInterceptMode(_)),
            "expected UnsupportedInterceptMode, got: {error:?}",
        );
        assert!(
            error.to_string().contains("wrapper mode"),
            "error must name wrapper mode as the alternative: {error}",
        );
    }

    #[test]
    fn test_wrapper_environment_path_setting_when_it_was_empty_before() {
        let fx = fixture::Fixture::new();
        let result =
            BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| true)
                .unwrap();

        let path = result.environment_overrides.get("PATH").unwrap();
        let expected = get_wrapper_dir_path(fx.current_dir_tempdir());
        assert_first_path_entry(&expected, path);
    }

    // Sets `CC`/`CXX` to raw absolute paths from a TempDir, which materialise
    // as backslash-separated strings on Windows. That input pattern is not a
    // realistic Windows scenario: MSYS2/Git Bash, where `make` actually runs
    // on Windows, use forward-slash paths. The equivalent Windows coverage
    // lives in
    // `env_with_flags::forward_slash_absolute_cc_registers_wrapper_on_windows`.
    #[cfg(unix)]
    #[test]
    fn test_build_environment_create_wrapper() {
        let mut fx = fixture::Fixture::new().with_preload_supported(true);
        let paths = fx.add_compilers_on_path(&["cc", "clang", "gcc", "g++"]);
        let [cc_path, clang_path, gcc_path, gxx_path] = [&paths[0], &paths[1], &paths[2], &paths[3]];
        let fx = fx.with_env("CC", &gcc_path.to_string_lossy()).with_env("CXX", &gxx_path.to_string_lossy());

        let executables =
            vec![cc_path.to_string_lossy().into_owned(), clang_path.to_string_lossy().into_owned()];
        let address = fixture::test_address();
        let result =
            BuildEnvironment::create_as_wrapper(&fx.context(), &executables, address.clone(), |_| true)
                .unwrap();

        let path = result.environment_overrides.get("PATH").unwrap();
        assert_first_path_entry(&get_wrapper_dir_path(fx.current_dir_tempdir()), path);

        let wrapper_dir = result._wrapper_directory.as_ref().expect("wrapper directory");
        let wrapper_config = wrapper_dir.config();
        assert_eq!(wrapper_config.collector_address, address);
        assert_eq!(wrapper_config.get_executable("cc").unwrap(), cc_path);
        assert_eq!(wrapper_config.get_executable("clang").unwrap(), clang_path);
        assert_eq!(wrapper_config.get_executable("gcc").unwrap(), gcc_path);
        assert_eq!(wrapper_config.get_executable("g++").unwrap(), gxx_path);

        assert!(result.environment_overrides.get("CC").unwrap().contains(".bear"));
        assert!(result.environment_overrides.get("CXX").unwrap().contains(".bear"));
    }

    // Requirements: interception-wrapper-mechanism
    #[test]
    fn test_path_discovery_with_empty_executables() {
        #[cfg(unix)]
        let compilers = ["gcc", "g++", "clang", "notacompiler"];
        #[cfg(not(unix))]
        let compilers = ["gcc.exe", "g++.exe", "clang.exe", "notacompiler"];

        let mut fx = fixture::Fixture::new().with_preload_supported(true);
        fx.add_compilers_on_path(&compilers);

        let known_compilers = ["gcc", "g++", "clang", "gcc.exe", "g++.exe", "clang.exe"];
        let build_env = BuildEnvironment::create_as_wrapper(
            &fx.context(),
            &[], // Empty executables - should trigger PATH discovery
            fixture::test_address(),
            |path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| known_compilers.contains(&n))
                    .unwrap_or(false)
            },
        )
        .expect("PATH discovery should succeed");

        let path = build_env.environment_overrides.get("PATH").unwrap();
        assert_first_path_entry(&get_wrapper_dir_path(fx.current_dir_tempdir()), path);

        let wrapper_config = build_env._wrapper_directory.as_ref().unwrap().config();
        #[cfg(unix)]
        for name in ["gcc", "g++", "clang"] {
            assert!(wrapper_config.get_executable(name).is_some(), "{name} should be discovered");
        }
        #[cfg(not(unix))]
        for name in ["gcc.exe", "g++.exe", "clang.exe"] {
            assert!(wrapper_config.get_executable(name).is_some(), "{name} should be discovered");
        }
        assert!(wrapper_config.get_executable("notacompiler").is_none());
    }

    fn exe(name: &str) -> String {
        if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
    }

    fn registered(build_env: &BuildEnvironment, name: &str) -> Option<PathBuf> {
        build_env._wrapper_directory.as_ref().unwrap().config().get_executable(name).cloned()
    }

    // Requirements: interception-wrapper-mechanism
    #[test]
    fn test_requested_items_do_not_turn_the_path_scan_off() {
        let mut fx = fixture::Fixture::new().with_preload_supported(true);
        fx.add_compiler_on_path(&exe("gcc"));
        let custom = fx.add_compiler_off_path(&exe("custom-gcc"));
        let requested = vec![custom.to_string_lossy().into_owned()];

        let build_env =
            BuildEnvironment::create_as_wrapper(&fx.context(), &requested, fixture::test_address(), |path| {
                path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("gcc"))
            })
            .expect("should succeed with requested items");

        assert_eq!(registered(&build_env, "custom-gcc"), Some(custom));
        assert!(registered(&build_env, "gcc").is_some(), "the PATH scan must still run");
    }

    // Requirements: interception-wrapper-mechanism
    #[test]
    fn test_requested_name_is_resolved_on_path() {
        let mut fx = fixture::Fixture::new();
        let tool = fx.add_compiler_on_path(&exe("my-tool"));

        let build_env = BuildEnvironment::create_as_wrapper(
            &fx.context(),
            &["my-tool".to_string()],
            fixture::test_address(),
            |_| false,
        )
        .unwrap();

        assert_eq!(registered(&build_env, "my-tool"), Some(tool));
    }

    // Requirements: interception-wrapper-mechanism
    #[test]
    fn test_requested_item_that_is_not_found_is_skipped() {
        let fx = fixture::Fixture::new().with_path_string("");
        let missing = std::env::temp_dir().join("bear-no-such-dir").join(exe("gone-cc"));
        let requested = vec![missing.to_string_lossy().into_owned(), "nowhere-tool".to_string()];

        let build_env =
            BuildEnvironment::create_as_wrapper(&fx.context(), &requested, fixture::test_address(), |_| {
                false
            })
            .expect("a missing item must not fail the run");

        assert!(registered(&build_env, "gone-cc").is_none());
        assert!(registered(&build_env, "nowhere-tool").is_none());
    }

    // Requirements: interception-wrapper-mechanism
    #[test]
    fn test_requested_item_wins_over_the_path_scan_of_the_same_name() {
        let mut fx = fixture::Fixture::new();
        fx.add_compiler_on_path(&exe("cc"));
        let chosen = fx.add_compiler_off_path(&exe("cc"));
        let requested = vec![chosen.to_string_lossy().into_owned()];

        let build_env =
            BuildEnvironment::create_as_wrapper(&fx.context(), &requested, fixture::test_address(), |_| true)
                .unwrap();

        assert_eq!(registered(&build_env, "cc"), Some(chosen));
    }

    // A program named by a compiler variable wins a clash on the file name.
    // Unix-only for the same reason as `test_env_var_absolute_path_passed_through`.
    // Requirements: interception-wrapper-mechanism
    #[cfg(unix)]
    #[test]
    fn test_compiler_variable_wins_a_clash_with_a_requested_item() {
        let mut fx = fixture::Fixture::new().with_path_string("/usr/bin");
        let from_variable = fx.add_compiler_off_path("dup-cc");
        let requested_path = fx.add_compiler_off_path("dup-cc");
        let fx = fx.with_env("CC", &from_variable.to_string_lossy());
        let requested = vec![requested_path.to_string_lossy().into_owned()];

        let build_env =
            BuildEnvironment::create_as_wrapper(&fx.context(), &requested, fixture::test_address(), |_| {
                false
            })
            .unwrap();

        assert_eq!(registered(&build_env, "dup-cc"), Some(from_variable));
    }

    // U1: resolve_program_path finds bare name via PATH
    #[test]
    fn test_env_var_bare_name_resolved_via_path() {
        let basename = fixture::compiler_basename();
        let mut fx = fixture::Fixture::new();
        let compiler_path = fx.add_compiler_on_path(basename);
        let fx = fx.with_env("CC", "fake-cc");

        let result =
            BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                .unwrap();

        let wrapper_config = result._wrapper_directory.as_ref().unwrap().config();
        assert_eq!(wrapper_config.get_executable(basename).unwrap(), &compiler_path);
        assert!(result.environment_overrides.get("CC").unwrap().contains(".bear"));
    }

    // U2: resolve_program_path returns absolute path as-is.
    // Unix-only: the TempDir path is backslash-separated on Windows, which is
    // not a realistic `CC` value on that platform. See the Windows-specific
    // counterpart `env_with_flags::forward_slash_absolute_cc_registers_wrapper_on_windows`.
    #[cfg(unix)]
    #[test]
    fn test_env_var_absolute_path_passed_through() {
        let compiler_name = "my-gcc";
        let mut fx = fixture::Fixture::new().with_path_string("/usr/bin");
        let compiler_path = fx.add_compiler_off_path(compiler_name);
        let fx = fx.with_env("CC", &compiler_path.to_string_lossy());

        let result =
            BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                .unwrap();

        assert!(
            result._wrapper_directory.as_ref().unwrap().config().get_executable(compiler_name).is_some(),
            "absolute CC path should be registered as {compiler_name}",
        );
    }

    // U4: resolve_program_path returns None for unresolvable name
    #[test]
    fn test_env_var_unresolvable_name_skipped() {
        let fx =
            fixture::Fixture::new().with_path_string("/usr/bin").with_env("CC", "nonexistent-compiler-xyz");

        let result =
            BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                .unwrap();

        assert!(!result.environment_overrides.contains_key("CC"));
    }

    // U3: resolve_program_path resolves relative path against cwd
    #[test]
    fn test_env_var_relative_path_resolved_against_cwd() {
        let compiler_name = if cfg!(windows) { "my-cc.exe" } else { "my-cc" };
        let mut fx = fixture::Fixture::new().with_path_string("/usr/bin");
        fx.add_compiler_in_cwd_subdir("tools", compiler_name);
        let fx = fx.with_env("CC", &format!("tools/{compiler_name}"));

        let result =
            BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                .unwrap();

        let resolved = result
            ._wrapper_directory
            .as_ref()
            .unwrap()
            .config()
            .get_executable(compiler_name)
            .unwrap_or_else(|| panic!("relative CC=tools/{compiler_name} should resolve against cwd"));
        assert!(resolved.is_absolute(), "resolved path should be absolute, got: {}", resolved.display());
        assert!(result.environment_overrides.get("CC").unwrap().contains(".bear"));
    }

    #[cfg(unix)]
    mod masquerade {
        use super::super::{filter_out_paths, is_masquerade_link, resolve_past_masquerade};
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;
        use tempfile::TempDir;

        fn write_executable(path: &std::path::Path, content: &str) {
            std::fs::write(path, content).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn detects_symlink_to_ccache() {
            let dir = TempDir::new().unwrap();
            let fake_ccache = dir.path().join("ccache");
            write_executable(&fake_ccache, "#!/bin/sh\n");
            let gcc_symlink = dir.path().join("masq").join("gcc");
            std::fs::create_dir_all(gcc_symlink.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&fake_ccache, &gcc_symlink).unwrap();

            assert!(is_masquerade_link(&gcc_symlink));
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn detects_all_known_wrapper_names() {
            let dir = TempDir::new().unwrap();
            for name in ["distcc", "icecc", "colorgcc", "buildcache"] {
                let target = dir.path().join(name);
                write_executable(&target, "#!/bin/sh\n");
                let link = dir.path().join(format!("{name}-gcc-link"));
                std::os::unix::fs::symlink(&target, &link).unwrap();
                assert!(is_masquerade_link(&link), "{name} target should be detected");
            }
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn ignores_real_compiler_and_non_wrapper_symlinks() {
            let dir = TempDir::new().unwrap();
            let real_gcc = dir.path().join("gcc-13");
            write_executable(&real_gcc, "#!/bin/sh\n");
            assert!(!is_masquerade_link(&real_gcc));

            let gcc_symlink = dir.path().join("gcc");
            std::os::unix::fs::symlink(&real_gcc, &gcc_symlink).unwrap();
            assert!(!is_masquerade_link(&gcc_symlink));
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn ignores_broken_and_missing_paths() {
            let dir = TempDir::new().unwrap();
            let broken = dir.path().join("broken-link");
            std::os::unix::fs::symlink(dir.path().join("does-not-exist"), &broken).unwrap();
            assert!(!is_masquerade_link(&broken));
            assert!(!is_masquerade_link(&dir.path().join("does-not-exist")));
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn filter_out_paths_drops_matching_entries_only() {
            let a = PathBuf::from("/a");
            let b = PathBuf::from("/b");
            let c = PathBuf::from("/c");
            let original = std::env::join_paths([&a, &b, &c]).unwrap().into_string().unwrap_or_default();

            let kept = filter_out_paths(&original, std::slice::from_ref(&b));
            let entries: Vec<PathBuf> = std::env::split_paths(&kept).collect();
            assert_eq!(entries, vec![a, c]);
        }

        /// A PATH entry written with a trailing separator must still match an
        /// excluded dir derived from `Path::parent()` (which never has one).
        // Requirements: interception-wrapper-masquerade
        #[test]
        fn filter_out_paths_matches_across_trailing_separator() {
            let sep = std::path::MAIN_SEPARATOR;
            let original = format!("{sep}a{sep}:{sep}b{sep}:{sep}c");
            let excluded = PathBuf::from(format!("{sep}b"));

            let kept = filter_out_paths(&original, std::slice::from_ref(&excluded));
            let entries: Vec<PathBuf> = std::env::split_paths(&kept).collect();
            assert_eq!(
                entries,
                vec![PathBuf::from(format!("{sep}a{sep}")), PathBuf::from(format!("{sep}c"))],
                "trailing-slash PATH entry was not filtered",
            );
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn resolver_returns_real_compiler_when_no_masquerade() {
            let dir = TempDir::new().unwrap();
            let real = dir.path().join("gcc");
            write_executable(&real, "#!/bin/sh\n");

            let path = std::env::join_paths([dir.path()]).unwrap().into_string().unwrap_or_default();
            let found = resolve_past_masquerade("gcc", &path, dir.path()).unwrap();
            assert_eq!(found, real);
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn resolver_skips_masquerade_and_returns_next_real_compiler() {
            let dir = TempDir::new().unwrap();
            let ccache_bin = dir.path().join("bin").join("ccache");
            std::fs::create_dir_all(ccache_bin.parent().unwrap()).unwrap();
            write_executable(&ccache_bin, "#!/bin/sh\n");

            let masq_dir = dir.path().join("ccache_dir");
            std::fs::create_dir_all(&masq_dir).unwrap();
            let masq_gcc = masq_dir.join("gcc");
            std::os::unix::fs::symlink(&ccache_bin, &masq_gcc).unwrap();

            let real_dir = dir.path().join("real");
            std::fs::create_dir_all(&real_dir).unwrap();
            let real_gcc = real_dir.join("gcc");
            write_executable(&real_gcc, "#!/bin/sh\n");

            let path =
                std::env::join_paths([&masq_dir, &real_dir]).unwrap().into_string().unwrap_or_default();
            let found = resolve_past_masquerade("gcc", &path, dir.path()).unwrap();
            assert_eq!(found, real_gcc);
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn resolver_returns_none_when_only_masquerade_is_reachable() {
            let dir = TempDir::new().unwrap();
            let ccache_bin = dir.path().join("ccache");
            write_executable(&ccache_bin, "#!/bin/sh\n");

            let masq_dir = dir.path().join("masq");
            std::fs::create_dir_all(&masq_dir).unwrap();
            let masq_gcc = masq_dir.join("gcc");
            std::os::unix::fs::symlink(&ccache_bin, &masq_gcc).unwrap();

            let path = std::env::join_paths([&masq_dir]).unwrap().into_string().unwrap_or_default();
            assert!(resolve_past_masquerade("gcc", &path, dir.path()).is_none());
        }

        // Requirements: interception-wrapper-masquerade
        #[test]
        fn resolver_skips_multiple_masquerade_layers() {
            let dir = TempDir::new().unwrap();
            let ccache_bin = dir.path().join("ccache");
            let distcc_bin = dir.path().join("distcc");
            write_executable(&ccache_bin, "#!/bin/sh\n");
            write_executable(&distcc_bin, "#!/bin/sh\n");

            let masq1 = dir.path().join("m1");
            let masq2 = dir.path().join("m2");
            let real = dir.path().join("real");
            std::fs::create_dir_all(&masq1).unwrap();
            std::fs::create_dir_all(&masq2).unwrap();
            std::fs::create_dir_all(&real).unwrap();

            std::os::unix::fs::symlink(&ccache_bin, masq1.join("gcc")).unwrap();
            std::os::unix::fs::symlink(&distcc_bin, masq2.join("gcc")).unwrap();
            let real_gcc = real.join("gcc");
            write_executable(&real_gcc, "#!/bin/sh\n");

            let path =
                std::env::join_paths([&masq1, &masq2, &real]).unwrap().into_string().unwrap_or_default();
            let found = resolve_past_masquerade("gcc", &path, dir.path()).unwrap();
            assert_eq!(found, real_gcc);
        }
    }

    /// An explicit CC=/path/to/ccache-masquerade/gcc must not be stored
    /// verbatim in the wrapper config, because that would recreate the
    /// recursion the masquerade filter is meant to prevent.
    // Requirements: interception-wrapper-masquerade
    #[cfg(unix)]
    #[test]
    fn resolve_program_path_falls_back_past_masquerade_for_absolute_cc() {
        use std::collections::HashMap;
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let ccache_bin = dir.path().join("ccache");
        std::fs::write(&ccache_bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&ccache_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let masq_dir = dir.path().join("masq");
        std::fs::create_dir_all(&masq_dir).unwrap();
        let masq_gcc = masq_dir.join("gcc");
        std::os::unix::fs::symlink(&ccache_bin, &masq_gcc).unwrap();

        let real_dir = dir.path().join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real_gcc = real_dir.join("gcc");
        std::fs::write(&real_gcc, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&real_gcc, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut environment = HashMap::new();
        environment.insert(
            KEY_OS_PATH.to_string(),
            std::env::join_paths([&masq_dir, &real_dir]).unwrap().into_string().unwrap(),
        );

        let context = context::Context {
            current_executable: PathBuf::from("/unused"),
            current_directory: dir.path().to_path_buf(),
            environment,
            preload_supported: true,
            confstr_path: String::new(),
            effective_uid: None,
        };

        let resolved = BuildEnvironment::resolve_program_path(&context, masq_gcc.to_str().unwrap());
        assert_eq!(
            resolved.as_deref(),
            Some(real_gcc.as_path()),
            "absolute CC pointing at a masquerade symlink must fall back to the real compiler on PATH",
        );
    }

    mod env_with_flags {
        //! Requirements: interception-cc-command-line
        use super::super::parse_program_env_value;
        use super::*;

        #[test]
        fn parser_skips_empty_and_whitespace() {
            assert_eq!(parse_program_env_value(""), None);
            assert_eq!(parse_program_env_value("   "), None);
            assert_eq!(parse_program_env_value("\t\n"), None);
        }

        #[test]
        fn parser_splits_bare_name_with_flags() {
            let (program, flags) = parse_program_env_value("gcc -std=c11 -Wall").unwrap();
            assert_eq!(program, "gcc");
            assert_eq!(flags, vec!["-std=c11", "-Wall"]);
        }

        #[test]
        fn parser_returns_program_alone_when_no_flags() {
            let (program, flags) = parse_program_env_value("gcc").unwrap();
            assert_eq!(program, "gcc");
            assert!(flags.is_empty());
        }

        /// Regression guard: when the env var has no flags, the override must
        /// be the wrapper path as a bare string, byte-identical to how it was
        /// emitted before this requirement.
        ///
        /// Unix-only: the fixture builds `CC` from a TempDir path, which is
        /// backslash-separated on Windows, which is not a realistic `CC` value
        /// in MSYS2/Git Bash (the shells where `bear -- make` runs on Windows).
        /// Windows coverage of absolute `CC` paths lives in
        /// `forward_slash_absolute_cc_registers_wrapper_on_windows`.
        #[cfg(unix)]
        #[test]
        fn no_flag_override_is_byte_identical_to_wrapper_path() {
            let basename = fixture::compiler_basename();
            let mut fx = fixture::Fixture::new();
            let compiler_path = fx.add_compiler_on_path(basename);
            let fx = fx.with_env("CC", &compiler_path.to_string_lossy());

            let result =
                BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                    .unwrap();

            assert_eq!(
                result.environment_overrides.get("CC").unwrap(),
                &fx.wrapper_path_for(basename).to_string_lossy().into_owned(),
                "no-flag override must be the raw wrapper path, no shell quoting",
            );
        }

        #[test]
        fn bare_cc_with_flags_resolves_program_and_preserves_flags() {
            let basename = fixture::compiler_basename();
            let mut fx = fixture::Fixture::new();
            let compiler_path = fx.add_compiler_on_path(basename);
            let fx = fx.with_env("CC", &format!("{basename} -std=c11 -Wall"));

            let result =
                BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                    .unwrap();

            assert_eq!(
                result._wrapper_directory.as_ref().unwrap().config().get_executable(basename).unwrap(),
                &compiler_path
            );
            let expected = format!("{} -std=c11 -Wall", fx.wrapper_path_for(basename).to_string_lossy());
            assert_eq!(result.environment_overrides.get("CC").unwrap(), &expected);
        }

        // Unix-only for the same reason as
        // `no_flag_override_is_byte_identical_to_wrapper_path`: backslash-
        // separated TempDir paths are not a realistic Windows `CC` shape.
        #[cfg(unix)]
        #[test]
        fn absolute_cc_with_flags_resolves_program_and_preserves_flags() {
            let basename = fixture::compiler_basename();
            let mut fx = fixture::Fixture::new().with_path_string("/usr/bin");
            let compiler_path = fx.add_compiler_off_path(basename);
            let fx = fx.with_env("CC", &format!("{} -m32 -DX=1", compiler_path.to_string_lossy()));

            let result =
                BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                    .unwrap();

            let expected = format!("{} -m32 -DX=1", fx.wrapper_path_for(basename).to_string_lossy());
            assert_eq!(result.environment_overrides.get("CC").unwrap(), &expected);
        }

        #[test]
        fn empty_or_whitespace_only_cc_is_not_rewritten() {
            for value in ["", "   ", "\t\n"] {
                let fx = fixture::Fixture::new().with_path_string("/usr/bin").with_env("CC", value);

                let result =
                    BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| {
                        false
                    })
                    .unwrap();

                assert!(
                    !result.environment_overrides.contains_key("CC"),
                    "CC={value:?} must not be rewritten"
                );
            }
        }

        /// Covers the intersection of `interception-wrapper-masquerade` and
        /// this requirement: a ccache masquerade dir first on PATH, with a
        /// real compiler past it, must resolve past the masquerade and still
        /// preserve the flags from the env var value.
        // Requirements: interception-cc-command-line, interception-wrapper-masquerade
        #[cfg(unix)]
        #[test]
        fn masquerade_with_flags_resolves_real_compiler_and_preserves_flags() {
            use std::os::unix::fs::PermissionsExt;

            let fx = fixture::Fixture::new();
            let dir = fx.current_dir();

            // ccache binary and a masq dir with a symlink to it. Bear's
            // resolver must step past the masq dir and land on `real/gcc`.
            let ccache_bin = dir.join("ccache");
            std::fs::write(&ccache_bin, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&ccache_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

            let masq_dir = dir.join("masq");
            std::fs::create_dir_all(&masq_dir).unwrap();
            std::os::unix::fs::symlink(&ccache_bin, masq_dir.join("gcc")).unwrap();

            let real_dir = dir.join("real");
            std::fs::create_dir_all(&real_dir).unwrap();
            let real_gcc = real_dir.join("gcc");
            std::fs::write(&real_gcc, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&real_gcc, std::fs::Permissions::from_mode(0o755)).unwrap();

            let path_value = std::env::join_paths([&masq_dir, &real_dir]).unwrap().into_string().unwrap();
            let fx = fx.with_path_string(&path_value).with_env("CC", "gcc -std=c11");

            let result =
                BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                    .unwrap();

            assert_eq!(
                result._wrapper_directory.as_ref().unwrap().config().get_executable("gcc").unwrap(),
                &real_gcc,
                "masquerade symlink must be resolved past, just like without flags",
            );
            let expected = format!("{} -std=c11", fx.wrapper_path_for("gcc").to_string_lossy());
            assert_eq!(result.environment_overrides.get("CC").unwrap(), &expected);
        }

        /// Windows coverage of `CC=<absolute path> -flag` using the path
        /// style MSYS2/Git Bash users actually produce: forward slashes
        /// with a drive letter (e.g. `C:/tools/gcc.exe`). Backslash-
        /// separated paths are shell escapes in those environments, so
        /// they are not a realistic `CC` value and are not exercised here.
        #[cfg(windows)]
        #[test]
        fn forward_slash_absolute_cc_registers_wrapper_on_windows() {
            let basename = fixture::compiler_basename();
            let mut fx = fixture::Fixture::new().with_path_string("C:/Windows/System32");
            let compiler_path = fx.add_compiler_off_path(basename);
            let forward_slash_path = compiler_path.to_string_lossy().replace('\\', "/");
            let fx = fx.with_env("CC", &format!("{forward_slash_path} -DBEAR_TEST=1"));

            let result =
                BuildEnvironment::create_as_wrapper(&fx.context(), &[], fixture::test_address(), |_| false)
                    .unwrap();

            assert!(
                result._wrapper_directory.as_ref().unwrap().config().get_executable(basename).is_some(),
                "forward-slash absolute CC path must register a wrapper for {basename}",
            );
            let cc_value = result.environment_overrides.get("CC").unwrap();
            assert!(
                cc_value.ends_with(" -DBEAR_TEST=1"),
                "override must preserve -DBEAR_TEST=1: {cc_value:?}"
            );
            assert!(cc_value.contains(".bear"), "override must point at the .bear wrapper: {cc_value:?}");
        }
    }
}
