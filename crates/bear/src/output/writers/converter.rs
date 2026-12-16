// SPDX-License-Identifier: GPL-3.0-or-later

use super::IteratorWriter;
use crate::config;
use crate::output::SerializationError;
use crate::output::clang;
use crate::output::statistics::OutputStatistics;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Converts `semantic::Recognized` instances into compilation database `Entry` objects,
/// tracking pipeline statistics.
pub(crate) struct ConverterClangOutputWriter<T: IteratorWriter<clang::Entry>> {
    converter: clang::EntryConverter,
    writer: T,
    stats: Arc<OutputStatistics>,
}

impl<T: IteratorWriter<clang::Entry>> ConverterClangOutputWriter<T> {
    pub(crate) fn new(writer: T, entry: &config::Entry, stats: Arc<OutputStatistics>) -> Self {
        Self { converter: clang::EntryConverter::new(entry.clone()), writer, stats }
    }
}

impl<T: IteratorWriter<clang::Entry>> IteratorWriter<semantic::Recognized> for ConverterClangOutputWriter<T> {
    fn write(self, semantics: impl Iterator<Item = semantic::Recognized>) -> Result<(), SerializationError> {
        let stats = Arc::clone(&self.stats);

        let dropped_stats = Arc::clone(&self.stats);
        let entries = semantics.flat_map(move |cmd| match self.converter.try_convert(&cmd) {
            Ok(entries) => entries,
            Err(unresolved) => {
                // Counted like a validation drop, so the run summary and the
                // all-dropped error cover it too.
                let dropped = unresolved.files.len();
                dropped_stats.compilation_entries_produced.fetch_add(dropped, Ordering::Relaxed);
                dropped_stats.entries_dropped_missing_directory.fetch_add(dropped, Ordering::Relaxed);
                for file in &unresolved.files {
                    log::info!(
                        "Dropping compilation database entry for file {:?}: cannot resolve directory {:?}: {}",
                        file,
                        unresolved.directory,
                        unresolved.reason
                    );
                }
                vec![]
            }
        });
        let counted_entries = entries.inspect(move |_| {
            stats.compilation_entries_produced.fetch_add(1, Ordering::Relaxed);
        });

        self.writer.write(counted_entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::statistics::OutputStatistics;
    use crate::output::writers::fixtures::CollectingWriter;
    use semantic::testing::Item;
    use semantic::{CompilerPass, FileType, PassEffect, Recognized};
    use std::path::PathBuf;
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

    fn make_preprocessing_command() -> Recognized {
        Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Preprocessing)), vec!["-E"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
            ],
        )
    }

    fn make_link_only_command() -> Recognized {
        Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![(Item::Input(FileType::Object), vec!["main.o"]), (Item::Output, vec!["-o", "program"])],
        )
    }

    #[test]
    fn test_statistics_counting_compile_commands() {
        let stats = OutputStatistics::new();
        let (writer, collected) = CollectingWriter::new();
        let format = config::Entry::default();
        let sut = ConverterClangOutputWriter::new(writer, &format, Arc::clone(&stats));

        let commands =
            vec![make_recognized("file1.c"), make_recognized("file2.c"), make_recognized("file3.c")];

        sut.write(commands.into_iter()).unwrap();

        assert_eq!(stats.compilation_entries_produced.load(Ordering::Relaxed), 3);

        let entries = collected.lock().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].file, PathBuf::from("file1.c"));
        assert_eq!(entries[1].file, PathBuf::from("file2.c"));
        assert_eq!(entries[2].file, PathBuf::from("file3.c"));
    }

    #[test]
    fn test_statistics_counting_preprocessing_and_link_only() {
        let stats = OutputStatistics::new();
        let (writer, _collected) = CollectingWriter::new();
        let format = config::Entry::default();
        let sut = ConverterClangOutputWriter::new(writer, &format, Arc::clone(&stats));

        let commands = vec![make_preprocessing_command(), make_link_only_command()];

        sut.write(commands.into_iter()).unwrap();

        assert_eq!(stats.compilation_entries_produced.load(Ordering::Relaxed), 0);
    }

    // Requirements: output-path-format, output-json-compilation-database
    #[test]
    fn test_unresolvable_directory_counts_each_entry_as_dropped() {
        let stats = OutputStatistics::new();
        let (writer, collected) = CollectingWriter::new();
        let format = config::Entry {
            paths: config::Paths {
                directory: config::PathResolver::Canonical,
                file: config::PathResolver::AsIs,
                remap: vec![],
            },
            ..config::Entry::default()
        };
        let sut = ConverterClangOutputWriter::new(writer, &format, Arc::clone(&stats));
        let command = Recognized::from_strings(
            "/nonexistent/bear/working/dir",
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["a.c"]),
                (Item::Input(FileType::Source), vec!["b.c"]),
            ],
        );

        sut.write(std::iter::once(command)).unwrap();

        assert!(collected.lock().unwrap().is_empty());
        assert_eq!(stats.entries_dropped_missing_directory.load(Ordering::Relaxed), 2);
        assert_eq!(stats.compilation_entries_produced.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn test_statistics_counting_empty_input() {
        let stats = OutputStatistics::new();
        let (writer, _collected) = CollectingWriter::new();
        let format = config::Entry::default();
        let sut = ConverterClangOutputWriter::new(writer, &format, Arc::clone(&stats));

        sut.write(std::iter::empty()).unwrap();

        assert_eq!(stats.compilation_entries_produced.load(Ordering::Relaxed), 0);
    }
}
