// SPDX-License-Identifier: GPL-3.0-or-later

//! Source filtering for the output pipeline.
//!
//! This module provides the source file filter and the pipeline writer that
//! uses it.
//!
//! ## Missing-source check
//!
//! When `filter.missing_sources` is `drop`, an entry whose source file is
//! missing from the file system is dropped. A relative `file` is resolved
//! against the entry's `directory`. A file that cannot be checked (for
//! example, access denied on a parent directory) counts as missing.
//!
//! The include and exclude source lists (`filter.sources`) are not read yet
//! (bear-7lb.5): the loader rejects a non-empty list.

use crate::config::MissingSources;
use crate::output::clang::Entry;
use crate::output::statistics::OutputStatistics;
use std::sync::Arc;
use std::sync::atomic::Ordering;

// --- Source entry filter ---

/// A filter that drops the entries whose source file is missing.
#[derive(Debug)]
pub(crate) struct SourceEntryFilter {
    missing_sources: MissingSources,
    /// Where drops by the missing-source check are counted, when wired to a pipeline.
    stats: Option<Arc<OutputStatistics>>,
}

impl From<MissingSources> for SourceEntryFilter {
    fn from(missing_sources: MissingSources) -> Self {
        SourceEntryFilter { missing_sources, stats: None }
    }
}

impl SourceEntryFilter {
    /// Counts the entries dropped by the missing-source check in `stats`.
    pub(crate) fn with_statistics(mut self, stats: Arc<OutputStatistics>) -> Self {
        self.stats = Some(stats);
        self
    }

    /// Checks that the source file exists.
    ///
    /// An error from the file system counts as missing: a file that cannot be
    /// checked cannot be read by the compiler or by clangd either.
    fn source_not_missing(&self, entry: &Entry) -> bool {
        if self.missing_sources == MissingSources::Keep {
            return true;
        }
        let path = entry.directory.join(&entry.file);
        let present = path.try_exists().unwrap_or(false);
        if !present {
            log::info!("Dropping entry whose source file is missing: {}", path.display());
            if let Some(stats) = &self.stats {
                stats.entries_dropped_missing_source.fetch_add(1, Ordering::Relaxed);
            }
        }
        present
    }
}

impl super::EntryFilter for SourceEntryFilter {
    fn accept(&mut self, entry: &Entry) -> bool {
        self.source_not_missing(entry)
    }
}

// Requirements: output-missing-source-filter
#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::writers::filtering::EntryFilter;
    use std::path::Path;
    use tempfile::TempDir;

    fn filter_with(missing_sources: MissingSources) -> SourceEntryFilter {
        SourceEntryFilter::from(missing_sources)
    }

    fn entry(file: &str, directory: &Path) -> Entry {
        Entry::from_arguments_str(file, vec!["gcc", "-c"], directory.to_str().unwrap(), None)
    }

    fn project() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/existing.c"), "").unwrap();
        dir
    }

    // Requirements: output-missing-source-filter
    #[test]
    fn test_missing_source_check() {
        struct Case {
            name: &'static str,
            missing_sources: MissingSources,
            file: &'static str,
            absolute: bool,
            expected: bool,
        }

        let cases = vec![
            Case {
                name: "existing absolute file is kept",
                missing_sources: MissingSources::Drop,
                file: "src/existing.c",
                absolute: true,
                expected: true,
            },
            Case {
                name: "missing absolute file is dropped",
                missing_sources: MissingSources::Drop,
                file: "src/missing.c",
                absolute: true,
                expected: false,
            },
            Case {
                name: "existing relative file is resolved against the directory",
                missing_sources: MissingSources::Drop,
                file: "src/existing.c",
                absolute: false,
                expected: true,
            },
            Case {
                name: "missing relative file is dropped",
                missing_sources: MissingSources::Drop,
                file: "src/missing.c",
                absolute: false,
                expected: false,
            },
            Case {
                name: "path through a regular file is dropped",
                missing_sources: MissingSources::Drop,
                file: "src/existing.c/missing.c",
                absolute: true,
                expected: false,
            },
            Case {
                name: "option off keeps a missing file",
                missing_sources: MissingSources::Keep,
                file: "src/missing.c",
                absolute: true,
                expected: true,
            },
        ];

        for case in cases {
            let dir = project();
            let mut sut = filter_with(case.missing_sources);
            let file = if case.absolute {
                dir.path().join(case.file).to_str().unwrap().to_string()
            } else {
                case.file.to_string()
            };

            let result = sut.accept(&entry(&file, dir.path()));

            assert_eq!(result, case.expected, "case: {}", case.name);
        }
    }

    // Requirements: output-missing-source-filter
    #[cfg(unix)]
    #[test]
    fn test_unreadable_parent_drops_the_entry() {
        use std::os::unix::fs::PermissionsExt;
        let dir = project();
        let locked = dir.path().join("src");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let denied = locked.join("existing.c").try_exists().is_err();
        let mut sut = filter_with(MissingSources::Drop);

        let result = sut.accept(&entry("src/existing.c", dir.path()));

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Root bypasses permissions: the file is found, so the check proves nothing.
        if denied {
            assert!(!result);
        }
    }
}
