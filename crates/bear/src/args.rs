// SPDX-License-Identifier: GPL-3.0-or-later

//! This module contains the command line interface of the application.
//!
//! The command line parsing is implemented using the `clap` library.
//! The module defines types to represent a structured form of program invocation.
//! The `Arguments` type is used to represent all possible invocations of the program.

use clap::{Arg, ArgAction, ArgMatches, Command, arg, command};
use std::fmt;

/// Common constants used in the module.
const MODE_INTERCEPT_SUBCOMMAND: &str = "intercept";
const MODE_REWRITE_SUBCOMMAND: &str = "rewrite";
const MODE_EXPLAIN_SUBCOMMAND: &str = "explain";
const MODE_CHECK_SUBCOMMAND: &str = "check";
const MODE_PARSE_SUBCOMMAND: &str = "parse";
const FORMAT_SH: &str = "sh";
const FORMAT_STRACE: &str = "strace";
const MODE_CONFIG_SUBCOMMAND: &str = "config";
const CONFIG_INIT_SUBCOMMAND: &str = "init";
const CONFIG_SHOW_SUBCOMMAND: &str = "show";
pub(crate) const DEFAULT_OUTPUT_FILE: &str = "compile_commands.json";
/// Default for `parse sh`'s and `rewrite`'s `--input`: the `-`
/// sentinel, meaning standard input, so these non-executing modes read a pipe with no
/// flags. Their output defaults to the compilation database name instead
/// (`-` names standard output explicitly). `intercept` has no event-file
/// default at all: it cannot fall back to standard output (the build owns
/// that stream), so its destination must be named explicitly (see
/// `specs/rationale/event-file-defaults.md`).
const DEFAULT_STDIO: &str = "-";

/// Returns true when `path` is the [`DEFAULT_STDIO`] sentinel meaning
/// standard input or standard output, depending on context.
pub(crate) fn is_stdio(path: &std::path::Path) -> bool {
    path.as_os_str() == DEFAULT_STDIO
}

/// Represents the command line arguments of the application.
#[derive(Debug, PartialEq)]
pub struct Arguments {
    /// The path of the configuration file.
    pub config: Option<String>,
    /// The one-off overrides of configuration keys, as (key, value) in command-line order.
    pub overrides: Vec<(String, String)>,
    /// Whether Bear may look at this machine to shape the output. False when
    /// the input comes from another machine (`--no-local-lookups`).
    pub local_lookups: bool,
    /// The mode of the application.
    pub mode: Mode,
}

/// Represents the mode of the application.
#[derive(Debug, PartialEq)]
pub enum Mode {
    Intercept {
        input: BuildCommand,
        output: BuildEvents,
    },
    /// `rewrite`: the inputs are events or databases.
    Rewrite {
        inputs: Vec<std::path::PathBuf>,
        output: BuildSemantic,
    },
    /// `check`: would a rewrite change these databases?
    Check {
        inputs: Vec<std::path::PathBuf>,
    },
    /// `explain`: how Bear reads each execution of the input.
    Explain {
        input: ExplainInput,
        json: bool,
    },
    Combined {
        input: BuildCommand,
        output: BuildSemantic,
    },
    ParseSh {
        input: ShScript,
        output: BuildSemantic,
    },
    ParseStrace {
        input: ShScript,
        output: BuildSemantic,
    },
    PrintCompilers,
    ConfigInit,
    ConfigShow,
}

/// What `explain` reads.
#[derive(Debug, PartialEq)]
pub enum ExplainInput {
    /// An events file or a compilation database (`-` reads standard input).
    File(std::path::PathBuf),
    /// One command, run in Bear's own directory and environment.
    Command(BuildCommand),
}

/// Represents the execution of a command.
#[derive(Debug, PartialEq)]
pub struct BuildCommand {
    /// The command arguments to execute. (This is a non-empty vector of strings.)
    pub arguments: Vec<String>,
}

/// Represents the semantic output configuration.
#[derive(Debug, PartialEq)]
pub struct BuildSemantic {
    /// The output file path.
    pub path: std::path::PathBuf,
    /// Whether to append to an existing file.
    pub append: bool,
}

/// Represents the build events configuration.
#[derive(Debug, PartialEq)]
pub struct BuildEvents {
    /// The path to the events file.
    pub path: std::path::PathBuf,
}

/// Represents the log input for `parse sh` and `parse strace`.
#[derive(Debug, PartialEq)]
pub struct ShScript {
    /// The path of the shell text to parse (`-` reads from standard input).
    pub path: std::path::PathBuf,
    /// The initial working directory for the parsed commands. When unset, the
    /// process's current directory is used.
    pub directory: Option<std::path::PathBuf>,
}

impl fmt::Display for Arguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Arguments:")?;
        match &self.config {
            Some(config) => writeln!(f, "Configuration File: {}", config)?,
            None => writeln!(f, "Configuration File: <default>")?,
        }
        write!(f, "Mode: {}", self.mode)
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mode::Intercept { input, output } => {
                writeln!(f, "Intercept")?;
                writeln!(f, "  Input: {}", input)?;
                write!(f, "  Output: {}", output)
            }
            Mode::Rewrite { inputs, output } => {
                writeln!(f, "Rewrite")?;
                for input in inputs {
                    writeln!(f, "  Input: {}", input.display())?;
                }
                write!(f, "  Output: {}", output)
            }
            Mode::Check { inputs } => {
                writeln!(f, "Check")?;
                for input in inputs {
                    writeln!(f, "  input: {}", input.display())?;
                }
                Ok(())
            }
            Mode::Explain { input, json } => match input {
                ExplainInput::File(path) => write!(f, "Explain {} (json: {})", path.display(), json),
                ExplainInput::Command(command) => write!(f, "Explain {} (json: {})", command, json),
            },
            Mode::Combined { input, output } => {
                writeln!(f, "Combined (Intercept + Semantic Analysis)")?;
                writeln!(f, "  Input: {}", input)?;
                write!(f, "  Output: {}", output)
            }
            Mode::ParseSh { input, output } => {
                writeln!(f, "Parse Shell Text")?;
                writeln!(f, "  Input: {}", input)?;
                write!(f, "  Output: {}", output)
            }
            Mode::ParseStrace { input, output } => {
                writeln!(f, "Parse strace Log")?;
                writeln!(f, "  Input: {}", input)?;
                write!(f, "  Output: {}", output)
            }
            Mode::PrintCompilers => write!(f, "Print Compilers"),
            Mode::ConfigInit => write!(f, "Config Init"),
            Mode::ConfigShow => write!(f, "Config Show"),
        }
    }
}

impl fmt::Display for BuildCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Build Command: {}", self.arguments.join(" "))
    }
}

impl fmt::Display for BuildSemantic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Semantic Output: {} (append: {})", self.path.display(), self.append)
    }
}

impl fmt::Display for BuildEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Events Output: {}", self.path.display())
    }
}

impl fmt::Display for ShScript {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.directory {
            Some(dir) => write!(f, "Shell Script: {} (directory: {})", self.path.display(), dir.display()),
            None => write!(f, "Shell Script: {} (directory: <current>)", self.path.display()),
        }
    }
}

impl TryFrom<ArgMatches> for Arguments {
    type Error = ParseError;

    fn try_from(matches: ArgMatches) -> Result<Self, Self::Error> {
        let config = config_of(&matches)?;
        let overrides = overrides_of(&matches);
        let local_lookups = local_lookups_enabled(&matches);
        let mode = Mode::try_from(matches)?;

        // These modes consult no config, so accepting `--config` or `--set`
        // would silently ignore it. Reject them instead.
        if config.is_some() || !overrides.is_empty() {
            match mode {
                Mode::PrintCompilers => {
                    return Err(ParseError::ConfigNotApplicable { mode: "the compiler list" });
                }
                Mode::ConfigInit => return Err(ParseError::ConfigNotApplicable { mode: "config init" }),
                _ => {}
            }
        }

        Ok(Arguments { config, overrides, local_lookups, mode })
    }
}

/// The matches of the command and of each subcommand below it, outermost first.
fn levels(matches: &ArgMatches) -> Vec<&ArgMatches> {
    let mut found = vec![matches];
    let mut current = matches;
    while let Some((_, sub)) = current.subcommand() {
        found.push(sub);
        current = sub;
    }
    found
}

/// The configuration file named before the run mode or after it, not both.
/// The flag is declared on each command, not global, for the same reason as
/// `--set`.
fn config_of(matches: &ArgMatches) -> Result<Option<String>, ParseError> {
    let mut named =
        levels(matches).into_iter().filter_map(|level| level.try_get_one::<String>("config").ok().flatten());
    let first = named.next();
    match named.next() {
        Some(_) => Err(ParseError::ConfigGivenTwice),
        None => Ok(first.cloned()),
    }
}

/// The overrides in command-line order: those given before the run mode,
/// then those given after it. The flag is declared on each command, not
/// global: clap keeps only the deepest level of a global flag, which would
/// lose the ones given first.
fn overrides_of(matches: &ArgMatches) -> Vec<(String, String)> {
    levels(matches)
        .into_iter()
        .filter_map(|level| level.try_get_many::<(String, String)>("set").ok().flatten())
        .flatten()
        .cloned()
        .collect()
}

/// The flag exists on the `rewrite`, `check`, `explain` and `parse sh` subcommands only.
fn local_lookups_enabled(matches: &ArgMatches) -> bool {
    levels(matches)
        .last()
        .is_none_or(|sub| !matches!(sub.try_get_one::<bool>("no-local-lookups"), Ok(Some(true))))
}

impl TryFrom<ArgMatches> for Mode {
    type Error = ParseError;

    fn try_from(matches: ArgMatches) -> Result<Self, Self::Error> {
        match matches.subcommand() {
            Some((MODE_INTERCEPT_SUBCOMMAND, intercept_matches)) => {
                let input = BuildCommand::try_from(intercept_matches)?;
                let path = intercept_matches
                    .get_one::<String>("output")
                    .map(std::path::PathBuf::from)
                    .expect("output is required");

                Ok(Mode::Intercept { input, output: BuildEvents { path } })
            }
            Some((MODE_REWRITE_SUBCOMMAND, rewrite_matches)) => {
                let inputs: Vec<std::path::PathBuf> = rewrite_matches
                    .get_many::<String>("input")
                    .expect("input is defaulted")
                    .map(std::path::PathBuf::from)
                    .collect();
                // Standard input can be read once.
                if inputs.iter().filter(|path| is_stdio(path)).count() > 1 {
                    return Err(ParseError::StdinGivenTwice);
                }

                let output = BuildSemantic::try_from(rewrite_matches)?;
                Ok(Mode::Rewrite { inputs, output })
            }
            Some((MODE_CHECK_SUBCOMMAND, check_matches)) => {
                let inputs = check_matches
                    .get_many::<String>("input")
                    .expect("input is defaulted")
                    .map(std::path::PathBuf::from)
                    .collect();
                Ok(Mode::Check { inputs })
            }
            Some((MODE_EXPLAIN_SUBCOMMAND, explain_matches)) => {
                if explain_matches.get_flag("compilers") {
                    return Ok(Mode::PrintCompilers);
                }
                let json = explain_matches.get_flag("json");
                let input = match explain_matches.get_many::<String>("BUILD_COMMAND") {
                    Some(words) => {
                        ExplainInput::Command(BuildCommand { arguments: words.cloned().collect() })
                    }
                    None => ExplainInput::File(
                        explain_matches
                            .get_one::<String>("input")
                            .map(std::path::PathBuf::from)
                            .expect("input is defaulted"),
                    ),
                };
                Ok(Mode::Explain { input, json })
            }
            Some((MODE_PARSE_SUBCOMMAND, parse_matches)) => match parse_matches.subcommand() {
                Some((FORMAT_SH, sh_matches)) => parse_sh_mode(sh_matches),
                Some((FORMAT_STRACE, strace_matches)) => parse_strace_mode(strace_matches),
                _ => Err(ParseError::UnrecognizedSubcommand),
            },
            Some((MODE_CONFIG_SUBCOMMAND, config_matches)) => match config_matches.subcommand() {
                Some((CONFIG_INIT_SUBCOMMAND, _)) => Ok(Mode::ConfigInit),
                Some((CONFIG_SHOW_SUBCOMMAND, _)) => Ok(Mode::ConfigShow),
                _ => Err(ParseError::UnrecognizedSubcommand),
            },
            None => {
                let input = BuildCommand::try_from(&matches)?;
                let output = BuildSemantic::try_from(&matches)?;
                Ok(Mode::Combined { input, output })
            }
            _ => Err(ParseError::UnrecognizedSubcommand),
        }
    }
}

fn parse_sh_mode(matches: &ArgMatches) -> Result<Mode, ParseError> {
    let input = matches.get_one::<String>("input").map(std::path::PathBuf::from).expect("input is defaulted");
    let directory = matches.get_one::<String>("directory").map(std::path::PathBuf::from);
    let output = BuildSemantic::try_from(matches)?;

    Ok(Mode::ParseSh { input: ShScript { path: input, directory }, output })
}

fn parse_strace_mode(matches: &ArgMatches) -> Result<Mode, ParseError> {
    let input = matches.get_one::<String>("input").map(std::path::PathBuf::from).expect("input is defaulted");
    let directory = matches.get_one::<String>("directory").map(std::path::PathBuf::from);
    let output = BuildSemantic::try_from(matches)?;

    Ok(Mode::ParseStrace { input: ShScript { path: input, directory }, output })
}

impl TryFrom<&ArgMatches> for BuildCommand {
    type Error = ParseError;

    fn try_from(matches: &ArgMatches) -> Result<Self, Self::Error> {
        let arguments: Vec<_> =
            matches.get_many("BUILD_COMMAND").ok_or(ParseError::MissingBuildCommand)?.cloned().collect();

        // The arguments must not be empty, and that is enforced by the CLI definition.
        Ok(BuildCommand { arguments })
    }
}

impl TryFrom<&ArgMatches> for BuildSemantic {
    type Error = ParseError;

    fn try_from(matches: &ArgMatches) -> Result<Self, Self::Error> {
        let path =
            matches.get_one::<String>("output").map(std::path::PathBuf::from).expect("output is defaulted");
        // Standard output cannot be merged into, so the default never picks it;
        // an explicit `--append` still reaches the writer and is rejected there.
        let append = *matches.get_one::<bool>("append").unwrap_or(&false)
            || (!*matches.get_one::<bool>("overwrite").unwrap_or(&false) && !is_stdio(&path));
        Ok(BuildSemantic { path, append })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("Unrecognized subcommand")]
    UnrecognizedSubcommand,
    #[error("Missing build command")]
    MissingBuildCommand,
    #[error("The --config and --set options do not apply to {mode}: it consults no config")]
    ConfigNotApplicable { mode: &'static str },
    #[error("The --config option is given both before and after the run mode: name the file once")]
    ConfigGivenTwice,
    #[error("{0} holds events: check reads compilation databases")]
    EventsToCheck(String),
    #[error("Standard input (-) is named as an input twice: it can be read once")]
    StdinGivenTwice,
}

/// Ends the process like any other malformed command line: the message on
/// standard error and the usage exit code.
pub fn usage_error(error: &ParseError) -> ! {
    cli().error(clap::error::ErrorKind::ArgumentConflict, error).exit()
}

/// Ends the process on a clap error. A run mode that 5.0 removed gets one
/// line that names its replacement; any other error is clap's own message.
/// Both end with the usage exit code.
pub fn parse_failure(error: clap::Error, arguments: &[std::ffi::OsString]) -> ! {
    match removed_run_mode_message(&error, arguments) {
        // FIXME: remove after 2027 (bear-icn); see specs/rationale/removed-run-mode-names.md
        Some(message) => {
            log::error!("{message}");
            std::process::exit(USAGE_EXIT_CODE)
        }
        None => error.exit(),
    }
}

const USAGE_EXIT_CODE: i32 = 2;

// FIXME: remove after 2027 (bear-icn); see specs/rationale/removed-run-mode-names.md
/// True when `word` is the first word that is not an option or an option
/// value, so no known subcommand comes before it.
fn is_verb_position(word: &str, arguments: &[std::ffi::OsString]) -> bool {
    let mut words = arguments.iter().skip(1).filter_map(|argument| argument.to_str());
    while let Some(argument) = words.next() {
        match argument {
            "-c" | "--config" | "--set" | "-o" | "--output" => {
                words.next();
            }
            _ if argument.starts_with('-') => {}
            _ => return argument == word,
        }
    }
    false
}

// FIXME: remove after 2027 (bear-icn); see specs/rationale/removed-run-mode-names.md
fn removed_run_mode_message(error: &clap::Error, arguments: &[std::ffi::OsString]) -> Option<String> {
    use clap::error::{ContextKind, ContextValue, ErrorKind};

    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let Some(ContextValue::String(rejected)) = error.get(ContextKind::InvalidArg) else {
        return None;
    };
    if !is_verb_position(rejected, arguments) {
        return None;
    }
    let replacement = match rejected.as_str() {
        "semantic" if arguments.iter().any(|argument| argument == "--print-compilers") => {
            "bear explain --compilers"
        }
        "semantic" => "bear rewrite",
        "parse-sh" => "bear parse sh",
        _ => return None,
    };
    Some(format!("'{rejected}' was removed in 5.0; use '{replacement}'"))
}

/// The arguments `rewrite` takes.
fn rewrite_args() -> Vec<Arg> {
    vec![
        arg!(-i --input <FILE> "Path of a compilation database or event file to read; repeat to merge several")
            .action(ArgAction::Append)
            .default_value(DEFAULT_STDIO)
            .hide_default_value(false),
        arg!(-o --output <FILE> "Path of the result file")
            .default_value(DEFAULT_OUTPUT_FILE)
            .hide_default_value(false),
        arg!(-a --append "Merge into the existing output file (the default)").action(ArgAction::SetTrue),
        arg!(--overwrite "Replace the existing output file instead of merging into it")
            .action(ArgAction::SetTrue)
            .conflicts_with("append"),
        arg!(--"no-local-lookups" "Input comes from another machine: do not look up files, programs, or environment on this machine")
            .action(ArgAction::SetTrue),
        config_arg(),
        override_arg(),
    ]
}

const PARSE_SH_HELP: &str = "Parses the text a build system prints in dry-run mode and writes the \
     compilation database, without running a build, e.g.:\n\n  \
     make -n | bear parse sh";

const PARSE_STRACE_HELP: &str = "Reads the log of `strace -f` and writes the compilation database, \
     without running a build. Record the build with:\n\n  \
     strace -f -v -s 65535 -y -o build.log -e trace=execve,execveat,chdir,fchdir,clone,clone3,fork,vfork \
     COMMAND\n\n  \
     bear parse strace -i build.log";

fn parse_log_args(input_help: &'static str) -> Vec<Arg> {
    vec![
        arg!(-i --input <FILE>)
            .help(input_help)
            .default_value(DEFAULT_STDIO)
            .hide_default_value(false),
        arg!(-o --output <FILE> "Path of the result file")
            .default_value(DEFAULT_OUTPUT_FILE)
            .hide_default_value(false),
        arg!(-a --append "Merge into the existing output file (the default)").action(ArgAction::SetTrue),
        arg!(--overwrite "Replace the existing output file instead of merging into it")
            .action(ArgAction::SetTrue)
            .conflicts_with("append"),
        arg!(-C --directory <DIR> "Initial working directory for the parsed commands"),
        arg!(--"no-local-lookups" "Input comes from another machine: do not look up files, programs, or environment on this machine")
            .action(ArgAction::SetTrue),
        config_arg(),
        override_arg(),
    ]
}

fn config_arg() -> Arg {
    arg!(-c --config <FILE> "Path of the config file")
}

fn override_arg() -> Arg {
    arg!(--set <"KEY=VALUE"> "Override a configuration key")
        .action(ArgAction::Append)
        .value_parser(parse_override)
}

/// Splits `KEY=VALUE` at the first `=`. The value may be empty and may hold more `=`.
fn parse_override(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((key, value)) if !key.is_empty() => Ok((key.to_string(), value.to_string())),
        Some(_) => Err(format!("'{text}' has an empty key; write KEY=VALUE")),
        None => Err(format!("'{text}' has no '='; write KEY=VALUE")),
    }
}

/// Represents the command line interface of the application.
///
/// This describes how the user can interact with the application.
/// The different modes of the application are represented as subcommands.
/// The application can be run in intercept mode, rewrite mode, parse mode, or the default mode where both intercept and rewrite are executed.
pub fn cli() -> Command {
    // The binary is `bear-driver` but users invoke it as `bear` via the
    // installed entry script, so we hardcode the user-facing name instead of
    // letting `command!()` pick up CARGO_BIN_NAME. `bin_name` has to be
    // set as well: `name` labels the command, while usage and error
    // messages are rendered from `bin_name`, which clap otherwise takes
    // from argv[0] and would print as `bear-driver`.
    command!()
        .name("bear")
        .bin_name("bear")
        .subcommand_required(false)
        .subcommand_negates_reqs(true)
        .subcommand_precedence_over_arg(true)
        .arg_required_else_help(true)
        .args(&[config_arg(), override_arg()])
        .after_help("Documentation: https://rizsotto.github.io/Bear/")
        .subcommand(
            Command::new(MODE_INTERCEPT_SUBCOMMAND)
                .about("intercepts command execution")
                .args(&[
                    arg!(<BUILD_COMMAND> "Build command")
                        .action(ArgAction::Append)
                        .value_terminator("--")
                        .num_args(1..)
                        .last(true)
                        .required(true),
                    arg!(-o --output <FILE> "Path of the event file to write").required(true),
                    config_arg(),
                    override_arg(),
                ])
                .arg_required_else_help(true),
        )
        .subcommand(
            Command::new(MODE_REWRITE_SUBCOMMAND)
                .about("run Bear's pipeline on events or a compilation database")
                .args(rewrite_args())
                .arg_required_else_help(false)
                .after_help(
                    "Reads a compilation database, or the event stream that `bear intercept` \
                     writes, and produces the compilation database. The input kind is told \
                     from its content, not its name, e.g.:\n\n  \
                     bear rewrite -i build/compile_commands.json",
                ),
        )
        .subcommand(
            Command::new(MODE_CHECK_SUBCOMMAND)
                .about("report what a rewrite would change in a compilation database")
                .args(&[
                    arg!(-i --input <FILE> "Path of a compilation database to check; repeat to check several")
                        .action(ArgAction::Append)
                        .default_value(DEFAULT_OUTPUT_FILE)
                        .hide_default_value(false),
                    arg!(--"no-local-lookups" "Input comes from another machine: do not look up files, programs, or environment on this machine")
                        .action(ArgAction::SetTrue),
                    config_arg(),
                    override_arg(),
                ])
                .arg_required_else_help(false)
                .after_help(
                    "Writes nothing. Prints a warning for each entry that `bear rewrite` would \
                     drop or change, then the command that fixes them, and exits 3 when there \
                     is any, e.g.:\n\n  \
                     bear check -i compile_commands.json",
                ),
        )
        .subcommand(
            Command::new(MODE_EXPLAIN_SUBCOMMAND)
                .about("show how Bear reads each execution of an input, and what happens to it")
                .args(&[
                    arg!(--compilers "Print the compilers Bear recognizes and exit")
                        .action(ArgAction::SetTrue)
                        .conflicts_with_all(["input", "json", "no-local-lookups", "BUILD_COMMAND"]),
                    arg!(-i --input <FILE> "Path of an event file or compilation database to read")
                        .default_value(DEFAULT_STDIO)
                        .hide_default_value(false)
                        .conflicts_with("BUILD_COMMAND"),
                    arg!(--json "Print JSON (the shape is not stable yet)").action(ArgAction::SetTrue),
                    arg!(--"no-local-lookups" "Input comes from another machine: do not look up files, programs, or environment on this machine")
                        .action(ArgAction::SetTrue),
                    arg!([BUILD_COMMAND] "Command to explain, run in the current directory and environment")
                        .action(ArgAction::Append)
                        .value_terminator("--")
                        .num_args(1..)
                        .last(true),
                    config_arg(),
                    override_arg(),
                ])
                .arg_required_else_help(false)
                .after_help(
                    "Reads the event stream that `bear intercept` writes, or a compilation \
                     database, and explains each execution: the compiler, its arguments, \
                     and the entries it gives or the rule that drops them, e.g.:\n\n  \
                     bear explain -i events.json\n  \
                     bear explain -- gcc -c a.c",
                ),
        )
        .subcommand(
            Command::new(MODE_CONFIG_SUBCOMMAND)
                .about("Print a starter bear.yml, or the effective configuration")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(Command::new(CONFIG_INIT_SUBCOMMAND).about("Print a starter bear.yml"))
                .subcommand(
                    Command::new(CONFIG_SHOW_SUBCOMMAND)
                        .about("Print the effective configuration")
                        .args(&[config_arg(), override_arg()]),
                ),
        )
        .subcommand(
            Command::new(MODE_PARSE_SUBCOMMAND)
                .about("build a database from a log of the commands a build ran")
                .override_usage("bear parse <FORMAT> [OPTIONS]")
                .subcommand_value_name("FORMAT")
                .subcommand_help_heading("Formats")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(
                    Command::new(FORMAT_SH)
                        .about("shell text: make -n, a build log")
                        .args(parse_log_args("Path of the shell text to parse"))
                        .arg_required_else_help(false)
                        .after_help(PARSE_SH_HELP),
                )
                .subcommand(
                    Command::new(FORMAT_STRACE)
                        .about("strace -f output (Linux)")
                        .args(parse_log_args("Path of the strace log to parse"))
                        .arg_required_else_help(false)
                        .after_help(PARSE_STRACE_HELP),
                ),
        )
        .args(&[
            arg!(<BUILD_COMMAND> "Build command")
                .action(ArgAction::Append)
                .value_terminator("--")
                .num_args(1..)
                .last(true)
                .required(true),
            arg!(-o --output <FILE> "Path of the result file")
                .default_value(DEFAULT_OUTPUT_FILE)
                .hide_default_value(false),
            arg!(-a --append "Merge into the existing output file (the default)").action(ArgAction::SetTrue),
            arg!(--overwrite "Replace the existing output file instead of merging into it")
                .action(ArgAction::SetTrue)
                .conflicts_with("append"),
        ])
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_only_the_top_level_help_ends_with_the_documentation_site() {
        let cases = [
            (vec!["bear", "--help"], true),
            (vec!["bear", "-h"], true),
            (vec!["bear", "rewrite", "--help"], false),
            (vec!["bear", "parse", "sh", "--help"], false),
            (vec!["bear", "config", "show", "--help"], false),
        ];

        for (line, expected) in cases {
            let error = cli().try_get_matches_from(line.clone()).expect_err("help ends the parsing");

            let result =
                error.to_string().trim_end().ends_with("Documentation: https://rizsotto.github.io/Bear/");

            assert_eq!(result, expected, "line: {line:?}");
        }
    }

    #[test]
    fn test_intercept_call() {
        let execution =
            vec!["bear", "-c", "~/bear.yaml", "intercept", "-o", "custom.json", "--", "make", "all"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: Some("~/bear.yaml".into()),
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Intercept {
                    input: BuildCommand {
                        arguments: vec!["make", "all"].into_iter().map(String::from).collect()
                    },
                    output: BuildEvents { path: "custom.json".into() },
                },
            }
        );
    }

    // Requirements: input-events-format
    //
    // Interception has no default event-file name: it cannot fall back to
    // standard output (the build owns that stream), so the destination
    // must be named and omitting it is a usage error.
    #[test]
    fn test_intercept_requires_output() {
        let execution = vec!["bear", "intercept", "--", "make", "all"];

        let result = cli().try_get_matches_from(execution);

        let error = result.expect_err("intercept without --output must be a usage error");
        assert_eq!(error.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn test_rewrite_call_with_config_and_append() {
        let execution =
            vec!["bear", "-c", "~/bear.yaml", "rewrite", "-i", "custom.json", "-o", "result.json", "-a"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: Some("~/bear.yaml".into()),
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Rewrite {
                    inputs: vec!["custom.json".into()],
                    output: BuildSemantic { path: "result.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: input-events-format
    //
    // `bear rewrite` is a filter: with no input named it reads the event
    // stream from standard input, so a producer pipes into it flag-free.
    #[test]
    fn test_rewrite_defaults_with_no_input() {
        let execution = vec!["bear", "rewrite"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: None,
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Rewrite {
                    inputs: vec!["-".into()],
                    output: BuildSemantic { path: "compile_commands.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: input-events-format
    #[test]
    fn test_rewrite_input_stdin() {
        let execution = vec!["bear", "rewrite", "-i", "-"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: None,
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Rewrite {
                    inputs: vec!["-".into()],
                    output: BuildSemantic { path: "compile_commands.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: input-events-format
    //
    // `-` parses successfully here: the CLI layer treats it as an ordinary
    // path value. The rejection (a mode that runs the build must not accept
    // `-` for output) happens at `Mode::configure` time, not at parse time,
    // and is covered by the integration tests for that requirement.
    #[test]
    fn test_intercept_output_dash_parses() {
        let execution = vec!["bear", "intercept", "-o", "-", "--", "make", "all"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: None,
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Intercept {
                    input: BuildCommand {
                        arguments: vec!["make", "all"].into_iter().map(String::from).collect()
                    },
                    output: BuildEvents { path: "-".into() },
                },
            }
        );
    }

    // Requirements: input-shell-text
    //
    // `parse sh` reads shell text from standard input and writes the
    // compilation database under its ecosystem-contracted name, so the
    // headline usage is flag-free: `make -n | bear parse sh`.
    #[test]
    fn test_parse_sh_defaults() {
        let execution = vec!["bear", "parse", "sh"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: None,
                local_lookups: true,
                overrides: vec![],
                mode: Mode::ParseSh {
                    input: ShScript { path: "-".into(), directory: None },
                    output: BuildSemantic { path: "compile_commands.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn test_parse_sh_call() {
        let execution = vec!["bear", "parse", "sh", "-i", "in.sh", "-o", "db.json", "-a", "-C", "/build"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: None,
                local_lookups: true,
                overrides: vec![],
                mode: Mode::ParseSh {
                    input: ShScript { path: "in.sh".into(), directory: Some("/build".into()) },
                    output: BuildSemantic { path: "db.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: input-strace-log, input-log-parsing
    #[test]
    fn test_parse_strace_defaults_and_call() {
        let cases = [
            (
                vec!["bear", "parse", "strace"],
                ShScript { path: "-".into(), directory: None },
                BuildSemantic { path: "compile_commands.json".into(), append: true },
            ),
            (
                vec![
                    "bear",
                    "parse",
                    "strace",
                    "-i",
                    "build.log",
                    "-o",
                    "db.json",
                    "--overwrite",
                    "-C",
                    "/build",
                ],
                ShScript { path: "build.log".into(), directory: Some("/build".into()) },
                BuildSemantic { path: "db.json".into(), append: false },
            ),
        ];

        for (execution, input, output) in cases {
            let matches = cli().get_matches_from(execution.clone());
            let result = Arguments::try_from(matches).unwrap();

            assert_eq!(result.mode, Mode::ParseStrace { input, output }, "line: {execution:?}");
        }
    }

    // Requirements: input-log-parsing
    #[test]
    fn test_parse_needs_a_known_format() {
        for execution in [vec!["bear", "parse"], vec!["bear", "parse", "nonsense"]] {
            let result = cli().try_get_matches_from(execution.clone());

            assert!(result.is_err(), "case: {execution:?}");
        }
    }

    // Requirements: input-shell-text
    //
    // Configuration shapes the semantic analysis parse sh runs, exactly as
    // in the other database-producing modes, so `--config` is accepted.
    #[test]
    fn test_parse_sh_accepts_config() {
        let execution = vec!["bear", "-c", "~/bear.yaml", "parse", "sh"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: Some("~/bear.yaml".into()),
                local_lookups: true,
                overrides: vec![],
                mode: Mode::ParseSh {
                    input: ShScript { path: "-".into(), directory: None },
                    output: BuildSemantic { path: "compile_commands.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: cli-explain-executions
    #[test]
    fn test_explain_reads_standard_input_or_a_command() {
        let cases = [
            (vec!["bear", "explain"], ExplainInput::File("-".into()), false),
            (vec!["bear", "explain", "-i", "e.json", "--json"], ExplainInput::File("e.json".into()), true),
            (
                vec!["bear", "explain", "--", "gcc", "-c", "a.c"],
                ExplainInput::Command(BuildCommand {
                    arguments: vec!["gcc".into(), "-c".into(), "a.c".into()],
                }),
                false,
            ),
        ];

        for (line, input, json) in cases {
            let matches = cli().get_matches_from(line.clone());

            let result = Arguments::try_from(matches).unwrap();

            assert_eq!(result.mode, Mode::Explain { input, json }, "line: {line:?}");
        }
    }

    // Requirements: cli-explain-executions
    #[test]
    fn test_explain_input_and_command_conflict() {
        let result = cli().try_get_matches_from(["bear", "explain", "-i", "e.json", "--", "gcc"]);

        assert!(result.is_err());
    }

    // Requirements: input-compilation-database
    //
    // `rewrite` reads standard input and writes the database under its
    // contracted name.
    #[test]
    fn test_rewrite_defaults() {
        let matches = cli().get_matches_from(vec!["bear", "rewrite"]);

        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: None,
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Rewrite {
                    inputs: vec!["-".into()],
                    output: BuildSemantic { path: "compile_commands.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: input-compilation-database
    #[test]
    fn test_rewrite_several_inputs_keep_their_order() {
        let matches =
            cli().get_matches_from(vec!["bear", "rewrite", "-i", "b.json", "-i", "-", "-i", "a.json"]);

        let result = Arguments::try_from(matches).unwrap();

        let expected: Vec<std::path::PathBuf> = vec!["b.json".into(), "-".into(), "a.json".into()];
        assert!(matches!(result.mode, Mode::Rewrite { inputs, .. } if inputs == expected));
    }

    // Requirements: input-compilation-database
    #[test]
    fn test_rewrite_standard_input_twice_is_rejected() {
        let matches = cli().get_matches_from(vec!["bear", "rewrite", "-i", "-", "-i", "-"]);

        let result = Arguments::try_from(matches);

        assert!(matches!(result, Err(ParseError::StdinGivenTwice)));
    }

    // Requirements: input-compilation-database
    #[test]
    fn test_rewrite_call() {
        let execution = vec![
            "bear",
            "--set",
            "headers.from=siblings",
            "rewrite",
            "-i",
            "in.json",
            "-o",
            "-",
            "-a",
            "-c",
            "x.yml",
        ];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: Some("x.yml".into()),
                local_lookups: true,
                overrides: vec![("headers.from".into(), "siblings".into())],
                mode: Mode::Rewrite {
                    inputs: vec!["in.json".into()],
                    output: BuildSemantic { path: "-".into(), append: true },
                },
            }
        );
    }

    // Requirements: cli-explain-executions
    #[test]
    fn test_explain_compilers_lists_the_compilers() {
        let matches = cli().get_matches_from(["bear", "explain", "--compilers"]);
        let result = Arguments::try_from(matches).unwrap();

        assert_eq!(result.mode, Mode::PrintCompilers);
    }

    // Requirements: cli-explain-executions
    #[test]
    fn test_explain_compilers_conflicts_with_the_input_options() {
        for line in [
            vec!["bear", "explain", "--compilers", "-i", "e.json"],
            vec!["bear", "explain", "--compilers", "--json"],
            vec!["bear", "explain", "--compilers", "--no-local-lookups"],
            vec!["bear", "explain", "--compilers", "--", "gcc", "-c", "a.c"],
        ] {
            let result = cli().try_get_matches_from(line.clone());

            let error = result.expect_err("the options must conflict");
            assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict, "line: {line:?}");
        }
    }

    // Requirements: cli-explain-executions, cli-configuration-file
    #[test]
    fn test_explain_compilers_rejects_config_and_override() {
        for line in [
            vec!["bear", "-c", "b.yaml", "explain", "--compilers"],
            vec!["bear", "explain", "--compilers", "--set", "a=1"],
        ] {
            let matches = cli().get_matches_from(line.clone());
            let result = Arguments::try_from(matches);

            assert!(matches!(result, Err(ParseError::ConfigNotApplicable { .. })), "line: {line:?}");
        }
    }

    #[test]
    fn test_all_call() {
        let execution = vec!["bear", "-c", "~/bear.yaml", "-o", "result.json", "-a", "--", "make", "all"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: Some("~/bear.yaml".to_string()),
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Combined {
                    input: BuildCommand {
                        arguments: vec!["make", "all"].into_iter().map(String::from).collect()
                    },
                    output: BuildSemantic { path: "result.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: output-append
    //
    // Appending is the default for a file, and never for standard output.
    #[test]
    fn test_append_is_the_default_for_a_file_and_not_for_standard_output() {
        let cases = vec![
            (vec!["bear", "rewrite"], "compile_commands.json", true),
            (vec!["bear", "rewrite", "-o", "db.json"], "db.json", true),
            (vec!["bear", "rewrite", "-o", "-"], "-", false),
            (vec!["bear", "rewrite", "-o", "-"], "-", false),
            (vec!["bear", "parse", "sh", "-o", "-"], "-", false),
            (vec!["bear", "parse", "sh", "-o", "db.json"], "db.json", true),
            (vec!["bear", "-o", "db.json", "--", "make"], "db.json", true),
        ];

        for (execution, path, append) in cases {
            let matches = cli().try_get_matches_from(&execution).unwrap();
            let arguments = Arguments::try_from(matches).unwrap();

            let output = match &arguments.mode {
                Mode::Combined { output, .. } => output,
                Mode::Rewrite { output, .. } => output,
                Mode::ParseSh { output, .. } => output,
                other => panic!("unexpected mode {:?} for {:?}", other, execution),
            };
            assert_eq!(output, &BuildSemantic { path: path.into(), append }, "case {execution:?}");
        }
    }

    // Requirements: output-append
    //
    // `--overwrite` parses everywhere `--append` does and turns the default off.
    #[test]
    fn test_overwrite_is_accepted_in_every_output_mode() {
        let executions = vec![
            vec!["bear", "--overwrite", "--", "make", "all"],
            vec!["bear", "rewrite", "--overwrite"],
            vec!["bear", "rewrite", "--overwrite"],
            vec!["bear", "parse", "sh", "--overwrite"],
        ];

        for execution in executions {
            let matches = cli().try_get_matches_from(&execution).expect("--overwrite is accepted");
            let arguments = Arguments::try_from(matches).unwrap();

            let output = match &arguments.mode {
                Mode::Combined { output, .. } => output,
                Mode::Rewrite { output, .. } => output,
                Mode::ParseSh { output, .. } => output,
                other => panic!("unexpected mode {:?} for {:?}", other, execution),
            };
            assert_eq!(output, &BuildSemantic { path: "compile_commands.json".into(), append: false });
        }
    }

    // Requirements: output-append
    //
    // Asking to accumulate and to overwrite in one invocation is a script
    // bug, and it is worth reporting now rather than after the default flips.
    #[test]
    fn test_overwrite_conflicts_with_append() {
        // Both orders, because a script that gets this wrong may well pass
        // the flags in either one.
        let executions = vec![
            vec!["bear", "-a", "--overwrite", "--", "make", "all"],
            vec!["bear", "--overwrite", "-a", "--", "make", "all"],
            vec!["bear", "rewrite", "--append", "--overwrite"],
            vec!["bear", "rewrite", "--overwrite", "--append"],
            vec!["bear", "rewrite", "--append", "--overwrite"],
            vec!["bear", "rewrite", "--overwrite", "--append"],
            vec!["bear", "parse", "sh", "--append", "--overwrite"],
            vec!["bear", "parse", "sh", "--overwrite", "--append"],
        ];

        for execution in executions {
            let result = cli().try_get_matches_from(&execution);

            let error = result.expect_err(&format!("case {execution:?} must be rejected"));
            assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict, "case {execution:?}");
        }
    }

    #[test]
    fn test_all_defaults() {
        let execution = vec!["bear", "--", "make", "all"];

        let matches = cli().get_matches_from(execution);
        let arguments = Arguments::try_from(matches).unwrap();

        assert_eq!(
            arguments,
            Arguments {
                config: None,
                local_lookups: true,
                overrides: vec![],
                mode: Mode::Combined {
                    input: BuildCommand {
                        arguments: vec!["make", "all"].into_iter().map(String::from).collect(),
                    },
                    output: BuildSemantic { path: "compile_commands.json".into(), append: true },
                },
            }
        );
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn test_no_local_lookups_is_accepted_by_rewrite_and_parse_sh() {
        let executions = vec![
            vec!["bear", "rewrite", "--no-local-lookups"],
            vec!["bear", "parse", "sh", "--no-local-lookups"],
        ];

        for execution in executions {
            let matches = cli().try_get_matches_from(&execution).expect("the flag is accepted");
            let result = Arguments::try_from(matches).unwrap();

            assert!(!result.local_lookups, "case {execution:?}");
        }
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn test_local_lookups_default_to_on() {
        let executions = vec![
            vec!["bear", "rewrite"],
            vec!["bear", "parse", "sh"],
            vec!["bear", "--", "make"],
            vec!["bear", "intercept", "-o", "e.json", "--", "make"],
        ];

        for execution in executions {
            let matches = cli().try_get_matches_from(&execution).unwrap();
            let result = Arguments::try_from(matches).unwrap();

            assert!(result.local_lookups, "case {execution:?}");
        }
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn test_no_local_lookups_is_rejected_where_the_build_runs() {
        let executions = vec![
            vec!["bear", "--no-local-lookups", "--", "make"],
            vec!["bear", "intercept", "--no-local-lookups", "-o", "e.json", "--", "make"],
        ];

        for execution in executions {
            let result = cli().try_get_matches_from(&execution);

            let error = result.expect_err(&format!("case {execution:?} must be rejected"));
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument, "case {execution:?}");
        }
    }

    fn pair(key: &str, value: &str) -> (String, String) {
        (key.to_string(), value.to_string())
    }

    fn overrides_of(execution: Vec<&str>) -> Vec<(String, String)> {
        let matches = cli().get_matches_from(execution);
        Arguments::try_from(matches).unwrap().overrides
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_override_splits_at_the_first_equals_sign() {
        let cases = [
            ("filter.missing_sources=keep", pair("filter.missing_sources", "keep")),
            ("a=b=c", pair("a", "b=c")),
            ("filter.sources=", pair("filter.sources", "")),
            ("filter.duplicates=[file, directory]", pair("filter.duplicates", "[file, directory]")),
        ];

        for (text, expected) in cases {
            let result = overrides_of(vec!["bear", "--set", text, "--", "make"]);

            assert_eq!(result, vec![expected], "case: {text}");
        }
    }

    // Requirements: cli-configuration-file, cli-exit-codes
    #[test]
    fn test_override_without_a_separator_or_a_key_is_a_usage_error() {
        for text in ["filter.missing_sources", "=keep", ""] {
            let result = cli().try_get_matches_from(vec!["bear", "--set", text, "--", "make"]);

            let error = result.expect_err("a malformed override must be a usage error");
            assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation, "case: {text:?}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_overrides_keep_the_command_line_order() {
        let execution = vec!["bear", "--set", "a=1", "--set", "b=2", "--set", "a=3", "--", "make"];

        let result = overrides_of(execution);

        assert_eq!(result, vec![pair("a", "1"), pair("b", "2"), pair("a", "3")]);
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_override_is_accepted_before_and_after_the_run_mode() {
        let cases = [
            vec!["bear", "--set", "a=1", "rewrite"],
            vec!["bear", "rewrite", "--set", "a=1"],
            vec!["bear", "--set", "a=1", "parse", "sh"],
            vec!["bear", "parse", "sh", "--set", "a=1"],
            vec!["bear", "--set", "a=1", "intercept", "-o", "e.json", "--", "make"],
            vec!["bear", "intercept", "-o", "e.json", "--set", "a=1", "--", "make"],
            vec!["bear", "--set", "a=1", "--", "make"],
        ];

        for execution in cases {
            let result = overrides_of(execution.clone());

            assert_eq!(result, vec![pair("a", "1")], "case: {execution:?}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_overrides_before_and_after_the_run_mode_are_all_kept() {
        let execution = vec!["bear", "--set", "a=1", "parse", "sh", "--set", "b=2"];

        let result = overrides_of(execution);

        assert_eq!(result, vec![pair("a", "1"), pair("b", "2")]);
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_config_is_accepted_before_and_after_the_run_mode() {
        let cases = [
            vec!["bear", "-c", "a.yml", "rewrite"],
            vec!["bear", "rewrite", "-c", "a.yml"],
            vec!["bear", "rewrite", "--config", "a.yml"],
            vec!["bear", "-c", "a.yml", "parse", "sh"],
            vec!["bear", "parse", "sh", "-c", "a.yml"],
            vec!["bear", "parse", "sh", "--config", "a.yml"],
            vec!["bear", "-c", "a.yml", "intercept", "-o", "e.json", "--", "make"],
            vec!["bear", "intercept", "-o", "e.json", "-c", "a.yml", "--", "make"],
            vec!["bear", "intercept", "-o", "e.json", "--config", "a.yml", "--", "make"],
            vec!["bear", "-c", "a.yml", "--", "make"],
        ];

        for execution in cases {
            let matches = cli().get_matches_from(execution.clone());
            let result = Arguments::try_from(matches);

            assert_eq!(result.unwrap().config, Some("a.yml".to_string()), "case: {execution:?}");
        }
    }

    // Requirements: cli-configuration-file, cli-exit-codes
    #[test]
    fn test_config_given_before_and_after_the_run_mode_is_rejected() {
        let matches = cli().get_matches_from(vec!["bear", "-c", "a.yml", "rewrite", "-c", "b.yml"]);

        let result = Arguments::try_from(matches);

        assert!(matches!(result, Err(ParseError::ConfigGivenTwice)));
    }

    // Requirements: cli-starter-configuration
    #[test]
    fn test_config_init_call() {
        let matches = cli().get_matches_from(vec!["bear", "config", "init"]);

        let result = Arguments::try_from(matches);

        assert_eq!(
            result.unwrap(),
            Arguments { config: None, local_lookups: true, overrides: vec![], mode: Mode::ConfigInit }
        );
    }

    // Requirements: cli-starter-configuration, cli-exit-codes
    #[test]
    fn test_config_init_rejects_a_config_file_and_an_override() {
        for execution in
            [vec!["bear", "-c", "a.yml", "config", "init"], vec!["bear", "--set", "a=1", "config", "init"]]
        {
            let matches = cli().get_matches_from(execution.clone());
            let result = Arguments::try_from(matches);

            assert!(matches!(result, Err(ParseError::ConfigNotApplicable { .. })), "case: {execution:?}");
        }
    }

    // Requirements: cli-starter-configuration, cli-exit-codes
    #[test]
    fn test_config_init_does_not_take_its_own_options() {
        for execution in [
            vec!["bear", "config", "-c", "a.yml", "init"],
            vec!["bear", "config", "init", "-c", "a.yml"],
            vec!["bear", "config", "init", "--set", "a=1"],
            vec!["bear", "config", "init", "out.yml"],
        ] {
            let result = cli().try_get_matches_from(execution.clone());

            assert!(result.is_err(), "case: {execution:?}");
        }
    }

    // Requirements: cli-exit-codes
    #[test]
    fn test_config_needs_a_verb() {
        let result = cli().try_get_matches_from(vec!["bear", "config"]);

        let error = result.expect_err("config without a verb is a usage error");
        assert_eq!(error.exit_code(), 2);
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_config_show_call() {
        let matches = cli().get_matches_from(vec!["bear", "config", "show"]);

        let result = Arguments::try_from(matches);

        assert_eq!(
            result.unwrap(),
            Arguments { config: None, local_lookups: true, overrides: vec![], mode: Mode::ConfigShow }
        );
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_config_show_takes_the_config_and_the_overrides_at_any_level() {
        let cases = [
            vec!["bear", "-c", "a.yml", "--set", "x=1", "config", "show", "--set", "y=2"],
            vec!["bear", "--set", "x=1", "config", "show", "-c", "a.yml", "--set", "y=2"],
        ];

        for execution in cases {
            let matches = cli().get_matches_from(execution.clone());
            let result = Arguments::try_from(matches).unwrap();

            assert_eq!(result.config, Some("a.yml".to_string()), "case: {execution:?}");
            assert_eq!(
                result.overrides,
                vec![("x".to_string(), "1".to_string()), ("y".to_string(), "2".to_string())],
                "case: {execution:?}"
            );
            assert_eq!(result.mode, Mode::ConfigShow, "case: {execution:?}");
        }
    }

    // Requirements: cli-effective-configuration, cli-exit-codes
    #[test]
    fn test_config_show_names_the_config_once() {
        let matches = cli().get_matches_from(vec!["bear", "-c", "a.yml", "config", "show", "-c", "b.yml"]);

        let result = Arguments::try_from(matches);

        assert!(matches!(result, Err(ParseError::ConfigGivenTwice)));
    }

    // Requirements: cli-effective-configuration, cli-exit-codes
    #[test]
    fn test_config_show_rejects_what_it_does_not_take() {
        for execution in
            [vec!["bear", "config", "-c", "a.yml", "show"], vec!["bear", "config", "show", "out.yml"]]
        {
            let result = cli().try_get_matches_from(execution.clone());

            assert!(result.is_err(), "case: {execution:?}");
        }
    }

    // Requirements: cli-exit-codes
    #[test]
    fn test_removed_run_mode_names_get_a_pointed_message() {
        let cases = [
            (vec!["bear", "semantic"], "'semantic' was removed in 5.0; use 'bear rewrite'"),
            (
                vec!["bear", "semantic", "-i", "e.json", "-o", "db.json"],
                "'semantic' was removed in 5.0; use 'bear rewrite'",
            ),
            (vec!["bear", "-c", "b.yaml", "semantic"], "'semantic' was removed in 5.0; use 'bear rewrite'"),
            (vec!["bear", "parse-sh", "-i", "in.sh"], "'parse-sh' was removed in 5.0; use 'bear parse sh'"),
            (
                vec!["bear", "semantic", "--print-compilers"],
                "'semantic' was removed in 5.0; use 'bear explain --compilers'",
            ),
        ];

        for (line, expected) in cases {
            let error = cli().try_get_matches_from(line.clone()).expect_err("the name is not a command");
            let arguments: Vec<std::ffi::OsString> = line.iter().map(Into::into).collect();

            let result = removed_run_mode_message(&error, &arguments);

            assert_eq!(result.as_deref(), Some(expected), "line: {line:?}");
        }
    }

    // Requirements: cli-exit-codes
    #[test]
    fn test_other_unknown_arguments_keep_clap_message() {
        for line in [
            vec!["bear", "nonsense"],
            vec!["bear", "--nonsense", "--", "make"],
            vec!["bear", "parse", "nonsense"],
        ] {
            let error = cli().try_get_matches_from(line.clone()).expect_err("rejected");
            let arguments: Vec<std::ffi::OsString> = line.iter().map(Into::into).collect();

            let result = removed_run_mode_message(&error, &arguments);

            assert_eq!(result, None, "line: {line:?}");
        }
    }

    // Requirements: cli-exit-codes
    #[test]
    fn test_removed_name_after_a_verb_keeps_clap_message() {
        for line in [vec!["bear", "rewrite", "semantic"], vec!["bear", "parse", "parse-sh"]] {
            let error = cli().try_get_matches_from(line.clone()).expect_err("rejected");
            let arguments: Vec<std::ffi::OsString> = line.iter().map(Into::into).collect();

            let result = removed_run_mode_message(&error, &arguments);

            assert_eq!(result, None, "line: {line:?}");
        }
    }
}
