// SPDX-License-Identifier: GPL-3.0-or-later

//! Statistics collection for the output pipeline.
//!
//! This module provides a centralized statistics structure that tracks metrics
//! across all stages of the output pipeline. Each writer in the chain updates
//! its specific field(s) as entries flow through, enabling comprehensive
//! visibility into the pipeline's behavior.
//!
//! # Usage
//!
//! Create a shared `OutputStatistics` instance and pass it to each writer
//! during pipeline construction. After processing completes, the statistics
//! can be logged to provide insight into how entries were transformed,
//! filtered, or deduplicated at each stage.

use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// Statistics collected during the output pipeline execution.
///
/// Each writer in the chain updates its specific field(s) using atomic
/// operations, allowing for lock-free updates as entries flow through.
///
/// # Fields by Writer
///
/// - **ConverterClangOutputWriter**: `semantic_commands_received`, `compilation_entries_produced`,
///   `entries_dropped_missing_directory`
/// - **AppendClangOutputWriter**: `entries_read_from_existing`, `entries_dropped_invalid_existing`
/// - **UniqueOutputWriter**: `duplicates_detected`
/// - **ToolFilterOutputWriter**: `entries_filtered_by_tool`
/// - **SourceFilterOutputWriter**: `entries_filtered_by_source`, and
///   `entries_dropped_missing_source` for the existence check
/// - **HeaderEntrySynthesizer**: entries_synthesized
/// - **ValidatingOutputWriter**: `entries_dropped_invalid`
/// - **ClangOutputWriter**: `entries_written`
#[derive(Debug, Default)]
pub struct OutputStatistics {
    /// Number of semantic commands received by the converter.
    pub semantic_commands_received: AtomicUsize,

    /// Number of recognized compiler calls, those that compile nothing included.
    pub compiler_calls: AtomicUsize,

    /// Set by the reader of an input that turned out to be empty: what it did not find.
    pub empty_input: OnceLock<&'static str>,

    /// Number of compilation database entries produced by the converter.
    pub compilation_entries_produced: AtomicUsize,

    /// Number of entries read from a compilation database: the existing output when
    /// appending, or an input of `rewrite`.
    pub entries_read_from_existing: AtomicUsize,

    /// Number of invalid entries skipped while reading a compilation database.
    pub entries_dropped_invalid_existing: AtomicUsize,

    /// Number of duplicate entries detected and removed.
    pub duplicates_detected: AtomicUsize,

    /// Number of database entries dropped because their compiler is not recognized.
    pub entries_dropped_unrecognized: AtomicUsize,

    /// Number of entries dropped because their tool is excluded.
    pub entries_filtered_by_tool: AtomicUsize,

    /// Number of entries filtered out based on source file location rules.
    pub entries_filtered_by_source: AtomicUsize,

    /// Number of entries dropped because their source file is missing.
    /// These are also counted in `entries_filtered_by_source`.
    pub entries_dropped_missing_source: AtomicUsize,

    /// Number of header entries synthesized from a donor translation unit.
    pub entries_synthesized: AtomicUsize,

    /// Number of entries dropped because their working directory could not be resolved.
    pub entries_dropped_missing_directory: AtomicUsize,

    /// Number of new entries dropped because they failed validation.
    pub entries_dropped_invalid: AtomicUsize,

    /// Total number of entries written to the final output file.
    pub entries_written: AtomicUsize,
}

impl OutputStatistics {
    /// Creates a new `OutputStatistics` instance wrapped in an `Arc` for sharing.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

impl fmt::Display for OutputStatistics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let semantic = self.semantic_commands_received.load(Ordering::Relaxed);
        let produced = self.compilation_entries_produced.load(Ordering::Relaxed);
        let from_existing = self.entries_read_from_existing.load(Ordering::Relaxed);
        let invalid_existing = self.entries_dropped_invalid_existing.load(Ordering::Relaxed);
        let duplicates = self.duplicates_detected.load(Ordering::Relaxed);
        let by_tool = self.entries_filtered_by_tool.load(Ordering::Relaxed);
        let filtered = self.entries_filtered_by_source.load(Ordering::Relaxed);
        let missing = self.entries_dropped_missing_source.load(Ordering::Relaxed);
        let synthesized = self.entries_synthesized.load(Ordering::Relaxed);
        let missing_directory = self.entries_dropped_missing_directory.load(Ordering::Relaxed);
        let dropped_invalid = self.entries_dropped_invalid.load(Ordering::Relaxed);
        let written = self.entries_written.load(Ordering::Relaxed);

        writeln!(f, "Output pipeline:")?;
        writeln!(f, "  semantic events: {}", semantic)?;
        writeln!(f, "  current entries: {}", produced)?;
        writeln!(f, "  previous entries: {} (invalid, dropped: {})", from_existing, invalid_existing)?;
        writeln!(f, "  filtered entries by duplicate: {}", duplicates)?;
        writeln!(f, "  filtered entries by tool: {}", by_tool)?;
        writeln!(f, "  filtered entries by source: {} (source file missing: {})", filtered, missing)?;
        writeln!(f, "  synthesized header entries: {}", synthesized)?;
        writeln!(f, "  dropped entries (missing working directory): {}", missing_directory)?;
        writeln!(f, "  dropped entries (invalid): {}", dropped_invalid)?;
        write!(f, "  total entries written: {}", written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_creates_arc() {
        let stats = OutputStatistics::new();
        assert_eq!(stats.semantic_commands_received.load(Ordering::Relaxed), 0);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn test_display_format() {
        let stats = OutputStatistics::new();
        stats.semantic_commands_received.store(20, Ordering::Relaxed);
        stats.compilation_entries_produced.store(15, Ordering::Relaxed);
        stats.entries_read_from_existing.store(5, Ordering::Relaxed);
        stats.entries_dropped_invalid_existing.store(2, Ordering::Relaxed);
        stats.duplicates_detected.store(3, Ordering::Relaxed);
        stats.entries_filtered_by_tool.store(6, Ordering::Relaxed);
        stats.entries_filtered_by_source.store(2, Ordering::Relaxed);
        stats.entries_dropped_missing_source.store(1, Ordering::Relaxed);
        stats.entries_synthesized.store(4, Ordering::Relaxed);
        stats.entries_dropped_missing_directory.store(3, Ordering::Relaxed);
        stats.entries_dropped_invalid.store(1, Ordering::Relaxed);
        stats.entries_written.store(10, Ordering::Relaxed);

        let output = format!("{}", stats);
        assert!(output.contains("Output pipeline:"));
        assert!(output.contains("semantic events: 20"));
        assert!(output.contains("current entries: 15"));
        assert!(output.contains("previous entries: 5 (invalid, dropped: 2)"));
        assert!(output.contains("filtered entries by duplicate: 3"));
        assert!(output.contains("filtered entries by tool: 6"));
        assert!(output.contains("filtered entries by source: 2 (source file missing: 1)"));
        assert!(output.contains("synthesized header entries: 4"));
        assert!(output.contains("dropped entries (missing working directory): 3"));
        assert!(output.contains("dropped entries (invalid): 1"));
        assert!(output.contains("total entries written: 10"));
    }

    #[test]
    fn test_atomic_updates_from_multiple_references() {
        let stats = OutputStatistics::new();
        let stats_clone = Arc::clone(&stats);

        stats.semantic_commands_received.fetch_add(5, Ordering::Relaxed);
        stats_clone.semantic_commands_received.fetch_add(3, Ordering::Relaxed);

        assert_eq!(stats.semantic_commands_received.load(Ordering::Relaxed), 8);
    }
}
