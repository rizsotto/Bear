// SPDX-License-Identifier: GPL-3.0-or-later

//! Streaming reader of `strace -f` logs for `bear parse strace`.
//!
//! See `specs/requirements/input-strace-log.md` for the contract and
//! `specs/rationale/strace-shortened-records-skipped.md` for why a shortened
//! record is skipped. The parser reads only the supplied reader: no ambient
//! I/O. The initial working directory comes from the caller through [`Context`].

pub mod parser;

pub use parser::{Context, Event, SkipReason, parse};
