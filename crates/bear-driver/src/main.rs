// SPDX-License-Identifier: GPL-3.0-or-later

//! This binary is the build supervisor (driver) of the application.
//!
//! It orchestrates interception and output: it captures the application
//! context, derives the installation layout from the current executable, and
//! parses the command line arguments. From those inputs it configures the
//! selected mode -- which loads the configuration it needs -- and runs it,
//! ending like the build: the same exit code, or the same signal on Unix.
//!
//! The heavy lifting lives elsewhere: the `bear` library provides argument
//! parsing, configuration, and the modes, while `intercept_supervisor`
//! supplies the application context and installation layout.

use anyhow::Context as _;
use bear::{args, modes};
use intercept_supervisor::{context, exit_like, installation};
use std::env;
use std::process::ExitCode;

/// Driver function of the application.
fn main() -> ExitCode {
    // Initialize the logging system. `RUST_LOG` is honored when set; when
    // unset, default to `warn` so recoverable anomalies (e.g. parse sh skip
    // reports) reach stderr without opting in.
    intercept::logging::init("bear");

    // Report a startup error through the logger, so it gets the same
    // `bear: error:` format as every other diagnostic.
    let exit = run().unwrap_or_else(|error| {
        log::error!("{error}");
        modes::Exit::Own(ExitCode::FAILURE)
    });
    match exit {
        modes::Exit::Own(code) => code,
        modes::Exit::Build(status) => exit_like(status),
    }
}

fn run() -> anyhow::Result<modes::Exit> {
    // Get the package name and version from Cargo
    let pkg_name = env!("CARGO_PKG_NAME");
    let pkg_version = env!("CARGO_PKG_VERSION");
    log::info!("{pkg_name} v{pkg_version}");
    let os = env::consts::OS;
    let family = env::consts::FAMILY;
    let arch = env::consts::ARCH;
    log::info!("Running on... {family}/{os} {arch}");

    // Capture application context.
    let context = context::Context::capture()?;
    log::info!("{context}");
    // Log the installation layout derived from the current executable.
    let layout = installation::InstallationLayout::try_from(context.current_executable.as_path())?;
    log::info!("{layout}");
    // Parse the command line arguments.
    let command_line: Vec<_> = env::args_os().collect();
    let matches = args::cli()
        .try_get_matches_from(&command_line)
        .unwrap_or_else(|error| args::parse_failure(error, &command_line));
    let arguments = args::Arguments::try_from(matches).unwrap_or_else(|error| args::usage_error(&error));
    log::info!("{arguments}");

    // Register the signals before `configure` creates the first temporary
    // artifact, so a signal can never find one that nothing cleans up.
    let signals = intercept_supervisor::signals().context("cannot register signal handlers")?;

    // Run the application. Configuration is loaded per mode inside `configure`
    // (parse sh consults none, so it loads none).
    let application = modes::Mode::configure(context, arguments).map_err(|error| match error {
        modes::ConfigurationError::Usage(error) => args::usage_error(&error),
        other => other,
    })?;
    log::debug!("Configuration complete, running the build now...");
    let result = application.run(signals);
    log::debug!("Exit code: {result:?}");

    Ok(result)
}
