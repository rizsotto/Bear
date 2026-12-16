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
mod remap;
mod stdout;
mod synthesis;
mod validating;

use super::statistics::OutputStatistics;
use super::{AtomicFile, SerializationError, WriterCreationError, WriterError};
use crate::args::is_stdio;
use crate::{args, config};
use std::path::PathBuf;
use std::sync::Arc;

use semantic::ProgramMatcher;

use append::AppendClangOutputWriter;
use converter::ConverterClangOutputWriter;
use file::ClangOutputWriter;
use filtering::FilteredOutputWriter;
pub(crate) use filtering::{Dropped, DuplicateEntryFilter, SourceEntryFilter, ToolEntryFilter};
pub(crate) use remap::PathRemapper;
use remap::RemapOutputWriter;
use stdout::ClangStdoutOutputWriter;
pub(crate) use synthesis::HeaderEntrySynthesizer;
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

/// The shared validating/deduplicating/remapping/synthesizing/source- and tool-filtering stack
/// that sits between a base writer and the final format converter. Both the
/// file pipeline and the stdout pipeline build this identically, so
/// filtering and formatting behave the same regardless of the sink.
type FilteredStack<Base> = FilteredOutputWriter<
    FilteredOutputWriter<
        HeaderEntrySynthesizer<
            RemapOutputWriter<FilteredOutputWriter<ValidatingOutputWriter<Base>, DuplicateEntryFilter>>,
        >,
        SourceEntryFilter,
    >,
    ToolEntryFilter,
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
    merges: bool,
}

impl SemanticCommandWriter {
    /// The file the output goes to, or a description of the stream.
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Whether the run merges an existing database into the output.
    pub(crate) fn merges(&self) -> bool {
        self.merges
    }

    /// Writes semantic commands through the pipeline.
    ///
    /// Returns the output to commit. On error the output is dropped, which
    /// rolls it back, and the error names the output path.
    pub(crate) fn write(
        self,
        semantics: impl Iterator<Item = semantic::Recognized>,
    ) -> Result<AtomicFile, WriterError> {
        let Self { inner, path, output, .. } = self;
        match inner {
            Pipeline::File(writer) => writer.write(semantics),
            Pipeline::Stdout(writer) => writer.write(semantics),
        }
        .map_err(|err| WriterError::Io(path, err))?;
        Ok(output)
    }
}

/// Builds the shared validating/deduplicating/synthesizing/source- and
/// tool-filtering stack on top of `base_writer`. Used by both the file and stdout branches
/// of [`create_pipeline`] so dedup, header synthesis, and source and tool
/// filtering behave identically regardless of the sink.
fn build_filtered_stack<Base: IteratorWriter<crate::output::clang::Entry>>(
    base_writer: Base,
    config: &config::Main,
    tools: ProgramMatcher,
    stats: Arc<OutputStatistics>,
) -> Result<FilteredStack<Base>, WriterCreationError> {
    let validating_writer = ValidatingOutputWriter::new(base_writer, Arc::clone(&stats));
    let duplicate_filter = DuplicateEntryFilter::try_from(config.filter.duplicates.clone())
        .map_err(|err| WriterCreationError::Configuration(err.to_string()))?;
    let unique_writer =
        FilteredOutputWriter::new(validating_writer, duplicate_filter, Arc::clone(&stats), |s| {
            &s.duplicates_detected
        });
    let remap_writer = RemapOutputWriter::new(unique_writer, &config.entry.paths.remap);
    let synthesizer = HeaderEntrySynthesizer::new(
        remap_writer,
        config.headers.as_ref().and_then(|headers| headers.from),
        Arc::clone(&stats),
    );
    let source_filter = SourceEntryFilter::from(config.filter.missing_sources)
        .with_statistics(Arc::clone(&stats))
        .with_rules(&config.filter.sources)
        .map_err(WriterCreationError::Configuration)?;
    let source_filter_writer =
        FilteredOutputWriter::new(synthesizer, source_filter, Arc::clone(&stats), |s| {
            &s.entries_filtered_by_source
        });

    let tool_filter_writer = FilteredOutputWriter::new(
        source_filter_writer,
        ToolEntryFilter::new(tools),
        Arc::clone(&stats),
        |s| &s.entries_filtered_by_tool,
    );

    Ok(tool_filter_writer)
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
/// 3. Tool filtering (`tools` lists the excluded tools; appended entries
///    pass it too)
/// 4. Missing source filtering
/// 5. Header entry synthesis (if configured; clones a donor translation
///    unit's arguments onto sibling header files)
/// 6. Path remapping (`entry.paths.remap`; after every stage that reads the
///    file system)
/// 7. Duplicate entry filtering (sees the remapped paths)
/// 8. Entry validation (drop invalid entries with a warning; earlier filters
///    never see an entry that will be dropped here)
/// 9. Serialization to the temp file of an [`AtomicFile`], which the caller
///    commits once the run succeeded
pub(crate) fn create_pipeline(
    args: &args::BuildSemantic,
    config: &config::Main,
    tools: ProgramMatcher,
    stats: Arc<OutputStatistics>,
) -> Result<SemanticCommandWriter, WriterCreationError> {
    if is_stdio(&args.path) {
        if args.append {
            return Err(WriterCreationError::Configuration("cannot append to standard output".to_string()));
        }

        let base_writer = ClangStdoutOutputWriter::new(Arc::clone(&stats));
        let source_filter_writer = build_filtered_stack(base_writer, config, tools, Arc::clone(&stats))?;
        let formatted_writer =
            ConverterClangOutputWriter::new(source_filter_writer, &config.entry, Arc::clone(&stats));

        return Ok(SemanticCommandWriter {
            inner: Pipeline::Stdout(formatted_writer),
            path: PathBuf::from("standard output"),
            output: AtomicFile::none(),
            merges: false,
        });
    }

    let final_path = &args.path;

    let merges = args.append && final_path.exists();
    let (output, file) = AtomicFile::create(final_path)?;
    let base_writer = ClangOutputWriter::new(file, Arc::clone(&stats));
    let source_filter_writer = build_filtered_stack(base_writer, config, tools, Arc::clone(&stats))?;
    let append_writer =
        AppendClangOutputWriter::new(source_filter_writer, final_path, args.append, Arc::clone(&stats))?;
    let formatted_writer = ConverterClangOutputWriter::new(append_writer, &config.entry, Arc::clone(&stats));

    Ok(SemanticCommandWriter {
        inner: Pipeline::File(formatted_writer),
        path: final_path.clone(),
        output,
        merges,
    })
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

    fn make_recognized(file: &str) -> semantic::Recognized {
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

    fn keep_missing_sources() -> config::Main {
        config::Main {
            filter: config::Filter { missing_sources: config::MissingSources::Keep, ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn test_create_pipeline_writes_entries() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = keep_missing_sources();
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, ProgramMatcher::new(), Arc::clone(&stats)).unwrap();

        let commands = vec![make_recognized("file1.c"), make_recognized("file2.c")];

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
        let config = keep_missing_sources();
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, ProgramMatcher::new(), Arc::clone(&stats)).unwrap();

        let commands =
            vec![make_recognized("file1.c"), make_recognized("file1.c"), make_recognized("file2.c")];

        pipeline.write(commands.into_iter()).unwrap().commit().unwrap();

        assert_eq!(stats.compilation_entries_produced.load(Ordering::Relaxed), 3);
        assert_eq!(stats.duplicates_detected.load(Ordering::Relaxed), 1);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn test_create_pipeline_filters_by_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("present.c"), "").unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = config::Main::default();
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, ProgramMatcher::new(), Arc::clone(&stats)).unwrap();

        let present = dir.path().join("present.c");
        let commands = vec![make_recognized(present.to_str().unwrap()), make_recognized("/gone/gone.c")];

        pipeline.write(commands.into_iter()).unwrap().commit().unwrap();

        assert_eq!(stats.entries_filtered_by_source.load(Ordering::Relaxed), 1);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 1);

        let content = std::fs::read_to_string(&output_path).unwrap();
        assert!(content.contains("present.c"));
        assert!(!content.contains("gone.c"));
    }

    fn excluding(name: &str) -> ProgramMatcher {
        let mut tools = ProgramMatcher::new();
        tools.add_name(name);
        tools
    }

    fn recognized_by(program: &str, directory: &str, file: &str) -> semantic::Recognized {
        Recognized::from_strings(
            directory,
            program,
            vec![
                (Item::Compiler, vec![program]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec![file]),
            ],
        )
    }

    // Requirements: output-tool-filter
    #[test]
    fn test_create_pipeline_drops_an_excluded_tool_and_counts_it() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();
        let pipeline =
            create_pipeline(&args, &keep_missing_sources(), excluding("nvcc"), Arc::clone(&stats)).unwrap();

        let commands = vec![
            recognized_by("/usr/bin/gcc", "/home/user", "a.c"),
            recognized_by("/usr/local/cuda/bin/nvcc", "/home/user", "k.cu"),
        ];
        pipeline.write(commands.into_iter()).unwrap().commit().unwrap();

        let content = std::fs::read_to_string(&output_path).unwrap();
        assert!(content.contains("a.c"), "{content}");
        assert!(!content.contains("k.cu"), "{content}");
        assert_eq!(stats.entries_filtered_by_tool.load(Ordering::Relaxed), 1);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 1);
    }

    // Requirements: output-tool-filter
    #[test]
    fn test_create_pipeline_drops_an_appended_entry_of_an_excluded_tool() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let directory = dir.path().to_str().unwrap();
        let existing = serde_json::json!([
            {"directory": directory, "file": "old.cu", "arguments": ["/opt/cuda/bin/nvcc", "-c", "old.cu"]},
            {"directory": directory, "file": "old.c", "arguments": ["gcc", "-c", "old.c"]},
        ]);
        std::fs::write(&output_path, existing.to_string()).unwrap();
        let args = args::BuildSemantic { path: output_path.clone(), append: true };
        let stats = OutputStatistics::new();
        let pipeline =
            create_pipeline(&args, &keep_missing_sources(), excluding("nvcc"), Arc::clone(&stats)).unwrap();

        pipeline.write(std::iter::empty()).unwrap().commit().unwrap();

        let content = std::fs::read_to_string(&output_path).unwrap();
        assert!(content.contains("old.c"), "{content}");
        assert!(!content.contains("old.cu"), "{content}");
        assert_eq!(stats.entries_filtered_by_tool.load(Ordering::Relaxed), 1);
    }

    // Requirements: output-tool-filter
    #[test]
    fn test_create_pipeline_filters_tools_before_header_synthesis() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.c"), "").unwrap();
        std::fs::write(dir.path().join("a.h"), "").unwrap();
        let directory = dir.path().to_str().unwrap();
        let config = config::Main {
            headers: Some(config::Headers { from: Some(config::HeaderStrategy::Siblings) }),
            ..keep_missing_sources()
        };
        let cases = [("gcc", true), ("/usr/bin/nvcc", false)];
        for (tool, header_expected) in cases {
            let output_path = dir.path().join(format!("{}.json", tool.replace('/', "_")));
            let args = args::BuildSemantic { path: output_path.clone(), append: false };
            let pipeline =
                create_pipeline(&args, &config, excluding("nvcc"), OutputStatistics::new()).unwrap();

            pipeline.write(std::iter::once(recognized_by(tool, directory, "a.c"))).unwrap().commit().unwrap();

            let content = std::fs::read_to_string(&output_path).unwrap();
            assert_eq!(content.contains("a.h"), header_expected, "{tool}: {content}");
        }
    }

    fn remapping(from: &std::path::Path, to: &std::path::Path) -> config::Main {
        config::Main {
            entry: config::Entry {
                paths: config::Paths {
                    remap: vec![config::Remap { from: from.to_path_buf(), to: to.to_path_buf() }],
                    ..Default::default()
                },
                ..Default::default()
            },
            ..config::Main::default()
        }
    }

    // Requirements: output-path-format
    #[test]
    fn test_create_pipeline_remaps_after_the_missing_source_check() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("container"), dir.path().join("host"));
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join("a.c"), "").unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();
        let pipeline =
            create_pipeline(&args, &remapping(&from, &to), ProgramMatcher::new(), Arc::clone(&stats))
                .unwrap();

        let source = from.join("a.c");
        pipeline.write(std::iter::once(make_recognized(source.to_str().unwrap()))).unwrap().commit().unwrap();

        let content: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&output_path).unwrap()).unwrap();
        assert_eq!(content[0]["file"], to.join("a.c").to_str().unwrap(), "{content}");
        assert_eq!(stats.entries_filtered_by_source.load(Ordering::Relaxed), 0);
    }

    // Requirements: output-path-format, output-duplicate-detection
    #[test]
    fn test_create_pipeline_detects_duplicates_after_remapping() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("container"), dir.path().join("host"));
        let output_path = dir.path().join("compile_commands.json");
        let existing = serde_json::json!([
            {"directory": to.to_str().unwrap(), "file": to.join("a.c").to_str().unwrap(), "arguments": ["gcc", "-c", "a.c"]},
        ]);
        std::fs::write(&output_path, existing.to_string()).unwrap();
        let config = config::Main {
            filter: config::Filter { missing_sources: config::MissingSources::Keep, ..Default::default() },
            ..remapping(&from, &to)
        };
        let args = args::BuildSemantic { path: output_path.clone(), append: true };
        let stats = OutputStatistics::new();
        let pipeline = create_pipeline(&args, &config, ProgramMatcher::new(), Arc::clone(&stats)).unwrap();

        let recorded = Recognized::from_strings(
            from.to_str().unwrap(),
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec![from.join("a.c").to_str().unwrap()]),
            ],
        );
        pipeline.write(std::iter::once(recorded)).unwrap().commit().unwrap();

        let content: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&output_path).unwrap()).unwrap();
        assert_eq!(content.as_array().unwrap().len(), 1, "{content}");
        assert_eq!(stats.duplicates_detected.load(Ordering::Relaxed), 1);
    }

    // Requirements: output-path-format
    #[test]
    fn test_create_pipeline_synthesizes_headers_before_remapping() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("container"), dir.path().join("host"));
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join("a.c"), "").unwrap();
        std::fs::write(from.join("a.h"), "").unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = config::Main {
            headers: Some(config::Headers { from: Some(config::HeaderStrategy::Siblings) }),
            ..remapping(&from, &to)
        };
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let pipeline =
            create_pipeline(&args, &config, ProgramMatcher::new(), OutputStatistics::new()).unwrap();

        let source = from.join("a.c");
        pipeline
            .write(std::iter::once(recognized_by("gcc", from.to_str().unwrap(), source.to_str().unwrap())))
            .unwrap()
            .commit()
            .unwrap();

        let content: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&output_path).unwrap()).unwrap();
        let files: Vec<_> = content.as_array().unwrap().iter().map(|entry| entry["file"].clone()).collect();
        assert!(files.contains(&serde_json::json!(to.join("a.h").to_str().unwrap())), "{content}");
        assert!(files.contains(&serde_json::json!(to.join("a.c").to_str().unwrap())), "{content}");
    }

    #[test]
    fn test_create_pipeline_empty_input() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("compile_commands.json");
        let config = config::Main::default();
        let args = args::BuildSemantic { path: output_path.clone(), append: false };
        let stats = OutputStatistics::new();

        let pipeline = create_pipeline(&args, &config, ProgramMatcher::new(), Arc::clone(&stats)).unwrap();
        pipeline.write(std::iter::empty()).unwrap().commit().unwrap();

        assert!(output_path.exists());
        assert_eq!(stats.semantic_commands_received.load(Ordering::Relaxed), 0);
        assert_eq!(stats.entries_written.load(Ordering::Relaxed), 0);
    }
}
