// SPDX-License-Identifier: GPL-3.0-or-later

//! Entry filtering for the output pipeline.
//!
//! This module provides the [`EntryFilter`] trait and a generic
//! [`FilteredOutputWriter`] that removes entries from the stream based on
//! pluggable filter implementations (tools, missing sources, duplicate detection).

pub(crate) mod source;
pub(crate) mod tools;
pub(crate) mod unique;

use super::IteratorWriter;
use crate::output::SerializationError;
use crate::output::clang::Entry;
use crate::output::statistics::OutputStatistics;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) use source::SourceEntryFilter;
pub(crate) use tools::ToolEntryFilter;
pub(crate) use unique::DuplicateEntryFilter;

/// What dropped an entry: a configuration key, and the rule value that
/// matched or the reason for a setting that decided.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dropped {
    pub(crate) key: &'static str,
    pub(crate) rule: Option<String>,
    pub(crate) reason: Option<String>,
}

impl Dropped {
    pub(crate) fn by_rule(key: &'static str, rule: &str) -> Self {
        Self { key, rule: Some(rule.to_string()), reason: None }
    }

    pub(crate) fn by_setting(key: &'static str, reason: impl Into<String>) -> Self {
        Self { key, rule: None, reason: Some(reason.into()) }
    }
}

impl std::fmt::Display for Dropped {
    /// `dropped by <key> "<value>"`, or `dropped by <key> (<reason>)`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "dropped by {}", self.key)?;
        match (&self.rule, &self.reason) {
            (Some(rule), _) => write!(f, " \"{rule}\""),
            (None, Some(reason)) => write!(f, " ({reason})"),
            (None, None) => Ok(()),
        }
    }
}

/// A trait for filtering compilation database entries.
///
/// Implementations decide whether an entry should be kept or removed from the
/// output pipeline. Uses `&mut self` to support stateful filters (e.g. dedup).
pub(crate) trait EntryFilter {
    fn accept(&mut self, entry: &Entry) -> bool;
}

/// A generic pipeline writer that filters entries using an [`EntryFilter`]
/// and delegates to an inner writer.
pub(crate) struct FilteredOutputWriter<T: IteratorWriter<Entry>, F: EntryFilter> {
    writer: T,
    filter: F,
    stats: Arc<OutputStatistics>,
    rejected_counter: fn(&OutputStatistics) -> &AtomicUsize,
}

impl<T: IteratorWriter<Entry>, F: EntryFilter> FilteredOutputWriter<T, F> {
    pub(crate) fn new(
        writer: T,
        filter: F,
        stats: Arc<OutputStatistics>,
        rejected_counter: fn(&OutputStatistics) -> &AtomicUsize,
    ) -> Self {
        Self { writer, filter, stats, rejected_counter }
    }
}

impl<T: IteratorWriter<Entry>, F: EntryFilter> IteratorWriter<Entry> for FilteredOutputWriter<T, F> {
    fn write(self, entries: impl Iterator<Item = Entry>) -> Result<(), SerializationError> {
        let mut filter = self.filter;
        let stats = Arc::clone(&self.stats);
        let rejected_counter = self.rejected_counter;

        let filtered_entries = entries.filter(move |entry| {
            let accepted = filter.accept(entry);
            if !accepted {
                rejected_counter(&stats).fetch_add(1, Ordering::Relaxed);
            }
            accepted
        });

        self.writer.write(filtered_entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::output::statistics::OutputStatistics;
    use crate::output::writers::fixtures::CollectingWriter;
    use std::sync::atomic::Ordering;

    #[test]
    fn test_filtered_writer_deduplicates_entries() {
        let stats = OutputStatistics::new();
        let (writer, collected) = CollectingWriter::new();
        let filter =
            DuplicateEntryFilter::try_from(vec![config::OutputFields::File, config::OutputFields::Directory])
                .unwrap();

        let sut = FilteredOutputWriter::new(writer, filter, Arc::clone(&stats), |s| &s.duplicates_detected);

        let entries = vec![
            Entry::from_arguments_str("file1.c", vec!["gcc", "-c"], "/project", None),
            Entry::from_arguments_str("file1.c", vec!["gcc", "-c", "-Wall"], "/project", None),
            Entry::from_arguments_str("file2.c", vec!["gcc", "-c"], "/project", None),
            Entry::from_arguments_str("file1.c", vec!["gcc", "-c", "-O2"], "/project", None),
        ];

        sut.write(entries.into_iter()).unwrap();

        let result = collected.lock().unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].file, std::path::PathBuf::from("file1.c"));
        assert_eq!(result[1].file, std::path::PathBuf::from("file2.c"));
        assert_eq!(stats.duplicates_detected.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn test_filtered_writer_filters_by_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("present.c"), "").unwrap();
        let project = dir.path().to_str().unwrap();
        let stats = OutputStatistics::new();
        let (writer, collected) = CollectingWriter::new();
        let filter = SourceEntryFilter::from(config::MissingSources::Drop);

        let sut =
            FilteredOutputWriter::new(writer, filter, Arc::clone(&stats), |s| &s.entries_filtered_by_source);

        let entries = vec![
            Entry::from_arguments_str("present.c", vec!["gcc", "-c"], project, None),
            Entry::from_arguments_str("gone.c", vec!["gcc", "-c"], project, None),
        ];

        sut.write(entries.into_iter()).unwrap();

        let result = collected.lock().unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].file, std::path::PathBuf::from("present.c"));
        assert_eq!(stats.entries_filtered_by_source.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn test_filtered_writer_preserves_order() {
        let stats = OutputStatistics::new();
        let (writer, collected) = CollectingWriter::new();
        let filter = DuplicateEntryFilter::try_from(vec![config::OutputFields::File]).unwrap();

        let sut = FilteredOutputWriter::new(writer, filter, Arc::clone(&stats), |s| &s.duplicates_detected);

        let entries = vec![
            Entry::from_arguments_str("c.c", vec!["gcc", "-c"], "/project", None),
            Entry::from_arguments_str("a.c", vec!["gcc", "-c"], "/project", None),
            Entry::from_arguments_str("b.c", vec!["gcc", "-c"], "/project", None),
        ];

        sut.write(entries.into_iter()).unwrap();

        let result = collected.lock().unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].file, std::path::PathBuf::from("c.c"));
        assert_eq!(result[1].file, std::path::PathBuf::from("a.c"));
        assert_eq!(result[2].file, std::path::PathBuf::from("b.c"));
    }
}
