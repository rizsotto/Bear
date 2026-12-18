// SPDX-License-Identifier: GPL-3.0-or-later

//! Streaming reader of `strace -f` logs for `bear parse strace`.
//!
//! See `specs/requirements/input-strace-log.md` for the contract and
//! `specs/rationale/strace-shortened-records-skipped.md` for why a shortened
//! record is skipped. Each layer is an iterator adapter over the one below it
//! (`NumberedLines`, `Tokenizer`, `Ordering`, `Directories`, `Assembler`), and the reader is touched only by
//! `NumberedLines`. No ambient I/O. The initial working directory comes from the
//! caller through [`Context`].

pub mod assembler;
mod cursor;
pub mod directories;
pub mod ordering;
pub mod parser;
pub mod tokenizer;

pub use assembler::Event;
pub use parser::{Context, parse};
pub use tokenizer::SkipReason;
