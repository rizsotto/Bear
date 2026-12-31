// SPDX-License-Identifier: GPL-3.0-or-later

//! This module is responsible for writing the output of semantic analysis.
//!
//! The output is written as JSON compilation databases.
//! The module provides functionality to write these outputs to files,
//! handle duplicates, and format the output as needed.
//!
//! The `OutputWriter` struct represents the main entry point for writing output.
//! The input to the `OutputWriter` is a stream of `semantic::Recognized` instances.

mod atomic;
mod check;
pub mod clang;
mod formats;
mod intercept;
mod judge;
mod statistics;
mod writers;

use crate::{args, config};
use semantic::ProgramMatcher;
use std::sync::Arc;
use thiserror::Error;

// Re-export types for convenience.
pub use atomic::AtomicFile;
pub use check::{DatabaseCheck, finding};
pub use formats::{SerializationError, SerializationFormat};
pub use intercept::ExecutionEventDatabase;
pub use judge::{EntryJudge, Fate, Judgement};
pub use statistics::OutputStatistics;

/// Represents the output writer for JSON compilation databases.
///
/// The writer handles writing semantic analysis results as JSON compilation databases,
/// with support for deduplication, atomic writes, and appending to existing files.
pub struct OutputWriter {
    writer: writers::SemanticCommandWriter,
    stats: Arc<OutputStatistics>,
    suggest_no_local_lookups: bool,
    no_entry_reason: &'static str,
}

impl OutputWriter {
    /// Builds the writer. `tools` lists the tools whose entries are dropped.
    pub fn new(
        args: &args::BuildSemantic,
        config: &config::Main,
        tools: ProgramMatcher,
    ) -> Result<Self, WriterCreationError> {
        let stats = OutputStatistics::new();
        let writer = writers::create_pipeline(args, config, tools, Arc::clone(&stats))?;

        Ok(Self { writer, stats, suggest_no_local_lookups: false, no_entry_reason: "no entry was produced" })
    }

    /// Names `--no-local-lookups` in the empty-output warning. Set it only for
    /// the modes that accept the option.
    pub fn suggesting_no_local_lookups(mut self, suggest: bool) -> Self {
        self.suggest_no_local_lookups = suggest;
        self
    }

    /// Says why a run without a compiler call produced no entry, for the
    /// messages about a merge that added nothing and an empty database.
    pub fn explaining_no_entries(mut self, reason: &'static str) -> Self {
        self.no_entry_reason = reason;
        self
    }

    /// Writes semantic commands using the configured output writer.
    ///
    /// # Arguments
    /// * `semantics` - An iterator of semantic commands to write
    ///
    /// # Returns
    /// The written output, still to be committed, or a `WriterError` if
    /// writing fails.
    pub fn write(
        self,
        semantics: impl Iterator<Item = semantic::Recognized>,
    ) -> Result<AtomicFile, WriterError> {
        let merges = self.writer.merges();
        let path = self.writer.path().to_path_buf();
        let result = self.writer.write(semantics);

        // Log pipeline statistics
        log::info!("{}", self.stats);

        let load =
            |counter: &std::sync::atomic::AtomicUsize| counter.load(std::sync::atomic::Ordering::Relaxed);
        let written = load(&self.stats.entries_written);
        let missing = load(&self.stats.entries_dropped_missing_source);
        let drops = Drops {
            invalid: load(&self.stats.entries_dropped_invalid)
                + load(&self.stats.entries_dropped_invalid_existing),
            missing,
            missing_directory: load(&self.stats.entries_dropped_missing_directory),
            // The missing sources are counted by the source filter too.
            by_rule: load(&self.stats.entries_filtered_by_source) - missing
                + load(&self.stats.entries_filtered_by_tool),
            unrecognized: load(&self.stats.entries_dropped_unrecognized),
        };
        let reason = if load(&self.stats.compiler_calls) > 0 {
            "no compiler call compiled a source file"
        } else {
            self.no_entry_reason
        };
        if merges && load(&self.stats.compilation_entries_produced) == 0 && result.is_ok() {
            log::info!("{}", nothing_added_message(&path, written, reason));
        }
        let empty_input = self.stats.empty_input.get().copied();
        let warning = if written == 0 {
            Some(empty_output_message(&drops, empty_input.unwrap_or(reason), self.suggest_no_local_lookups))
        } else {
            if drops.unrecognized > 0 {
                log::warn!("{}", dropped_unrecognized_message(drops.unrecognized));
            }
            if drops.invalid > 0 {
                // The per-entry lines are lost in a long build log; this one comes last.
                log::warn!("{}", dropped_invalid_message(drops.invalid));
            }
            empty_input.map(String::from)
        };

        result.map(|output| output.warning(warning))
    }

    /// Returns the statistics collected during the output pipeline execution.
    pub fn statistics(&self) -> &Arc<OutputStatistics> {
        &self.stats
    }
}

fn nothing_added_message(path: &std::path::Path, kept: usize, reason: &str) -> String {
    let entries = if kept == 1 { "entry" } else { "entries" };
    format!("nothing was added to {} ({reason}); kept {kept} {entries}", path.display())
}

fn dropped_unrecognized_message(count: usize) -> String {
    let entries = if count == 1 {
        "entry of an unrecognized compiler was"
    } else {
        "entries of unrecognized compilers were"
    };
    format!("{count} {entries} dropped; name one in recognize to keep it")
}

/// How many candidate entries were dropped, by cause.
#[derive(Default)]
struct Drops {
    invalid: usize,
    missing: usize,
    missing_directory: usize,
    by_rule: usize,
    unrecognized: usize,
}

/// `reason` says why there was no candidate entry; it is used when none was dropped.
fn empty_output_message(drops: &Drops, reason: &str, suggest_no_local_lookups: bool) -> String {
    let causes: Vec<_> = [
        ("invalid", drops.invalid),
        ("source file missing", drops.missing),
        ("working directory missing", drops.missing_directory),
        ("filter rule", drops.by_rule),
        ("unrecognized compiler", drops.unrecognized),
    ]
    .iter()
    .filter(|(_, count)| *count > 0)
    .map(|(cause, count)| format!("{cause}: {count}"))
    .collect();
    if causes.is_empty() {
        return format!("Compilation database is empty: {reason}");
    }

    let mut message =
        format!("Compilation database is empty: all candidate entries were dropped ({})", causes.join(", "));
    // The drops by a filter rule are not logged one by one.
    if drops.by_rule == 0 {
        message.push_str("; run with RUST_LOG=info to see each one");
    }
    if drops.missing > 0 {
        message.push_str("; set filter.missing_sources: keep to keep entries whose source file is missing");
        if suggest_no_local_lookups {
            message.push_str(", or, when the input comes from another machine, pass --no-local-lookups");
        }
    }
    if drops.unrecognized > 0 {
        message.push_str("; name the compiler in recognize to keep its entries");
    }
    message
}

fn dropped_invalid_message(count: usize) -> String {
    if count == 1 {
        "1 invalid entry was dropped; run with RUST_LOG=info to see it".to_string()
    } else {
        format!("{count} invalid entries were dropped; run with RUST_LOG=info to see each one")
    }
}

/// Represents errors that can occur while creating an output writer.
#[derive(Error, Debug)]
pub enum WriterCreationError {
    #[error("cannot create {0}: {1}")]
    Io(std::path::PathBuf, std::io::Error),
    #[error("cannot read {0}: {1}")]
    Read(std::path::PathBuf, std::io::Error),
    #[error("{0}")]
    Configuration(String),
}

/// Represents errors that can occur while writing output.
#[derive(Error, Debug)]
pub enum WriterError {
    #[error("cannot write {0}: {1}")]
    Io(std::path::PathBuf, SerializationError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use semantic::testing::Item;
    use semantic::{CompilerPass, FileType, PassEffect, Recognized};
    use std::sync::atomic::Ordering;

    fn make_recognized(file: &str) -> Recognized {
        Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec![file]),
            ],
        )
    }

    #[test]
    fn test_output_writer_new_and_write() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let config = config::Main {
            filter: config::Filter { missing_sources: config::MissingSources::Keep, ..Default::default() },
            ..Default::default()
        };

        let writer = OutputWriter::new(&args, &config, ProgramMatcher::new()).unwrap();

        let stats = writer.statistics().clone();

        let commands = vec![make_recognized("main.c"), make_recognized("util.c")];

        writer.write(commands.into_iter()).unwrap().commit().unwrap();

        assert!(output_path.exists());
        let content = std::fs::read_to_string(&output_path).unwrap();
        assert!(content.contains("main.c"));
        assert!(content.contains("util.c"));

        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn test_output_writer_creation_failure() {
        let args = args::BuildSemantic {
            path: std::path::PathBuf::from("/nonexistent/dir/output.json"),
            append: false,
        };
        let config = config::Main::default();

        let result = OutputWriter::new(&args, &config, ProgramMatcher::new());
        assert!(result.is_err());
    }

    #[test]
    fn nothing_added_message_names_the_file_the_count_and_the_reason() {
        let one = nothing_added_message(std::path::Path::new("db.json"), 1, "the build ran no compiler");
        let many =
            nothing_added_message(std::path::Path::new("db.json"), 3, "the input held no compiler call");

        assert_eq!(one, "nothing was added to db.json (the build ran no compiler); kept 1 entry");
        assert_eq!(many, "nothing was added to db.json (the input held no compiler call); kept 3 entries");
    }

    #[test]
    fn empty_output_message_names_the_option_only_when_it_exists() {
        for (invalid, missing) in [(0, 2), (1, 2)] {
            let drops = Drops { invalid, missing, ..Default::default() };
            let with = empty_output_message(&drops, "", true);
            let without = empty_output_message(&drops, "", false);

            assert!(with.contains("--no-local-lookups"), "{invalid}/{missing}: {with}");
            assert!(!without.contains("--no-local-lookups"), "{invalid}/{missing}: {without}");
            assert!(without.contains("filter.missing_sources"), "{invalid}/{missing}: {without}");
        }
    }

    #[test]
    fn empty_output_message_for_a_missing_directory_names_no_option() {
        let result = empty_output_message(&Drops { missing_directory: 2, ..Default::default() }, "", true);

        assert!(result.contains("working directory missing: 2"), "{result}");
        assert!(!result.contains("filter.missing_sources"), "{result}");
        assert!(!result.contains("--no-local-lookups"), "{result}");
    }
}
