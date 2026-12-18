// SPDX-License-Identifier: GPL-3.0-or-later

//! Streaming shell-text parsing for the `parse sh` producer mode.
//!
//! See `specs/requirements/input-shell-text.md` for the
//! contract, and `specs/rationale/parse-sh-single-tokenizer.md` for the
//! internal shape: a single streaming tokenizer owns every lexical rule
//! (quotes, comments, redirections, here-documents, continuations), a
//! filter turns make's directory lines into `pushd` and `popd` commands
//! before it, and a parser groups its token stream into commands and an assembler turns
//! them into execution events
//! while tracking the working directory and environment. Each layer is an
//! iterator adapter over the one below it (`NumberedLines`,
//! `MakePrintDirectoryFilter`, `Tokenizer`, `ShellParser`, `Assembler`), and the
//! reader is touched only by `NumberedLines`: memory is
//! bounded by the longest logical line, and events are yielded as their
//! line completes. No ambient I/O (`std::env`, `std::fs`); the
//! CLI wiring lives in the modes.

pub mod assembler;
pub mod make;
pub mod parser;
pub mod tokenizer;

pub use assembler::{Context, Event};
pub use parser::parse;
