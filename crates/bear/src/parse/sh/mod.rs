// SPDX-License-Identifier: GPL-3.0-or-later

//! Streaming shell-text parsing for the `parse sh` producer mode.
//!
//! See `specs/requirements/input-shell-text.md` for the contract, and
//! `specs/rationale/parse-sh-single-tokenizer.md` for the internal shape:
//! a single streaming tokenizer owns every lexical rule (quotes, comments,
//! redirections, here-documents, continuations) and splits words into
//! parts. A filter turns make's directory lines into `pushd` and `popd`
//! commands before it. A parser groups its token stream into commands and
//! drains a line after a line skip. An assembler turns each command into
//! an execution event or a skip, while tracking the working directory (a
//! directory it cannot follow is unknown, and commands in it are skipped)
//! and the per-command environment.
//!
//! Each layer is an iterator adapter over the one below it
//! (`NumberedLines`, `MakePrintDirectoryFilter`, `Tokenizer`,
//! `ShellParser`, `Assembler`), and the reader is touched only by
//! `NumberedLines`. No layer holds a line of commands: a skip never
//! reaches back, so each event is yielded the moment its command is read,
//! and memory is bounded by the longest logical line. No ambient I/O
//! (`std::env`, `std::fs`); the CLI wiring lives in the modes.

pub mod assembler;
mod directory;
pub mod make;
pub mod parser;
pub mod tokenizer;
mod variables;

pub use assembler::{Context, Event};
pub use parser::parse;
