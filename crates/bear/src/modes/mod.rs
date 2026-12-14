// SPDX-License-Identifier: GPL-3.0-or-later

//! # Execution Modes
//!
//! This module provides the core execution patterns for Bear's operation modes.
//! It defines traits and implementations for the producer-consumer pattern
//! used throughout the application.

mod execution;

use crate::args::is_stdio;
use crate::environment;
use crate::{args, config, output};
use intercept_supervisor::context;
use intercept_supervisor::{Collector, SignalSource, SocketAccess, abort, abort_on_termination};
use semantic::{CompilerHints, CompilerRecognizer, HintError, ProgramMatcher};
use std::path::Path;
use std::process::{ExitCode, ExitStatus};
use std::sync::Arc;

/// Represents the application execution modes.
///
/// Bear supports four user-facing modes:
/// - **Intercept only**: Capture build commands and write them to a file for later analysis.
/// - **Semantic only**: Read previously captured build commands from a file and analyze them.
/// - **Combined**: Capture build commands and analyze them in real-time.
/// - **Parse shell text**: Interpret shell command text and produce the compilation database.
///
/// Internally, this enum distinguishes between:
/// - `Intercept`: Modes that execute build commands while capturing events (intercept-only and combined)
/// - `Replay`: Modes that process an existing input without running a build (semantic-only and parse-sh)
///
/// The distinction between the input sources and output formats is handled by
/// the producer and consumer configuration, not the mode itself.
pub enum Mode {
    /// Run the build and capture its events.
    Intercept(execution::Interceptor, args::BuildCommand),
    /// Process an existing input, with no build.
    Replay(execution::Replayer),
    /// Print the compilers Bear recognizes, then exit. Consults no config
    /// and reads no input, so it is handled like parse-sh, before config load.
    PrintCompilers,
    /// Print the starter configuration, then exit. Consults no config.
    ConfigInit,
    /// Print the effective configuration, then exit. The text is ready: the
    /// configuration loaded and validated like it does for every run mode.
    ConfigShow(String),
}

impl Mode {
    /// Configure the application mode from the command line arguments.
    ///
    /// For the modes that consume it, this loads the configuration (from
    /// `--config`, a default-location file, or built-in defaults), checks that
    /// the argument/configuration combination is valid, and builds the matching
    /// mode instance. Returns a useful error otherwise.
    pub fn configure(context: context::Context, args: args::Arguments) -> Result<Self, ConfigurationError> {
        let args::Arguments { config: config_path, overrides, local_lookups, mode } = args;

        // print-compilers runs without configuration: it only lists the
        // built-in recognition tables, so it loads none.
        if let args::Mode::PrintCompilers = mode {
            log::debug!("Mode: print recognized compilers");
            return Ok(Self::PrintCompilers);
        }
        if let args::Mode::ConfigInit = mode {
            log::debug!("Mode: print the starter configuration");
            return Ok(Self::ConfigInit);
        }

        let (mut config, origins) = config::Loader::load(&context, &config_path, &overrides, local_lookups)
            .map_err(|error| ConfigurationError::ConfigLoad(Box::new(error)))?;
        // Input from another machine: its sources are not here, so the
        // missing-source filter cannot apply, whatever the config says.
        if !local_lookups {
            config.filter.missing_sources = config::MissingSources::Keep;
        }
        log::info!("{config}");

        // Unset inlines response files, unless their files are on another machine.
        let inline_response_files =
            config.entry.fields.arguments.from_response_files.unwrap_or(local_lookups);
        // The config dump above omits the key when it is unset; say what applies.
        log::info!("response-file inlining: {}", if inline_response_files { "on" } else { "off" });

        // Resolve every configured `as:` spelling once, here, so a typo fails
        // at startup in every mode that reads configuration, before a build
        // starts. This is also the only place that sees both the config types
        // and the semantic types, so it owns the conversion between them.
        let hints = compiler_hints(&config.recognize, local_lookups, &origins.name_of("recognize"))?;
        let tools = excluded_tools(
            &config.filter.tools.exclude,
            local_lookups,
            &origins.name_of("filter.tools.exclude"),
        )?;

        match mode {
            args::Mode::ConfigShow => {
                log::debug!("Mode: print the effective configuration");
                Ok(Self::ConfigShow(config::effective(&config, &origins)))
            }
            args::Mode::Intercept { input, output } => {
                log::debug!("Mode: intercept build and write events");

                let (producer, build) = prepare_build(&context, &config)?;

                let consumer = impls::RawEventWriter::create(&output.path)
                    .map_err(ConfigurationError::ConsumerCreation)?;

                let intercept = execution::Interceptor::new(
                    Arc::new(impls::SocketEventProducer::create(producer)),
                    Box::new(consumer),
                    Box::new(impls::BuildExecutor::create(build)),
                    events_when_interrupted(&output.path),
                );

                Ok(Self::Intercept(intercept, input))
            }
            args::Mode::Semantic { input, output } => {
                log::debug!("Mode: replay events and semantic analysis");

                let source = impls::RawEventReader::create(&input.path)?;
                let suggest_no_local_lookups = true;
                let consumer = impls::SemanticEventWriter::create(
                    output,
                    &config,
                    hints,
                    tools,
                    suggest_no_local_lookups,
                    inline_response_files,
                )
                .map_err(ConfigurationError::ConsumerCreation)?;

                let replayer = execution::Replayer::new(Box::new(source), Box::new(consumer));

                Ok(Self::Replay(replayer))
            }
            args::Mode::ParseSh { input, output } => {
                log::debug!("Mode: parse shell text and semantic analysis");

                // When the caller left the directory override unset, fall
                // back to Bear's invocation directory so the producer always
                // has a concrete path to interpret from.
                let directory = input.directory.unwrap_or_else(|| context.current_directory.clone());
                // Bear's own environment is not part of a log from another machine.
                let environment = if local_lookups {
                    context.environment.clone()
                } else {
                    std::collections::HashMap::new()
                };
                let producer = impls::ShellScriptReader::create(&input.path, directory, environment)?;
                let suggest_no_local_lookups = true;
                let consumer = impls::SemanticEventWriter::create(
                    output,
                    &config,
                    hints,
                    tools,
                    suggest_no_local_lookups,
                    inline_response_files,
                )
                .map_err(ConfigurationError::ConsumerCreation)?;

                let replayer = execution::Replayer::new(Box::new(producer), Box::new(consumer));

                Ok(Self::Replay(replayer))
            }
            args::Mode::Combined { input, output } => {
                log::debug!("Mode: intercept build and semantic analysis");

                if is_stdio(&output.path) {
                    return Err(ConfigurationError::InvalidConfiguration(
                        "cannot write the compilation database to stdout while running the build: \
                         it would mix with build output; write to a file, or split into \
                         `bear intercept` then `bear semantic`"
                            .to_string(),
                    ));
                }

                let (producer, build) = prepare_build(&context, &config)?;

                // Read before the consumer exists: it may create files beside the output.
                let (append, path, existed) = (output.append, output.path.clone(), output.path.exists());
                let suggest_no_local_lookups = false;
                let consumer = impls::SemanticEventWriter::create(
                    output,
                    &config,
                    hints,
                    tools,
                    suggest_no_local_lookups,
                    inline_response_files,
                )
                .map_err(ConfigurationError::ConsumerCreation)?;

                let intercept = execution::Interceptor::new(
                    Arc::new(impls::SocketEventProducer::create(producer)),
                    Box::new(consumer),
                    Box::new(impls::BuildExecutor::create(build)),
                    database_when_interrupted(&path, append, existed),
                );

                Ok(Self::Intercept(intercept, input))
            }
            // print-compilers is handled above, before configuration loads.
            args::Mode::PrintCompilers | args::Mode::ConfigInit => {
                unreachable!("modes that load no config are handled above")
            }
        }
    }

    /// Runs the application mode.
    ///
    /// This executes the build command in intercept mode, or reads the input
    /// source (event file or shell text) in replay mode. All errors returned
    /// are runtime errors that occur after valid arguments and configuration
    /// have been provided.
    pub fn run(self, mut signals: SignalSource) -> Exit {
        let status = match self {
            Self::Intercept(interceptor, command) => {
                if let Some(signal) = signals.pending_termination() {
                    abort(signal);
                }
                interceptor.run(command, signals, abort_on_termination)
            }
            Self::Replay(replayer) => {
                abort_on_termination(signals);
                replayer.run().map(Exit::Own)
            }
            Self::PrintCompilers => {
                abort_on_termination(signals);
                print!(
                    "Bear {} recognizes the following compilers:\n\n{}",
                    env!("CARGO_PKG_VERSION"),
                    semantic::print_compilers()
                );
                return Exit::Own(ExitCode::SUCCESS);
            }
            Self::ConfigInit => {
                abort_on_termination(signals);
                return Exit::Own(print_to_stdout(&config::starter()));
            }
            Self::ConfigShow(text) => {
                abort_on_termination(signals);
                return Exit::Own(print_to_stdout(&text));
            }
        };
        status.unwrap_or_else(|error| {
            log::error!("{error}");
            Exit::Own(ExitCode::FAILURE)
        })
    }
}

/// How the process ends.
#[derive(Debug)]
pub enum Exit {
    /// Bear's own result.
    Own(ExitCode),
    /// The build's end, to be copied by the caller.
    Build(ExitStatus),
}

/// Why a mode could not be set up from the arguments and configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigurationError {
    #[error("cannot listen for intercepted commands: {0}")]
    CollectorCreation(std::io::Error),
    #[error(transparent)]
    ExecutorCreation(environment::ConfigurationError),
    #[error(transparent)]
    ConsumerCreation(output::WriterCreationError),
    #[error("cannot read {0}: {1}")]
    InputAccess(std::path::PathBuf, std::io::Error),
    #[error("{0}")]
    InvalidConfiguration(String),
    #[error(transparent)]
    ConfigLoad(Box<config::ConfigError>),
    /// Names the file and the offending item, because the schema layer does
    /// not resolve the spelling and so cannot point at a line.
    #[error("{file}: recognize item '{item}': {source}")]
    CompilerSpelling {
        file: String,
        item: String,
        #[source]
        source: HintError,
    },
    #[error("{file}: filter.tools.exclude item '{item}' is a launcher; list the compiler it runs instead")]
    ExcludedLauncher { file: String, item: String },
}

/// Converts the `recognize` items into the semantic hint table.
///
/// Every item has its `as:` spelling resolved, so a typo fails the run.
fn compiler_hints(
    items: &[config::Hint],
    local_lookups: bool,
    file: &str,
) -> Result<CompilerHints, ConfigurationError> {
    let mut hints = if local_lookups { CompilerHints::new() } else { CompilerHints::without_local_lookups() };
    for item in items {
        // Validation rejects a hint without a family before this runs.
        let spelling = item.as_.as_deref().unwrap_or_default();
        let added = if item.is_path() {
            hints.add_path(Path::new(&item.match_), spelling)
        } else if config::is_pattern(&item.match_) {
            hints.add_name_pattern(&item.match_, spelling)
        } else {
            hints.add_name(&item.match_, spelling)
        };
        added.map_err(|source| ConfigurationError::CompilerSpelling {
            file: file.to_string(),
            item: item.match_.clone(),
            source,
        })?;
    }
    Ok(hints)
}

/// Converts the `filter.tools.exclude` items into the semantic matcher.
///
/// A launcher is dropped from every entry, so excluding one would drop nothing.
/// A masquerade path (`/usr/lib/ccache/gcc`) is a compiler by its file name and is valid.
fn excluded_tools(
    items: &[String],
    local_lookups: bool,
    file: &str,
) -> Result<ProgramMatcher, ConfigurationError> {
    let mut matcher =
        if local_lookups { ProgramMatcher::new() } else { ProgramMatcher::without_local_lookups() };
    for item in items {
        let name = Path::new(item).file_name().and_then(|name| name.to_str()).unwrap_or(item);
        if semantic::is_launcher_name(name) {
            return Err(ConfigurationError::ExcludedLauncher { file: file.to_string(), item: item.clone() });
        }
        if config::is_path(item) {
            matcher.add_path(Path::new(item));
        } else if config::is_pattern(item) {
            matcher.add_name_pattern(item).map_err(|error| {
                ConfigurationError::InvalidConfiguration(format!(
                    "{file}: filter.tools.exclude item '{item}': not a valid name pattern: {error}"
                ))
            })?;
        } else {
            matcher.add_name(item);
        }
    }
    Ok(matcher)
}

/// Opens the collector, then builds the environment the build runs in.
///
/// The environment points the build at the collector and, in wrapper mode,
/// decides which commands on PATH to wrap, so the collector comes first.
fn prepare_build(
    context: &context::Context,
    config: &config::Main,
) -> Result<(Collector, environment::BuildEnvironment), ConfigurationError> {
    let (collector, address) = create_collector(context, &config.intercept)?;
    // The scan wraps by the built-in names only. A user hint must not widen it:
    // a `match: "*"` would otherwise wrap the shell.
    let recognizer = CompilerRecognizer::new_with_hints(CompilerHints::new());
    let build = environment::BuildEnvironment::create(
        context,
        &config.intercept,
        &config.recognize,
        address,
        |path| recognizer.recognize(path).is_some(),
    )
    .map_err(ConfigurationError::ExecutorCreation)?;
    Ok((collector, build))
}

/// Creates the collector from the context and the `intercept.socket` section.
fn create_collector(
    context: &context::Context,
    intercept: &config::Intercept,
) -> Result<(Collector, intercept::wire::Address), ConfigurationError> {
    let section = intercept.effective_socket();
    let bases = socket_bases(&context.environment, section.and_then(|socket| socket.dir.as_deref()));
    let access = socket_access(section.and_then(|socket| socket.access), context.effective_uid);
    if access == SocketAccess::All {
        let reason =
            if section.and_then(|socket| socket.access).is_some() { "configured" } else { "running as root" };
        log::info!("report socket open to all users ({reason})");
    }
    // A configured directory fails loudly instead of being replaced by TCP.
    let fallback = loopback_fallback(section);
    let (collector, address) =
        Collector::new(&bases, access, fallback).map_err(ConfigurationError::CollectorCreation)?;
    let configured = section.and_then(|socket| socket.access);
    if warns_on_fallback(configured, matches!(address, intercept::wire::Address::Tcp(_))) {
        log::warn!("reporting over the loopback interface: the owner-only socket access does not apply");
    }
    Ok((collector, address))
}

/// The loopback interface cannot enforce an access the configuration asked for explicitly.
fn warns_on_fallback(configured: Option<config::SocketAccess>, fell_back: bool) -> bool {
    fell_back && configured == Some(config::SocketAccess::Owner)
}

/// Only a configured socket directory turns the loopback fallback off.
fn loopback_fallback(section: Option<&config::Socket>) -> bool {
    section.and_then(|socket| socket.dir.as_ref()).is_none()
}

/// The directories to try for the socket directory, in order.
///
/// A configured directory is the only one. Otherwise `XDG_RUNTIME_DIR`, `TMPDIR` and `/tmp`,
/// read from Bear's own environment, which the build cannot change.
fn socket_bases(
    environment: &std::collections::HashMap<String, String>,
    configured: Option<&std::path::Path>,
) -> Vec<std::path::PathBuf> {
    if let Some(dir) = configured {
        return vec![dir.to_path_buf()];
    }
    ["XDG_RUNTIME_DIR", "TMPDIR"]
        .into_iter()
        .filter_map(|name| environment.get(name))
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .chain(std::iter::once(std::path::PathBuf::from("/tmp")))
        .collect()
}

/// Who may connect: the configured value, else everybody when Bear runs as root (so a build
/// that drops to another user still reports), else the user who runs Bear.
fn socket_access(configured: Option<config::SocketAccess>, effective_uid: Option<u32>) -> SocketAccess {
    match (configured, effective_uid) {
        (Some(config::SocketAccess::Owner), _) => SocketAccess::Owner,
        (Some(config::SocketAccess::All), _) | (None, Some(0)) => SocketAccess::All,
        (None, _) => SocketAccess::Owner,
    }
}

/// An interrupted intercept run keeps the events captured so far.
/// A closed pipe is the reader's choice, not an error of Bear's.
fn print_to_stdout(text: &str) -> ExitCode {
    use std::io::Write;

    match write!(std::io::stdout().lock(), "{text}") {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
            log::error!("cannot write to standard output: {error}");
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}

fn events_when_interrupted(path: &Path) -> execution::WhenInterrupted {
    let warning = format!("the build was interrupted; {} holds the events captured so far", path.display());
    execution::WhenInterrupted { publish: true, warning }
}

/// An interrupted run that appends leaves the database as it was, so a
/// partial build does not drop entries. One that replaces publishes the
/// partial result.
fn database_when_interrupted(path: &Path, append: bool, existed: bool) -> execution::WhenInterrupted {
    let path = path.display();
    let warning = match (append, existed) {
        (true, true) => format!("the build was interrupted; {path} is unchanged"),
        (true, false) => format!("the build was interrupted; {path} was not written"),
        (false, _) => format!("the build was interrupted; {path} was replaced with a partial result"),
    };
    execution::WhenInterrupted { publish: !append, warning }
}

mod impls {
    use super::ConfigurationError;
    use super::execution;
    use super::execution::DynError;
    use crate::args::BuildCommand;
    use crate::environment;
    use crate::output::{
        AtomicFile, ExecutionEventDatabase, SerializationFormat, WriterCreationError, WriterError,
    };
    use crate::{args, config, output, parse_sh};
    use intercept_supervisor::Collector;
    use intercept_supervisor::{Outcome, SuperviseError};
    use semantic::{CompilerHints, ProgramMatcher};
    use std::collections::HashMap;
    use std::io::IsTerminal;
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, SyncSender};
    use std::{fs, io};
    use thiserror::Error;

    pub(super) struct SocketEventProducer {
        source: Collector,
    }

    impl SocketEventProducer {
        pub(super) fn create(source: Collector) -> Self {
            Self { source }
        }
    }

    impl execution::Producer for SocketEventProducer {
        fn produce(&self, destination: SyncSender<intercept::Execution>) -> Result<(), DynError> {
            forward(self.source.executions(), &destination);
            Ok(())
        }
    }

    impl execution::Cancellable for SocketEventProducer {
        fn cancel(&self) -> Result<(), DynError> {
            self.source.shutdown().map_err(Into::into)
        }
    }

    impl execution::CancellableProducer for SocketEventProducer {}

    /// Passes the reports on until the iterator ends.
    ///
    /// When the consumer is gone, the iterator is still read to its end and the reports are
    /// dropped. The collector's queue must keep draining until shutdown, or a reporter that
    /// connects to a full queue blocks, and so does the build.
    pub(super) fn forward(
        executions: impl Iterator<Item = Result<intercept::Execution, intercept::wire::ReporterError>>,
        destination: &SyncSender<intercept::Execution>,
    ) {
        let mut closed = false;
        for execution in executions {
            match execution {
                Ok(execution) => {
                    if !closed && destination.send(execution).is_err() {
                        log::debug!("Consumer channel closed; discarding the remaining executions");
                        closed = true;
                    }
                }
                Err(error) => {
                    log::warn!("cannot receive an intercepted command: {error}");
                }
            }
        }
    }

    /// Fails before the run when a named input file cannot be read.
    fn check_input_file(path: &std::path::Path) -> Result<(), ConfigurationError> {
        let error = |err| ConfigurationError::InputAccess(path.to_path_buf(), err);
        let metadata = fs::metadata(path).map_err(error)?;
        if !metadata.is_file() {
            return Err(error(io::Error::other("not a regular file")));
        }
        Ok(())
    }

    /// Errors raised while reading and replaying a raw event file.
    #[derive(Debug, Error)]
    enum ReplayReadError {
        #[error("cannot read {0}: {1}")]
        Open(std::path::PathBuf, io::Error),
        #[error("every one of {0} event line(s) was rejected; no events to analyze")]
        AllRejected(usize),
    }

    /// Represents an event file reader to be event source.
    ///
    /// The event file is written by the interceptor mode and contains unprocessed
    /// events that can be later processed by the semantic analysis pipeline.
    pub(super) struct RawEventReader {
        path: std::path::PathBuf,
    }

    impl RawEventReader {
        /// Create a new raw event reader.
        ///
        /// This reader will read the intercepted events from a file in a raw format,
        /// or from standard input when the path is the `-` sentinel (the default:
        /// `semantic` is a filter and reads standard input unless a file is named).
        pub(super) fn create(path: &std::path::Path) -> Result<Self, ConfigurationError> {
            if super::is_stdio(path) {
                // A filter blocking on an interactive terminal is almost
                // always a missing producer in front of the pipe; say so
                // instead of waiting silently.
                if io::stdin().is_terminal() {
                    log::warn!(
                        "reading events from standard input (a terminal); \
                         pipe a producer in, or name an event file with --input"
                    );
                }
            } else {
                check_input_file(path)?;
            }

            Ok(Self { path: path.to_path_buf() })
        }
    }

    impl execution::Producer for RawEventReader {
        /// Opens the event source (a file, or standard input when the path is
        /// `-`) and reads it through `ExecutionEventDatabase::read`, the
        /// single line-numbering, resilient JSON-Lines parser (see
        /// `specs/requirements/input-events-format.md`): a malformed
        /// line does not stop parsing of the remaining lines, and its
        /// `Display` already carries its physical line number.
        ///
        /// Tallies non-blank lines seen (`nonempty`) against accepted ones;
        /// if every non-empty line was rejected, the run fails so the caller
        /// does not exit successfully having analyzed nothing. An entirely
        /// empty stream stays a success (an empty database is a valid
        /// output) but is reported on stderr, since it is almost always a
        /// plumbing mistake.
        fn produce(&self, destination: SyncSender<intercept::Execution>) -> Result<(), DynError> {
            let source: Box<dyn io::Read> = if super::is_stdio(&self.path) {
                Box::new(io::stdin().lock())
            } else {
                Box::new(
                    fs::File::open(&self.path)
                        .map_err(|err| ReplayReadError::Open(self.path.clone(), err))?,
                )
            };

            let mut nonempty = 0usize;
            let mut accepted = 0usize;

            for result in ExecutionEventDatabase::read(source) {
                nonempty += 1;
                match result {
                    Ok(execution) => {
                        accepted += 1;
                        if destination.send(execution).is_err() {
                            log::debug!("Consumer channel closed; stopping execution forwarding");
                            break;
                        }
                    }
                    Err(error) => {
                        log::warn!("event stream: {error}");
                    }
                }
            }

            if nonempty == 0 {
                log::warn!("event stream: no events found in input");
            } else if accepted == 0 {
                return Err(ReplayReadError::AllRejected(nonempty).into());
            }

            Ok(())
        }
    }

    /// Errors raised while reading and interpreting shell command text.
    #[derive(Debug, Error)]
    enum ShellScriptReadError {
        #[error("cannot read standard input: {0}")]
        ReadStdin(io::Error),
        #[error("cannot read {0}: {1}")]
        ReadFile(std::path::PathBuf, io::Error),
        #[error("every non-empty line was skipped; no commands parsed (see warnings above)")]
        AllSkipped,
    }

    /// Represents a shell text reader to be an execution source.
    ///
    /// Streams the `parse_sh` tokenizer/parser pipeline over shell command
    /// text (e.g. a `make -n` capture) and produces the recognized commands
    /// as executions, as if `bear intercept` had observed them; the semantic
    /// stage downstream turns them into the compilation database.
    pub(super) struct ShellScriptReader {
        path: std::path::PathBuf,
        working_dir: std::path::PathBuf,
        environment: HashMap<String, String>,
    }

    impl ShellScriptReader {
        /// Create a new shell text reader.
        ///
        /// This reader will read the shell text from a file, or from standard
        /// input when the path is the `-` sentinel. The `working_dir` is the
        /// already-resolved initial working directory the parsed commands are
        /// interpreted from, and `environment` is the startup environment the
        /// parsed commands are interpreted against (captured once in `Context`,
        /// so `produce` performs no ambient environment I/O).
        pub(super) fn create(
            path: &std::path::Path,
            working_dir: std::path::PathBuf,
            environment: HashMap<String, String>,
        ) -> Result<Self, ConfigurationError> {
            if !super::is_stdio(path) {
                check_input_file(path)?;
            }

            Ok(Self { path: path.to_path_buf(), working_dir, environment })
        }
    }

    impl execution::Producer for ShellScriptReader {
        /// Streams the input (a file, or standard input when the path is
        /// `-`) through the parser and sends each recognized command down
        /// the channel as its line completes; memory stays bounded by the
        /// longest logical line. Skipped lines are logged as warnings;
        /// when every non-empty line was skipped, the run fails so the
        /// caller does not exit successfully having emitted nothing.
        fn produce(&self, destination: SyncSender<intercept::Execution>) -> Result<(), DynError> {
            let input: Box<dyn io::BufRead> = if super::is_stdio(&self.path) {
                Box::new(io::stdin().lock())
            } else {
                let file = fs::File::open(&self.path)
                    .map_err(|error| ShellScriptReadError::ReadFile(self.path.clone(), error))?;
                Box::new(io::BufReader::new(file))
            };

            let context = parse_sh::Context {
                working_dir: self.working_dir.clone(),
                environment: self.environment.clone(),
            };

            let mut emitted = 0usize;
            let mut skipped = 0usize;
            for event in parse_sh::parse(input, &context) {
                match event {
                    Err(error) => {
                        return Err(if super::is_stdio(&self.path) {
                            ShellScriptReadError::ReadStdin(error).into()
                        } else {
                            ShellScriptReadError::ReadFile(self.path.clone(), error).into()
                        });
                    }
                    Ok(parse_sh::Event::Skipped(line)) => {
                        log::warn!("line {}: skipped ({})", line.line, line.reason);
                        skipped += 1;
                    }
                    Ok(parse_sh::Event::Execution(execution)) => {
                        emitted += 1;
                        // Trim the environment to the build-relevant subset,
                        // matching the shape `bear intercept` emits (see
                        // `intercept::Execution::trim`).
                        if destination.send(execution.trim()).is_err() {
                            log::debug!("Consumer channel closed; stopping execution forwarding");
                            break;
                        }
                    }
                }
            }

            if skipped > 0 {
                log::warn!("parse-sh: {emitted} command(s) parsed, {skipped} line(s) skipped");
            } else {
                log::info!("parse-sh: {emitted} command(s) parsed, {skipped} line(s) skipped");
            }

            if emitted == 0 {
                if skipped > 0 {
                    return Err(ShellScriptReadError::AllSkipped.into());
                }
                log::warn!("parse-sh: no commands found in input");
            }

            Ok(())
        }
    }

    /// Represents a raw event writer to be used as a consumer.
    ///
    /// The raw event writer will write the intercepted events as they are observed
    /// without any transformation. This can be later replayed to analyze the build.
    pub(super) struct RawEventWriter {
        path: std::path::PathBuf,
        output: AtomicFile,
        destination: io::BufWriter<fs::File>,
    }

    impl RawEventWriter {
        /// Create a new raw event writer.
        ///
        /// This writer will write the intercepted events to a file in a raw format.
        /// Rejects the `-` sentinel: interception runs the build, and the
        /// build's own stdout shares that stream, so a non-atomic write here
        /// could split a JSON line and corrupt the output.
        pub(super) fn create(path: &std::path::Path) -> Result<Self, WriterCreationError> {
            if super::is_stdio(path) {
                return Err(WriterCreationError::Configuration(
                    "cannot write events to stdout: interception shares stdout with the build \
                     and would corrupt the stream; write to a file instead"
                        .to_string(),
                ));
            }

            Self::create_file(path)
        }

        fn create_file(path: &std::path::Path) -> Result<Self, WriterCreationError> {
            let (output, file) = AtomicFile::create(path)?;

            Ok(Self { path: path.to_path_buf(), output, destination: io::BufWriter::new(file) })
        }
    }

    impl execution::Consumer for RawEventWriter {
        /// Using existing file format, write the intercepted executions to the output file.
        fn consume(
            self: Box<Self>,
            executions: Receiver<intercept::Execution>,
        ) -> Result<AtomicFile, DynError> {
            let Self { path, output, destination } = *self;
            ExecutionEventDatabase::write(destination, executions.into_iter())
                .map_err(|err| WriterError::Io(path, err))?;
            Ok(output)
        }
    }

    /// Represents a semantic event writer as a consumer.
    ///
    /// The output of this writer is a semantic analysis of the build commands
    /// that were intercepted. It uses the semantic interpreter to transform the
    /// intercepted events into semantic events and writes them to the output file
    /// in the specified format.
    pub(super) struct SemanticEventWriter {
        interpreter: Box<dyn semantic::Interpreter>,
        writer: output::OutputWriter,
    }

    impl SemanticEventWriter {
        /// Create a new semantic analysis pipeline based on the output configuration.
        ///
        /// The `output` argument contains the configuration for the output file location,
        /// while the `config` argument contains the configuration for the semantic analysis
        /// and clang compilation database formatting. The `hints` were resolved once in
        /// [`super::Mode::configure`].
        pub(super) fn create(
            output: args::BuildSemantic,
            config: &config::Main,
            hints: CompilerHints,
            tools: ProgramMatcher,
            suggest_no_local_lookups: bool,
            inline_response_files: bool,
        ) -> Result<Self, WriterCreationError> {
            let interpreter = semantic::interpreters::create(
                hints,
                inline_response_files,
                config.entry.fields.arguments.from_environment,
            );
            let writer = output::OutputWriter::new(&output, config, tools)?
                .suggesting_no_local_lookups(suggest_no_local_lookups);

            Ok(Self { interpreter: Box::new(interpreter), writer })
        }
    }

    impl execution::Consumer for SemanticEventWriter {
        /// Consume the intercepted executions, transform them into semantic events,
        /// and write them into the target file (with the right format).
        fn consume(
            self: Box<Self>,
            executions: Receiver<intercept::Execution>,
        ) -> Result<AtomicFile, DynError> {
            let stats = Arc::clone(self.writer.statistics());

            let semantics =
                executions.into_iter().filter_map(|execution| match self.interpreter.recognize(execution) {
                    semantic::RecognizeResult::Recognized(recognized) => {
                        stats.semantic_commands_received.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        Some(recognized)
                    }
                    semantic::RecognizeResult::Ignored { .. } => {
                        stats.semantic_commands_received.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        None
                    }
                    semantic::RecognizeResult::NotRecognized(_) => None,
                });

            Ok(self.writer.write(semantics)?)
        }
    }

    pub(super) struct BuildExecutor {
        environment: environment::BuildEnvironment,
    }

    impl BuildExecutor {
        /// Create a new build executor with the given environment.
        pub(super) fn create(environment: environment::BuildEnvironment) -> Self {
            Self { environment }
        }
    }

    impl execution::Executor for BuildExecutor {
        /// Execute the build command in the given environment.
        ///
        /// This will run the build command and return the exit code.
        fn run(
            &self,
            command: BuildCommand,
            signals: &mut dyn Iterator<Item = intercept_supervisor::Received>,
        ) -> Result<Outcome, SuperviseError> {
            self.environment.run_build(command, signals)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;

    // Requirements: interception-report-channel
    #[test]
    fn loopback_fallback_is_off_only_with_a_dir() {
        let dir = Some(PathBuf::from("/var/run"));
        let access = Some(config::SocketAccess::Owner);
        let cases = [
            ("absent", None, true),
            ("empty", Some(config::Socket { dir: None, access: None }), true),
            ("access only", Some(config::Socket { dir: None, access }), true),
            ("dir only", Some(config::Socket { dir: dir.clone(), access: None }), false),
            ("dir and access", Some(config::Socket { dir, access }), false),
        ];

        for (name, section, expected) in cases {
            assert_eq!(loopback_fallback(section.as_ref()), expected, "case: {name}");
        }
    }

    // Requirements: interception-report-channel
    #[test]
    fn only_a_configured_owner_access_warns_on_fallback() {
        use config::SocketAccess::{All, Owner};
        let cases = [
            ("unset, fell back", None, true, false),
            ("owner, fell back", Some(Owner), true, true),
            ("all, fell back", Some(All), true, false),
            ("owner, socket works", Some(Owner), false, false),
        ];

        for (name, configured, fell_back, expected) in cases {
            assert_eq!(warns_on_fallback(configured, fell_back), expected, "case: {name}");
        }
    }

    // Requirements: output-append, input-events-format
    #[test]
    fn interrupted_run_keeps_or_publishes_by_output() {
        let db = Path::new("db.json");
        // (case, result, publish, warning)
        let cases = [
            (
                "appended, existed",
                database_when_interrupted(db, true, true),
                false,
                "the build was interrupted; db.json is unchanged",
            ),
            (
                "appended, new",
                database_when_interrupted(db, true, false),
                false,
                "the build was interrupted; db.json was not written",
            ),
            (
                "replaced, existed",
                database_when_interrupted(db, false, true),
                true,
                "the build was interrupted; db.json was replaced with a partial result",
            ),
            (
                "replaced, new",
                database_when_interrupted(db, false, false),
                true,
                "the build was interrupted; db.json was replaced with a partial result",
            ),
            (
                "events",
                events_when_interrupted(Path::new("events.json")),
                true,
                "the build was interrupted; events.json holds the events captured so far",
            ),
        ];

        for (case, result, publish, warning) in cases {
            assert_eq!(result.publish, publish, "case: {case}");
            assert_eq!(result.warning, warning, "case: {case}");
        }
    }

    mod fixture {
        use super::*;
        use tempfile::TempDir;

        /// A configuration file on disk, so the run reaches the `as:`
        /// resolution and the tool checks.
        pub(super) struct ConfiguredRun {
            _root: TempDir,
            config_file: PathBuf,
            compiler: PathBuf,
            current_directory: PathBuf,
        }

        impl ConfiguredRun {
            /// Writes a config whose single `recognize` item carries `spelling`.
            pub(super) fn with_hint(spelling: &str) -> Self {
                let root = tempfile::tempdir().expect("tempdir");
                let compiler = root.path().join("my-compiler");
                let yaml = format!(
                    "schema: 5\nrecognize:\n  - match: {}\n    as: \"{}\"\n",
                    compiler.display(),
                    spelling
                );
                Self::with_yaml(root, compiler, &yaml)
            }

            /// Writes a config whose `filter.tools.exclude` holds `item`.
            pub(super) fn with_excluded_tool(item: &str) -> Self {
                let root = tempfile::tempdir().expect("tempdir");
                let compiler = root.path().join("my-compiler");
                let yaml = format!("schema: 5\nfilter:\n  tools:\n    exclude: [\"{item}\"]\n");
                Self::with_yaml(root, compiler, &yaml)
            }

            fn with_yaml(root: TempDir, compiler: PathBuf, yaml: &str) -> Self {
                let config_file = root.path().join("bear.yml");
                std::fs::write(&config_file, yaml).expect("write config");

                let current_directory = root.path().to_path_buf();
                Self { _root: root, config_file, compiler, current_directory }
            }

            /// The config file's path, as the diagnostic should name it.
            pub(super) fn config_path(&self) -> String {
                self.config_file.display().to_string()
            }

            /// The configured compiler's path, as the diagnostic should name it.
            pub(super) fn compiler_path(&self) -> String {
                self.compiler.display().to_string()
            }

            pub(super) fn context(&self) -> context::Context {
                context::Context {
                    current_executable: PathBuf::from("/usr/bin/bear"),
                    current_directory: self.current_directory.clone(),
                    environment: HashMap::new(),
                    preload_supported: false,
                    confstr_path: String::new(),
                    effective_uid: None,
                }
            }

            /// Semantic mode reading standard input: the mode itself performs
            /// no work at configure time, so the outcome is the `as:` verdict.
            pub(super) fn arguments(&self) -> args::Arguments {
                args::Arguments {
                    config: Some(self.config_file.display().to_string()),
                    overrides: vec![],
                    local_lookups: true,
                    mode: args::Mode::Semantic {
                        input: args::BuildEvents { path: PathBuf::from("-") },
                        output: args::BuildSemantic { path: PathBuf::from("-"), append: false },
                    },
                }
            }
        }
    }

    /// A misspelled `as:` fails at startup, before any input is read. The
    /// message names the file and the item, and still lists every accepted
    /// spelling.
    // Requirements: recognition-compiler-names
    #[test]
    fn configure_rejects_an_unknown_compiler_as_spelling() {
        let fixture = fixture::ConfiguredRun::with_hint("invalid_compiler_type");

        let result =
            Mode::configure(fixture.context(), fixture.arguments()).err().map(|error| error.to_string());

        let Some(message) = result else {
            panic!("expected the configuration to be rejected");
        };
        assert!(message.contains(&fixture.config_path()), "message: {message}");
        assert!(message.contains(&fixture.compiler_path()), "message: {message}");
        assert!(message.contains("unknown compiler id"), "message: {message}");
        assert!(message.contains("invalid_compiler_type"), "message: {message}");
        assert!(!message.contains("wrapper"), "message: {message}");
        assert!(message.contains("gcc"), "message: {message}");
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn configure_rejects_a_launcher_as_the_family() {
        let fixture = fixture::ConfiguredRun::with_hint("ccache");

        let result =
            Mode::configure(fixture.context(), fixture.arguments()).err().map(|error| error.to_string());

        let Some(message) = result else {
            panic!("expected the configuration to be rejected");
        };
        assert!(message.contains(&fixture.config_path()), "message: {message}");
        assert!(message.contains("ccache"), "message: {message}");
    }

    #[test]
    fn configure_accepts_a_known_compiler_as_spelling() {
        let fixture = fixture::ConfiguredRun::with_hint("gcc");

        let result = Mode::configure(fixture.context(), fixture.arguments());

        assert!(result.is_ok(), "expected the configuration to be accepted");
    }

    // Requirements: output-tool-filter
    #[test]
    fn configure_rejects_a_launcher_in_the_tool_filter() {
        for item in ["ccache", "/usr/bin/ccache", "distcc"] {
            let fixture = fixture::ConfiguredRun::with_excluded_tool(item);

            let result =
                Mode::configure(fixture.context(), fixture.arguments()).err().map(|error| error.to_string());

            let Some(message) = result else {
                panic!("{item}: expected the configuration to be rejected");
            };
            assert!(message.contains(&fixture.config_path()), "{item}: {message}");
            assert!(message.contains("launcher"), "{item}: {message}");
            assert!(message.contains(item), "{item}: {message}");
        }
    }

    // Requirements: output-tool-filter
    #[test]
    fn configure_accepts_a_masquerade_and_a_missing_path_in_the_tool_filter() {
        for item in ["/usr/lib/ccache/gcc", "nvcc", "/nonexistent/bin/icc"] {
            let fixture = fixture::ConfiguredRun::with_excluded_tool(item);

            let result = Mode::configure(fixture.context(), fixture.arguments());

            assert!(result.is_ok(), "{item}: expected the configuration to be accepted");
        }
    }

    fn environment_with(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()
    }

    // Requirements: interception-report-channel
    #[test]
    fn socket_bases_follow_the_order_and_skip_unset_and_empty() {
        let cases = [
            ("none set", environment_with(&[]), vec!["/tmp"]),
            (
                "runtime dir",
                environment_with(&[("XDG_RUNTIME_DIR", "/run/user/1")]),
                vec!["/run/user/1", "/tmp"],
            ),
            ("tmpdir", environment_with(&[("TMPDIR", "/var/t")]), vec!["/var/t", "/tmp"]),
            (
                "both",
                environment_with(&[("XDG_RUNTIME_DIR", "/run/user/1"), ("TMPDIR", "/var/t")]),
                vec!["/run/user/1", "/var/t", "/tmp"],
            ),
            ("empty ones", environment_with(&[("XDG_RUNTIME_DIR", ""), ("TMPDIR", "")]), vec!["/tmp"]),
        ];

        for (case, environment, expected) in cases {
            let result = socket_bases(&environment, None);

            let expected: Vec<PathBuf> = expected.into_iter().map(PathBuf::from).collect();
            assert_eq!(result, expected, "case: {case}");
        }
    }

    // Requirements: interception-report-channel
    #[test]
    fn a_configured_socket_dir_is_the_only_base() {
        let environment = environment_with(&[("XDG_RUNTIME_DIR", "/run/user/1"), ("TMPDIR", "/var/t")]);

        let result = socket_bases(&environment, Some(Path::new("/run/build")));

        assert_eq!(result, vec![PathBuf::from("/run/build")]);
    }

    // Requirements: interception-report-channel
    #[test]
    fn socket_access_follows_the_configuration_then_the_user() {
        use config::SocketAccess as Configured;
        let cases = [
            ("unset, root", None, Some(0), SocketAccess::All),
            ("unset, user", None, Some(1000), SocketAccess::Owner),
            ("unset, no uid", None, None, SocketAccess::Owner),
            ("owner, root", Some(Configured::Owner), Some(0), SocketAccess::Owner),
            ("all, user", Some(Configured::All), Some(1000), SocketAccess::All),
        ];

        for (case, configured, uid, expected) in cases {
            let result = socket_access(configured, uid);

            assert_eq!(result, expected, "case: {case}");
        }
    }

    // Requirements: interception-report-channel
    #[test]
    fn reports_are_read_to_the_end_when_the_consumer_is_gone() {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        drop(receiver);
        let mut pulled = 0;
        let executions = std::iter::repeat_with(|| {
            pulled += 1;
            Ok(intercept::Execution::from_strings("/usr/bin/cc", vec!["cc"], "/tmp", HashMap::new()))
        })
        .take(10);

        impls::forward(executions, &sender);

        assert_eq!(pulled, 10);
    }
}
