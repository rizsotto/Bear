// SPDX-License-Identifier: GPL-3.0-or-later

//! Duplicate entry filtering for the output pipeline.
//!
//! This module provides both the duplicate detection logic and the pipeline writer
//! that uses it. The filter can be configured to use different fields of the
//! compilation database entries to determine if they are duplicates.
//!
//! Detection compares 64-bit hashes (`DefaultHasher`/SipHash) of the configured
//! fields rather than the entries themselves, so memory grows O(n) in unique
//! entries while the stream is processed one entry at a time. A hash collision
//! would silently drop a non-duplicate entry (a false positive); with a 64-bit
//! hash this is negligible for typical databases, and trading that vanishing
//! risk for the simplicity and speed of hashing is intentional.

use crate::config;
use crate::output::clang::Entry;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use thiserror::Error;

// --- Duplicate entry filter ---

#[derive(Debug)]
pub(crate) struct DuplicateEntryFilter {
    /// The fields to use for filtering duplicate entries.
    fields: Vec<config::OutputFields>,
    /// The cache of seen hashes.
    hash_values: HashSet<u64>,
}

impl DuplicateEntryFilter {
    fn unique(&mut self, entry: &Entry) -> bool {
        let hash = self.hash_function(entry);
        if self.hash_values.contains(&hash) {
            return false;
        }
        self.hash_values.insert(hash);
        true
    }

    fn hash_function(&self, entry: &Entry) -> u64 {
        let mut hasher = DefaultHasher::new();
        for field in &self.fields {
            match field {
                config::OutputFields::Directory => entry.directory.hash(&mut hasher),
                config::OutputFields::File => entry.file.hash(&mut hasher),
                config::OutputFields::Arguments => entry.arguments.hash(&mut hasher),
                config::OutputFields::Command => entry.command.hash(&mut hasher),
                config::OutputFields::Output => entry.output.hash(&mut hasher),
            }
        }
        hasher.finish()
    }
}

impl DuplicateEntryFilter {
    /// What duplicate detection says about the entry: `None` keeps it.
    /// A kept entry is remembered, so a later one that matches it is dropped.
    pub(crate) fn dropped_if_duplicate(&mut self, entry: &Entry) -> Option<super::Dropped> {
        if self.unique(entry) {
            return None;
        }
        let names: Vec<&str> = self
            .fields
            .iter()
            .map(|field| match field {
                config::OutputFields::Directory => "directory",
                config::OutputFields::File => "file",
                config::OutputFields::Arguments => "arguments",
                config::OutputFields::Command => "command",
                config::OutputFields::Output => "output",
            })
            .collect();
        Some(super::Dropped::by_setting("filter.duplicates", format!("same {}", names.join(", "))))
    }
}

impl super::EntryFilter for DuplicateEntryFilter {
    fn accept(&mut self, entry: &Entry) -> bool {
        self.unique(entry)
    }
}

#[derive(Error, Debug)]
pub(crate) enum ConfigurationError {
    #[error("filter.duplicates lists a field twice: {0:?}")]
    DuplicateField(config::OutputFields),
    #[error("filter.duplicates cannot hold both command and arguments")]
    CommandAndArgumentsBothSpecified,
    #[error("filter.duplicates is empty; list at least one field")]
    EmptyFieldList,
}

impl TryFrom<Vec<config::OutputFields>> for DuplicateEntryFilter {
    type Error = ConfigurationError;

    fn try_from(fields: Vec<config::OutputFields>) -> Result<Self, Self::Error> {
        if fields.is_empty() {
            return Err(ConfigurationError::EmptyFieldList);
        }
        let mut already_seen = HashSet::new();
        for field in &fields {
            if !already_seen.insert(field) {
                return Err(ConfigurationError::DuplicateField(*field));
            }
        }

        if already_seen.contains(&config::OutputFields::Command)
            && already_seen.contains(&config::OutputFields::Arguments)
        {
            return Err(ConfigurationError::CommandAndArgumentsBothSpecified);
        }

        Ok(DuplicateEntryFilter { fields, hash_values: HashSet::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::writers::filtering::EntryFilter;

    #[test]
    fn test_try_from_success() {
        let config = vec![config::OutputFields::File, config::OutputFields::Directory];

        let result = DuplicateEntryFilter::try_from(config);
        assert!(result.is_ok());
    }

    #[test]
    fn test_try_from_failure_empty_fields() {
        let config = vec![];

        let result = DuplicateEntryFilter::try_from(config);
        assert!(matches!(result, Err(ConfigurationError::EmptyFieldList)));
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_try_from_failure_duplicate_fields() {
        let config = vec![config::OutputFields::File, config::OutputFields::File];

        let result = DuplicateEntryFilter::try_from(config);
        assert!(matches!(result, Err(ConfigurationError::DuplicateField(config::OutputFields::File))));
    }

    #[test]
    fn test_try_from_failure_command_and_arguments() {
        let config = vec![config::OutputFields::Command, config::OutputFields::Arguments];
        let result = DuplicateEntryFilter::try_from(config);
        assert!(matches!(result, Err(ConfigurationError::CommandAndArgumentsBothSpecified)));
    }

    #[test]
    fn test_accept_rejects_duplicates_by_file_and_directory() {
        let config = vec![config::OutputFields::File, config::OutputFields::Directory];
        let mut sut = DuplicateEntryFilter::try_from(config).unwrap();

        let entry1 = Entry::from_arguments_str(
            "/home/user/project/source.c",
            vec!["cc", "-c", "source.c"],
            "/home/user/project",
            Some("/home/user/project/source.o"),
        );
        let entry2 = Entry::from_arguments_str(
            "/home/user/project/source.c",
            vec!["cc", "-c", "-Wall", "source.c"],
            "/home/user/project",
            Some("/home/user/project/source.o"),
        );

        assert!(sut.accept(&entry1));
        assert!(!sut.accept(&entry2));
    }

    #[test]
    fn test_accept_distinguishes_by_output() {
        let config = vec![config::OutputFields::Output];
        let mut sut = DuplicateEntryFilter::try_from(config).unwrap();

        let entry1 = Entry::from_arguments_str(
            "/home/user/project/source.c",
            vec!["cc", "-c", "source.c"],
            "/home/user/project",
            Some("/home/user/project/source.o"),
        );
        let entry2 = Entry::from_arguments_str(
            "/home/user/project/source.c",
            vec!["cc", "-c", "source.c", "-o", "test.o"],
            "/home/user/project",
            Some("/home/user/project/test.o"),
        );

        assert!(sut.accept(&entry1));
        assert!(sut.accept(&entry2));
    }

    #[test]
    fn test_accept_distinguishes_by_arguments() {
        let config = vec![config::OutputFields::Arguments];
        let mut sut = DuplicateEntryFilter::try_from(config).unwrap();

        let entry1 = Entry::from_arguments_str(
            "/home/user/project/source.c",
            vec!["cc", "-c", "source.c"],
            "/home/user/project",
            Some("/home/user/project/source.o"),
        );
        let entry2 = Entry::from_arguments_str(
            "/home/user/project/source.c",
            vec!["cc", "-c", "-Wall", "source.c"],
            "/home/user/project",
            Some("/home/user/project/source.o"),
        );

        assert!(sut.accept(&entry1));
        assert!(sut.accept(&entry2));
    }
}
