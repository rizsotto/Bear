// SPDX-License-Identifier: GPL-3.0-or-later

//! Output writer pipeline for compilation databases.
//!
//! This module provides a composable pipeline of writers that transform,
//! filter, and serialize compilation database entries. Each writer
//! implements the `IteratorWriter` trait and wraps an inner writer,
//! forming a chain of responsibility.
//!
//! The [`create_pipeline`] function assembles the full writer stack from
//! configuration and returns an opaque writer that accepts semantic commands.

mod append;
mod converter;
mod file;
mod filtering;
mod stdout;
mod synthesis;
mod validating;

use super::statistics::OutputStatistics;
use super::{AtomicFile, SerializationError, WriterCreationError, WriterError};
use crate::args::is_stdio;
use crate::{args, config};
use std::path::PathBuf;
use std::sync::Arc;

use append::AppendClangOutputWriter;
use converter::ConverterClangOutputWriter;
use file::ClangOutputWriter;
use filtering::{DuplicateEntryFilter, FilteredOutputWriter, SourceEntryFilter};
use stdout::ClangStdoutOutputWriter;
use synthesis::HeaderEntrySynthesizer;
use validating::ValidatingOutputWriter;

/// A trait representing a writer for iterator type `T`.
///
/// This trait is implemented by types that can consume an iterator of type `T`
/// and write its elements to some output. The writing process may succeed or fail,
/// returning either `()` on success or an error.
pub(crate) trait IteratorWriter<T> {
    /// Writes the iterator as a sequence of elements.
    ///
    /// Consumes the iterator and returns either nothing on success or an error.
    ///
    /// The error carries no path: the writers do not know which file they
    /// end up in, so the caller adds it.
    fn write(self, items: impl Iterator<Item = T>) -> Result<(), SerializationError>;
}

/// The shared validating/deduplicating/synthesizing/source-filtering stack
/// that sits between a base writer and the final format converter. Both the
/// file pipeline and the stdout pipeline build this identically, so
/// filtering and formatting behave the same regardless of the sink.
type FilteredStack<Base> = FilteredOutputWriter<
    HeaderEntrySynthesizer<FilteredOutputWriter<ValidatingOutputWriter<Base>, DuplicateEntryFilter>>,
    SourceEntryFilter,
>;

/// The assembled writer pipeline type for Clang compilation databases
/// written to a file: optional append, then the write to the temp file of
/// an [`AtomicFile`].
type ClangWriterStack = ConverterClangOutputWriter<AppendClangOutputWriter<FilteredStack<ClangOutputWriter>>>;

/// The assembled writer pipeline type for Clang compilation databases
/// streamed to standard output: no atomic file and no append, since
/// neither is possible on a stream.
type ClangWriterStdoutStack = ConverterClangOutputWriter<FilteredStack<ClangStdoutOutputWriter>>;

/// The concrete pipeline behind [`SemanticCommandWriter`].
///
/// A plain trait object is not an option here: `IteratorWriter::write` takes
/// a generic `impl Iterator` parameter, which makes the trait non-object-safe.
/// An enum over the two concrete pipeline shapes is the direct alternative.
enum Pipeline {
    File(ClangWriterStack),
    Stdout(ClangWriterStdoutStack),
}

/// An opaque writer that accepts semantic commands and produces a compilation database.
///
/// This struct hides the concrete pipeline type from consumers. Use [`create_pipeline`]
/// to construct one.
pub(crate) struct SemanticCommandWriter {
    inner: Pipeline,
    path: PathBuf,
    output: AtomicFile,
}

impl SemanticCommandWriter {
    /// Writes semantic commands through the pipeline.
    ///
    /// Returns the output to commit. On error the output is dropped, which
    /// rolls it back, and the error names the output path.
    pub(crate) fn write(
        self,
        semantics: impl Iterator<Item = semantic::Recognized>,
    ) -> Result<AtomicFile, WriterError> {
        let Self { inner, path, output } = self;
        match inner {
            Pipeline::File(writer) => writer.write(semantics),
            Pipeline::Stdout(writer) => writer.write(semantics),
        }
        .map_err(|err| WriterError::Io(path, err))?;
        Ok(output)
    }
}

/// Builds the shared validating/deduplicating/synthesizing/source-filtering
/// stack on top of `base_writer`. Used by both the file and stdout branches
/// of [`create_pipeline`] so dedup, header synthesis, and source filtering
/// behave identically regardless of the sink.
fn build_filtered_stack<Base: IteratorWriter<crate::output::clang::Entry>>(
    base_writer: Base,
    config: &config::Main,
    stats: Arc<OutputStatistics>,
) -> Result<FilteredStack<Base>, WriterCreationError> {
    let validating_writer = ValidatingOutputWriter::new(base_writer, Arc::clone(&stats));
    let duplicate_filter = DuplicateEntryFilter::try_from(config.duplicates.clone())
        .map_err(|err| WriterCreationError::Configuration(err.to_string()))?;
    let unique_writer =
        FilteredOutputWriter::new(validating_writer, duplicate_filter, Arc::clone(&stats), |s| {
            &s.duplicates_detected
        });
    let synthesizer = HeaderEntrySynthesizer::new(unique_writer, config.headers.clone(), Arc::clone(&stats));
    let source_filter_writer = FilteredOutputWriter::new(
        synthesizer,
        SourceEntryFilter::from(config.sources.clone()).with_statistics(Arc::clone(&stats)),
        Arc::clone(&stats),
        |s| &s.entries_filtered_by_source,
    );

    Ok(source_filter_writer)
}

/// Assembles the full output writer pipeline from configuration.
///
/// When `args.path` is the `-` sentinel, the pipeline streams the
/// compilation database to standard output instead of a file: the atomic
/// file and the append step are skipped, since neither applies
/// to a stream (see [`ClangWriterStdoutStack`]). `--append` combined with
/// `-` is rejected up front, since appending to a stream is impossible.
///
/// Otherwise the pipeline processes semantic commands through the following
/// stages:
/// 1. Convert semantic commands to compilation database entries
/// 2. Append entries from an existing database (if configured)
/// 3. Source file path filtering
/// 4. Header entry synthesis (if configured; clones a donor translation
///    unit's arguments onto sibling header files)
/// 5. Duplicate entry filtering
/// 6. Entry validation (drop invalid entries with a warning; earlier filters
///    never see an entry that will be dropped here)
/// 7. Serialization to the temp file of an [`AtomicFile`], which the caller
///    commits once the run succeeded
pub(crate) fn create_pipeline(
    args: &args::BuildSemantic,
    config: &config::Main,
    stats: Arc<OutputStatistics>,
) -> Result<SemanticCommandWriter, WriterCreationError> {
    if is_stdio(&args.path) {
        if args.append {
            return Err(WriterCreationError::Configuration("cannot append to standard output".to_string()));
        }

        let base_writer = ClangStdoutOutputWriter::new(Arc::clone(&stats));
        let source_filter_writer = build_filtered_stack(base_writer, config, Arc::clone(&stats))?;
        let formatted_writer =
            ConverterClangOutputWriter::new(source_filter_writer, &config.format, Arc::clone(&stats));

        return Ok(SemanticCommandWriter {
            inner: Pipeline::Stdout(formatted_writer),
            path: PathBuf::from("standard output"),
            output: AtomicFile::none(),
        });
    }

    let final_path = &args.path;

    let (output, file) = AtomicFile::create(final_path)?;
    let base_writer = ClangOutputWriter::new(file, Arc::clone(&stats));
    let source_filter_writer = build_filtered_stack(base_writer, config, Arc::clone(&stats))?;
    let append_writer =
        AppendClangOutputWriter::new(source_filter_writer, final_path, args.append, Arc::clone(&stats))?;
    let formatted_writer = ConverterClangOutputWriter::new(append_writer, &config.format, Arc::clone(&stats));

    Ok(SemanticCommandWriter { inner: Pipeline::File(formatted_writer), path: final_path.clone(), output })
}

#[cfg(test)]
mod fixtures {
    use super::{IteratorWriter, SerializationError};

    /// A test writer that collects all entries into a shared vector.
    ///
    /// This allows tests to verify exactly which entries pass through a writer
    /// pipeline, including their contents and ordering. When inspection is not
    /// needed, simply ignore the collected vector.
    pub(crate) struct CollectingWriter {
        pub collected: std::sync::Arc<std::sync::Mutex<Vec<crate::output::clang::Entry>>>,
    }

    impl CollectingWriter {
        pub fn new() -> (Self, std::sync::Arc<std::sync::Mutex<Vec<crate::output::clang::Entry>>>) {
            let collected = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            (Self { collected: std::sync::Arc::clone(&collected) }, collected)
        }
    }

    impl IteratorWriter<crate::output::clang::Entry> for CollectingWriter {
        fn write(
            self,
            entries: impl Iterator<Item = crate::output::clang::Entry>,
        ) -> Result<(), SerializationError> {
            let mut collected = self.collected.lock().unwrap();
            collected.extend(entries);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use semantic::testing::Item;
    use semantic::{CompilerPass, FileType, PassEffect, Recognized};
    use std::sync::atomic::Ordering;

    fn make_compile_command(file: &str) -> semantic::Recognized {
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
    fn test_create_pipeline_writes_entries() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = config::Main {
            sources: config::SourceFilter { only_existing_files: false, ..Default::default() },
            ..Default::default()
        };
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, Arc::clone(&stats)).unwrap();

        let commands = vec![make_compile_command("file1.c"), make_compile_command("file2.c")];

        pipeline.write(commands.into_iter()).unwrap().commit().unwrap();

        assert!(output_path.exists());
        let content = std::fs::read_to_string(&output_path).unwrap();
        assert!(content.contains("file1.c"));
        assert!(content.contains("file2.c"));

        assert_eq!(stats.compilation_entries_produced.load(Ordering::Relaxed), 2);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 2);
        assert_eq!(stats.duplicates_detected.load(Ordering::Relaxed), 0);
        assert_eq!(stats.entries_filtered_by_source.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn test_create_pipeline_deduplicates_entries() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = config::Main {
            sources: config::SourceFilter { only_existing_files: false, ..Default::default() },
            ..Default::default()
        };
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, Arc::clone(&stats)).unwrap();

        let commands = vec![
            make_compile_command("file1.c"),
            make_compile_command("file1.c"),
            make_compile_command("file2.c"),
        ];

        pipeline.write(commands.into_iter()).unwrap().commit().unwrap();

        assert_eq!(stats.compilation_entries_produced.load(Ordering::Relaxed), 3);
        assert_eq!(stats.duplicates_detected.load(Ordering::Relaxed), 1);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn test_create_pipeline_filters_by_source() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = config::Main {
            sources: config::SourceFilter {
                only_existing_files: false,
                directories: vec![config::DirectoryRule {
                    path: std::path::PathBuf::from("/usr/include"),
                    action: config::DirectoryAction::Exclude,
                }],
                files: vec![],
            },
            ..config::Main::default()
        };
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, Arc::clone(&stats)).unwrap();

        let commands = vec![make_compile_command("src/main.c"), make_compile_command("/usr/include/stdio.h")];

        pipeline.write(commands.into_iter()).unwrap().commit().unwrap();

        assert_eq!(stats.entries_filtered_by_source.load(Ordering::Relaxed), 1);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 1);

        let content = std::fs::read_to_string(&output_path).unwrap();
        assert!(content.contains("src/main.c"));
        assert!(!content.contains("stdio.h"));
    }

    #[test]
    fn test_create_pipeline_empty_input() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = config::Main::default();
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, Arc::clone(&stats)).unwrap();
        pipeline.write(std::iter::empty()).unwrap().commit().unwrap();

        assert!(output_path.exists());
        assert_eq!(stats.semantic_commands_received.load(Ordering::Relaxed), 0);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 0);
    }
}
