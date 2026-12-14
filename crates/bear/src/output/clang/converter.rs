// SPDX-License-Identifier: GPL-3.0-or-later

//! Recognized call to compilation database entry conversion.
//!
//! The [`EntryConverter`] formats the compile steps of a recognized call
//! into clang compilation database [`Entry`] objects. Which steps a call has,
//! and which arguments belong to each, is decided by
//! [`semantic::Recognized::steps`]. The converter drops the launcher,
//! writes the compiler as its path, resolves paths, and applies the format
//! configuration (array or string command, `output` field).

use super::Entry;
use super::path_format::{ResolveFn, resolver_for};
use crate::config;
use semantic::{Argument, Recognized, Role, Step};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// A recognized call whose working directory cannot be formatted, so none of
/// its entries can be produced.
#[derive(Debug)]
pub struct UnresolvedDirectory {
    pub directory: PathBuf,
    pub files: Vec<PathBuf>,
    pub reason: String,
}

/// Converts recognized calls into compilation database entries.
///
/// The format configuration is given at construction and applies to every
/// entry.
pub struct EntryConverter {
    fields: config::Fields,
    directory_resolver: ResolveFn,
    file_resolver: ResolveFn,
}

impl EntryConverter {
    /// Creates a new EntryConverter with the specified entry configuration.
    pub fn new(entry: config::Entry) -> Self {
        Self::from_resolvers(
            entry.fields,
            resolver_for(entry.paths.directory),
            resolver_for(entry.paths.file),
        )
    }

    /// Constructs the converter from raw resolver functions. Production code
    /// goes through `new`; tests use this directly to inject deterministic
    /// resolvers without touching the filesystem.
    fn from_resolvers(
        fields: config::Fields,
        directory_resolver: ResolveFn,
        file_resolver: ResolveFn,
    ) -> Self {
        Self { fields, directory_resolver, file_resolver }
    }

    /// Converts a recognized call into compilation database entries.
    ///
    /// Test helper: an unresolvable directory yields no entries.
    #[cfg(test)]
    pub fn convert(&self, recognized: &Recognized) -> Vec<Entry> {
        self.try_convert(recognized).unwrap_or_default()
    }

    /// Converts a recognized call into compilation database entries.
    ///
    /// Fails when the working directory cannot be formatted; the error lists
    /// the source files whose entries are dropped because of it.
    pub fn try_convert(&self, recognized: &Recognized) -> Result<Vec<Entry>, UnresolvedDirectory> {
        let working_dir = &recognized.execution.working_dir;
        let steps = recognized.steps();
        let compiles: Vec<(&Path, &[&Argument], Option<&Path>)> = steps
            .iter()
            .filter_map(|step| match step {
                Step::Compile { source, arguments, output } => Some((*source, arguments.as_slice(), *output)),
                _ => None,
            })
            .collect();
        if compiles.is_empty() {
            return Ok(vec![]);
        }

        let formatted_directory = match (self.directory_resolver)(working_dir, working_dir) {
            Ok(dir) => dir,
            Err(e) => {
                return Err(UnresolvedDirectory {
                    directory: working_dir.clone(),
                    files: compiles.iter().map(|(source, ..)| source.to_path_buf()).collect(),
                    reason: e.to_string(),
                });
            }
        };
        // All compile steps of one call share the same output.
        let output_file = self.format_output_file(&formatted_directory, compiles[0].2);
        Ok(compiles
            .into_iter()
            .map(|(source, arguments, _)| {
                self.build_entry(source, arguments, &formatted_directory, &output_file)
            })
            .collect())
    }

    /// Formats an entry kept as written: its directory, file and output go
    /// through the path resolvers and the `output` and `write_as` settings
    /// apply. The arguments stay as they are.
    pub fn format_kept(&self, entry: Entry) -> Result<Entry, UnresolvedDirectory> {
        let Entry { file, arguments, directory, output, .. } = entry;
        let formatted_directory =
            (self.directory_resolver)(&directory, &directory).map_err(|error| UnresolvedDirectory {
                directory: directory.clone(),
                files: vec![file.clone()],
                reason: error.to_string(),
            })?;
        let formatted_file = self.format_file(&formatted_directory, &file);
        let formatted_output = self.format_output_file(&formatted_directory, output.as_deref());

        let formatted = if self.fields.arguments.write_as == config::WriteAs::Arguments {
            Entry::with_arguments(formatted_file, arguments, formatted_directory, formatted_output)
        } else {
            Entry::with_command(formatted_file, arguments, formatted_directory, formatted_output)
        };
        Ok(Entry { kept: true, ..formatted })
    }

    /// Builds a single compilation database entry for a compile step.
    fn build_entry(
        &self,
        source: &Path,
        arguments: &[&Argument],
        formatted_directory: &Path,
        output_file: &Option<PathBuf>,
    ) -> Entry {
        let formatted_source_file = self.format_file(formatted_directory, source);
        let command_args = self.build_command_args(arguments, formatted_directory);

        if self.fields.arguments.write_as == config::WriteAs::Arguments {
            Entry::with_arguments(
                formatted_source_file,
                command_args,
                formatted_directory,
                output_file.as_ref(),
            )
        } else {
            Entry::with_command(
                formatted_source_file,
                command_args,
                formatted_directory,
                output_file.as_ref(),
            )
        }
    }

    /// Formats the output path if the format includes output fields.
    ///
    /// Returns the step's output, or `None` when the output field is off or
    /// the step has no output.
    fn format_output_file(&self, formatted_directory: &Path, output: Option<&Path>) -> Option<PathBuf> {
        if !self.fields.output {
            return None;
        }

        let output_path = output?;
        match (self.file_resolver)(formatted_directory, output_path) {
            Ok(formatted_path) => Some(formatted_path),
            Err(e) => {
                log::warn!("Failed to format output file path {}: {}", output_path.display(), e);
                Some(output_path.to_path_buf())
            }
        }
    }

    /// Formats a file path against the formatted directory.
    ///
    /// Returns the formatted path, falling back to the original path on error.
    fn format_file(&self, formatted_directory: &Path, file_path: &Path) -> PathBuf {
        match (self.file_resolver)(formatted_directory, file_path) {
            Ok(formatted_path) => formatted_path,
            Err(e) => {
                log::warn!("Failed to format file path {}: {}", file_path.display(), e);
                file_path.to_path_buf()
            }
        }
    }

    /// Builds the command arguments of an entry from the items of a compile step.
    ///
    /// The launcher is dropped and the compiler is written as its path. Every
    /// other item is written as its tokens, with its paths going through the
    /// resolver.
    fn build_command_args(&self, arguments: &[&Argument], formatted_directory: &Path) -> Vec<String> {
        // Every path goes through the resolver, the same one the `output` field
        // uses, so an entry cannot disagree with itself about a path.
        let format_path: &dyn Fn(&Path) -> Cow<Path> =
            &|path: &Path| Cow::Owned(self.format_file(formatted_directory, path));

        let mut result = Vec::with_capacity(arguments.len());
        for item in arguments {
            match &item.role {
                Role::Launcher => {}
                Role::Compiler { path } => match path.to_str() {
                    Some(path) => result.push(path.to_string()),
                    None => result.extend(item.tokens.iter().cloned()),
                },
                _ => item.push_arguments(format_path, &mut result),
            }
        }
        result
    }
}

#[cfg(test)]
mod argv_regression;

#[cfg(test)]
mod tests {
    use super::super::path_format::FormatError;
    use super::*;
    use crate::config::{ArgumentsFields, Fields, PathResolver, Paths, WriteAs};
    use semantic::testing::Item;
    use semantic::{CompilerPass, FileType, PassEffect, Recognized};
    use std::ffi::OsStr;
    use std::io;

    pub(super) fn resolver_identity(_base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
        Ok(path.to_path_buf())
    }

    fn resolver_always_fails(_base: &Path, _path: &Path) -> Result<PathBuf, FormatError> {
        Err(FormatError::PathCanonicalize(io::Error::other("test injected")))
    }

    fn resolver_fail_for_object_files(_base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
        if path.extension() == Some(OsStr::new("o")) {
            Err(FormatError::PathCanonicalize(io::Error::other("test injected")))
        } else {
            Ok(path.to_path_buf())
        }
    }

    fn fields(array: bool, output: bool) -> Fields {
        let write_as = if array { WriteAs::Arguments } else { WriteAs::Command };
        Fields { arguments: ArgumentsFields { write_as, ..ArgumentsFields::default() }, output }
    }

    fn format_with(fields: Fields) -> config::Entry {
        config::Entry { paths: Paths::default(), fields }
    }

    #[test]
    fn test_compiler_command_to_entries_single_source() {
        let command = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Flag(PassEffect::None), vec!["-Wall"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
                (Item::Output, vec!["-o", "main.o"]),
            ],
        );

        let sut = {
            let format = format_with(Fields::default());
            EntryConverter::new(format)
        };

        let result = sut.convert(&command);

        let expected = vec![Entry::from_arguments_str(
            "main.c",
            vec!["/usr/bin/gcc", "-c", "-Wall", "main.c", "-o", "main.o"],
            "/home/user",
            Some("main.o"),
        )];
        assert_eq!(result, expected);
    }

    #[test]
    fn test_compiler_command_to_entries_multiple_sources() {
        let command = Recognized::from_strings(
            "/home/user",
            "/usr/bin/g++",
            vec![
                (Item::Compiler, vec!["/usr/bin/g++"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["file1.cpp"]),
                (Item::Input(FileType::Source), vec!["file2.cpp"]),
            ],
        );

        let sut = {
            let format = format_with(Fields::default());
            EntryConverter::new(format)
        };

        let result = sut.convert(&command);

        let expected = vec![
            Entry::from_arguments_str(
                "file1.cpp",
                vec!["/usr/bin/g++", "-c", "file1.cpp"],
                "/home/user",
                None,
            ),
            Entry::from_arguments_str(
                "file2.cpp",
                vec!["/usr/bin/g++", "-c", "file2.cpp"],
                "/home/user",
                None,
            ),
        ];
        assert_eq!(result, expected);
    }

    #[test]
    fn test_compiler_command_to_entries_no_sources() {
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![(Item::Flag(PassEffect::InfoAndExit), vec!["--version"])],
        );

        let sut = {
            let format = format_with(Fields::default());
            EntryConverter::new(format)
        };

        let result = sut.convert(&command);

        let expected: Vec<Entry> = vec![];
        assert_eq!(result, expected);
    }

    #[test]
    fn test_to_entries_command_field_as_string() {
        let command = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
                (Item::Output, vec!["-o", "main.o"]),
            ],
        );

        let sut = {
            let format = format_with(fields(false, true));
            EntryConverter::new(format)
        };

        let result = sut.convert(&command);

        let expected = vec![Entry::from_command_str(
            "main.c",
            "/usr/bin/gcc -c main.c -o main.o",
            "/home/user",
            Some("main.o"),
        )];
        assert_eq!(result, expected);
    }

    #[test]
    fn test_to_entries_without_output_field() {
        let command = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
                (Item::Output, vec!["-o", "main.o"]),
            ],
        );

        let sut = {
            let format = format_with(fields(true, false));
            EntryConverter::new(format)
        };

        let result = sut.convert(&command);

        let expected = vec![Entry::from_arguments_str(
            "main.c",
            vec!["/usr/bin/gcc", "-c", "main.c", "-o", "main.o"],
            "/home/user",
            None,
        )];
        assert_eq!(result, expected);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_output_field_absent_when_invocation_has_no_output_flag() {
        // Output field enabled, but the invocation carries no -o flag: the
        // entry must omit the field rather than invent a value.
        let command = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
            ],
        );

        let sut = {
            let format = format_with(fields(true, true));
            EntryConverter::new(format)
        };

        let result = sut.convert(&command);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].output, None, "entry must have no output field");
    }

    #[test]
    fn test_converted_entry_passes_validation() {
        // An entry from the converter passes `Entry::validate`.
        let sut = {
            let format = format_with(fields(true, false));
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["test.c"]),
            ],
        );

        let result = sut.convert(&command);

        assert_eq!(result.len(), 1);
        assert!(result[0].validate().is_ok());
    }

    #[test]
    fn test_directory_format_failure_yields_no_entries() {
        let sut = EntryConverter::from_resolvers(Fields::default(), resolver_always_fails, resolver_identity);
        let cmd = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![(Item::Input(FileType::Source), vec!["main.c"])],
        );
        let result = sut.convert(&cmd);

        assert!(result.is_empty());
    }

    #[test]
    fn test_file_format_failure_falls_back_to_original_path() {
        let sut = EntryConverter::from_resolvers(Fields::default(), resolver_identity, resolver_always_fails);
        let cmd = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![(Item::Input(FileType::Source), vec!["nonexistent.c"])],
        );

        let result = sut.convert(&cmd);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].directory, PathBuf::from("/home/user"));
        assert_eq!(result[0].file, PathBuf::from("nonexistent.c"));
    }

    #[test]
    fn test_output_format_failure_falls_back_only_for_output() {
        let sut = EntryConverter::from_resolvers(
            fields(true, true),
            resolver_identity,
            resolver_fail_for_object_files,
        );
        let cmd = Recognized::from_strings(
            "/home/user",
            "/usr/bin/gcc",
            vec![(Item::Input(FileType::Source), vec!["main.c"]), (Item::Output, vec!["-o", "main.o"])],
        );

        let result = sut.convert(&cmd);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].file, PathBuf::from("main.c"));
        assert_eq!(result[0].output, Some(PathBuf::from("main.o")));
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_preprocessing_only_command_no_entries() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Preprocessing)), vec!["-E"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 0);
    }

    /// Runs the production compiler recognition over an `executable`
    /// invocation and converts the result with the default format. The
    /// dependency-generation tests below must exercise the real flag
    /// classification (not a hand-written one), because entry suppression is
    /// decided from it.
    fn recognize_and_convert(executable: &str, args: Vec<&str>) -> Vec<Entry> {
        use semantic::{CompilerHints, Interpreter, RecognizeResult};

        let execution = intercept::Execution::from_strings(
            executable,
            args,
            "/home/user",
            std::collections::HashMap::new(),
        );
        // The same wiring the driver builds: no hints, nothing ignored, and
        // the default argument handling.
        let interpreter = semantic::interpreters::create(CompilerHints::new(), false, true);
        let RecognizeResult::Recognized(recognized) = interpreter.recognize(execution) else {
            panic!("{executable} invocation must be recognized as a compiler command");
        };
        EntryConverter::new(config::Entry::default()).convert(&recognized)
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_dependency_generation_only_command_no_entries() {
        // -M and -MM imply -E: the compiler only emits a dependency rule,
        // nothing is compiled, so no entry may be produced.
        for flag in ["-M", "-MM"] {
            let result = recognize_and_convert("/usr/bin/gcc", vec!["gcc", flag, "main.c"]);

            assert!(result.is_empty(), "gcc {flag} main.c must produce no entries, got: {result:?}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_dependency_side_effect_compile_produces_entry() {
        // -MD emits the dependency file as a side effect of a real compile
        // step, so the invocation still produces its entry.
        let result = recognize_and_convert("/usr/bin/gcc", vec!["gcc", "-MD", "-c", "main.c"]);

        assert_eq!(result.len(), 1, "gcc -MD -c main.c must produce one entry, got: {result:?}");
        assert_eq!(result[0].file, PathBuf::from("main.c"));
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_nasm_dependency_generation_only_command_no_entries() {
        // NASM's -M and -MG emit Makefile dependencies and stop: nothing is
        // assembled, so no entry may be produced.
        for flag in ["-M", "-MG"] {
            let result = recognize_and_convert("/usr/bin/nasm", vec!["nasm", flag, "hello.asm"]);

            assert!(result.is_empty(), "nasm {flag} hello.asm must produce no entries, got: {result:?}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_nasm_dependency_side_effect_assembly_produces_entry() {
        // NASM's -MD generates the dependency file as a side effect of a
        // real assembly step, so the invocation still produces its entry.
        let result = recognize_and_convert(
            "/usr/bin/nasm",
            vec!["nasm", "-MD", "hello.d", "-f", "elf64", "-o", "hello.o", "hello.asm"],
        );

        assert_eq!(result.len(), 1, "nasm -MD ... hello.asm must produce one entry, got: {result:?}");
        assert_eq!(result[0].file, PathBuf::from("hello.asm"));
    }

    #[test]
    fn test_linking_only_command_no_entries() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // Linking object files (no -c flag, object file inputs)
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Input(FileType::Object), vec!["main.o"]),
                (Item::Input(FileType::Object), vec!["lib.o"]),
                (Item::Output, vec!["-o", "program"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Linking)), vec!["-L/usr/lib"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 0);
    }

    #[test]
    fn test_compile_only_command_generates_entries() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
                (Item::Output, vec!["-o", "main.o"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].file, PathBuf::from("main.c"));
    }

    #[test]
    fn test_compile_and_link_filters_linking_flags() {
        let sut = {
            let format = format_with(fields(true, false));
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Input(FileType::Source), vec!["main.c"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Linking)), vec!["-L/usr/lib"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Linking)), vec!["-lmath"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Compiling)), vec!["-Wall"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 1);

        let entry = &result[0];
        assert_eq!(entry.file, PathBuf::from("main.c"));

        // Check that linking flags are filtered out
        let args_str = entry.arguments.join(" ");
        assert!(args_str.contains("-Wall")); // Compile flag should be present
        assert!(!args_str.contains("-L/usr/lib")); // Link flag should be filtered
        assert!(!args_str.contains("-lmath")); // Link flag should be filtered
    }

    #[test]
    fn test_info_command_no_entries() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![(Item::Flag(PassEffect::InfoAndExit), vec!["--version"])],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 0);
    }

    #[test]
    fn test_realistic_source_file_detection() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // Test compile-and-link with real source files (should generate entries)
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Input(FileType::Source), vec!["main.c"]), // Real source file
                (Item::Input(FileType::Source), vec!["utils.cpp"]), // Real source file
                (Item::Flag(PassEffect::Configures(CompilerPass::Linking)), vec!["-lm"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 2); // Should generate entries for both source files

        // Test linking with object files only (should not generate entries)
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Input(FileType::Object), vec!["main.o"]),  // Object file
                (Item::Input(FileType::Object), vec!["utils.a"]), // Static library
                (Item::Output, vec!["-o", "program"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 0); // Should not generate entries for object files
    }

    #[test]
    fn test_semantic_classification_vs_raw_flags() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // Test that we rely on semantic classification, not raw flag strings
        // This tests a hypothetical case where a flag might look like "-E" but
        // is classified differently by semantic analysis

        // Test preprocessing flag properly classified
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (
                    Item::Flag(PassEffect::StopsAt(CompilerPass::Preprocessing)),
                    vec!["-E"], // Semantically classified as preprocessing
                ),
                (Item::Input(FileType::Source), vec!["main.c"]),
            ],
        );
        let result = sut.convert(&command);
        assert_eq!(result.len(), 0); // Should skip preprocessing commands

        // Test compilation flag properly classified
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (
                    Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)),
                    vec!["-c"], // Semantically classified as assembling
                ),
                (Item::Input(FileType::Source), vec!["main.c"]),
            ],
        );
        let result = sut.convert(&command);
        assert_eq!(result.len(), 1); // Should generate entry for compilation

        // Test info flag properly classified
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![(
                Item::Flag(PassEffect::InfoAndExit),
                vec!["--version"], // Semantically classified as info
            )],
        );
        let result = sut.convert(&command);
        assert_eq!(result.len(), 0); // Should skip info commands

        // Test that linking flags are filtered out (not raw string matching)
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Input(FileType::Source), vec!["main.c"]),
                (
                    Item::Flag(PassEffect::Configures(CompilerPass::Linking)),
                    vec!["-lmath"], // Semantically classified as linking
                ),
                (
                    Item::Flag(PassEffect::Configures(CompilerPass::Compiling)),
                    vec!["-O2"], // Compilation flag
                ),
            ],
        );
        let result = sut.convert(&command);
        assert_eq!(result.len(), 1);

        // Verify linking flag is filtered out while compilation flag remains
        let args_str = result[0].arguments.join(" ");
        assert!(!args_str.contains("-lmath")); // Linking flag filtered
        assert!(args_str.contains("-O2")); // Compilation flag preserved
    }

    #[test]
    fn test_directory_source_and_output_paths_are_formatted() {
        let sut = {
            let format = format_with(fields(true, true));
            EntryConverter::new(format)
        };

        // The directory, source and output paths are all formatted.
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Compiler, vec!["gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
                (Item::Output, vec!["-o", "main.o"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 1);

        let entry = &result[0];

        // Working directory
        assert_eq!(entry.directory, PathBuf::from("/home/user"));

        // Source file
        assert_eq!(entry.file, PathBuf::from("main.c"));

        // Output file
        assert_eq!(entry.output, Some(PathBuf::from("main.o")));

        // Verify the command includes the formatted paths
        assert!(entry.arguments.contains(&"gcc".to_string()));
        assert!(entry.arguments.contains(&"-c".to_string()));
        assert!(entry.arguments.contains(&"main.c".to_string()));
        assert!(entry.arguments.contains(&"-o".to_string()));
        assert!(entry.arguments.contains(&"main.o".to_string()));
    }

    #[test]
    fn test_preprocessing_and_compilation_flags_generates_entries() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // Test command with both preprocessing flags (-D) and compilation flags (-c)
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Compiler, vec!["gcc"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Preprocessing)), vec!["-DWRAPPER_FLAG"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["test.c"]),
            ],
        );

        let result = sut.convert(&command);

        // Should generate entries because it has compilation flags, not just preprocessing
        assert_eq!(result.len(), 1);

        let entry = &result[0];
        assert_eq!(entry.file, PathBuf::from("test.c"));
        assert_eq!(entry.directory, PathBuf::from("/home/user"));

        // Verify the arguments include both preprocessing and compilation flags
        assert!(entry.arguments.contains(&"gcc".to_string()));
        assert!(entry.arguments.contains(&"-DWRAPPER_FLAG".to_string()));
        assert!(entry.arguments.contains(&"-c".to_string()));
        assert!(entry.arguments.contains(&"test.c".to_string()));
    }

    #[test]
    fn test_preprocessing_only_with_defines_no_entries() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // Test command with only preprocessing flags (no -c flag)
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Compiler, vec!["gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Preprocessing)), vec!["-E"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Preprocessing)), vec!["-DSOME_DEFINE"]),
                (Item::Input(FileType::Source), vec!["test.c"]),
            ],
        );

        let result = sut.convert(&command);

        // Should NOT generate entries because it's preprocessing-only (has -E flag)
        assert_eq!(result.len(), 0);
    }

    // --- Tests for non-trivial Paths configurations (end-to-end through EntryConverter::new) ---

    #[test]
    fn test_absolute_path_format_makes_paths_absolute() {
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();
        let working_dir = temp_path.to_str().unwrap();

        // Create actual source file so canonicalize can work if needed
        std::fs::write(temp_path.join("main.c"), "").unwrap();

        let sut = {
            let format = config::Entry {
                paths: Paths { directory: PathResolver::Absolute, file: PathResolver::Absolute },
                fields: Fields::default(),
            };
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            working_dir,
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
                (Item::Output, vec!["-o", "main.o"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 1);

        let entry = &result[0];
        // Directory should be absolute
        assert!(entry.directory.is_absolute(), "directory should be absolute: {:?}", entry.directory);
        // File should be absolute
        assert!(entry.file.is_absolute(), "file should be absolute: {:?}", entry.file);
    }

    #[test]
    fn test_canonical_path_format_resolves_dotdot() {
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();

        // Create subdirectory and file
        let sub_dir = temp_path.join("src");
        std::fs::create_dir(&sub_dir).unwrap();
        let source_file = sub_dir.join("main.c");
        std::fs::write(&source_file, "").unwrap();

        // Use a path with .. components
        let working_dir_with_dotdot = sub_dir.join("..").join("src");
        let working_dir_str = working_dir_with_dotdot.to_str().unwrap();

        let sut = {
            let format = config::Entry {
                paths: Paths { directory: PathResolver::Canonical, file: PathResolver::Canonical },
                fields: Fields::default(),
            };
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            working_dir_str,
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec![source_file.to_str().unwrap()]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 1);

        let entry = &result[0];
        // Canonical paths should not contain ".."
        let dir_str = entry.directory.to_string_lossy();
        assert!(!dir_str.contains(".."), "canonical directory should not contain '..': {}", dir_str);
        let file_str = entry.file.to_string_lossy();
        assert!(!file_str.contains(".."), "canonical file should not contain '..': {}", file_str);
    }

    #[test]
    fn test_mixed_path_format_absolute_directory_relative_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();
        let working_dir = temp_path.to_str().unwrap();

        std::fs::write(temp_path.join("main.c"), "").unwrap();

        let sut = {
            let format = config::Entry {
                paths: Paths { directory: PathResolver::Absolute, file: PathResolver::Relative },
                fields: Fields::default(),
            };
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            working_dir,
            "/usr/bin/gcc",
            vec![
                (Item::Compiler, vec!["/usr/bin/gcc"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
            ],
        );

        let result = sut.convert(&command);
        assert_eq!(result.len(), 1);

        let entry = &result[0];
        // Directory should be absolute
        assert!(entry.directory.is_absolute(), "directory should be absolute: {:?}", entry.directory);
        // File should be relative
        assert!(!entry.file.is_absolute(), "file should be relative: {:?}", entry.file);
    }

    /// Builds a `Recognized` with `source_mode` set to `Combined`, mirroring what
    /// the valac interpreter produces. `from_strings` always sets
    /// `PerSourceStripped`, so combined-path tests flip it here.
    fn combined(cmd: Recognized) -> Recognized {
        cmd.with_source_mode(semantic::SourceMode::Combined)
    }

    /// Builds a `Recognized` with `source_mode` set to `PerSourceFull`, mirroring
    /// what the swiftc interpreter produces. `from_strings` always sets
    /// `PerSourceStripped`, so whole-module tests flip it here.
    fn per_source_full(cmd: Recognized) -> Recognized {
        cmd.with_source_mode(semantic::SourceMode::PerSourceFull)
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_combined_sources_produce_single_entry() {
        let sut = {
            let format = format_with(fields(true, false));
            EntryConverter::new(format)
        };

        // valac-style: two sources compiled as one translation unit, producing a
        // library/binding. `--library`/`--vapi` classify as `none`, not stripped.
        let command = combined(Recognized::from_strings(
            "/home/user",
            "valac",
            vec![
                (Item::Compiler, vec!["valac"]),
                (Item::Flag(PassEffect::None), vec!["--library", "foo"]),
                (Item::Input(FileType::Source), vec!["a.vala"]),
                (Item::Input(FileType::Source), vec!["b.vala"]),
                (Item::Input(FileType::Source), vec!["c.vala"]),
            ],
        ));

        let result = sut.convert(&command);

        // Exactly one entry, file == first source, all three sources retained.
        assert_eq!(result.len(), 1);
        let entry = &result[0];
        assert_eq!(entry.file, PathBuf::from("a.vala"));

        let args_str = entry.arguments.join(" ");
        assert!(args_str.contains("a.vala"), "first source must be present: {}", args_str);
        assert!(args_str.contains("b.vala"), "sibling source must be retained: {}", args_str);
        assert!(args_str.contains("c.vala"), "sibling source must be retained: {}", args_str);
        assert!(args_str.contains("--library"), "non-link flag must be retained: {}", args_str);
        assert!(args_str.contains("foo"), "--library value must be retained: {}", args_str);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_combined_sources_emit_command_string_form() {
        // vala-language-server reads only the command-string form, so guard that
        // a combined entry serializes its single command (with every source) when
        // write_as is command.
        let sut = {
            let format = format_with(fields(false, false));
            EntryConverter::new(format)
        };

        let command = combined(Recognized::from_strings(
            "/home/user",
            "valac",
            vec![
                (Item::Compiler, vec!["valac"]),
                (Item::Flag(PassEffect::None), vec!["--library", "foo"]),
                (Item::Input(FileType::Source), vec!["a.vala"]),
                (Item::Input(FileType::Source), vec!["b.vala"]),
            ],
        ));

        let result = sut.convert(&command);

        // Exactly one entry in command-string form: `command` set, `arguments` empty.
        assert_eq!(result.len(), 1);
        let entry = &result[0];
        assert_eq!(entry.file, PathBuf::from("a.vala"));
        assert!(entry.arguments.is_empty(), "command form must leave arguments empty");
        assert!(entry.command.contains("a.vala"), "command must keep first source: {}", entry.command);
        assert!(entry.command.contains("b.vala"), "command must keep sibling source: {}", entry.command);
        assert!(entry.command.contains("--library"), "command must keep non-link flag: {}", entry.command);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_combined_sources_strip_link_only_flags() {
        let sut = {
            let format = format_with(fields(true, false));
            EntryConverter::new(format)
        };

        let command = combined(Recognized::from_strings(
            "/home/user",
            "valac",
            vec![
                (Item::Compiler, vec!["valac"]),
                (Item::Input(FileType::Source), vec!["a.vala"]),
                (Item::Input(FileType::Source), vec!["b.vala"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Linking)), vec!["-L/usr/lib"]),
            ],
        ));

        let result = sut.convert(&command);

        assert_eq!(result.len(), 1);
        let args_str = result[0].arguments.join(" ");
        assert!(args_str.contains("a.vala"));
        assert!(args_str.contains("b.vala"));
        assert!(!args_str.contains("-L/usr/lib"), "link-only flag must be stripped: {}", args_str);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_separable_sources_remain_one_entry_per_source() {
        // Regression guard: the default separable path still fans out.
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        let command = Recognized::from_strings(
            "/home/user",
            "/usr/bin/g++",
            vec![
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["file1.cpp"]),
                (Item::Input(FileType::Source), vec!["file2.cpp"]),
            ],
        );

        let result = sut.convert(&command);

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].file, PathBuf::from("file1.cpp"));
        assert_eq!(result[1].file, PathBuf::from("file2.cpp"));
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_combined_sources_skip_leading_binary_input() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // A binary input appears before the first compilable source: the
        // representative `file` must be the source, and the binary input is not
        // emitted as its own entry.
        let command = combined(Recognized::from_strings(
            "/home/user",
            "valac",
            vec![
                (Item::Compiler, vec!["valac"]),
                (Item::Input(FileType::Object), vec!["prebuilt.o"]),
                (Item::Input(FileType::Source), vec!["a.vala"]),
                (Item::Input(FileType::Source), vec!["b.vala"]),
            ],
        ));

        let result = sut.convert(&command);

        // Exactly one entry: the binary input is not promoted to its own entry,
        // and the representative `file` is the first compilable source.
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].file, PathBuf::from("a.vala"));
        // Combined mode keeps every input in the command, including the binary one
        // (no sibling stripping); only the entry count collapses to one.
        let args_str = result[0].arguments.join(" ");
        assert!(args_str.contains("prebuilt.o"), "binary input must remain in args: {}", args_str);
        assert!(args_str.contains("a.vala"), "first source must be present: {}", args_str);
        assert!(args_str.contains("b.vala"), "sibling source must be present: {}", args_str);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_combined_sources_with_no_compilable_source_produce_no_entry() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // Only binary inputs: a pure link step yields no entry, same as separable.
        let command = combined(Recognized::from_strings(
            "/home/user",
            "valac",
            vec![
                (Item::Compiler, vec!["valac"]),
                (Item::Input(FileType::Object), vec!["prebuilt.o"]),
                (Item::Output, vec!["-o", "program"]),
            ],
        ));

        let result = sut.convert(&command);

        assert_eq!(result.len(), 0);
    }

    // Requirements: output-compilation-entries, recognition-compiler-names
    #[test]
    fn test_per_source_full_produces_one_entry_per_source_with_full_arguments() {
        let sut = {
            let format = format_with(fields(true, false));
            EntryConverter::new(format)
        };

        // swiftc-style whole-module invocation: two sources compiled together,
        // each file's semantics depend on the whole module.
        let command = per_source_full(Recognized::from_strings(
            "/home/user",
            "swiftc",
            vec![
                (Item::Compiler, vec!["swiftc"]),
                (Item::Flag(PassEffect::None), vec!["-module-name", "App"]),
                (Item::Input(FileType::Source), vec!["a.swift"]),
                (Item::Input(FileType::Source), vec!["b.swift"]),
            ],
        ));

        let result = sut.convert(&command);

        // Two entries, one per source, each keeping the whole invocation.
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].file, PathBuf::from("a.swift"));
        assert_eq!(result[1].file, PathBuf::from("b.swift"));

        for entry in &result {
            let args_str = entry.arguments.join(" ");
            assert!(
                args_str.contains("a.swift"),
                "entry for {:?} must keep a.swift: {}",
                entry.file,
                args_str
            );
            assert!(
                args_str.contains("b.swift"),
                "entry for {:?} must keep b.swift: {}",
                entry.file,
                args_str
            );
            assert!(
                args_str.contains("-module-name"),
                "entry for {:?} must keep non-source flags: {}",
                entry.file,
                args_str
            );
        }
    }

    // Requirements: output-compilation-entries, recognition-compiler-names
    #[test]
    fn test_per_source_full_strips_link_only_flags() {
        let sut = {
            let format = format_with(fields(true, false));
            EntryConverter::new(format)
        };

        let command = per_source_full(Recognized::from_strings(
            "/home/user",
            "swiftc",
            vec![
                (Item::Compiler, vec!["swiftc"]),
                (Item::Input(FileType::Source), vec!["a.swift"]),
                (Item::Input(FileType::Source), vec!["b.swift"]),
                (Item::Flag(PassEffect::Configures(CompilerPass::Linking)), vec!["-lm"]),
            ],
        ));

        let result = sut.convert(&command);

        assert_eq!(result.len(), 2);
        for entry in &result {
            let args_str = entry.arguments.join(" ");
            assert!(!args_str.contains("-lm"), "link-only flag must be stripped: {}", args_str);
        }
    }

    // Requirements: output-compilation-entries, recognition-compiler-names
    #[test]
    fn test_per_source_full_with_no_compilable_source_produces_no_entries() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        let command = per_source_full(Recognized::from_strings(
            "/home/user",
            "swiftc",
            vec![(Item::Compiler, vec!["swiftc"]), (Item::Flag(PassEffect::InfoAndExit), vec!["--version"])],
        ));

        let result = sut.convert(&command);
        assert_eq!(result.len(), 0);
    }

    #[test]
    fn test_driver_option_does_not_affect_entry_generation() {
        let sut = {
            let format = config::Entry::default();
            EntryConverter::new(format)
        };

        // Test command with driver options like -pipe (should still generate entries)
        let command = Recognized::from_strings(
            "/home/user",
            "gcc",
            vec![
                (Item::Compiler, vec!["gcc"]),
                (Item::Flag(PassEffect::DriverOption), vec!["-pipe"]),
                (Item::Flag(PassEffect::StopsAt(CompilerPass::Assembling)), vec!["-c"]),
                (Item::Input(FileType::Source), vec!["main.c"]),
            ],
        );

        let result = sut.convert(&command);

        // Should generate entries - driver options don't stop compilation
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].file, PathBuf::from("main.c"));

        // Verify -pipe is included in the command
        assert!(result[0].arguments.contains(&"-pipe".to_string()));
    }

    fn resolver_tagging(_base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
        Ok(PathBuf::from(format!("R:{}", path.display())))
    }

    fn kept_entry() -> Entry {
        Entry::kept("a.c", vec!["iccarm".into(), "-c".into(), "a.c".into()], "/p", Some("a.o".into()))
    }

    // Requirements: input-compilation-database
    #[test]
    fn test_format_kept_keeps_arguments_and_formats_paths() {
        let sut = EntryConverter::from_resolvers(Fields::default(), resolver_tagging, resolver_tagging);

        let result = sut.format_kept(kept_entry()).unwrap();

        let expected = Entry::kept(
            "R:a.c",
            vec!["iccarm".into(), "-c".into(), "a.c".into()],
            "R:/p",
            Some("R:a.o".into()),
        );
        assert_eq!(result, expected);
    }

    // Requirements: input-compilation-database
    #[test]
    fn test_format_kept_follows_the_output_and_write_as_settings() {
        // (case, output on, as arguments, expected output, expected command)
        let cases = [
            ("output on", true, true, Some(PathBuf::from("a.o")), ""),
            ("output off", false, true, None, ""),
            ("command form", true, false, Some(PathBuf::from("a.o")), "iccarm -c a.c"),
        ];

        for (case, output, array, expected_output, expected_command) in cases {
            let sut =
                EntryConverter::from_resolvers(fields(array, output), resolver_identity, resolver_identity);

            let result = sut.format_kept(kept_entry()).unwrap();

            assert_eq!(result.output, expected_output, "case: {case}");
            assert_eq!(result.command, expected_command, "case: {case}");
            assert_eq!(result.arguments.is_empty(), !array, "case: {case}");
        }
    }

    // Requirements: input-compilation-database
    #[test]
    fn test_format_kept_reports_an_unresolvable_directory() {
        let sut = EntryConverter::from_resolvers(Fields::default(), resolver_always_fails, resolver_identity);

        let result = sut.format_kept(kept_entry());

        let error = result.unwrap_err();
        assert_eq!(error.directory, PathBuf::from("/p"));
        assert_eq!(error.files, vec![PathBuf::from("a.c")]);
    }

    // Requirements: input-compilation-database
    #[test]
    fn test_format_kept_falls_back_to_the_written_file_and_output() {
        let sut = EntryConverter::from_resolvers(
            Fields::default(),
            resolver_identity,
            resolver_fail_for_object_files,
        );

        let result = sut.format_kept(kept_entry()).unwrap();

        assert_eq!(result.output, Some(PathBuf::from("a.o")));
    }
}
