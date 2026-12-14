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
    /// * `hints` - The `recognize` items (the ones that are not patterns are wrapped)
    /// * `address` - The socket address where the interceptor should report executions
    /// * `is_compiler` - Predicate used for PATH-based compiler discovery (built-in names only)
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
                let requested = requested_programs(hints, &intercept.wrap);
                runner::BuildEnvironment::create_as_wrapper(context, &requested, address, is_compiler)?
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

/// The programs to wrap in wrapper mode besides the PATH scan, in order of
/// precedence: `recognize` items that are paths, then the ones that are
/// names, then the `intercept.wrap` items.
///
/// Items are passed as written. The supervisor finds them, and skips one it
/// cannot find, since a hint need not exist on this machine. A name pattern
/// has nothing to name a wrapper after, so it adds nothing here.
fn requested_programs(hints: &[config::Hint], wrap: &[String]) -> Vec<String> {
    let items = hints.iter().map(|hint| hint.match_.as_str()).filter(|item| !config::is_pattern(item));
    let (paths, names): (Vec<&str>, Vec<&str>) = items.partition(|item| config::is_path(item));
    paths.into_iter().chain(names).map(str::to_string).chain(wrap.iter().cloned()).collect()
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

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    // Requirements: interception-wrapper-mechanism, recognition-compiler-names
    #[test]
    fn requested_programs_drop_patterns_and_keep_names_and_paths() {
        let path = std::env::temp_dir().join("mycc").display().to_string();
        let cases = [
            ("nothing configured", vec![], vec![], vec![]),
            ("one path", vec![hint(&path)], vec![], vec![path.clone()]),
            ("a name", vec![hint("my-gcc.sh")], vec![], vec!["my-gcc.sh".to_string()]),
            ("a pattern", vec![hint("arm-*-gcc")], vec![], vec![]),
            ("match everything", vec![hint("*")], vec![], vec![]),
            (
                "a missing path is not checked here",
                vec![hint("/gone/cc")],
                vec![],
                vec!["/gone/cc".to_string()],
            ),
        ];

        for (case, hints, wrap, expected) in cases {
            let result = requested_programs(&hints, &wrap);

            assert_eq!(result, expected, "case: {case}");
        }
    }

    /// Hint paths come first, then hint names, then the extra items, so a
    /// path wins a clash on the file name before a name does.
    // Requirements: interception-wrapper-mechanism
    #[test]
    fn requested_programs_order_hint_paths_hint_names_then_wrap_items() {
        let hints = vec![hint("my-gcc.sh"), hint("/opt/a/cc"), hint("arm-*-gcc"), hint("/opt/b/ld")];
        let wrap = strings(&["late-cc", "/opt/c/late-ld"]);

        let result = requested_programs(&hints, &wrap);

        assert_eq!(result, strings(&["/opt/a/cc", "/opt/b/ld", "my-gcc.sh", "late-cc", "/opt/c/late-ld"]));
    }

    /// The wrap set comes from `recognize` alone: a tool that is also in the
    /// tool filter stays wrapped, so only its entries are dropped.
    // Requirements: output-tool-filter
    #[test]
    fn excluding_a_tool_keeps_it_in_the_wrap_set() {
        let tool = std::env::temp_dir().join("nvcc").display().to_string();
        let config = config::Main {
            recognize: vec![hint(&tool)],
            filter: config::Filter {
                tools: config::ToolFilter { exclude: vec![tool.clone()] },
                ..Default::default()
            },
            ..Default::default()
        };

        let result = requested_programs(&config.recognize, &config.intercept.wrap);

        assert_eq!(result, vec![tool]);
    }
}
