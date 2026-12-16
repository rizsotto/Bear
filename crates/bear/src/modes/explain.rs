// SPDX-License-Identifier: GPL-3.0-or-later

//! `bear explain`: how Bear reads each execution of an input, and what the
//! output pipeline does with it.
//!
//! The text form is for people and may change. The JSON form is not stable
//! yet: its shape is settled with users before a release.

use super::Candidate;
use super::execution::{Consumer, DynError, Producer};
use crate::output::{AtomicFile, EntryJudge, Fate, Judgement};
use semantic::{
    Argument, Basis, CompilerPass, FileType, Interpreter, PassEffect, Provenance, RecognizeResult,
    Recognized, Role,
};
use serde_json::{Value, json};
use std::io::Write;
use std::sync::mpsc::{Receiver, SyncSender};

/// The stages the explanation does not run: they need other entries, the
/// file system, or an existing database.
const NOT_RUN: [&str; 2] = ["duplicate detection", "missing-source check"];

/// Where an execution came from. A database entry has no environment.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Origin {
    Event,
    DatabaseEntry,
}

/// What was found out about one execution.
struct Explanation {
    origin: Origin,
    execution: intercept::Execution,
    reading: Reading,
}

enum Reading {
    NotACompilerCall { reason: Option<&'static str> },
    Compiler { recognized: Box<Recognized>, judgements: Vec<Judgement> },
}

/// Reads one execution through the same recognition as a rewrite, then
/// judges the entries it gives.
pub(super) struct Explainer {
    interpreter: Box<dyn Interpreter>,
    judge: EntryJudge,
    json: bool,
}

impl Explainer {
    pub(super) fn new(interpreter: Box<dyn Interpreter>, judge: EntryJudge, json: bool) -> Self {
        Self { interpreter, judge, json }
    }

    fn explain(&self, candidate: Candidate) -> Explanation {
        let (origin, execution) = match candidate {
            Candidate::Event(execution) => (Origin::Event, execution),
            Candidate::DbEntry { execution, .. } => (Origin::DatabaseEntry, execution),
            Candidate::Invalid { .. } => unreachable!("explain does not ask the reader for invalid entries"),
        };
        // The interpreter takes the execution; the explanation keeps a copy.
        let shown = execution.clone();
        let reading = match self.interpreter.recognize(execution) {
            RecognizeResult::Recognized(recognized) => {
                let judgements = self.judge.judge(&recognized);
                Reading::Compiler { recognized: Box::new(recognized), judgements }
            }
            RecognizeResult::Ignored { reason, .. } => Reading::NotACompilerCall { reason: Some(reason) },
            RecognizeResult::NotRecognized(_) => Reading::NotACompilerCall { reason: None },
        };
        Explanation { origin, execution: shown, reading }
    }
}

impl Consumer<Candidate> for Explainer {
    fn consume(self: Box<Self>, candidates: Receiver<Candidate>) -> Result<AtomicFile, DynError> {
        let mut out = std::io::stdout().lock();
        let mut blocks = Vec::new();
        let mut first = true;
        for candidate in candidates {
            let explanation = self.explain(candidate);
            if self.json {
                blocks.push(to_json(&explanation));
                continue;
            }
            if !first && !write_ignoring_closed_pipe(&mut out, "\n") {
                break;
            }
            first = false;
            if !write_ignoring_closed_pipe(&mut out, &to_text(&explanation)) {
                break;
            }
        }
        if self.json {
            let text = serde_json::to_string_pretty(&Value::Array(blocks)).map_err(Box::new)?;
            write_ignoring_closed_pipe(&mut out, &format!("{text}\n"));
        }
        Ok(AtomicFile::none())
    }
}

/// A closed pipe is the reader's choice, not an error of Bear's. Returns
/// false when nothing more can be written.
fn write_ignoring_closed_pipe(out: &mut impl Write, text: &str) -> bool {
    match out.write_all(text.as_bytes()) {
        Ok(()) => true,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::BrokenPipe {
                log::error!("cannot write to standard output: {error}");
            }
            false
        }
    }
}

/// Sends the one execution of the `-- COMMAND` shorthand.
pub(super) struct CommandProducer {
    execution: intercept::Execution,
}

impl CommandProducer {
    pub(super) fn new(execution: intercept::Execution) -> Self {
        Self { execution }
    }
}

impl Producer<Candidate> for CommandProducer {
    fn produce(&self, destination: SyncSender<Candidate>) -> Result<(), DynError> {
        // A closed channel means the consumer is gone; nothing is left to do.
        let _ = destination.send(Candidate::Event(self.execution.clone()));
        Ok(())
    }
}

// --- Words ---

fn pass_name(pass: CompilerPass) -> &'static str {
    match pass {
        CompilerPass::Preprocessing => "preprocessing",
        CompilerPass::Compiling => "compiling",
        CompilerPass::Assembling => "assembling",
        CompilerPass::Linking => "linking",
    }
}

fn file_type_name(file_type: FileType) -> &'static str {
    match file_type {
        FileType::Source => "source",
        FileType::SourceHeader => "header",
        FileType::SourceModule => "module source",
        FileType::PreprocessedSource => "preprocessed source",
        FileType::Assembly => "assembly",
        FileType::AssemblyWithCpp => "assembly with preprocessing",
        FileType::Object => "object",
    }
}

fn effect_text(effect: PassEffect) -> String {
    match effect {
        PassEffect::Configures(pass) => format!("configures {}", pass_name(pass)),
        PassEffect::StopsAt(pass) => format!("stops at {}", pass_name(pass)),
        PassEffect::InfoAndExit => "prints information and exits".to_string(),
        PassEffect::DriverOption => "driver option".to_string(),
        PassEffect::None => "no effect".to_string(),
        PassEffect::Unknown => "not in the flag table".to_string(),
    }
}

fn range_text(range: &std::ops::RangeInclusive<CompilerPass>) -> String {
    if range.start() == range.end() {
        pass_name(*range.start()).to_string()
    } else {
        format!("{}..{}", pass_name(*range.start()), pass_name(*range.end()))
    }
}

/// A probe of a bare name found the program on the `PATH` of this run.
fn basis_text(basis: &Basis, program: &str) -> String {
    let bare = std::path::Path::new(program).parent().is_none_or(|parent| parent.as_os_str().is_empty());
    match basis {
        Basis::Probe if bare => "probe: --version; PATH of this run".to_string(),
        Basis::Hint(rule) => format!("hint \"{rule}\""),
        Basis::Probe => "probe: --version".to_string(),
        Basis::Name => "by name".to_string(),
        Basis::Assumed => "assumed, no local lookups".to_string(),
    }
}

fn origin_text(provenance: &Provenance) -> Option<String> {
    match provenance {
        Provenance::CommandLine => None,
        Provenance::ResponseFile(path) => Some(format!("response file {}", path.display())),
        Provenance::Environment(name) => Some(format!("environment variable {name}")),
    }
}

/// The passes the whole call runs: from the earliest pass an input starts at
/// to the last pass. `None` when nothing runs.
fn call_passes(recognized: &Recognized) -> Option<std::ops::RangeInclusive<CompilerPass>> {
    let last = recognized.last_pass()?;
    let first = recognized
        .arguments()
        .filter_map(|argument| match &argument.role {
            Role::Input { file_type, .. } => recognized.passes_of(*file_type).map(|range| *range.start()),
            _ => None,
        })
        .min()
        .unwrap_or(CompilerPass::Preprocessing);
    (first <= last).then_some(first..=last)
}

fn compiler_path(recognized: &Recognized) -> String {
    recognized
        .arguments()
        .find_map(|argument| match &argument.role {
            Role::Compiler { path } => Some(path.display().to_string()),
            _ => None,
        })
        .unwrap_or_else(|| recognized.execution.executable.display().to_string())
}

fn launcher_of(recognized: &Recognized) -> Option<String> {
    recognized.arguments().find_map(|argument| match argument.role {
        Role::Launcher => Some(argument.tokens.join(" ")),
        _ => None,
    })
}

/// What an argument is, in words: the role, then the effect or the passes.
fn describe(argument: &Argument, recognized: &Recognized) -> (&'static str, String) {
    match &argument.role {
        Role::Launcher => ("launcher", "dropped from the entry".to_string()),
        Role::Compiler { .. } => ("compiler", String::new()),
        Role::ArgumentsFile { .. } => ("response file", "not read".to_string()),
        Role::Input { file_type, .. } => {
            let passes = match recognized.passes_of(*file_type) {
                Some(range) => format!("passes {}", range_text(&range)),
                None => "no pass runs on it".to_string(),
            };
            (file_type_name(*file_type), passes)
        }
        Role::Output { pass, .. } => {
            let detail = match pass {
                Some(pass) => format!("written by {}", pass_name(*pass)),
                None => "written by the last pass".to_string(),
            };
            ("output", detail)
        }
        Role::Flag(effect) => ("flag", effect_text(*effect)),
    }
}

// --- Text ---

fn to_text(explanation: &Explanation) -> String {
    let mut lines: Vec<(&str, String)> = vec![
        ("execution", explanation.execution.arguments.join(" ")),
        ("directory", explanation.execution.working_dir.display().to_string()),
        (
            "environment",
            match explanation.origin {
                Origin::Event => "recorded".to_string(),
                Origin::DatabaseEntry => "not recorded".to_string(),
            },
        ),
    ];
    match &explanation.reading {
        Reading::NotACompilerCall { reason } => {
            let text = match reason {
                Some(reason) => format!("not a compiler call ({reason})"),
                None => "not a compiler call".to_string(),
            };
            lines.push(("outcome", text));
        }
        Reading::Compiler { recognized, .. } => {
            lines.push((
                "compiler",
                format!(
                    "{} as {} ({})",
                    compiler_path(recognized),
                    recognized.family(),
                    basis_text(recognized.basis(), &compiler_path(recognized))
                ),
            ));
            if let Some(launcher) = launcher_of(recognized) {
                lines.push(("launcher", launcher));
            }
            lines.push((
                "passes",
                match call_passes(recognized) {
                    Some(range) => range_text(&range),
                    None => "none".to_string(),
                },
            ));
        }
    }
    let mut text = String::new();
    for (label, value) in &lines {
        text.push_str(&format!("{label:<13}{value}\n"));
    }
    if let Reading::Compiler { recognized, judgements } = &explanation.reading {
        text.push_str("arguments\n");
        for argument in recognized.arguments() {
            let (role, detail) = describe(argument, recognized);
            let mut detail = detail;
            if let Some(origin) = origin_text(argument.provenance()) {
                if !detail.is_empty() {
                    detail.push_str("; ");
                }
                detail.push_str(&format!("from {origin}"));
            }
            let row = format!("  {:<28}{role:<14}{detail}", argument.tokens.join(" "));
            text.push_str(row.trim_end());
            text.push('\n');
        }
        if judgements.is_empty() {
            text.push_str(&format!("{:<13}no entry: the call has no compile step\n", "outcome"));
        }
        for judgement in judgements {
            text.push_str(&format!("{:<13}{}\n", "entry", judgement_text(judgement)));
        }
    }
    text.push_str(&format!("{:<13}{}\n", "not run", NOT_RUN.join(", ")));
    text
}

fn judgement_text(judgement: &Judgement) -> String {
    let file = judgement.file.display();
    match &judgement.fate {
        Fate::Kept => match &judgement.output {
            Some(output) => format!("yes: file {file}, output {}", output.display()),
            None => format!("yes: file {file}"),
        },
        Fate::Filtered(dropped) => format!("no: file {file}, {dropped}"),
        Fate::Invalid(reason) => format!("no: file {file}, invalid ({reason})"),
    }
}

// --- JSON ---

fn range_json(range: Option<std::ops::RangeInclusive<CompilerPass>>) -> Value {
    match range {
        Some(range) => json!({ "first": pass_name(*range.start()), "last": pass_name(*range.end()) }),
        None => Value::Null,
    }
}

fn basis_json(basis: &Basis) -> Value {
    match basis {
        Basis::Hint(rule) => json!({ "kind": "hint", "rule": rule }),
        Basis::Probe => json!({ "kind": "probe" }),
        Basis::Name => json!({ "kind": "name" }),
        Basis::Assumed => json!({ "kind": "assumed" }),
    }
}

fn provenance_json(provenance: &Provenance) -> Value {
    match provenance {
        Provenance::CommandLine => json!({ "kind": "command-line" }),
        Provenance::ResponseFile(path) => json!({ "kind": "response-file", "path": path }),
        Provenance::Environment(name) => json!({ "kind": "environment", "variable": name }),
    }
}

fn argument_json(argument: &Argument, recognized: &Recognized) -> Value {
    let (_, detail) = describe(argument, recognized);
    let role = match &argument.role {
        Role::Launcher => "launcher",
        Role::Compiler { .. } => "compiler",
        Role::ArgumentsFile { .. } => "response-file",
        Role::Input { .. } => "input",
        Role::Output { .. } => "output",
        Role::Flag(_) => "flag",
    };
    let mut item = json!({
        "tokens": argument.tokens,
        "role": role,
        "detail": detail,
        "from": provenance_json(argument.provenance()),
    });
    if let Role::Input { file_type, .. } = &argument.role {
        item["file_type"] = json!(file_type_name(*file_type));
        item["passes"] = range_json(recognized.passes_of(*file_type));
    }
    item
}

fn judgement_json(judgement: &Judgement) -> Value {
    let fate = match &judgement.fate {
        Fate::Kept => json!({ "kind": "kept" }),
        Fate::Filtered(dropped) => json!({
            "kind": "dropped",
            "key": dropped.key,
            "rule": dropped.rule,
            "reason": dropped.reason,
        }),
        Fate::Invalid(reason) => json!({ "kind": "invalid", "reason": reason }),
    };
    json!({
        "file": judgement.file,
        "directory": judgement.directory,
        "output": judgement.output,
        "fate": fate,
    })
}

fn to_json(explanation: &Explanation) -> Value {
    let mut block = json!({
        "execution": explanation.execution.arguments,
        "directory": explanation.execution.working_dir,
        "environment_recorded": explanation.origin == Origin::Event,
        "not_run": NOT_RUN,
    });
    match &explanation.reading {
        Reading::NotACompilerCall { reason } => {
            block["outcome"] = json!({ "kind": "not-a-compiler-call", "reason": reason });
        }
        Reading::Compiler { recognized, judgements } => {
            block["compiler"] = json!({
                "program": compiler_path(recognized),
                "family": recognized.family(),
                "recognized_by": basis_json(recognized.basis()),
            });
            block["launcher"] = json!(launcher_of(recognized));
            block["passes"] = range_json(call_passes(recognized));
            block["arguments"] = Value::Array(
                recognized.arguments().map(|argument| argument_json(argument, recognized)).collect(),
            );
            block["outcome"] = json!({
                "kind": "entries",
                "entries": judgements.iter().map(judgement_json).collect::<Vec<_>>(),
            });
        }
    }
    block
}
