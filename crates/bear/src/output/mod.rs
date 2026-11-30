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
pub mod clang;
mod formats;
mod intercept;
mod statistics;
mod writers;

use crate::{args, config};
use std::sync::Arc;
use thiserror::Error;

// Re-export types for convenience.
pub use atomic::AtomicFile;
pub use formats::{SerializationError, SerializationFormat};
pub use intercept::ExecutionEventDatabase;
pub use statistics::OutputStatistics;

/// Represents the output writer for JSON compilation databases.
///
/// The writer handles writing semantic analysis results as JSON compilation databases,
/// with support for deduplication, atomic writes, and appending to existing files.
pub struct OutputWriter {
    writer: writers::SemanticCommandWriter,
    stats: Arc<OutputStatistics>,
    suggest_no_local_lookups: bool,
}

impl TryFrom<(&args::BuildSemantic, &config::Main)> for OutputWriter {
    type Error = WriterCreationError;

    fn try_from(value: (&args::BuildSemantic, &config::Main)) -> Result<Self, Self::Error> {
        let (args, config) = value;
        let stats = OutputStatistics::new();
        let writer = writers::create_pipeline(args, config, Arc::clone(&stats))?;

        Ok(Self { writer, stats, suggest_no_local_lookups: false })
    }
}

impl OutputWriter {
    /// Names `--no-local-lookups` in the empty-output error. Set it only for
    /// the modes that accept the option.
    pub fn suggesting_no_local_lookups(mut self, suggest: bool) -> Self {
        self.suggest_no_local_lookups = suggest;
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
        let result = self.writer.write(semantics);

        // Log pipeline statistics
        log::info!("{}", self.stats);

        // If nothing was written and entries were dropped as invalid or for a
        // missing source file, surface that as one ERROR so the empty
        // compilation database is never silent. The per-entry logs explain
        // individual drops; this one explains the shape of the whole output.
        let load =
            |counter: &std::sync::atomic::AtomicUsize| counter.load(std::sync::atomic::Ordering::Relaxed);
        let written = load(&self.stats.entries_written);
        let invalid = load(&self.stats.entries_dropped_invalid);
        let missing = load(&self.stats.entries_dropped_missing_source);
        let filtered = load(&self.stats.entries_filtered_by_source);
        if written == 0 && (invalid > 0 || (missing > 0 && missing == filtered)) {
            log::error!("{}", empty_output_message(invalid, missing, self.suggest_no_local_lookups));
        }

        result
    }

    /// Returns the statistics collected during the output pipeline execution.
    pub fn statistics(&self) -> &Arc<OutputStatistics> {
        &self.stats
    }
}

fn empty_output_message(invalid: usize, missing: usize, suggest_no_local_lookups: bool) -> String {
    let other_machine = if suggest_no_local_lookups {
        ", or, when the input comes from another machine, pass --no-local-lookups"
    } else {
        ""
    };
    match (invalid > 0, missing > 0) {
        (true, false) => format!(
            "Compilation database is empty: all {invalid} candidate entries were dropped as invalid; see WARN log lines above for per-entry reasons"
        ),
        (false, _) => format!(
            "Compilation database is empty: all {missing} candidate entries were dropped because their source file is missing; set sources.only_existing_files to false to keep them{other_machine}"
        ),
        (true, true) => format!(
            "Compilation database is empty: all candidate entries were dropped (invalid: {invalid}, source file missing: {missing}); see WARN log lines above for per-entry reasons, and set sources.only_existing_files to false to keep entries whose source file is missing{other_machine}"
        ),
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

    fn make_compile_command(file: &str) -> Recognized {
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
    fn test_output_writer_try_from_and_write() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let config = config::Main {
            sources: config::SourceFilter { only_existing_files: false, ..Default::default() },
            ..Default::default()
        };

        let writer = OutputWriter::try_from((&args, &config)).unwrap();

        let stats = writer.statistics().clone();

        let commands = vec![make_compile_command("main.c"), make_compile_command("util.c")];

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

        let result = OutputWriter::try_from((&args, &config));
        assert!(result.is_err());
    }

    #[test]
    fn empty_output_message_names_the_option_only_when_it_exists() {
        for (invalid, missing) in [(0, 2), (1, 2)] {
            let with = empty_output_message(invalid, missing, true);
            let without = empty_output_message(invalid, missing, false);

            assert!(with.contains("--no-local-lookups"), "{invalid}/{missing}: {with}");
            assert!(!without.contains("--no-local-lookups"), "{invalid}/{missing}: {without}");
            assert!(without.contains("sources.only_existing_files"), "{invalid}/{missing}: {without}");
        }
    }
}
