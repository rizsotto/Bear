// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiler recognition and command line flag parsing.
//!
//! Decides whether an intercepted [`Execution`] is a compiler invocation, and
//! if so parses its command line into classified arguments. This crate is the
//! analysis core: it knows about compilers, not about how Bear intercepts a
//! build or how it writes its output.
//!
//! # Pipeline
//!
//! 1. **Recognition** ([`Interpreter`]) - classifies an [`Execution`] as a
//!    recognized compiler call, an ignored program, or neither
//!    ([`RecognizeResult`]). Build the configured chain with
//!    [`interpreters::create`].
//!
//! 2. **Parsing** - a recognized call is a [`Recognized`]: the observed
//!    [`Execution`], the call read as an [`Interpretation`], and the
//!    [`Tool`] that read it.
//!
//! # Interpretation
//!
//! An [`Interpretation`] is a list of [`Argument`]. Each item keeps its raw
//! tokens and a [`Role`]: launcher, compiler, input, output, flag, or an
//! `@file` that was not read. Response files that were read are spliced in
//! where the `@file` stood, and environment-derived words sit before or
//! after the command line, each tagged with its variable. Everything else
//! is a view over that list:
//!
//! - `arguments()` - the items in output order, each with where it came
//!   from ([`Provenance`])
//! - `inputs()` and `outputs()` - the files the call reads and writes
//!
//! [`Recognized::passes`] gives the [`CompilerPass`]es each input goes
//! through, and [`Recognized::steps`] gives the [`Step`]s: one compile step per
//! translation unit, and a link step when an input reaches linking. Each
//! step has its inputs, its arguments, and its output (the rule is on
//! [`Step`]). Both need the [`Tool`] (its source mode and kind), so they
//! live on [`Recognized`].
//!
//! # Core types
//!
//! - [`Recognized`] - an observed execution, its [`Interpretation`], and
//!   the [`Tool`]
//! - [`Tool`] - the call-level facts: the family id and its [`SourceMode`]
//! - [`Interpretation`] - a recognized call as classified [`Argument`]
//! - [`Argument`], [`Role`], [`FileType`] - one item and what
//!   it means
//! - [`PassEffect`] - how an argument affects the compilation pipeline
//! - [`CompilerHints`] - caller-supplied overrides for which executables are
//!   which compiler, built from the `compilers:` configuration section

pub mod interpreters;

mod interpretation;

/// Factories for recognized calls in tests. Compiled only for this
/// crate's own tests and for dependents that turn on the `testing` feature.
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use interpretation::{
    Argument, CompilerPass, FileType, Interpretation, PassEffect, Provenance, Role, SourceMode, Step,
};
pub use interpreters::compilers::compiler_recognition::{CompilerHints, CompilerRecognizer};
pub use interpreters::compilers::identity::SpellingError;
pub use interpreters::compilers::print_compilers;
pub use interpreters::matchers::{is_c_family_source, is_header_file, looks_like_a_source_file};

use intercept::Execution;
use std::ops::RangeInclusive;
use std::path::Path;

/// Responsible for recognizing the semantic meaning of an executed command.
///
/// `Send` because the interpreter is moved into the consumer thread that
/// drains the interception channel (see `modes::execution::Interceptor`).
/// Recognition runs on that one thread only, so `Sync` is deliberately
/// not required: implementations may use single-threaded interior
/// mutability (e.g. `RefCell`) for caches.
#[cfg_attr(test, mockall::automock)]
pub trait Interpreter: Send {
    fn recognize(&self, execution: Execution) -> RecognizeResult;
}

/// Result of semantic recognition of an executed command.
///
/// Every outcome carries the execution exactly as it was observed, so a
/// later stage can report what ran even when the entry names something else
/// (a launcher's inner compiler, for one).
#[derive(Debug)]
pub enum RecognizeResult {
    /// A recognized compiler invocation with parsed, classified arguments.
    Recognized(Recognized),
    /// A command that is intentionally ignored (e.g. coreutils, excluded compilers).
    Ignored { execution: Execution, reason: &'static str },
    /// The interpreter did not recognize this execution. Ownership is returned.
    NotRecognized(Execution),
}

/// A recognized call: the observed execution, the call read as an
/// interpretation, and the tool that read it. This is what the output
/// writer streams.
#[derive(Debug)]
pub struct Recognized {
    pub execution: Execution,
    pub interpretation: Interpretation,
    pub tool: Tool,
}

/// What is known about a call as a whole, as opposed to its arguments.
#[derive(Debug)]
pub struct Tool {
    /// The id of the compiler family that read the flags.
    pub id: &'static str,
    pub kind: ToolKind,
    pub source_mode: SourceMode,
}

/// What kind of program a family describes. It sets the last pass the
/// program can run: an assembler stops at assembling, so it never links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Compiler,
    Assembler,
}

impl Recognized {
    /// The steps the call performs, per the tool's source mode. See
    /// [`Step`].
    pub fn steps(&self) -> Vec<Step<'_>> {
        self.interpretation.steps(self.tool.source_mode, self.tool.kind)
    }

    /// The passes `input` goes through, per the tool's kind. `None` when it
    /// goes through none, or when no input has that path.
    pub fn passes(&self, input: &Path) -> Option<RangeInclusive<CompilerPass>> {
        self.interpretation.passes(input, self.tool.kind)
    }
}
