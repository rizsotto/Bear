// SPDX-License-Identifier: GPL-3.0-or-later

//! # Execution Modes
//!
//! This module provides the core execution patterns for Bear's operation modes.
//! It defines traits and implementations for the producer-consumer pattern
//! used throughout the application.

mod check;
mod execution;
mod explain;

use crate::args::is_stdio;
use crate::environment;
use crate::{args, config, output};
use intercept_supervisor::context;
use intercept_supervisor::{Collector, SignalSource, SocketAccess, abort, abort_on_termination};
use semantic::{CompilerHints, CompilerRecognizer, HintError, ProgramMatcher};
use std::path::Path;
use std::process::{ExitCode, ExitStatus};
use std::sync::Arc;

/// What the replay modes carry from the reader to the writer.
pub enum Candidate {
    /// A call from an events file or shell text. One that is not a compiler call gives nothing.
    Event(intercept::Execution),
    /// An entry of a compilation database, read as the call it records. One whose compiler
    /// is not recognized is kept as written.
    DbEntry { execution: intercept::Execution, entry: output::clang::Entry },
    /// An entry of a database that cannot be used. Only a reader asked to report them sends it.
    Invalid { input: String, position: usize, reason: String },
}

/// Represents the application execution modes.
///
/// Bear supports four user-facing modes:
/// - **Intercept only**: Capture build commands and write them to a file for later analysis.
/// - **Rewrite** (and `semantic`, its alias): Read previously captured build commands, or a
///   compilation database, and analyze them.
/// - **Combined**: Capture build commands and analyze them in real-time.
/// - **Parse shell text**: Interpret shell command text and produce the compilation database.
///
/// Internally, this enum distinguishes between:
/// - `Intercept`: Modes that execute build commands while capturing events (intercept-only and combined)
/// - `Replay`: Modes that process an existing input without running a build (rewrite and parse sh)
///
/// The distinction between the input sources and output formats is handled by
/// the producer and consumer configuration, not the mode itself.
pub enum Mode {
    /// Run the build and capture its events.
    Intercept(execution::Interceptor, args::BuildCommand),
    /// Process an existing input, with no build.
    Replay(execution::Replayer<Candidate>),
    /// Check databases, with no build. The count of findings is set when the run ends.
    Check(execution::Replayer<Candidate>, Arc<std::sync::atomic::AtomicUsize>),
    /// Print the compilers Bear recognizes, then exit. Consults no config
    /// and reads no input, so it is handled like parse sh, before config load.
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

        // the compiler list runs without configuration: it only lists the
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
        let inline_response_files = config.entry.arguments.from_response_files.unwrap_or(local_lookups);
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
            args::Mode::Rewrite { inputs, mut output } => {
                log::debug!("Mode: replay events or a compilation database and semantic analysis");

                // Before the output side exists: a missing input is the only complaint.
                let readers = inputs
                    .iter()
                    .map(|input| impls::InputReader::create(input, &context.current_directory))
                    .collect::<Result<Vec<_>, _>>()?;
                // The output is already read as an input: merging it again
                // would restore the entries this rewrite drops.
                output.append &=
                    !inputs.iter().any(|input| same_file(&context.current_directory, input, &output.path));
                check_remap_with_append(&config, &output, local_lookups)?;
                let suggest_no_local_lookups = true;
                let consumer = impls::SemanticEventWriter::create(
                    output,
                    &config,
                    hints,
                    tools,
                    suggest_no_local_lookups,
                    "the input held no compiler call that Bear recognizes",
                    inline_response_files,
                )
                .map_err(ConfigurationError::ConsumerCreation)?;
                let source = impls::InputReaders::new(
                    readers.into_iter().map(|reader| reader.counting_in(consumer.statistics())).collect(),
                );

                let replayer = execution::Replayer::new(Box::new(source), Box::new(consumer));

                Ok(Self::Replay(replayer))
            }
            args::Mode::Check { inputs } => {
                log::debug!("Mode: check databases");

                for input in inputs.iter().filter(|input| !is_stdio(input)) {
                    if holds_events(&context.current_directory.join(input)).unwrap_or(false) {
                        return Err(ConfigurationError::Usage(args::ParseError::EventsToCheck(
                            input.display().to_string(),
                        )));
                    }
                }
                let readers = inputs
                    .iter()
                    .map(|input| {
                        impls::InputReader::create(input, &context.current_directory)
                            .map(impls::InputReader::reporting_invalid)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let interpreter = semantic::interpreters::create(
                    hints,
                    inline_response_files,
                    config.entry.arguments.from_environment,
                );
                let check = output::DatabaseCheck::new(&config, tools)
                    .map_err(ConfigurationError::ConsumerCreation)?;
                let fix = check::fix_command(
                    &inputs,
                    config_path.as_deref(),
                    &overrides,
                    local_lookups,
                    args::DEFAULT_OUTPUT_FILE,
                );
                let findings = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let checker = check::Checker::new(
                    Box::new(interpreter),
                    check,
                    impls::labels(&readers),
                    fix,
                    Arc::clone(&findings),
                );
                let source = impls::InputReaders::new(readers);

                Ok(Self::Check(execution::Replayer::new(Box::new(source), Box::new(checker)), findings))
            }
            args::Mode::Explain { input, json } => {
                log::debug!("Mode: explain executions");

                let producer: Box<dyn execution::Producer<Candidate>> = match input {
                    args::ExplainInput::File(path) => {
                        Box::new(impls::InputReader::create(&path, &context.current_directory)?)
                    }
                    args::ExplainInput::Command(command) => {
                        let execution = environment::execution_from_build_command(&command);
                        Box::new(explain::CommandProducer::new(execution))
                    }
                };
                let interpreter = semantic::interpreters::create(
                    hints,
                    inline_response_files,
                    config.entry.arguments.from_environment,
                );
                let judge =
                    output::EntryJudge::new(&config, tools).map_err(ConfigurationError::ConsumerCreation)?;
                let explainer = explain::Explainer::new(Box::new(interpreter), judge, json);

                Ok(Self::Replay(execution::Replayer::new(producer, Box::new(explainer))))
            }
            args::Mode::ParseSh { input, output } => {
                log::debug!("Mode: parse shell text and semantic analysis");

                check_remap_with_append(&config, &output, local_lookups)?;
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
                    "the input held no compiler call that Bear recognizes",
                    inline_response_files,
                )
                .map_err(ConfigurationError::ConsumerCreation)?;

                let replayer = execution::Replayer::new(
                    Box::new(producer.counting_in(consumer.statistics())),
                    Box::new(consumer),
                );

                Ok(Self::Replay(replayer))
            }
            args::Mode::ParseStrace { input, output } => {
                log::debug!("Mode: parse strace log and semantic analysis");

                check_remap_with_append(&config, &output, local_lookups)?;
                let directory = input.directory.unwrap_or_else(|| context.current_directory.clone());
                let producer = impls::StraceLogReader::create(&input.path, directory)?;
                let suggest_no_local_lookups = true;
                let consumer = impls::SemanticEventWriter::create(
                    output,
                    &config,
                    hints,
                    tools,
                    suggest_no_local_lookups,
                    "the input held no compiler call that Bear recognizes",
                    inline_response_files,
                )
                .map_err(ConfigurationError::ConsumerCreation)?;

                let replayer = execution::Replayer::new(
                    Box::new(producer.counting_in(consumer.statistics())),
                    Box::new(consumer),
                );

                Ok(Self::Replay(replayer))
            }
            args::Mode::Combined { input, output } => {
                log::debug!("Mode: intercept build and semantic analysis");

                if is_stdio(&output.path) {
                    return Err(ConfigurationError::InvalidConfiguration(
                        "cannot write the compilation database to stdout while running the build: \
                         it would mix with build output; write to a file, or split into \
                         `bear intercept` then `bear rewrite`"
                            .to_string(),
                    ));
                }

                check_remap_with_append(&config, &output, local_lookups)?;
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
                    "the build ran no compiler that Bear recognizes",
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
            // the compiler list is handled above, before configuration loads.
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
            Self::Check(replayer, findings) => {
                abort_on_termination(signals);
                match replayer.run() {
                    Err(execution::RuntimeError::Consumer(error)) if error.is::<check::NotADatabase>() => {
                        args::usage_error(&args::ParseError::EventsToCheck("standard input".to_string()))
                    }
                    other => other.map(|code| {
                        let found = findings.load(std::sync::atomic::Ordering::Relaxed) > 0;
                        Exit::Own(if found { ExitCode::from(CHECK_FINDINGS_EXIT) } else { code })
                    }),
                }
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

/// The exit code of `check` when it found something a rewrite would change.
const CHECK_FINDINGS_EXIT: u8 = 3;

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
    /// The command line is malformed in a way only the input shows.
    #[error(transparent)]
    Usage(args::ParseError),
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

/// Whether a file holds events: it is not empty and not a database.
fn holds_events(path: &Path) -> std::io::Result<bool> {
    let mut reader = std::io::BufReader::new(std::fs::File::open(path)?);
    let (kind, head) = impls::sniff(&mut reader)?;
    Ok(kind == impls::Kind::Events
        && (!head.is_empty() || !std::io::BufRead::fill_buf(&mut reader)?.is_empty()))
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

/// Whether an input and the output name the same existing file. Standard
/// input never does, and an output that does not exist has nothing to merge.
fn same_file(current_directory: &Path, input: &Path, output: &Path) -> bool {
    if is_stdio(input) {
        return false;
    }
    match (current_directory.join(input).canonicalize(), current_directory.join(output).canonicalize()) {
        (Ok(input), Ok(output)) => input == output,
        _ => false,
    }
}

/// Remap rules and appending do not mix when the run reads this machine's
/// files: the old entries carry paths from the other side, and the checks
/// that read the file system would drop them. Rejected only when there is
/// something to drop, so a first run, or an empty database, passes.
fn check_remap_with_append(
    config: &config::Main,
    output: &args::BuildSemantic,
    local_lookups: bool,
) -> Result<(), ConfigurationError> {
    if config.entry.paths.remap.is_empty()
        || !local_lookups
        || !output.append
        || is_stdio(&output.path)
        || !holds_entries(&output.path)
    {
        return Ok(());
    }
    Err(ConfigurationError::InvalidConfiguration(format!(
        "entry.paths.remap cannot be used while appending to {}: its entries carry paths that \
         are not on this machine, and the checks that read the file system would drop them; \
         replace the file with --overwrite, or capture without remapping and rewrite on the \
         host with --no-local-lookups",
        output.path.display()
    )))
}

/// Whether the file holds a database with at least one entry. A file that is
/// missing, blank or an empty array holds none. A file that cannot be read,
/// or is not an array, may hold some, so it counts.
fn holds_entries(path: &Path) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return path.exists();
    };
    let mut bytes =
        std::io::BufReader::new(file).bytes().map_while(Result::ok).skip_while(u8::is_ascii_whitespace);
    match bytes.next() {
        None => false,
        Some(b'[') => bytes.find(|byte| !byte.is_ascii_whitespace()) != Some(b']'),
        Some(_) => true,
    }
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
    use super::execution;
    use super::execution::DynError;
    use super::{Candidate, ConfigurationError};
    use crate::args::BuildCommand;
    use crate::environment;
    use crate::output::{
        AtomicFile, ExecutionEventDatabase, SerializationFormat, WriterCreationError, WriterError,
    };
    use crate::parse::{sh as parse_sh, strace as parse_strace};
    use crate::{args, config, output};
    use intercept_supervisor::Collector;
    use intercept_supervisor::{Outcome, SuperviseError};
    use semantic::{CompilerHints, ProgramMatcher};
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, VecDeque};
    use std::io::IsTerminal;
    use std::path::Path;
    use std::rc::Rc;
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

    /// Errors raised while reading and replaying an input.
    #[derive(Debug, Error)]
    enum ReplayReadError {
        #[error("cannot read {0}: {1}")]
        Open(std::path::PathBuf, io::Error),
        #[error("every one of {0} event line(s) was rejected; no events to analyze")]
        AllRejected(usize),
        #[error("the compilation database has no valid entry ({0} invalid); no entries to analyze")]
        AllInvalid(usize),
        #[error("the compilation database breaks before its first entry; no entries to analyze")]
        Broken,
        #[error("the fragments in {0} are malformed: {1}")]
        Fragments(String, String),
        #[error("{0} mixes event lines with fragments; a line ending in a comma is a fragment")]
        MixedFragments(String),
    }

    /// What an input holds.
    #[derive(Debug, PartialEq)]
    pub(super) enum Kind {
        Database,
        /// Concatenated `-MJ` fragments: JSON objects, each followed by a comma.
        Fragments,
        Events,
    }

    /// Tells a compilation database, a run of fragments and an events file
    /// apart by content. A database is a JSON array, so its first non-blank
    /// character is `[`. Fragments and events both start with `{`, and
    /// an events file has one object per line, so the first non-blank line
    /// tells: a comma at its end makes it a fragment.
    ///
    /// Only when the first non-blank character is `{` is anything consumed:
    /// the bytes up to the end of that line, which come back as the second
    /// value to be read again first. Otherwise nothing is consumed unless the
    /// buffer is all blanks, so the event line numbers in messages stay
    /// physical.
    pub(super) fn sniff(reader: &mut impl io::BufRead) -> io::Result<(Kind, Vec<u8>)> {
        loop {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                return Ok((Kind::Events, Vec::new()));
            }
            match buffer.iter().position(|byte| !byte.is_ascii_whitespace()) {
                Some(at) if buffer[at] == b'[' => return Ok((Kind::Database, Vec::new())),
                Some(at) if buffer[at] == b'{' => {
                    let mut head = Vec::new();
                    let mut line_start = 0;
                    while reader.read_until(b'\n', &mut head)? > 0 {
                        if head[line_start..].iter().any(|byte| !byte.is_ascii_whitespace()) {
                            break;
                        }
                        line_start = head.len();
                    }
                    let first = head[line_start..].trim_ascii_end();
                    let kind = if first.ends_with(b",") { Kind::Fragments } else { Kind::Events };
                    return Ok((kind, head));
                }
                Some(_) => return Ok((Kind::Events, Vec::new())),
                None => {
                    let blanks = buffer.len();
                    reader.consume(blanks);
                }
            }
        }
    }

    /// Reads concatenated `-MJ` fragments as the JSON array of their objects:
    /// it adds the brackets and drops the commas after the objects.
    ///
    /// A flaw (an object with no comma after it, a cut object, anything that
    /// is not an object) ends the array where it is, and `failure` tells
    /// what it was, so the caller fails the run once the array is read.
    pub(super) struct FragmentsAsArray<R> {
        inner: R,
        failure: Rc<RefCell<Option<Flaw>>>,
        opened: bool,
        finished: bool,
        after: After,
        depth: usize,
        in_string: bool,
        escaped: bool,
        objects: usize,
        last: Vec<u8>,
        out: VecDeque<u8>,
    }

    /// Passes the bytes of an events file through and notes whether a line
    /// ends in a comma: no event line does, so it is a fragment among them.
    struct CommaLines<R> {
        inner: R,
        last: u8,
        found: Rc<Cell<bool>>,
    }

    impl<R: io::Read> CommaLines<R> {
        fn new(inner: R) -> (Self, Rc<Cell<bool>>) {
            let found = Rc::new(Cell::new(false));
            (Self { inner, last: b' ', found: Rc::clone(&found) }, found)
        }
    }

    impl<R: io::Read> io::Read for CommaLines<R> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.inner.read(buffer)?;
            for &byte in &buffer[..count] {
                if byte == b'\n' {
                    if self.last == b',' {
                        self.found.set(true);
                    }
                    self.last = b' ';
                } else if !byte.is_ascii_whitespace() {
                    self.last = byte;
                }
            }
            if count == 0 && self.last == b',' {
                self.found.set(true);
            }
            Ok(count)
        }
    }

    /// What is wrong with a run of fragments.
    pub(super) enum Flaw {
        Malformed(String),
        Mixed,
    }

    /// What the last thing outside an object was.
    #[derive(Clone, Copy, PartialEq)]
    enum After {
        Nothing,
        Object,
        Comma,
    }

    impl<R: io::Read> FragmentsAsArray<R> {
        pub(super) fn new(inner: R) -> (Self, Rc<RefCell<Option<Flaw>>>) {
            let failure = Rc::new(RefCell::new(None));
            let reader = Self {
                inner,
                failure: Rc::clone(&failure),
                opened: false,
                finished: false,
                after: After::Nothing,
                depth: 0,
                in_string: false,
                escaped: false,
                objects: 0,
                last: Vec::new(),
                out: VecDeque::new(),
            };
            (reader, failure)
        }

        fn fail(&mut self, reason: String) {
            *self.failure.borrow_mut() = Some(Flaw::Malformed(reason));
            self.finish();
        }

        /// Whether the last object has the shape of an entry, and not of an event.
        fn last_is_entry(&self) -> bool {
            serde_json::from_slice::<serde_json::Value>(&self.last)
                .is_ok_and(|value| value.get("directory").is_some() || value.get("file").is_some())
        }

        fn finish(&mut self) {
            self.out.push_back(b']');
            self.finished = true;
        }

        fn feed(&mut self, byte: u8) {
            if self.depth > 0 {
                self.out.push_back(byte);
                self.last.push(byte);
                if self.in_string {
                    if self.escaped {
                        self.escaped = false;
                    } else if byte == b'\\' {
                        self.escaped = true;
                    } else if byte == b'"' {
                        self.in_string = false;
                    }
                } else {
                    match byte {
                        b'"' => self.in_string = true,
                        b'{' | b'[' => self.depth += 1,
                        b'}' | b']' => {
                            self.depth -= 1;
                            if self.depth == 0 {
                                self.after = After::Object;
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            match byte {
                _ if byte.is_ascii_whitespace() => self.out.push_back(byte),
                b'{' => {
                    if self.after == After::Object {
                        self.fail(format!("object {} has no comma after it", self.objects));
                        return;
                    }
                    if self.after == After::Comma {
                        self.out.push_back(b',');
                    }
                    self.objects += 1;
                    self.depth = 1;
                    self.out.push_back(byte);
                    self.last.clear();
                    self.last.push(byte);
                }
                b',' if self.after == After::Object => self.after = After::Comma,
                _ => self.fail(format!(
                    "unexpected {:?} after object {}; only objects, each followed by a comma, are fragments",
                    char::from(byte),
                    self.objects
                )),
            }
        }
    }

    impl<R: io::Read> io::Read for FragmentsAsArray<R> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if !self.opened {
                self.opened = true;
                self.out.push_back(b'[');
            }
            while self.out.is_empty() && !self.finished {
                let mut chunk = [0u8; 8192];
                let count = self.inner.read(&mut chunk)?;
                if count == 0 {
                    if self.depth > 0 {
                        self.fail(format!("object {} is cut short", self.objects));
                        self.out.clear();
                        self.finished = true;
                    } else if self.after == After::Object && !self.last_is_entry() {
                        *self.failure.borrow_mut() = Some(Flaw::Mixed);
                        self.finish();
                    } else {
                        self.finish();
                    }
                    break;
                }
                for &byte in &chunk[..count] {
                    if self.finished {
                        break;
                    }
                    self.feed(byte);
                }
            }
            let count = buffer.len().min(self.out.len());
            for (slot, byte) in buffer.iter_mut().zip(self.out.drain(..count)) {
                *slot = byte;
            }
            Ok(count)
        }
    }

    /// The directory a relative `directory` of a database entry is taken
    /// against: the folder of the input file, or the current directory for
    /// standard input.
    pub(super) fn base_directory(input: &Path, current_directory: &Path) -> std::path::PathBuf {
        match input.parent() {
            Some(folder) if !super::is_stdio(input) && !folder.as_os_str().is_empty() => {
                current_directory.join(folder)
            }
            _ => current_directory.to_path_buf(),
        }
    }

    /// The call a database entry records, run in its directory with an empty
    /// environment. `None` when the entry has no word to run.
    pub(super) fn execution_of(entry: &output::clang::Entry, base: &Path) -> Option<intercept::Execution> {
        let arguments = if entry.arguments.is_empty() {
            output::clang::command_line::split(&entry.command).ok()?
        } else {
            entry.arguments.clone()
        };
        let executable = std::path::PathBuf::from(arguments.first()?);
        Some(intercept::Execution {
            executable,
            arguments,
            working_dir: if entry.directory.is_absolute() {
                entry.directory.clone()
            } else {
                crate::path::lexical_normalize(&base.join(&entry.directory))
            },
            environment: HashMap::new(),
        })
    }

    /// What reading an input came to.
    enum Content {
        Some,
        /// The input was empty; the message says what was not found.
        Nothing(&'static str),
    }

    /// Represents the input reader to be the source: an event file or a
    /// compilation database, told apart by content.
    ///
    /// An event file is written by the interceptor mode and contains unprocessed
    /// events that can be later processed by the semantic analysis pipeline. A
    /// database entry is read as the call it records.
    pub(super) struct InputReader {
        path: std::path::PathBuf,
        base: std::path::PathBuf,
        stats: Arc<output::OutputStatistics>,
        report_invalid: bool,
    }

    impl InputReader {
        /// Create a new input reader.
        ///
        /// This reader will read the input from a file, or from standard input
        /// when the path is the `-` sentinel (the default: `rewrite` is a filter
        /// and reads standard input unless a file is named). It fails on an
        /// unreadable input, so it runs before anything is created for the output.
        pub(super) fn create(path: &Path, current_directory: &Path) -> Result<Self, ConfigurationError> {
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

            Ok(Self {
                path: path.to_path_buf(),
                base: base_directory(path, current_directory),
                stats: output::OutputStatistics::new(),
                report_invalid: false,
            })
        }

        /// Counts the invalid entries of a database in `stats`, for the warning
        /// at the end of the run.
        pub(super) fn counting_in(mut self, stats: Arc<output::OutputStatistics>) -> Self {
            self.stats = stats;
            self
        }

        /// Sends the invalid entries of a database down the channel too.
        pub(super) fn reporting_invalid(mut self) -> Self {
            self.report_invalid = true;
            self
        }

        fn label(&self) -> String {
            if super::is_stdio(&self.path) {
                "standard input".to_string()
            } else {
                self.path.display().to_string()
            }
        }

        /// Reads a compilation database. An entry that is invalid, or that has
        /// no word to run, is skipped and counted. The run fails when no entry
        /// is usable, unless the database is an empty array.
        fn produce_entries(
            &self,
            source: impl io::Read,
            destination: &SyncSender<Candidate>,
        ) -> Result<Content, DynError> {
            let mut entries = output::clang::serialization::read_entries(
                std::path::PathBuf::from(self.label()),
                "entries",
                source,
                Arc::clone(&self.stats),
            );
            let mut usable = 0usize;
            let mut unusable = 0usize;

            loop {
                let next = entries.next();
                if self.report_invalid {
                    for (position, reason) in entries.take_rejected() {
                        let invalid = Candidate::Invalid { input: self.label(), position, reason };
                        if destination.send(invalid).is_err() {
                            return Ok(Content::Some);
                        }
                    }
                }
                let Some(entry) = next else { break };
                let Some(execution) = execution_of(&entry, &self.base) else {
                    log::info!(
                        "Dropping invalid entry from {}: no command to run for {}",
                        self.label(),
                        entry.file.display()
                    );
                    self.stats
                        .entries_dropped_invalid_existing
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    unusable += 1;
                    if self.report_invalid {
                        let reason = "no command to run".to_string();
                        let position = entries.position();
                        let invalid = Candidate::Invalid { input: self.label(), position, reason };
                        if destination.send(invalid).is_err() {
                            return Ok(Content::Some);
                        }
                    }
                    continue;
                };
                usable += 1;
                if destination.send(Candidate::DbEntry { execution, entry }).is_err() {
                    log::debug!("Consumer channel closed; stopping execution forwarding");
                    return Ok(Content::Some);
                }
            }

            let invalid = entries.invalid() + unusable;
            if usable == 0 {
                // The run fails with its own error, so the writer must not add
                // an "empty database" one for the same entries.
                self.stats
                    .entries_dropped_invalid_existing
                    .fetch_sub(invalid, std::sync::atomic::Ordering::Relaxed);
                if invalid > 0 {
                    return Err(ReplayReadError::AllInvalid(invalid).into());
                }
                if entries.broke_before_first() {
                    return Err(ReplayReadError::Broken.into());
                }
                return Ok(Content::Nothing("no entries found in the input"));
            }
            Ok(Content::Some)
        }

        /// Reads an event file through `ExecutionEventDatabase::read`, the
        /// single line-numbering, resilient JSON-Lines parser (see
        /// `specs/requirements/input-events-format.md`): a malformed
        /// line does not stop parsing of the remaining lines, and its
        /// `Display` already carries its physical line number.
        ///
        /// Tallies non-blank lines seen (`nonempty`) against accepted ones;
        /// if every non-empty line was rejected, the run fails so the caller
        /// does not exit successfully having analyzed nothing. An entirely
        /// empty stream stays a success (an empty database is a valid
        /// output), but the caller reports it, since it is almost always a
        /// plumbing mistake.
        fn produce_events(
            &self,
            source: impl io::Read,
            destination: &SyncSender<Candidate>,
        ) -> Result<Content, DynError> {
            let mut nonempty = 0usize;
            let mut accepted = 0usize;

            for result in ExecutionEventDatabase::read(source) {
                nonempty += 1;
                match result {
                    Ok(execution) => {
                        accepted += 1;
                        if destination.send(Candidate::Event(execution)).is_err() {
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
                return Ok(Content::Nothing("no events found in the input"));
            }
            if accepted == 0 {
                return Err(ReplayReadError::AllRejected(nonempty).into());
            }

            Ok(Content::Some)
        }

        /// Opens the input (a file, or standard input when the path is `-`),
        /// tells what it holds, and sends what it reads down the channel.
        fn read(&self, destination: &SyncSender<Candidate>) -> Result<Content, DynError> {
            let source: Box<dyn io::Read> = if super::is_stdio(&self.path) {
                Box::new(io::stdin().lock())
            } else {
                Box::new(
                    fs::File::open(&self.path)
                        .map_err(|err| ReplayReadError::Open(self.path.clone(), err))?,
                )
            };
            let mut source = io::BufReader::new(source);

            let (kind, head) =
                sniff(&mut source).map_err(|err| ReplayReadError::Open(self.path.clone(), err))?;
            let source = io::Read::chain(io::Cursor::new(head), source);
            match kind {
                Kind::Database => self.produce_entries(source, destination),
                Kind::Fragments => {
                    let (array, failure) = FragmentsAsArray::new(source);
                    let result = self.produce_entries(array, destination);
                    match failure.take() {
                        Some(Flaw::Malformed(reason)) => {
                            return Err(ReplayReadError::Fragments(self.label(), reason).into());
                        }
                        Some(Flaw::Mixed) => {
                            return Err(ReplayReadError::MixedFragments(self.label()).into());
                        }
                        None => {}
                    }
                    result
                }
                Kind::Events => {
                    let (lines, comma_line) = CommaLines::new(source);
                    let result = self.produce_events(lines, destination);
                    if comma_line.get() {
                        return Err(ReplayReadError::MixedFragments(self.label()).into());
                    }
                    result
                }
            }
        }
    }

    impl execution::Producer<Candidate> for InputReader {
        fn produce(&self, destination: SyncSender<Candidate>) -> Result<(), DynError> {
            if let Content::Nothing(message) = self.read(&destination)? {
                log::warn!("{message}");
            }
            Ok(())
        }
    }

    /// Several inputs read in the order named: the entries of an earlier one
    /// come before those of a later one. When all of them are empty the
    /// consumer reports it, since only it knows what that means for the run.
    pub(super) struct InputReaders {
        readers: Vec<InputReader>,
    }

    pub(super) fn labels(readers: &[InputReader]) -> Vec<String> {
        readers.iter().map(InputReader::label).collect()
    }

    impl InputReaders {
        pub(super) fn new(readers: Vec<InputReader>) -> Self {
            Self { readers }
        }
    }

    impl execution::Producer<Candidate> for InputReaders {
        fn produce(&self, destination: SyncSender<Candidate>) -> Result<(), DynError> {
            let mut empty = Vec::new();
            for reader in &self.readers {
                if let Content::Nothing(message) = reader.read(&destination)? {
                    empty.push((reader, message));
                }
            }
            if empty.len() == self.readers.len() {
                if let Some((reader, message)) = empty.first() {
                    let _ = reader.stats.empty_input.set(message);
                }
            } else {
                for (reader, message) in empty {
                    log::warn!("{}: {message}", reader.label());
                }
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
        stats: Arc<output::OutputStatistics>,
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

            let stats = output::OutputStatistics::new();
            Ok(Self { path: path.to_path_buf(), working_dir, environment, stats })
        }

        /// Notes an empty input in `stats`, for the warning at the end of the run.
        pub(super) fn counting_in(mut self, stats: Arc<output::OutputStatistics>) -> Self {
            self.stats = stats;
            self
        }
    }

    impl execution::Producer<Candidate> for ShellScriptReader {
        /// Streams the input (a file, or standard input when the path is
        /// `-`) through the parser and sends each recognized command down
        /// the channel as its line completes; memory stays bounded by the
        /// longest logical line. Skipped lines are logged as warnings;
        /// when every non-empty line was skipped, the run fails so the
        /// caller does not exit successfully having emitted nothing.
        fn produce(&self, destination: SyncSender<Candidate>) -> Result<(), DynError> {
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
                    Ok(parse_sh::Event::Skipped { line, reason }) => {
                        log::warn!("line {line}: skipped ({reason})");
                        skipped += 1;
                    }
                    Ok(parse_sh::Event::UnclosedGroup { line }) => {
                        log::warn!("a `{{` opened on line {line} is never closed");
                    }
                    Ok(parse_sh::Event::Execution(execution)) => {
                        emitted += 1;
                        // Trim the environment to the build-relevant subset,
                        // matching the shape `bear intercept` emits (see
                        // `intercept::Execution::trim`).
                        if destination.send(Candidate::Event(execution.trim())).is_err() {
                            log::debug!("Consumer channel closed; stopping execution forwarding");
                            break;
                        }
                    }
                }
            }

            if skipped > 0 {
                log::warn!("parse sh: {emitted} command(s) parsed, {skipped} line(s) skipped");
            } else {
                log::info!("parse sh: {emitted} command(s) parsed, {skipped} line(s) skipped");
            }

            if emitted == 0 {
                if skipped > 0 {
                    return Err(ShellScriptReadError::AllSkipped.into());
                }
                let _ = self.stats.empty_input.set("no commands found in the input");
            }

            Ok(())
        }
    }

    /// How to record a build so that `bear parse strace` reads all of it.
    const STRACE_RECIPE: &str = "strace -f -v -s 65535 -y -o build.log \
         -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork COMMAND";

    /// Errors raised while reading an strace log.
    #[derive(Debug, Error)]
    enum StraceLogReadError {
        #[error("cannot read standard input: {0}")]
        ReadStdin(io::Error),
        #[error("cannot read {0}: {1}")]
        ReadFile(std::path::PathBuf, io::Error),
        #[error(
            "no exec record was read: every one was skipped, or the input holds none (see warnings above)"
        )]
        NoExecRead,
    }

    /// Reads an `strace -f` log as an execution source.
    pub(super) struct StraceLogReader {
        path: std::path::PathBuf,
        working_dir: std::path::PathBuf,
        stats: Arc<output::OutputStatistics>,
    }

    impl StraceLogReader {
        pub(super) fn create(
            path: &std::path::Path,
            working_dir: std::path::PathBuf,
        ) -> Result<Self, ConfigurationError> {
            if !super::is_stdio(path) {
                check_input_file(path)?;
            }

            Ok(Self { path: path.to_path_buf(), working_dir, stats: output::OutputStatistics::new() })
        }

        /// Notes an empty input in `stats`, for the warning at the end of the run.
        pub(super) fn counting_in(mut self, stats: Arc<output::OutputStatistics>) -> Self {
            self.stats = stats;
            self
        }
    }

    impl execution::Producer<Candidate> for StraceLogReader {
        /// Streams the log through the parser. Bear's own environment is
        /// never part of an entry: the log holds the environment of the build.
        fn produce(&self, destination: SyncSender<Candidate>) -> Result<(), DynError> {
            let (input, name): (Box<dyn io::BufRead>, String) = if super::is_stdio(&self.path) {
                (Box::new(io::stdin().lock()), "standard input".to_string())
            } else {
                let file = fs::File::open(&self.path)
                    .map_err(|error| StraceLogReadError::ReadFile(self.path.clone(), error))?;
                (Box::new(io::BufReader::new(file)), self.path.display().to_string())
            };

            let context = parse_strace::Context { working_dir: self.working_dir.clone() };

            let mut read = 0usize;
            let mut shortened = 0usize;
            let mut without_environment = false;
            let mut parser = parse_strace::parse(input, &context);
            for event in parser.by_ref() {
                match event {
                    Err(error) => {
                        return Err(if super::is_stdio(&self.path) {
                            StraceLogReadError::ReadStdin(error).into()
                        } else {
                            StraceLogReadError::ReadFile(self.path.clone(), error).into()
                        });
                    }
                    Ok(parse_strace::Event::Skipped { line, reason }) => {
                        log::warn!("{name}: line {line}: skipped ({reason})");
                        if reason == parse_strace::SkipReason::Shortened {
                            shortened += 1;
                        }
                    }
                    Ok(parse_strace::Event::EnvironmentCut { line, name: variable }) => match variable {
                        Some(variable) => log::warn!(
                            "{name}: line {line}: environment variable {variable} was cut short by \
                             strace and is not used"
                        ),
                        None => log::warn!(
                            "{name}: line {line}: strace cut the environment short; some variables are not used"
                        ),
                    },
                    Ok(parse_strace::Event::FailedExec) => read += 1,
                    Ok(parse_strace::Event::NoEnvironment) => without_environment = true,
                    Ok(parse_strace::Event::Execution(execution)) => {
                        read += 1;
                        if destination.send(Candidate::Event(execution.trim())).is_err() {
                            log::debug!("Consumer channel closed; stopping execution forwarding");
                            break;
                        }
                    }
                }
            }

            if shortened > 0 {
                log::warn!(
                    "{shortened} exec(s) skipped because strace shortened them; record the build with: {STRACE_RECIPE}"
                );
            }
            if without_environment {
                log::warn!(
                    "the log holds no environment of the execs, so variables such as CPATH \
                     are not seen; record the build with: {STRACE_RECIPE}"
                );
            }
            if read == 0 && parser.has_content() {
                return Err(StraceLogReadError::NoExecRead.into());
            }
            if !parser.has_content() {
                let _ = self.stats.empty_input.set("no strace output found in the input");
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
            no_entry_reason: &'static str,
            inline_response_files: bool,
        ) -> Result<Self, WriterCreationError> {
            let interpreter = semantic::interpreters::create(
                hints,
                inline_response_files,
                config.entry.arguments.from_environment,
            );
            let writer = output::OutputWriter::new(&output, config, tools)?
                .suggesting_no_local_lookups(suggest_no_local_lookups)
                .explaining_no_entries(no_entry_reason);

            Ok(Self { interpreter: Box::new(interpreter), writer })
        }
    }

    impl SemanticEventWriter {
        /// The statistics the output pipeline collects.
        pub(super) fn statistics(&self) -> Arc<output::OutputStatistics> {
            Arc::clone(self.writer.statistics())
        }

        /// Transform the candidates into what the output writes, and write it
        /// into the target file (with the right format).
        ///
        /// A call or entry that is not a recognized compiler call gives nothing.
        /// A dropped database entry is counted, for the warning at the end.
        fn write_all(self, candidates: impl Iterator<Item = Candidate>) -> Result<AtomicFile, DynError> {
            let stats = self.statistics();

            let products = candidates.filter_map(|candidate| {
                let (execution, entry) = match candidate {
                    Candidate::Event(execution) => (execution, None),
                    Candidate::DbEntry { execution, entry } => (execution, Some(entry)),
                    Candidate::Invalid { .. } => return None,
                };
                match self.interpreter.recognize(execution) {
                    semantic::RecognizeResult::Recognized(recognized) => {
                        stats.compiler_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        stats.semantic_commands_received.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        Some(recognized)
                    }
                    semantic::RecognizeResult::Ignored { .. } => {
                        stats.semantic_commands_received.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        None
                    }
                    semantic::RecognizeResult::NotRecognized(execution) => {
                        if let Some(entry) = entry {
                            log::info!(
                                "Dropping entry for file {}: compiler {} is not recognized",
                                entry.file.display(),
                                execution.executable.display()
                            );
                            stats
                                .entries_dropped_unrecognized
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        None
                    }
                }
            });

            Ok(self.writer.write(products)?)
        }
    }

    impl execution::Consumer for SemanticEventWriter {
        /// Consume the intercepted executions.
        fn consume(
            self: Box<Self>,
            executions: Receiver<intercept::Execution>,
        ) -> Result<AtomicFile, DynError> {
            self.write_all(executions.into_iter().map(Candidate::Event))
        }
    }

    impl execution::Consumer<Candidate> for SemanticEventWriter {
        /// Consume what a replay reads: events and database entries.
        fn consume(self: Box<Self>, candidates: Receiver<Candidate>) -> Result<AtomicFile, DynError> {
            self.write_all(candidates.into_iter())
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

    fn remapping() -> config::Main {
        let rule = config::Remap { from: "/src".into(), to: "/host".into() };
        config::Main {
            entry: config::Entry { paths: config::Paths { remap: vec![rule] }, ..Default::default() },
            ..config::Main::default()
        }
    }

    // Requirements: output-path-format
    #[test]
    fn remap_with_append_is_rejected_only_when_there_is_something_to_drop() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, content: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, content).unwrap();
            path
        };
        let entries = write("entries.json", r#"[{"directory": "/h", "file": "a.c", "arguments": ["gcc"]}]"#);
        let empty_array = write("array.json", " [ \n ] ");
        let blank = write("blank.json", "  \n");
        let missing = dir.path().join("missing.json");
        let plain = config::Main::default();
        // (case, config, path, append, local lookups, rejected)
        let cases = [
            ("entries, appending", remapping(), &entries, true, true, true),
            ("entries, overwriting", remapping(), &entries, false, true, false),
            ("entries, input from another machine", remapping(), &entries, true, false, false),
            ("empty array", remapping(), &empty_array, true, true, false),
            ("blank file", remapping(), &blank, true, true, false),
            ("missing file", remapping(), &missing, true, true, false),
            ("no rules", plain, &entries, true, true, false),
        ];

        for (case, config, path, append, local_lookups, rejected) in cases {
            let output = args::BuildSemantic { path: path.clone(), append };

            let result = check_remap_with_append(&config, &output, local_lookups);

            assert_eq!(result.is_err(), rejected, "case: {case}");
        }
    }

    // Requirements: output-path-format
    #[test]
    fn remap_with_append_diagnostic_names_the_rules_and_the_ways_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.json");
        std::fs::write(&path, r#"[{"directory": "/h", "file": "a.c", "arguments": ["gcc"]}]"#).unwrap();
        let output = args::BuildSemantic { path, append: true };

        let result = check_remap_with_append(&remapping(), &output, true);

        let message = result.unwrap_err().to_string();
        assert!(message.contains("entry.paths.remap"), "{message}");
        assert!(message.contains("--overwrite"), "{message}");
        assert!(message.contains("--no-local-lookups"), "{message}");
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

    mod input {
        use super::*;
        use crate::output::OutputStatistics;
        use std::io::{self, BufRead};
        use std::sync::mpsc::sync_channel;

        fn database(entries: &[serde_json::Value]) -> String {
            serde_json::Value::Array(entries.to_vec()).to_string()
        }

        fn gcc_entry(directory: &str, file: &str) -> serde_json::Value {
            serde_json::json!({ "directory": directory, "file": file, "arguments": ["gcc", "-c", file] })
        }

        fn event_line(directory: &str) -> String {
            serde_json::json!({
                "executable": "gcc",
                "arguments": ["gcc", "-c", "a.c"],
                "working_dir": directory,
                "environment": {}
            })
            .to_string()
        }

        /// Produces what the reader finds in `text`, read as the file `name` in a fresh folder.
        fn produced_from(
            text: &str,
            stats: &Arc<OutputStatistics>,
        ) -> (Result<(), execution::DynError>, Vec<Candidate>) {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("input.json");
            std::fs::write(&path, text).expect("write input");
            let reader =
                impls::InputReader::create(&path, dir.path()).expect("reader").counting_in(Arc::clone(stats));
            let (sender, receiver) = sync_channel(64);

            let result = execution::Producer::produce(&reader, sender);

            (result, receiver.try_iter().collect())
        }

        // Requirements: input-compilation-database
        #[test]
        fn the_content_tells_a_database_from_events() {
            // (case, text, is a database)
            let cases = [
                ("array", "[]", true),
                ("array after blanks", " \n\t [ {", true),
                ("event", "{\"executable\": \"gcc\"}", false),
                ("event after blank lines", "\n\n{\"executable\": \"gcc\"}", false),
                ("empty", "", false),
                ("blanks only", "  \n ", false),
                ("shell text", "gcc -c a.c\n", false),
            ];

            for (case, text, expected) in cases {
                let mut reader = io::BufReader::new(text.as_bytes());

                let (result, _) = impls::sniff(&mut reader).unwrap();

                assert_eq!(result == impls::Kind::Database, expected, "case: {case}");
            }
        }

        // Requirements: input-compilation-database
        #[test]
        fn a_comma_at_the_end_of_the_first_line_tells_fragments_from_events() {
            // (case, text, is fragments)
            let cases = [
                ("fragment", "{\"a\": 1},\n", true),
                ("fragment without newline", "{\"a\": 1},", true),
                ("fragment after blank lines", "\n \n{\"a\": 1},\r\n", true),
                ("fragment with a comma in a string", "{\"a\": \"x,\"},\n", true),
                ("event", "{\"a\": 1}\n", false),
                ("event with a comma inside", "{\"a\": [1, 2]}\n{\"b\": 1},\n", false),
            ];

            for (case, text, expected) in cases {
                let mut reader = io::BufReader::new(text.as_bytes());

                let (kind, head) = impls::sniff(&mut reader).unwrap();

                assert_eq!(kind == impls::Kind::Fragments, expected, "case: {case}");
                let mut rest = Vec::new();
                io::Read::read_to_end(&mut reader, &mut rest).unwrap();
                assert_eq!([head, rest].concat(), text.as_bytes(), "case: {case}");
            }
        }

        // Requirements: input-events-format
        #[test]
        fn sniffing_leaves_leading_blank_lines_so_event_line_numbers_hold() {
            let mut reader = io::BufReader::new("\n\n{\"executable\"".as_bytes());

            let (_, head) = impls::sniff(&mut reader).unwrap();

            assert_eq!(
                [head.as_slice(), reader.fill_buf().unwrap()].concat(),
                "\n\n{\"executable\"".as_bytes()
            );
        }

        // Requirements: input-compilation-database
        #[test]
        fn a_relative_directory_is_taken_against_the_folder_of_the_input() {
            let cwd = Path::new("/work");
            // (case, input, expected base)
            let cases = [
                ("file in a folder", "sub/db.json", PathBuf::from("/work").join("sub")),
                ("file in the current folder", "db.json", PathBuf::from("/work")),
                ("standard input", "-", PathBuf::from("/work")),
            ];

            for (case, input, expected) in cases {
                let result = impls::base_directory(Path::new(input), cwd);

                assert_eq!(result, expected, "case: {case}");
            }
        }

        // Requirements: input-compilation-database
        #[test]
        fn an_entry_is_read_as_a_call_with_an_empty_environment() {
            let entry = |directory: &str, command: Option<&str>| {
                let mut value = gcc_entry(directory, "a.c");
                if let Some(command) = command {
                    value.as_object_mut().unwrap().remove("arguments");
                    value["command"] = command.into();
                }
                serde_json::from_value::<crate::output::clang::Entry>(value).unwrap()
            };
            let base = PathBuf::from("/work").join("sub");
            let absolute = std::env::temp_dir();
            let absolute_text = absolute.to_str().unwrap();

            let from_arguments = impls::execution_of(&entry(absolute_text, None), &base).unwrap();
            let from_command =
                impls::execution_of(&entry("build", Some(r#"gcc -DNAME="a b" -c a.c"#)), &base).unwrap();

            assert_eq!(
                from_arguments,
                intercept::Execution {
                    executable: "gcc".into(),
                    arguments: vec!["gcc".into(), "-c".into(), "a.c".into()],
                    working_dir: absolute,
                    environment: HashMap::new(),
                }
            );
            assert_eq!(from_command.arguments, vec!["gcc", "-DNAME=a b", "-c", "a.c"]);
            assert_eq!(impls::execution_of(&entry(".", None), &base).unwrap().working_dir, base);
            assert_eq!(
                impls::execution_of(&entry("../build/./x", None), &base).unwrap().working_dir,
                PathBuf::from("/work").join("build").join("x")
            );
            assert_eq!(from_command.working_dir, base.join("build"));
            assert!(from_command.environment.is_empty());
        }

        // Requirements: input-compilation-database
        #[cfg(windows)]
        #[test]
        fn a_command_with_windows_quoting_becomes_the_right_arguments() {
            let entry = serde_json::from_value::<crate::output::clang::Entry>(serde_json::json!({
                "directory": "C:\\p",
                "file": "a.c",
                "command": r#"cl /DNAME="a b" /c C:\src\a.c"#
            }))
            .unwrap();

            let result = impls::execution_of(&entry, Path::new("C:\\work")).unwrap();

            assert_eq!(result.arguments, vec!["cl", "/DNAME=a b", "/c", r"C:\src\a.c"]);
        }

        // Requirements: input-compilation-database
        #[test]
        fn an_entry_with_no_words_is_not_a_call() {
            let entry = serde_json::from_value::<crate::output::clang::Entry>(
                serde_json::json!({ "directory": "/p", "file": "a.c", "command": "  " }),
            )
            .unwrap();

            assert!(impls::execution_of(&entry, Path::new("/work")).is_none());
        }

        // Requirements: input-compilation-database
        #[test]
        fn a_database_gives_its_entries_as_database_candidates() {
            let stats = OutputStatistics::new();
            let text = database(&[gcc_entry("/p", "a.c"), gcc_entry("/p", "b.c")]);

            let (result, candidates) = produced_from(&text, &stats);

            result.unwrap();
            assert_eq!(candidates.len(), 2);
            assert!(candidates.iter().all(|candidate| matches!(candidate, Candidate::DbEntry { .. })));
        }

        // Requirements: input-events-format
        #[test]
        fn events_give_event_candidates() {
            let stats = OutputStatistics::new();

            let (result, candidates) = produced_from(&event_line("/p"), &stats);

            result.unwrap();
            assert!(matches!(candidates.as_slice(), [Candidate::Event(_)]));
        }

        // Requirements: input-compilation-database, cli-exit-codes
        #[test]
        fn a_database_with_no_valid_entry_or_a_break_before_the_first_fails() {
            let stats = OutputStatistics::new();
            let invalid = serde_json::json!({ "file": "a.c", "arguments": ["gcc"] });
            let cases = [
                ("only invalid", database(&[invalid.clone(), invalid])),
                ("break before the first", "[ {\"directory\": \"/p\", \"fi".to_string()),
            ];

            for (case, text) in cases {
                let (result, candidates) = produced_from(&text, &stats);

                assert!(result.is_err(), "case: {case}");
                assert!(candidates.is_empty(), "case: {case}");
            }
        }

        fn fragments(entries: &[serde_json::Value]) -> String {
            entries.iter().map(|entry| format!("{entry},\n")).collect()
        }

        // Requirements: input-compilation-database
        #[test]
        fn fragments_give_their_objects_as_database_candidates() {
            let stats = OutputStatistics::new();
            // (case, text, expected entries)
            let cases = [
                ("two fragments", fragments(&[gcc_entry("/p", "a.c"), gcc_entry("/p", "b.c")]), 2),
                (
                    "blanks before and between",
                    format!(
                        "\n{}\n\n{}",
                        fragments(&[gcc_entry("/p", "a.c")]),
                        fragments(&[gcc_entry("/p", "b.c")])
                    ),
                    2,
                ),
                ("one fragment, no newline", format!("{},", gcc_entry("/p", "a.c")), 1),
                (
                    "no comma after the last",
                    format!("{}{}\n", fragments(&[gcc_entry("/p", "a.c")]), gcc_entry("/p", "b.c")),
                    2,
                ),
            ];

            for (case, text, expected) in cases {
                let (result, candidates) = produced_from(&text, &stats);

                result.unwrap_or_else(|error| panic!("case: {case}: {error}"));
                assert_eq!(candidates.len(), expected, "case: {case}");
                assert!(
                    candidates.iter().all(|candidate| matches!(candidate, Candidate::DbEntry { .. })),
                    "case: {case}"
                );
            }
        }

        // Requirements: input-compilation-database
        #[test]
        fn a_long_first_fragment_is_still_told_from_events() {
            let stats = OutputStatistics::new();
            let long = "x".repeat(100_000);
            let entry = serde_json::json!({ "directory": "/p", "file": "a.c", "arguments": ["gcc", "-DX", long, "-c", "a.c"] });

            let (result, candidates) = produced_from(&fragments(&[entry]), &stats);

            result.unwrap();
            assert!(matches!(candidates.as_slice(), [Candidate::DbEntry { .. }]));
        }

        // Requirements: input-compilation-database
        #[test]
        fn an_invalid_fragment_is_dropped_and_counted_like_an_invalid_entry() {
            let stats = OutputStatistics::new();
            let invalid = serde_json::json!({ "file": "a.c", "arguments": ["gcc"] });

            let (result, candidates) = produced_from(&fragments(&[invalid, gcc_entry("/p", "b.c")]), &stats);

            result.unwrap();
            assert_eq!(candidates.len(), 1);
            assert_eq!(stats.entries_dropped_invalid_existing.load(std::sync::atomic::Ordering::Relaxed), 1);
        }

        // Requirements: input-compilation-database
        #[test]
        fn a_run_of_fragments_with_a_flaw_is_an_input_error() {
            let stats = OutputStatistics::new();
            let first = gcc_entry("/p", "a.c");
            let second = gcc_entry("/p", "b.c");
            // (case, text)
            let cases = [
                ("no comma after the first", format!("{first}\n{second},\n")),
                ("an event line before a fragment", format!("{}\n{first},\n", event_line("/p"))),
                ("an event line after a fragment", format!("{first},\n{}\n", event_line("/p"))),
                ("a cut object", format!("{first},\n{{\"directory\": \"/p\", \"fi")),
                ("a stray comma", format!("{first},\n,\n{second},\n")),
            ];

            for (case, text) in cases {
                let (result, _) = produced_from(&text, &stats);

                assert!(result.is_err(), "case: {case}");
            }
        }

        // Requirements: input-compilation-database, cli-exit-codes
        #[test]
        fn an_empty_array_and_a_database_with_a_valid_entry_succeed() {
            let stats = OutputStatistics::new();
            let invalid = serde_json::json!({ "file": "a.c", "arguments": ["gcc"] });
            let cases = [
                ("empty array", "[]".to_string(), 0),
                ("one valid among invalid", database(&[invalid, gcc_entry("/p", "a.c")]), 1),
            ];

            for (case, text, expected) in cases {
                let (result, candidates) = produced_from(&text, &stats);

                assert!(result.is_ok(), "case: {case}");
                assert_eq!(candidates.len(), expected, "case: {case}");
            }
        }

        // Requirements: input-compilation-database, output-json-compilation-database
        #[test]
        fn invalid_input_entries_reach_the_end_of_run_count() {
            let stats = OutputStatistics::new();
            let invalid = serde_json::json!({ "file": "a.c", "arguments": ["gcc"] });
            let text = database(&[invalid, gcc_entry("/p", "a.c")]);

            produced_from(&text, &stats).0.unwrap();

            let counted = stats.entries_dropped_invalid_existing.load(std::sync::atomic::Ordering::Relaxed);
            assert_eq!(counted, 1);
        }
    }

    mod unrecognized {
        use super::*;

        fn entry(file: &str, output: Option<&str>) -> crate::output::clang::Entry {
            let mut value = serde_json::json!({ "directory": "/p", "file": file, "arguments": ["x"] });
            if let Some(output) = output {
                value["output"] = output.into();
            }
            serde_json::from_value(value).unwrap()
        }

        // Requirements: input-compilation-database
        #[test]
        fn a_database_entry_of_an_unrecognized_compiler_is_dropped_and_counted_and_an_event_is_not() {
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join("out.json");
            let config = config::Main {
                filter: config::Filter {
                    missing_sources: config::MissingSources::Keep,
                    ..Default::default()
                },
                ..Default::default()
            };
            let args = args::BuildSemantic { path: output.clone(), append: false };
            let sut = impls::SemanticEventWriter::create(
                args,
                &config,
                CompilerHints::new(),
                ProgramMatcher::new(),
                false,
                "the input held no compiler call that Bear recognizes",
                true,
            )
            .unwrap();
            let statistics = sut.statistics();
            let execution =
                intercept::Execution::from_strings("iccarm", vec!["iccarm", "a.c"], "/p", HashMap::new());
            let (sender, receiver) = std::sync::mpsc::sync_channel(4);
            sender.send(Candidate::Event(execution.clone())).unwrap();
            sender.send(Candidate::DbEntry { execution, entry: entry("a.c", None) }).unwrap();
            drop(sender);

            let result = execution::Consumer::<Candidate>::consume(Box::new(sut), receiver).unwrap();

            result.commit().unwrap();
            let text = std::fs::read_to_string(output).unwrap();
            let written: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
            assert!(written.is_empty(), "{text}");
            assert_eq!(statistics.entries_dropped_unrecognized.load(std::sync::atomic::Ordering::Relaxed), 1);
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
                    mode: args::Mode::Rewrite {
                        inputs: vec![PathBuf::from("-")],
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
