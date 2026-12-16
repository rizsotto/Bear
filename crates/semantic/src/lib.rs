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
//!    [`Execution`], the call read as an `Interpretation`, and the
//!    `Tool` that read it.
//!
//! # Interpretation
//!
//! An `Interpretation` is a list of [`Argument`]. Each item keeps its raw
//! tokens and a [`Role`]: launcher, compiler, input, output, flag, or an
//! `@file` that was not read. Response files that were read are spliced in
//! where the `@file` stood, and environment-derived words sit before or
//! after the command line, each tagged with its variable. Everything else
//! is a view over that list:
//!
//! - `arguments()` - the items in output order, each with where it came
//!   from (its provenance)
//! - `outputs()` - the files the call writes
//!
//! [`Recognized::steps`] gives the [`Step`]s: one compile step per
//! translation unit, and a link step when an input reaches linking. Each
//! step has its inputs, its arguments, and its output (the rule is on
//! [`Step`]). It needs the `Tool` (its source mode and kind), so it
//! lives on [`Recognized`].
//!
//! # Core types
//!
//! - [`Recognized`] - an observed execution, its `Interpretation`, and
//!   the `Tool`
//! - `Tool` - the call-level facts: the family id and its [`SourceMode`]
//! - `Interpretation` - a recognized call as classified [`Argument`]
//! - [`Argument`], [`Role`], [`FileType`] - one item and what
//!   it means
//! - [`PassEffect`] - how an argument affects the compilation pipeline
//! - [`ProgramMatcher`] - which executables a caller listed, by path, name
//!   or name pattern, with the matching the hints use
//! - [`CompilerHints`] - caller-supplied overrides for which executables are
//!   which compiler, built from the `compilers:` configuration section

pub mod interpreters;

mod interpretation;

/// Factories for recognized calls in tests. Compiled only for this
/// crate's own tests and for dependents that turn on the `testing` feature.
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub(crate) use interpretation::Interpretation;
pub use interpretation::{Argument, CompilerPass, FileType, PassEffect, Provenance, Role, SourceMode, Step};
pub use interpreters::compilers::compiler_recognition::Basis;
pub use interpreters::compilers::compiler_recognition::{
    CompilerHints, CompilerRecognizer, HintError, ProgramMatcher,
};
pub use interpreters::compilers::identity::SpellingError;
pub use interpreters::compilers::{is_launcher_name, print_compilers};
pub use interpreters::matchers::{is_c_family_source, is_header_file, looks_like_a_source_file};

use intercept::Execution;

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
    pub(crate) interpretation: Interpretation,
    pub(crate) tool: Tool,
}

/// What is known about a call as a whole, as opposed to its arguments.
#[derive(Debug)]
pub(crate) struct Tool {
    /// The id of the compiler family that read the flags.
    pub id: &'static str,
    pub kind: ToolKind,
    pub source_mode: SourceMode,
    /// What the family choice rests on.
    pub basis: Basis,
}

/// What kind of program a family describes. It sets the last pass the
/// program can run: an assembler stops at assembling, so it never links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolKind {
    Compiler,
    Assembler,
}

impl Recognized {
    /// The id of the compiler family that read the call.
    pub fn family(&self) -> &'static str {
        self.tool.id
    }

    /// What the family choice rests on.
    pub fn basis(&self) -> &Basis {
        &self.tool.basis
    }

    /// Every item of the call in output order, each with its role and where
    /// it came from.
    pub fn arguments(&self) -> impl Iterator<Item = &Argument> {
        self.interpretation.arguments()
    }

    /// The last pass the call runs, or `None` when it runs nothing
    /// (information only).
    pub fn last_pass(&self) -> Option<CompilerPass> {
        self.interpretation.last_pass(self.tool.kind)
    }

    /// The passes an input goes through. `None` when it goes through none.
    pub fn passes_of(&self, file_type: FileType) -> Option<std::ops::RangeInclusive<CompilerPass>> {
        self.interpretation.passes_of(file_type, self.tool.kind)
    }

    /// The steps the call performs, per the tool's source mode. See
    /// [`Step`].
    pub fn steps(&self) -> Vec<Step<'_>> {
        self.interpretation.steps(self.tool.source_mode, self.tool.kind)
    }
}
