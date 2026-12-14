// SPDX-License-Identifier: GPL-3.0-or-later

//! Config-to-primitive adapter for the driver-side build environment.
//!
//! The interception mechanism itself (wrapper directory, preload injection,
//! masquerade resolution, supervised execution) lives in
//! `intercept_supervisor::runner`, which works in terms of primitives only
//! so it carries no `config`/`args`/`clap` dependency. This module is the thin
//! `bear`-side adapter that maps Bear's `config` and `args` types onto those
//! primitive calls.

use crate::{args, config};
use intercept::wire::Address;
use intercept_supervisor::context;
use intercept_supervisor::runner;
use std::path::{Path, PathBuf};

pub use intercept_supervisor::ConfigurationError;

/// Driver-side build environment: a thin wrapper over
/// [`intercept_supervisor::BuildEnvironment`] that adapts Bear's `config` and
/// `args` types to the supervisor's primitive API.
pub struct BuildEnvironment {
    inner: runner::BuildEnvironment,
}

impl BuildEnvironment {
    /// Creates a new `BuildEnvironment` configured for the specified interception method.
    ///
    /// This method dispatches to the appropriate specialized creation method based on the
    /// configuration type (wrapper or preload mode). In both modes, the interceptor will
    /// report execution events over a socket to the specified address.
    ///
    /// # Arguments
    ///
    /// * `intercept` - The interception configuration specifying the mode
    /// * `hints` - The `recognize` items (the ones that are paths are wrapped)
    /// * `address` - The socket address where the interceptor should report executions
    /// * `is_compiler` - Predicate used for PATH-based compiler discovery
    ///
    /// # Returns
    ///
    /// Returns a configured `BuildEnvironment` on success, or a `ConfigurationError`
    /// if the configuration is invalid or environment setup fails.
    pub fn create(
        context: &context::Context,
        intercept: &config::Intercept,
        hints: &[config::Hint],
        address: Address,
        is_compiler: impl Fn(&Path) -> bool,
    ) -> Result<Self, ConfigurationError> {
        let inner = match intercept.mode {
            config::InterceptMode::Wrapper => {
                let executables = wrapped_executables(hints);
                runner::BuildEnvironment::create_as_wrapper(context, &executables, address, is_compiler)?
            }
            config::InterceptMode::Preload => runner::BuildEnvironment::create_as_preload(context, address)?,
        };
        Ok(Self { inner })
    }

    /// Executes a build command within the configured interception environment.
    ///
    /// Adapts the clap `args::BuildCommand` into the primitive argument slice
    /// the supervisor's `run_build` expects.
    pub fn run_build(
        &self,
        build_command: args::BuildCommand,
        signals: &mut dyn Iterator<Item = intercept_supervisor::Received>,
    ) -> Result<intercept_supervisor::Outcome, intercept_supervisor::SuperviseError> {
        self.inner.run_build(&build_command.arguments, signals)
    }
}

/// The configured executables to wrap in wrapper mode: the `recognize`
/// items that are paths to an existing file.
///
/// A hint need not exist, since recognition works on any machine, but a
/// wrapper for a missing file cannot be made. Such an item is skipped. A
/// name is not a path to an executable, so it adds nothing here. A
/// configuration that only names tools yields an empty list, which leaves
/// the supervisor free to discover compilers on PATH. A non-empty list
/// replaces that scan (see `interception-wrapper-mechanism`).
fn wrapped_executables(hints: &[config::Hint]) -> Vec<PathBuf> {
    hints
        .iter()
        .filter(|hint| hint.is_path())
        .map(|hint| PathBuf::from(&hint.match_))
        .filter(|path| {
            let exists = path.is_file();
            if !exists {
                log::debug!("not wrapping {}: no such file", path.display());
            }
            exists
        })
        .collect()
}

/// Creates an [`intercept::Execution`] from a build command with automatic
/// environment trimming.
///
/// The working directory is obtained from the current process, and environment
/// variables are filtered to include only those relevant for compilation
/// database generation.
///
/// This lives in `bear` (not the supervisor crate) because it depends on
/// [`args::BuildCommand`], which carries `clap` into the build graph; keeping it
/// here lets the supervisor stay `clap`-free.
pub fn execution_from_build_command(command: &args::BuildCommand) -> intercept::Execution {
    let working_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let environment = std::env::vars().collect();

    intercept::Execution {
        executable: PathBuf::from(&command.arguments[0]),
        arguments: command.arguments.clone(),
        working_dir,
        environment,
    }
    .trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(item: &str) -> config::Hint {
        config::Hint { match_: item.to_string(), as_: Some("gcc".to_string()) }
    }

    // Requirements: interception-wrapper-mechanism, recognition-compiler-names
    #[test]
    fn only_the_hints_that_are_existing_paths_are_wrapped() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("mycc");
        std::fs::write(&present, "").unwrap();
        let present = present.display().to_string();
        let missing = dir.path().join("gone").display().to_string();
        let cases = [
            ("nothing configured", vec![], vec![]),
            ("one path", vec![hint(&present)], vec![present.clone()]),
            ("a missing path", vec![hint(&missing)], vec![]),
            ("a name", vec![hint("my-gcc.sh")], vec![]),
            ("one of each", vec![hint("my-gcc.sh"), hint(&missing), hint(&present)], vec![present.clone()]),
        ];

        for (case, hints, expected) in cases {
            let result = wrapped_executables(&hints);

            let expected: Vec<PathBuf> = expected.into_iter().map(PathBuf::from).collect();
            assert_eq!(result, expected, "case: {case}");
        }
    }

    /// A configuration that only names tools must not switch interception
    /// over to the configured list, because that would silently stop the
    /// PATH scan and leave the real compilers unwrapped.
    // Requirements: interception-wrapper-mechanism
    #[test]
    fn naming_tools_leaves_path_discovery_enabled() {
        let hints = vec![hint("my-gcc.sh"), hint("other-cc")];

        let result = wrapped_executables(&hints);

        assert!(result.is_empty(), "names alone must not count as a configured list");
    }

    /// The wrap set comes from `recognize` alone: a tool that is also in the
    /// tool filter stays wrapped, so only its entries are dropped.
    // Requirements: output-tool-filter
    #[test]
    fn excluding_a_tool_keeps_it_in_the_wrap_set() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("nvcc");
        std::fs::write(&tool, "").unwrap();
        let tool = tool.display().to_string();
        let config = config::Main {
            recognize: vec![hint(&tool)],
            filter: config::Filter {
                tools: config::ToolFilter { exclude: vec![tool.clone()] },
                ..Default::default()
            },
            ..Default::default()
        };

        let result = wrapped_executables(&config.recognize);

        assert_eq!(result, vec![PathBuf::from(&tool)]);
    }
}
