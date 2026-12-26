// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiler interpreters for recognizing and parsing compiler invocations.
//!
//! One flag-table interpreter serves every compiler family defined in
//! `compilers/*.yaml`. Compiler launchers (ccache, distcc, icecc, sccache)
//! are peeled off first, so the family interpreter sees the real compiler call.

pub mod compiler_recognition;
mod flag_based;
pub mod identity;
mod launcher;
mod print;
mod probe;
mod response_file;

pub use launcher::is_launcher_name;
pub use print::print_compilers;

use super::super::{Interpreter, RecognizeResult};
use super::combinators::log_result;
use compiler_recognition::{CompilerHints, CompilerRecognizer};
use flag_based::{Call, FlagBasedInterpreter};
use identity::CompilerType;
use intercept::Execution;
use std::collections::HashMap;

/// Main compiler interpreter that delegates to specific compiler implementations.
///
/// `recognize` runs the recognizer to classify the executable, transparently
/// peels off any launcher layer (ccache/distcc/icecc/sccache) via [`launcher::unwrap`],
/// then dispatches to the per-type flag interpreter.
pub struct CompilerInterpreter {
    recognizer: CompilerRecognizer,
    interpreters: HashMap<CompilerType, FlagBasedInterpreter>,
    inline_response_files: bool,
}

impl CompilerInterpreter {
    /// Builds a fully configured compiler interpreter from the compiler hints
    /// and the two argument-formatting switches: `from_response_files` inlines
    /// `@file` references, `from_environment` folds compiler environment
    /// variables into the arguments. Registers every supported compiler type
    /// exactly once.
    pub fn new_with_format(hints: CompilerHints, from_response_files: bool, from_environment: bool) -> Self {
        let mut result = Self {
            recognizer: CompilerRecognizer::new_with_hints(hints),
            interpreters: HashMap::new(),
            inline_response_files: from_response_files,
        };
        result.register_all(from_environment);
        result
    }

    /// Convenience constructor for tests: response-file inlining off (so no
    /// test reads files by accident), environment-flag folding on. The
    /// product default for inlining is on; the `bear` crate decides it.
    pub fn new_with_hints(hints: CompilerHints) -> Self {
        Self::new_with_format(hints, false, true)
    }

    /// Registers every supported compiler family from the generated
    /// [`flag_based::FAMILIES`] registry, threading `from_environment` into
    /// each per-family interpreter. Adding a family is a YAML edit; nothing
    /// here changes.
    fn register_all(&mut self, from_environment: bool) {
        for def in flag_based::FAMILIES {
            self.register(
                CompilerType::compiler(def.id),
                flag_based::FlagBasedInterpreter::new(def, from_environment),
            );
        }
    }

    /// Registers the interpreter for a specific compiler type.
    fn register(&mut self, compiler_type: CompilerType, interpreter: FlagBasedInterpreter) {
        self.interpreters.insert(compiler_type, interpreter);
    }
}

impl Default for CompilerInterpreter {
    fn default() -> Self {
        Self::new_with_hints(CompilerHints::new())
    }
}

impl Interpreter for CompilerInterpreter {
    fn recognize(&self, execution: Execution) -> RecognizeResult {
        // Classify the executable. A launcher (ccache/distcc/icecc/sccache) is not a
        // compiler; it carries one in argv. launcher::unwrap says how many
        // argv tokens belong to it and what the inner compiler is, so we
        // don't have to re-run the recognizer.
        let (launcher_len, compiler_type, basis) = match self.recognizer.classify(&execution.executable) {
            Some((CompilerType::Launcher, _)) => match launcher::unwrap(&execution, &self.recognizer) {
                Some(found) => found,
                None => return RecognizeResult::NotRecognized(execution),
            },
            Some((ty, basis)) => (0, ty, basis),
            None => return RecognizeResult::NotRecognized(execution),
        };
        let Some(interpreter) = self.interpreters.get(&compiler_type) else {
            return RecognizeResult::NotRecognized(execution);
        };

        let result = interpreter.recognize(Call {
            execution,
            launcher_len,
            inline_response_files: self.inline_response_files,
            basis,
        });
        log_result(&compiler_type.to_string(), &result);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Item;
    use crate::{CompilerPass, FileType, PassEffect, Recognized};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use Item::*;

    /// Short alias for `Flag(PassEffect::StopsAt(pass))`.
    fn stops_at(pass: CompilerPass) -> Item {
        Flag(PassEffect::StopsAt(pass))
    }
    /// Short alias for `Flag(PassEffect::Configures(pass))`.
    fn configures(pass: CompilerPass) -> Item {
        Flag(PassEffect::Configures(pass))
    }
    /// Short alias for `Input(FileType::Source)`.
    fn source() -> Item {
        Input(FileType::Source)
    }
    /// Short alias for `Flag(PassEffect::None)`.
    fn none() -> Item {
        Flag(PassEffect::None)
    }
    /// Short alias for `Flag(PassEffect::Unknown)`.
    fn unknown() -> Item {
        Flag(PassEffect::Unknown)
    }
    /// Short alias for `Flag(PassEffect::DriverOption)`.
    fn driver() -> Item {
        Flag(PassEffect::DriverOption)
    }
    /// Short alias for `Flag(PassEffect::InfoAndExit)`.
    fn info() -> Item {
        Flag(PassEffect::InfoAndExit)
    }

    fn assert_command(result: RecognizeResult, expected: Vec<(Item, Vec<&str>)>) {
        let RecognizeResult::Recognized(recognized) = result else {
            panic!("Expected Recognized, got {:?}", result);
        };
        let actual = recognized.interpretation.items();
        let expected: Vec<(Item, Vec<String>)> =
            expected.into_iter().map(|(k, args)| (k, args.into_iter().map(String::from).collect())).collect();
        assert_eq!(actual, expected);
    }

    /// One table row: a command line and the items it should classify into.
    type Row<'a> = (Vec<&'a str>, Vec<(Item, Vec<&'a str>)>);

    /// Check a table of calls. Each row is an argv and its expected items;
    /// the executable is `argv[0]`. A failure names the row.
    fn assert_calls(rows: Vec<Row<'_>>) {
        let sut = CompilerInterpreter::default();
        for (argv, expected) in rows {
            let execution = create_execution(argv[0], argv.clone(), "/project");
            let RecognizeResult::Recognized(recognized) = sut.recognize(execution) else {
                panic!("Expected Recognized for {argv:?}");
            };
            let expected: Vec<(Item, Vec<String>)> = expected
                .into_iter()
                .map(|(k, args)| (k, args.into_iter().map(String::from).collect()))
                .collect();
            assert_eq!(recognized.interpretation.items(), expected, "case {argv:?}");
        }
    }

    fn assert_ignored(result: RecognizeResult, expected_reason: &str) {
        let RecognizeResult::Ignored { reason, .. } = result else {
            panic!("Expected Ignored, got {:?}", result);
        };
        assert_eq!(reason, expected_reason);
    }

    fn create_execution(executable: &str, args: Vec<&str>, working_dir: &str) -> Execution {
        Execution::from_strings(executable, args, working_dir, HashMap::new())
    }

    fn create_execution_with_env(
        executable: &str,
        args: Vec<&str>,
        working_dir: &str,
        environment: HashMap<&str, &str>,
    ) -> Execution {
        Execution::from_strings(executable, args, working_dir, environment)
    }

    fn create_path_string(paths: &[&str]) -> String {
        let path_bufs: Vec<std::path::PathBuf> = paths.iter().map(std::path::PathBuf::from).collect();
        std::env::join_paths(path_bufs).unwrap().to_string_lossy().to_string()
    }

    mod structural {
        use super::*;

        #[test]
        fn gcc_recognition_and_delegation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("/usr/bin/gcc", vec!["/usr/bin/gcc", "-c", "test.c"], "/tmp");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)), "GCC command should be recognized");
            if let RecognizeResult::Recognized(recognized) = result {
                assert_eq!(recognized.interpretation.items()[0].1, vec!["/usr/bin/gcc"]);
                assert_eq!(recognized.execution.working_dir, PathBuf::from("/tmp"));
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn clang_recognition_and_delegation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("clang", vec!["clang", "-c", "main.c", "-o", "main.o"], "/tmp");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)), "Clang command should be recognized");
            if let RecognizeResult::Recognized(recognized) = result {
                assert_eq!(recognized.interpretation.items()[0].1, vec!["clang"]);
                assert_eq!(recognized.execution.working_dir, PathBuf::from("/tmp"));
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn unrecognized_compiler() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("unknown_compiler", vec!["unknown_compiler", "-c", "test.c"], "/tmp");
            assert!(
                matches!(sut.recognize(execution), RecognizeResult::NotRecognized(_)),
                "Unknown compiler should not be recognized"
            );
        }

        #[test]
        fn delegation_preserves_execution_details() {
            let sut = CompilerInterpreter::default();
            let working_dir = PathBuf::from("/custom/working/dir");
            let mut environment = std::collections::HashMap::new();
            environment.insert("CC".to_string(), "gcc".to_string());
            let execution = Execution {
                executable: PathBuf::from("gcc"),
                arguments: vec!["gcc".to_string(), "-c".to_string(), "file.c".to_string()],
                working_dir: working_dir.clone(),
                environment,
            };
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)), "the call should be recognized");
            if let RecognizeResult::Recognized(recognized) = result {
                assert_eq!(recognized.execution.working_dir, working_dir);
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn end_to_end_config_based_compiler_hints() {
            let mut hints = CompilerHints::new();
            hints.add_path(Path::new("/custom/path/my-gcc"), "gcc").unwrap();
            hints.add_path(Path::new("/opt/clang/bin/clang++"), "clang").unwrap();

            let sut = CompilerInterpreter::new_with_hints(hints);
            let custom_gcc =
                create_execution("/custom/path/my-gcc", vec!["/custom/path/my-gcc", "-c", "test.c"], "/tmp");
            assert!(
                matches!(sut.recognize(custom_gcc), RecognizeResult::Recognized(_)),
                "Custom GCC path should be recognized via config hint"
            );
            let custom_clang = create_execution(
                "/opt/clang/bin/clang++",
                vec!["/opt/clang/bin/clang++", "-c", "main.cpp"],
                "/tmp",
            );
            assert!(
                matches!(sut.recognize(custom_clang), RecognizeResult::Recognized(_)),
                "Custom Clang path should be recognized via config hint"
            );
            let normal_gcc = create_execution("gcc", vec!["gcc", "-c", "normal.c"], "/tmp");
            assert!(
                matches!(sut.recognize(normal_gcc), RecognizeResult::Recognized(_)),
                "Standard GCC should still be recognized"
            );
        }

        // Requirements: recognition-compiler-launchers
        #[test]
        fn launcher_recognition_and_delegation() {
            let sut = CompilerInterpreter::default();
            let ccache_execution = create_execution("ccache", vec!["ccache", "gcc", "-c", "test.c"], "/tmp");
            let result = sut.recognize(ccache_execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let arguments: Vec<String> =
                    recognized.interpretation.items().into_iter().flat_map(|(_, tokens)| tokens).collect();
                assert_eq!(vec!["gcc".to_string(), "-c".to_string(), "test.c".to_string()], arguments);
            } else {
                panic!("Expected compiler command");
            }
        }

        // Requirements: recognition-compiler-launchers
        #[test]
        fn launcher_call_keeps_the_observed_execution() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("/usr/bin/ccache", vec!["ccache", "gcc", "-c", "main.c"], "/tmp");

            let result = sut.recognize(execution);

            let RecognizeResult::Recognized(recognized) = result else {
                panic!("Expected Recognized, got {:?}", result);
            };
            assert_eq!(recognized.execution.executable, PathBuf::from("/usr/bin/ccache"));
            assert_eq!(recognized.execution.arguments, vec!["ccache", "gcc", "-c", "main.c"]);
            assert_eq!(recognized.interpretation.items()[0].1, vec!["gcc"]);
        }

        // Requirements: output-response-file-inlining
        #[test]
        fn inlining_keeps_the_response_file_token_in_the_execution() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("flags.resp"), "-DEXTRA=1").unwrap();
            let working_dir = dir.path().to_str().unwrap();
            let sut = CompilerInterpreter::new_with_format(CompilerHints::new(), true, true);
            let execution = create_execution("gcc", vec!["gcc", "@flags.resp", "-c", "main.c"], working_dir);

            let result = sut.recognize(execution);

            let RecognizeResult::Recognized(recognized) = result else {
                panic!("Expected Recognized, got {:?}", result);
            };
            assert_eq!(recognized.execution.arguments, vec!["gcc", "@flags.resp", "-c", "main.c"]);
            let inlined: Vec<String> =
                recognized.interpretation.items().into_iter().flat_map(|(_, tokens)| tokens).collect();
            assert!(inlined.contains(&"-DEXTRA=1".to_string()));
        }

        #[test]
        fn uniform_delegation() {
            let sut = CompilerInterpreter::default();
            let executables = vec!["gcc", "clang", "nvcc", "gfortran", "ifort"];
            for executable in executables {
                let execution = create_execution(executable, vec![executable, "-c", "test.c"], "/tmp");
                let recognized_type = sut.recognizer.recognize(&execution.executable);
                if let Some(compiler_type) = recognized_type {
                    assert!(
                        sut.interpreters.contains_key(&compiler_type),
                        "Interpreter should be registered for {}",
                        executable
                    );
                }
            }
        }

        /// Data-driven completeness check over every row of the codegen-generated
        /// `RECOGNITION_PATTERNS` table (see `compiler_recognition.rs`): for the
        /// first executable name in each row, dispatch through the full
        /// `CompilerInterpreter` (recognizer + launcher-unwrap + registered
        /// interpreter), not just the recognizer.
        ///
        /// Why this matters: recognition and registration are generated from
        /// the same compiler-definition data, but through separate paths (the
        /// `RECOGNITION_PATTERNS` table and the `FAMILIES` registry). If those
        /// two ever disagree -- a recognized id with no registry row -- every
        /// recognition unit test still passes (the regex matches and
        /// `recognize()` returns `Some(type)`), but `CompilerInterpreter` has no
        /// interpreter for that type, so every real execution of the family
        /// silently falls through to `NotRecognized` -- the same failure mode
        /// as not recognizing the compiler at all, just discovered later and
        /// more confusingly. This test catches that gap for every family
        /// automatically, current and future, without needing a new test per
        /// family.
        ///
        /// `NotRecognized` is the only failure signal: `Ignored` also proves
        /// registration ran (the internal-executable rows -- cc1, c1, etc. --
        /// legitimately resolve there via `ignore_when`), so the assertion is
        /// "not NotRecognized", not "Recognized".
        #[test]
        fn every_recognition_pattern_row_is_dispatched_by_a_registered_interpreter() {
            let sut = CompilerInterpreter::default();

            for &(type_str, executables, _cross_compilation, _versioned, _description) in
                compiler_recognition::RECOGNITION_PATTERNS
            {
                let name = executables[0];
                // Every family dispatches on a plain "-c hello.c" invocation
                // regardless of the source extension: source-vs-flag
                // classification in FlagBasedInterpreter never inspects the
                // file extension (verified empirically against vala, cuda,
                // and the fortran families -- all still recognize a `.c`
                // source; extension only sets the file type of an
                // already-classified input, not the RecognizeResult variant). Launcher rows are the one exception: `-c` is not a
                // real compiler name, so a launcher's own unwrap logic would
                // resolve NotRecognized on that invocation; dispatch a full
                // valid launcher invocation instead (`<name> gcc -c hello.c`),
                // which also proves every launcher basename unwraps to a
                // registered inner compiler.
                let args = if type_str == "launcher" {
                    vec![name, "gcc", "-c", "hello.c"]
                } else {
                    vec![name, "-c", "hello.c"]
                };
                let execution = create_execution(name, args, "/project");
                let result = sut.recognize(execution);
                assert!(
                    !matches!(result, RecognizeResult::NotRecognized(_)),
                    "family '{}' (executable '{}') matched the recognizer but was not dispatched \
                     by any registered interpreter -- its id is in RECOGNITION_PATTERNS but not in \
                     the generated FAMILIES registry",
                    type_str,
                    name
                );
            }
        }
    }

    mod gcc {
        use super::*;

        #[test]
        fn simple_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("gcc", vec!["gcc", "-c", "main.c", "-o", "main.o"], "/project");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (source(), vec!["main.c"]),
                    (Output, vec!["-o", "main.o"]),
                ],
            );
        }

        #[test]
        fn ada_compilation() {
            let sut = CompilerInterpreter::default();

            for source in ["main.adb", "sensor.ads"] {
                let execution =
                    create_execution("gcc", vec!["gcc", "-c", "-x", "ada", "-gnatA", source], "/project");
                assert_command(
                    sut.recognize(execution),
                    vec![
                        (Compiler, vec!["gcc"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Compiling), vec!["-x", "ada"]),
                        (configures(CompilerPass::Compiling), vec!["-gnatA"]),
                        (Input(FileType::Source), vec![source]),
                    ],
                );
            }
        }

        #[test]
        fn combined_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "gcc",
                vec!["gcc", "-I/usr/include", "-DDEBUG=1", "-o", "main", "main.c"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (configures(CompilerPass::Preprocessing), vec!["-I/usr/include"]),
                    (configures(CompilerPass::Preprocessing), vec!["-DDEBUG=1"]),
                    (Output, vec!["-o", "main"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        #[test]
        fn separate_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "gcc",
                vec!["gcc", "-I", "/usr/include", "-D", "DEBUG=1", "main.c"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (configures(CompilerPass::Preprocessing), vec!["-I", "/usr/include"]),
                    (configures(CompilerPass::Preprocessing), vec!["-D", "DEBUG=1"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        /// The value of these flags may be the next argument. It is part of the flag,
        /// not an input of the call.
        // Requirements: output-compilation-entries
        #[test]
        fn separate_value_stays_with_its_flag() {
            let cases = [
                ("--param", "ssp-buffer-size=4", configures(CompilerPass::Compiling)),
                ("--sysroot", "/opt/sdk", configures(CompilerPass::Preprocessing)),
                ("--include", "config.h", configures(CompilerPass::Preprocessing)),
                ("--imacros", "macros.h", configures(CompilerPass::Preprocessing)),
                ("--define-macro", "DEBUG=1", configures(CompilerPass::Preprocessing)),
                ("--undefine-macro", "DEBUG", configures(CompilerPass::Preprocessing)),
                ("--include-directory", "include", configures(CompilerPass::Preprocessing)),
                ("--include-directory-after", "include", configures(CompilerPass::Preprocessing)),
                ("--prefix", "/opt/bin", configures(CompilerPass::Preprocessing)),
                ("--output", "main.o", Output),
                ("--language", "c", configures(CompilerPass::Compiling)),
                ("-specs", "nano.specs", driver()),
                ("--specs", "nano.specs", driver()),
                ("-F", "/Frameworks", configures(CompilerPass::Compiling)),
                ("--library-directory", "lib", configures(CompilerPass::Linking)),
                ("--entry", "start", configures(CompilerPass::Linking)),
                ("--for-linker", "--gc-sections", configures(CompilerPass::Linking)),
                ("-Ttext", "0x7c00", configures(CompilerPass::Linking)),
                ("--for-assembler", "-L", configures(CompilerPass::Assembling)),
            ];

            assert_calls(
                cases
                    .into_iter()
                    .map(|(flag, value, item)| {
                        (
                            vec!["gcc", flag, value, "-c", "main.c"],
                            vec![
                                (Compiler, vec!["gcc"]),
                                (item, vec![flag, value]),
                                (stops_at(CompilerPass::Assembling), vec!["-c"]),
                                (source(), vec!["main.c"]),
                            ],
                        )
                    })
                    .collect(),
            );
        }

        /// `-J` and `-fintrinsic-modules-path` take a directory, often as the next
        /// argument (`-J build/mod`).
        // Requirements: output-compilation-entries
        #[test]
        fn gfortran_module_directory_stays_with_its_flag() {
            let cases = [
                ("-J", "build/mod", configures(CompilerPass::Compiling)),
                ("-fintrinsic-modules-path", "finclude", configures(CompilerPass::Compiling)),
            ];

            assert_calls(
                cases
                    .into_iter()
                    .map(|(flag, value, item)| {
                        (
                            vec!["gfortran", flag, value, "-c", "main.f90"],
                            vec![
                                (Compiler, vec!["gfortran"]),
                                (item, vec![flag, value]),
                                (stops_at(CompilerPass::Assembling), vec!["-c"]),
                                (source(), vec!["main.f90"]),
                            ],
                        )
                    })
                    .collect(),
            );
        }

        #[test]
        fn response_file() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("gcc", vec!["gcc", "@response.txt", "main.c"], "/project");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (ArgumentsFile, vec!["@response.txt"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        // Requirements: output-response-file-inlining
        #[test]
        fn bare_at_sign_stays_a_flag() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("gcc", vec!["gcc", "-c", "main.c", "@"], "/project");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (source(), vec!["main.c"]),
                    (unknown(), vec!["@"]),
                ],
            );
        }

        // Requirements: output-compilation-entries
        #[test]
        fn print_commands_flag_is_info_and_exit() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("gcc", vec!["gcc", "-###", "-c", "main.c"], "/project");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (info(), vec!["-###"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        #[test]
        fn warning_flags() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("gcc", vec!["gcc", "-Wall", "-Wextra", "-Wno-unused", "main.c"], "/project");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (none(), vec!["-Wall"]),
                    (none(), vec!["-Wextra"]),
                    (none(), vec!["-Wno-unused"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        #[test]
        fn std_flag_variations() {
            let sut = CompilerInterpreter::default();

            for (args, expected_flag_args) in [
                (vec!["gcc", "-std", "c99", "main.c"], vec!["-std", "c99"]),
                (vec!["gcc", "-std=c99", "main.c"], vec!["-std=c99"]),
            ] {
                let execution = create_execution("gcc", args, "/project");
                let result = sut.recognize(execution);
                if let RecognizeResult::Recognized(recognized) = result {
                    let cmd = recognized.interpretation.items();
                    assert_eq!(cmd[1].0, configures(CompilerPass::Compiling));
                    assert_eq!(cmd[1].1, expected_flag_args);
                }
            }
        }

        #[test]
        fn complex_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "gcc",
                vec![
                    "gcc",
                    "-Wall",
                    "-Werror",
                    "-O2",
                    "-g",
                    "-I/usr/local/include",
                    "-I",
                    "/opt/include",
                    "-DVERSION=1.0",
                    "-D",
                    "DEBUG",
                    "-fPIC",
                    "-m64",
                    "-c",
                    "main.c",
                    "utils.c",
                    "-o",
                    "program",
                ],
                "/project",
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert!(cmd.len() >= 10);
                let source_count = cmd.iter().filter(|a| matches!(a.0, Input(_))).count();
                let output_count = cmd.iter().filter(|a| a.0 == Output).count();
                assert_eq!(source_count, 2);
                assert_eq!(output_count, 1);
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn comprehensive_flag_coverage() {
            let sut = CompilerInterpreter::default();

            // (flags, expected_kind) for prefix-matching flag groups
            let cases: Vec<(Vec<&str>, Item)> = vec![
                (vec!["-O2", "-Os", "-Ofast", "-Og"], configures(CompilerPass::Compiling)),
                (vec!["-g", "-g3", "-gdwarf-4", "-ggdb"], configures(CompilerPass::Compiling)),
                (vec!["-Wall", "-Wextra", "-Wno-unused", "-Werror=format"], none()),
                (
                    vec!["-fPIC", "-fstack-protector", "-fno-omit-frame-pointer", "-flto"],
                    configures(CompilerPass::Compiling),
                ),
                (
                    vec!["-m64", "-march=native", "-mtune=generic", "-msse4.2"],
                    configures(CompilerPass::Compiling),
                ),
            ];

            for (flags, expected_kind) in cases {
                let mut args = vec!["gcc"];
                args.extend(&flags);
                args.push("main.c");
                let execution = create_execution("gcc", args, "/project");
                let result = sut.recognize(execution);
                if let RecognizeResult::Recognized(Recognized { interpretation, .. }) = result {
                    let items = interpretation.items();
                    assert!(items.len() > flags.len());
                    for i in 1..=flags.len() {
                        assert_eq!(items[i].0, expected_kind, "flag: {}", flags[i - 1]);
                    }
                }
            }
        }

        #[test]
        fn linker_and_system_flags() {
            let sut = CompilerInterpreter::default();

            // Test linker flags
            let execution = create_execution(
                "gcc",
                vec![
                    "gcc",
                    "-Wl,--gc-sections",
                    "-Wl,-rpath,/usr/local/lib",
                    "-static",
                    "-shared",
                    "-pie",
                    "-pthread",
                    "main.c",
                ],
                "/project",
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                for argument in &cmd[1..=3] {
                    assert_eq!(argument.0, configures(CompilerPass::Linking));
                }
            }

            // Test system include and library paths
            let execution = create_execution(
                "gcc",
                vec![
                    "gcc",
                    "-isystem",
                    "/usr/local/include",
                    "-L/usr/local/lib",
                    "-lmath",
                    "--sysroot=/opt/sysroot",
                    "main.c",
                ],
                "/project",
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd[1].0, configures(CompilerPass::Preprocessing));
                assert_eq!(cmd[2].0, configures(CompilerPass::Linking));
                assert_eq!(cmd[3].0, configures(CompilerPass::Linking));
            }
        }

        #[test]
        fn response_files_and_plugins() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "gcc",
                vec![
                    "gcc",
                    "@compile_flags.txt",
                    "-fplugin=myplugin.so",
                    "-fplugin-arg-myplugin-option=value",
                    "-save-temps=obj",
                    "main.c",
                ],
                "/project",
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd[1].0, ArgumentsFile);
                assert_eq!(cmd[2].0, configures(CompilerPass::Compiling));
                assert_eq!(cmd[3].0, configures(CompilerPass::Compiling));
                assert_eq!(cmd[4].0, driver());
            }
        }

        /// Requirements: output-env-derived-flags
        #[test]
        fn environment_disabled_suppresses_injected_flags() {
            let sut = CompilerInterpreter::new_with_format(CompilerHints::new(), false, false);
            let cpath = create_path_string(&["/usr/include", "/opt/include"]);
            let mut env = HashMap::new();
            env.insert("CPATH", cpath.as_str());
            let execution = create_execution_with_env(
                "gcc",
                vec!["gcc", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );

            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (source(), vec!["main.c"]),
                    (Output, vec!["-o", "main.o"]),
                ],
            );
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_cpath() {
            let sut = CompilerInterpreter::default();
            let cpath = create_path_string(&["/usr/include", "/opt/include"]);
            let mut env = HashMap::new();
            env.insert("CPATH", cpath.as_str());
            let execution = create_execution_with_env(
                "gcc",
                vec!["gcc", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 6);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-I".to_string()));
                assert!(args.contains(&"/usr/include".to_string()));
                assert!(args.contains(&"/opt/include".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_c_include_path() {
            let sut = CompilerInterpreter::default();
            let mut env = HashMap::new();
            env.insert("C_INCLUDE_PATH", "/usr/local/include");
            let execution = create_execution_with_env(
                "gcc",
                vec!["gcc", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 5);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-isystem".to_string()));
                assert!(args.contains(&"/usr/local/include".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_cplus_include_path() {
            let sut = CompilerInterpreter::default();
            let mut env = HashMap::new();
            env.insert("CPLUS_INCLUDE_PATH", "/usr/include/c++/11");
            let execution = create_execution_with_env(
                "g++",
                vec!["g++", "-c", "main.cpp", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 5);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-isystem".to_string()));
                assert!(args.contains(&"/usr/include/c++/11".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_multiple() {
            let sut = CompilerInterpreter::default();
            let cpath = create_path_string(&["/usr/include", "/opt/include"]);
            let mut env = HashMap::new();
            env.insert("CPATH", cpath.as_str());
            env.insert("C_INCLUDE_PATH", "/usr/local/include");
            env.insert("CPLUS_INCLUDE_PATH", "/usr/include/c++/11");
            let execution = create_execution_with_env(
                "gcc",
                vec!["gcc", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 8);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"/usr/include".to_string()));
                assert!(args.contains(&"/opt/include".to_string()));
                assert!(args.contains(&"/usr/local/include".to_string()));
                assert!(args.contains(&"/usr/include/c++/11".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_objc_include_path() {
            let sut = CompilerInterpreter::default();
            let objc_include_path = create_path_string(&["/System/Library/Frameworks", "/usr/local/objc"]);
            let mut env = HashMap::new();
            env.insert("OBJC_INCLUDE_PATH", objc_include_path.as_str());
            let execution = create_execution_with_env(
                "gcc",
                vec!["gcc", "-c", "main.m", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 6);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-isystem".to_string()));
                assert!(args.contains(&"/System/Library/Frameworks".to_string()));
                assert!(args.contains(&"/usr/local/objc".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_all_types() {
            let sut = CompilerInterpreter::default();
            let mut env = HashMap::new();
            env.insert("CPATH", "/usr/include");
            env.insert("C_INCLUDE_PATH", "/usr/local/include");
            env.insert("CPLUS_INCLUDE_PATH", "/usr/include/c++/11");
            env.insert("OBJC_INCLUDE_PATH", "/System/Library/Frameworks");
            let execution = create_execution_with_env(
                "gcc",
                vec!["gcc", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 8);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"/usr/include".to_string()));
                assert!(args.contains(&"/usr/local/include".to_string()));
                assert!(args.contains(&"/usr/include/c++/11".to_string()));
                assert!(args.contains(&"/System/Library/Frameworks".to_string()));
                assert!(args.contains(&"-I".to_string()));
                assert!(args.contains(&"-isystem".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn environment_variables_empty_paths() {
            let sut = CompilerInterpreter::default();
            let c_include_path = create_path_string(&["", "", "", ""]);
            let mut env = HashMap::new();
            env.insert("CPATH", "");
            env.insert("C_INCLUDE_PATH", c_include_path.as_str());
            let execution = create_execution_with_env(
                "gcc",
                vec!["gcc", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 4);
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn preprocessor_comprehensive_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "gcc",
                vec![
                    "gcc",
                    "-E",
                    "-C",
                    "-CC",
                    "-P",
                    "-traditional",
                    "-trigraphs",
                    "-undef",
                    "-Wp,-MD,deps.d",
                    "-M",
                    "-MM",
                    "-MG",
                    "-MP",
                    "main.c",
                ],
                "/project",
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                // -E, -M and -MM stop the compiler after preprocessing (the
                // latter two imply -E); the rest only configure it.
                for i in [1, 9, 10] {
                    assert_eq!(cmd[i].0, stops_at(CompilerPass::Preprocessing), "index {i}");
                }
                for i in (2..9).chain(11..13) {
                    assert_eq!(cmd[i].0, configures(CompilerPass::Preprocessing), "index {i}");
                }
            }
        }

        #[test]
        fn internal_executables_are_ignored() {
            let sut = CompilerInterpreter::default();

            let internal_cases = [
                ("/usr/libexec/gcc/x86_64-linux-gnu/11/cc1", vec!["cc1", "-quiet", "test.c"]),
                ("/usr/lib/gcc/x86_64-linux-gnu/11/cc1plus", vec!["cc1plus", "-quiet", "test.cpp"]),
                (
                    "/usr/libexec/gcc/x86_64-linux-gnu/11/collect2",
                    vec!["collect2", "-o", "program", "main.o"],
                ),
                (
                    "/usr/libexec/gcc/x86_64-redhat-linux/15/f951",
                    vec!["f951", "fortran.f90", "-mtune=generic", "-march=x86-64", "-o", "/tmp/cc6kwJ3Y.s"],
                ),
            ];
            for (exe, args) in &internal_cases {
                let execution = create_execution(exe, args.clone(), "/home/user");
                assert_ignored(sut.recognize(execution), "internal executable");
            }

            // Regular gcc should still be recognized as a compiler
            let gcc_execution =
                create_execution("/usr/bin/gcc", vec!["gcc", "-c", "-O2", "main.c"], "/home/user");
            assert!(matches!(sut.recognize(gcc_execution), RecognizeResult::Recognized(_)));
        }

        #[test]
        fn linker_command_with_object_files() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "gcc",
                vec!["gcc", "-o", "a.out", "source1.o", "source2.o", "-lx", "-L/usr/local/lib"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["gcc"]),
                    (Output, vec!["-o", "a.out"]),
                    (Input(FileType::Object), vec!["source1.o"]),
                    (Input(FileType::Object), vec!["source2.o"]),
                    (configures(CompilerPass::Linking), vec!["-lx"]),
                    (configures(CompilerPass::Linking), vec!["-L/usr/local/lib"]),
                ],
            );
        }

        #[test]
        fn comprehensive_linker_scenarios() {
            let sut = CompilerInterpreter::default();

            // Mixed compilation and linking
            let execution = create_execution(
                "gcc",
                vec![
                    "gcc",
                    "-o",
                    "myprogram",
                    "main.o",
                    "utils.o",
                    "lib.a",
                    "-L/usr/lib",
                    "-L",
                    "/opt/lib",
                    "-lmath",
                    "-l",
                    "pthread",
                    "-Wl,--as-needed",
                    "-static",
                    "-pie",
                ],
                "/project",
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(Recognized { interpretation, .. }) = result {
                let items = interpretation.items();
                assert!(items.len() >= 10);
                let linking_count = items
                    .iter()
                    .filter(|(kind, _)| matches!(kind, Flag(PassEffect::Configures(CompilerPass::Linking))))
                    .count();
                assert_eq!(linking_count, 7);
            }

            // Pure linking command
            let pure_linking = create_execution(
                "gcc",
                vec![
                    "gcc",
                    "-o",
                    "final_program",
                    "obj1.o",
                    "obj2.o",
                    "obj3.o",
                    "libstatic.a",
                    "-lssl",
                    "-lcrypto",
                    "-L/usr/local/ssl/lib",
                    "-Wl,-rpath,/usr/local/ssl/lib",
                ],
                "/build",
            );
            let result = sut.recognize(pure_linking);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                let object_files: Vec<_> = cmd
                    .iter()
                    .filter(|a| {
                        let args = &a.1;
                        args.len() == 1 && (args[0].ends_with(".o") || args[0].ends_with(".a"))
                    })
                    .collect();
                assert_eq!(object_files.len(), 4);
                for obj_file in object_files {
                    assert_eq!(obj_file.0, Input(FileType::Object));
                }
            }
        }

        #[test]
        fn arch_flag_preserves_argument() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "gcc",
                vec!["gcc", "-arch", "arm64", "-Wall", "-O2", "-c", "hello.c"],
                "/project",
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                let arch_arg = cmd.iter().find(|a| {
                    let tokens = &a.1;
                    tokens.len() == 2 && tokens[0] == "-arch" && tokens[1] == "arm64"
                });
                assert!(arch_arg.is_some(), "-arch arm64 should be captured as a single argument pair");
                assert_eq!(arch_arg.unwrap().0, configures(CompilerPass::Compiling));
                let bad_source = cmd.iter().any(|a| {
                    let tokens = &a.1;
                    tokens.len() == 1 && tokens[0] == "arm64"
                });
                assert!(!bad_source, "arm64 must not be misclassified as a source file");
            } else {
                panic!("Expected compiler command");
            }
        }

        // Requirements: recognition-cpp20-modules
        #[test]
        fn modules_ts_flag_recognizes_module_interface_source() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "g++",
                vec!["g++", "-std=c++20", "-fmodules-ts", "-c", "mod.cppm"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["g++"]),
                    (configures(CompilerPass::Compiling), vec!["-std=c++20"]),
                    (configures(CompilerPass::Compiling), vec!["-fmodules-ts"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (Input(FileType::SourceModule), vec!["mod.cppm"]),
                ],
            );
        }
    }

    mod clang {
        use super::*;

        #[test]
        fn simple_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("clang", vec!["clang", "-c", "-O2", "main.c"], "/project");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (configures(CompilerPass::Compiling), vec!["-O2"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        /// The value of these flags may be the next argument. It is part of the flag,
        /// not an input of the call.
        // Requirements: output-compilation-entries
        #[test]
        fn separate_value_stays_with_its_flag() {
            let cases = [
                ("--param", "ssp-buffer-size=4", configures(CompilerPass::Compiling)),
                ("--stdlib", "libc++", configures(CompilerPass::Preprocessing)),
                ("--std", "c11", configures(CompilerPass::Compiling)),
                ("-include-pch", "pch.pch", configures(CompilerPass::Preprocessing)),
                ("-cxx-isystem", "include", configures(CompilerPass::Preprocessing)),
                ("-iframework", "/Frameworks", configures(CompilerPass::Preprocessing)),
                ("-ivfsoverlay", "overlay.yaml", configures(CompilerPass::Preprocessing)),
                ("-working-directory", "/project", configures(CompilerPass::Compiling)),
                ("-serialize-diagnostics", "main.dia", driver()),
                ("-fdebug-compilation-dir", ".", configures(CompilerPass::Compiling)),
                ("-mmlir", "--help", configures(CompilerPass::Compiling)),
                ("-Xoffload-linker", "--lto", configures(CompilerPass::Linking)),
                ("-compatibility_version", "1.0", configures(CompilerPass::Linking)),
                ("-exported_symbols_list", "symbols.txt", configures(CompilerPass::Linking)),
                ("-undefined", "dynamic_lookup", configures(CompilerPass::Linking)),
                ("-weak_framework", "Cocoa", configures(CompilerPass::Linking)),
            ];

            assert_calls(
                cases
                    .into_iter()
                    .map(|(flag, value, item)| {
                        (
                            vec!["clang", flag, value, "-c", "main.c"],
                            vec![
                                (Compiler, vec!["clang"]),
                                (item, vec![flag, value]),
                                (stops_at(CompilerPass::Assembling), vec!["-c"]),
                                (source(), vec!["main.c"]),
                            ],
                        )
                    })
                    .collect(),
            );
        }

        #[test]
        fn specific_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang++",
                vec![
                    "clang++",
                    "-Weverything",
                    "--target",
                    "x86_64-apple-darwin",
                    "-fsanitize=address",
                    "-std=c++20",
                    "main.cpp",
                ],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang++"]),
                    (none(), vec!["-Weverything"]),
                    (configures(CompilerPass::Compiling), vec!["--target", "x86_64-apple-darwin"]),
                    (configures(CompilerPass::Compiling), vec!["-fsanitize=address"]),
                    (configures(CompilerPass::Compiling), vec!["-std=c++20"]),
                    (source(), vec!["main.cpp"]),
                ],
            );
        }

        #[test]
        fn optimization_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec!["clang", "-O3", "-flto", "-fsave-optimization-record", "main.c"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (configures(CompilerPass::Compiling), vec!["-O3"]),
                    (configures(CompilerPass::Compiling), vec!["-flto"]),
                    (configures(CompilerPass::Compiling), vec!["-fsave-optimization-record"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        #[test]
        fn target_flag_variations() {
            let sut = CompilerInterpreter::default();

            for (args, expected_flag_args) in [
                (
                    vec!["clang", "--target", "arm64-apple-macos", "main.c"],
                    vec!["--target", "arm64-apple-macos"],
                ),
                (
                    vec!["clang", "-target", "arm64-apple-macos", "main.c"],
                    vec!["-target", "arm64-apple-macos"],
                ),
            ] {
                let execution = create_execution("clang", args, "/project");
                let result = sut.recognize(execution);
                if let RecognizeResult::Recognized(recognized) = result {
                    let cmd = recognized.interpretation.items();
                    assert_eq!(cmd.len(), 3);
                    assert_eq!(cmd[1].1, expected_flag_args);
                }
            }
        }

        #[test]
        fn sanitizer_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec![
                    "clang",
                    "-fsanitize=address,undefined",
                    "-fsanitize-recover=unsigned-integer-overflow",
                    "-fsanitize-ignorelist=mylist.txt",
                    "main.c",
                ],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (configures(CompilerPass::Compiling), vec!["-fsanitize=address,undefined"]),
                    (
                        configures(CompilerPass::Compiling),
                        vec!["-fsanitize-recover=unsigned-integer-overflow"],
                    ),
                    (configures(CompilerPass::Compiling), vec!["-fsanitize-ignorelist=mylist.txt"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        #[test]
        fn mllvm_flag() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec!["clang", "-O2", "-mllvm", "-inline-threshold=100", "myfile.c"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (configures(CompilerPass::Compiling), vec!["-O2"]),
                    (configures(CompilerPass::Compiling), vec!["-mllvm", "-inline-threshold=100"]),
                    (source(), vec!["myfile.c"]),
                ],
            );
        }

        #[test]
        fn mllvm_flag_equals_form() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec!["clang", "-O2", "-mllvm=-inline-threshold=100", "myfile.c"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (configures(CompilerPass::Compiling), vec!["-O2"]),
                    (configures(CompilerPass::Compiling), vec!["-mllvm=-inline-threshold=100"]),
                    (source(), vec!["myfile.c"]),
                ],
            );
        }

        #[test]
        fn comprehensive_flag_coverage() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec![
                    "clang",
                    "-c",
                    "-Wall",
                    "-Weverything",
                    "-O2",
                    "-g",
                    "-fmodules",
                    "-fcolor-diagnostics",
                    "-I/usr/include",
                    "-D_GNU_SOURCE",
                    "--target=x86_64-linux-gnu",
                    "-fsanitize=address",
                    "main.c",
                ],
                "/project",
            );
            if let RecognizeResult::Recognized(Recognized { interpretation, .. }) = sut.recognize(execution) {
                let items = interpretation.items();
                assert_eq!(items.len(), 13);
                for (i, (kind, _)) in items.iter().enumerate().take(12).skip(1) {
                    match kind {
                        Flag(PassEffect::Configures(_))
                        | Flag(PassEffect::StopsAt(_))
                        | Flag(PassEffect::None) => {}
                        other => panic!("Unexpected argument kind at index {}: {:?}", i, other),
                    }
                }
                assert_eq!(items[12].0, Input(FileType::Source));
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn cross_compilation_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec![
                    "clang",
                    "--target=aarch64-linux-gnu",
                    "--gcc-toolchain=/opt/gcc-cross",
                    "--gcc-install-dir=/opt/gcc",
                    "-triple",
                    "arm64-apple-ios",
                    "main.c",
                ],
                "/project",
            );
            if let RecognizeResult::Recognized(recognized) = sut.recognize(execution) {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 6);
                for argument in &cmd[1..5] {
                    assert_eq!(argument.0, configures(CompilerPass::Compiling));
                }
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn cuda_and_openmp_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec![
                    "clang",
                    "--cuda-path=/usr/local/cuda",
                    "--cuda-gpu-arch=sm_70",
                    "-fcuda-rdc",
                    "-fopenmp",
                    "-fopenmp-targets=nvptx64",
                    "main.cu",
                ],
                "/project",
            );
            if let RecognizeResult::Recognized(recognized) = sut.recognize(execution) {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 7);
                for argument in &cmd[1..6] {
                    assert_eq!(argument.0, configures(CompilerPass::Compiling));
                }
                assert_eq!(cmd[6].0, Input(FileType::Source));
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn framework_and_plugin_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec![
                    "clang",
                    "-F/System/Library/Frameworks",
                    "-framework",
                    "Foundation",
                    "-load",
                    "/path/to/plugin.so",
                    "-plugin",
                    "my-plugin",
                    "main.m",
                ],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (configures(CompilerPass::Compiling), vec!["-F/System/Library/Frameworks"]),
                    (configures(CompilerPass::Linking), vec!["-framework", "Foundation"]),
                    (configures(CompilerPass::Compiling), vec!["-load", "/path/to/plugin.so"]),
                    (configures(CompilerPass::Compiling), vec!["-plugin", "my-plugin"]),
                    (source(), vec!["main.m"]),
                ],
            );
        }

        #[test]
        fn analysis_and_codegen_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec![
                    "clang",
                    "--analyze",
                    "-Xanalyzer",
                    "-analyzer-output=text",
                    "-emit-llvm",
                    "-fprofile-instr-generate",
                    "main.c",
                ],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (configures(CompilerPass::Compiling), vec!["--analyze"]),
                    (configures(CompilerPass::Compiling), vec!["-Xanalyzer", "-analyzer-output=text"]),
                    (configures(CompilerPass::Compiling), vec!["-emit-llvm"]),
                    (configures(CompilerPass::Compiling), vec!["-fprofile-instr-generate"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        #[test]
        fn compilation_database_flag() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang",
                vec!["clang", "-MJ", "compile_commands.json", "main.c"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang"]),
                    (configures(CompilerPass::Preprocessing), vec!["-MJ", "compile_commands.json"]),
                    (source(), vec!["main.c"]),
                ],
            );
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_cpath() {
            let sut = CompilerInterpreter::default();
            let cpath = create_path_string(&["/usr/include", "/opt/include"]);
            let mut env = HashMap::new();
            env.insert("CPATH", cpath.as_str());
            let execution = create_execution_with_env(
                "clang",
                vec!["clang", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 6);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-I".to_string()));
                assert!(args.contains(&"/usr/include".to_string()));
                assert!(args.contains(&"/opt/include".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_c_include_path() {
            let sut = CompilerInterpreter::default();
            let mut env = HashMap::new();
            env.insert("C_INCLUDE_PATH", "/usr/local/include");
            let execution = create_execution_with_env(
                "clang",
                vec!["clang", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 5);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-isystem".to_string()));
                assert!(args.contains(&"/usr/local/include".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_cplus_include_path() {
            let sut = CompilerInterpreter::default();
            let mut env = HashMap::new();
            env.insert("CPLUS_INCLUDE_PATH", "/usr/include/c++/11");
            let execution = create_execution_with_env(
                "clang++",
                vec!["clang++", "-c", "main.cpp", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 5);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-isystem".to_string()));
                assert!(args.contains(&"/usr/include/c++/11".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_multiple() {
            let sut = CompilerInterpreter::default();
            let cpath = create_path_string(&["/usr/include", "/opt/include"]);
            let mut env = HashMap::new();
            env.insert("CPATH", cpath.as_str());
            env.insert("C_INCLUDE_PATH", "/usr/local/include");
            env.insert("CPLUS_INCLUDE_PATH", "/usr/include/c++/11");
            let execution = create_execution_with_env(
                "clang",
                vec!["clang", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 8);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"/usr/include".to_string()));
                assert!(args.contains(&"/opt/include".to_string()));
                assert!(args.contains(&"/usr/local/include".to_string()));
                assert!(args.contains(&"/usr/include/c++/11".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn environment_variables_empty_paths() {
            let sut = CompilerInterpreter::default();
            let c_include_path = create_path_string(&["", "", "", ""]);
            let mut env = HashMap::new();
            env.insert("CPATH", "");
            env.insert("C_INCLUDE_PATH", c_include_path.as_str());
            let execution = create_execution_with_env(
                "clang",
                vec!["clang", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 4);
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_objc_include_path() {
            let sut = CompilerInterpreter::default();
            let objc_include_path = create_path_string(&["/System/Library/Frameworks", "/usr/local/objc"]);
            let mut env = HashMap::new();
            env.insert("OBJC_INCLUDE_PATH", objc_include_path.as_str());
            let execution = create_execution_with_env(
                "clang",
                vec!["clang", "-c", "main.m", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 6);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"-isystem".to_string()));
                assert!(args.contains(&"/System/Library/Frameworks".to_string()));
                assert!(args.contains(&"/usr/local/objc".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        /// Uses contains-checks instead of assert_command because environment
        /// variable processing order may not match HashMap iteration order.
        #[test]
        fn environment_variables_all_types() {
            let sut = CompilerInterpreter::default();
            let mut env = HashMap::new();
            env.insert("CPATH", "/usr/include");
            env.insert("C_INCLUDE_PATH", "/usr/local/include");
            env.insert("CPLUS_INCLUDE_PATH", "/usr/include/c++/11");
            env.insert("OBJC_INCLUDE_PATH", "/System/Library/Frameworks");
            let execution = create_execution_with_env(
                "clang",
                vec!["clang", "-c", "main.c", "-o", "main.o"],
                "/project",
                env,
            );
            let result = sut.recognize(execution);
            if let RecognizeResult::Recognized(recognized) = result {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 8);
                let args: Vec<String> = cmd.iter().flat_map(|a| a.1.clone()).collect();
                assert!(args.contains(&"/usr/include".to_string()));
                assert!(args.contains(&"/usr/local/include".to_string()));
                assert!(args.contains(&"/usr/include/c++/11".to_string()));
                assert!(args.contains(&"/System/Library/Frameworks".to_string()));
                assert!(args.contains(&"-I".to_string()));
                assert!(args.contains(&"-isystem".to_string()));
            } else {
                panic!("Expected compiler command");
            }
        }

        #[test]
        fn cc1_invocation_ignored() {
            let sut = CompilerInterpreter::default();

            // User-facing clang command should be recognized
            let user_execution = create_execution(
                "clang++",
                vec!["clang++", "-c", "-std=c++23", "-o", "hello-world", "hello-world.cpp"],
                "/home/user/project",
            );
            if let RecognizeResult::Recognized(recognized) = sut.recognize(user_execution) {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 5);
                assert_eq!(cmd[0].0, Compiler);
            } else {
                panic!("Expected compiler command for user-facing invocation");
            }

            // Internal -cc1 clang command should be ignored
            let cc1_execution = create_execution(
                "clang++",
                vec![
                    "clang++",
                    "-cc1",
                    "-triple",
                    "x86_64-pc-linux-gnu",
                    "-emit-obj",
                    "-dumpdir",
                    "hello-world-",
                    "-disable-free",
                    "-clear-ast-before-backend",
                    "-disable-llvm-verifier",
                    "-discard-value-names",
                    "-main-file-name",
                    "hello-world.cpp",
                    "-mrelocation-model",
                    "pic",
                    "-pic-level",
                    "2",
                    "-pic-is-pie",
                    "-mframe-pointer=all",
                    "-fmath-errno",
                    "-ffp-contract=on",
                    "-fno-rounding-math",
                    "-mconstructor-aliases",
                    "-funwind-tables=2",
                    "-target-cpu",
                    "x86-64",
                    "-tune-cpu",
                    "generic",
                    "-debugger-tuning=gdb",
                    "-fdebug-compilation-dir=/home/user/project",
                    "-fcoverage-compilation-dir=/home/user/project",
                    "-resource-dir",
                    "/usr/lib/clang/20",
                    "-std=c++23",
                    "-fdeprecated-macro",
                    "-ferror-limit",
                    "19",
                    "-stack-protector",
                    "2",
                    "-fgnuc-version=4.2.1",
                    "-fno-implicit-modules",
                    "-fskip-odr-check-in-gmf",
                    "-fcxx-exceptions",
                    "-fexceptions",
                    "-fcolor-diagnostics",
                    "-faddrsig",
                    "-D__GCC_HAVE_DWARF2_CFI_ASM=1",
                    "-x",
                    "c++",
                    "-o",
                    "/tmp/hello-world-bd186e.o",
                    "hello-world.cpp",
                ],
                "/home/user/project",
            );
            assert_ignored(sut.recognize(cc1_execution), "internal invocation");
        }

        // Requirements: recognition-cpp20-modules
        #[test]
        fn precompile_module_interface_does_not_source_the_output() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang++",
                vec!["clang++", "--precompile", "-std=c++20", "foo.cppm", "-o", "foo.pcm"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang++"]),
                    (stops_at(CompilerPass::Compiling), vec!["--precompile"]),
                    (configures(CompilerPass::Compiling), vec!["-std=c++20"]),
                    (Input(FileType::SourceModule), vec!["foo.cppm"]),
                    (Output, vec!["-o", "foo.pcm"]),
                ],
            );
        }

        // Requirements: recognition-cpp20-modules
        #[test]
        fn module_file_flag_consumes_precompiled_module_without_sourcing_it() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "clang++",
                vec!["clang++", "-std=c++20", "-fmodule-file=foo=foo.pcm", "-c", "main.cpp"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["clang++"]),
                    (configures(CompilerPass::Compiling), vec!["-std=c++20"]),
                    (configures(CompilerPass::Compiling), vec!["-fmodule-file=foo=foo.pcm"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (source(), vec!["main.cpp"]),
                ],
            );
        }
    }

    mod flang {
        use super::*;

        #[test]
        fn basic() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "flang",
                vec!["flang", "-fbackslash", "-ffree-form", "-J/path/to/modules", "-cpp", "main.f90"],
                "/project",
            );
            if let RecognizeResult::Recognized(recognized) = sut.recognize(execution) {
                let cmd = recognized.interpretation.items();
                assert_eq!(cmd.len(), 6);
                assert_eq!(cmd[1].0, configures(CompilerPass::Compiling));
                assert_eq!(cmd[2].0, configures(CompilerPass::Compiling));
                assert_eq!(cmd[3].0, configures(CompilerPass::Compiling));
                assert_eq!(cmd[4].0, configures(CompilerPass::Preprocessing));
            } else {
                panic!("Expected compiler command for Flang");
            }
        }

        /// The value of these flags may be the next argument. It is part of the flag,
        /// not an input of the call.
        // Requirements: output-compilation-entries
        #[test]
        fn separate_value_stays_with_its_flag() {
            let cases = [
                ("-J", "build/mod", configures(CompilerPass::Compiling)),
                ("-target", "aarch64-linux-gnu", configures(CompilerPass::Compiling)),
                ("-resource-dir", "/opt/flang", configures(CompilerPass::Compiling)),
                ("-mllvm", "-debug", configures(CompilerPass::Compiling)),
                ("-rpath", "/opt/lib", configures(CompilerPass::Linking)),
            ];

            assert_calls(
                cases
                    .into_iter()
                    .map(|(flag, value, item)| {
                        (
                            vec!["flang", flag, value, "-c", "main.f90"],
                            vec![
                                (Compiler, vec!["flang"]),
                                (item, vec![flag, value]),
                                (stops_at(CompilerPass::Assembling), vec!["-c"]),
                                (source(), vec!["main.f90"]),
                            ],
                        )
                    })
                    .collect(),
            );
        }
    }

    mod cuda {
        use super::*;

        #[test]
        fn basic_compilation() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("nvcc", vec!["nvcc", "-c", "kernel.cu", "-o", "kernel.o"], "/test");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["nvcc"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (source(), vec!["kernel.cu"]),
                    (Output, vec!["-o", "kernel.o"]),
                ],
            );
        }

        #[test]
        fn gpu_architecture_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "nvcc",
                vec![
                    "nvcc",
                    "--gpu-architecture=sm_80",
                    "-arch=sm_70",
                    "--gpu-code=sm_80,compute_80",
                    "-c",
                    "kernel.cu",
                ],
                "/test",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["nvcc"]),
                    (configures(CompilerPass::Compiling), vec!["--gpu-architecture=sm_80"]),
                    (configures(CompilerPass::Compiling), vec!["-arch=sm_70"]),
                    (configures(CompilerPass::Compiling), vec!["--gpu-code=sm_80,compute_80"]),
                    (stops_at(CompilerPass::Assembling), vec!["-c"]),
                    (source(), vec!["kernel.cu"]),
                ],
            );
        }

        #[test]
        fn device_compilation_modes() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "nvcc",
                vec!["nvcc", "--device-c", "--relocatable-device-code=true", "kernel.cu", "-o", "kernel.o"],
                "/test",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["nvcc"]),
                    (stops_at(CompilerPass::Assembling), vec!["--device-c"]),
                    (configures(CompilerPass::Compiling), vec!["--relocatable-device-code=true"]),
                    (source(), vec!["kernel.cu"]),
                    (Output, vec!["-o", "kernel.o"]),
                ],
            );
        }

        #[test]
        fn host_compiler_passthrough() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "nvcc",
                vec!["nvcc", "-Xcompiler", "-Wall", "-Xlinker", "-rpath=/usr/lib", "main.cu"],
                "/test",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["nvcc"]),
                    (configures(CompilerPass::Compiling), vec!["-Xcompiler"]),
                    (none(), vec!["-Wall"]),
                    (configures(CompilerPass::Linking), vec!["-Xlinker"]),
                    (unknown(), vec!["-rpath=/usr/lib"]),
                    (source(), vec!["main.cu"]),
                ],
            );
        }

        #[test]
        fn debug_and_optimization() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "nvcc",
                vec!["nvcc", "-G", "--generate-line-info", "-O2", "--use_fast_math", "kernel.cu"],
                "/test",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["nvcc"]),
                    (configures(CompilerPass::Compiling), vec!["-G"]),
                    (configures(CompilerPass::Compiling), vec!["--generate-line-info"]),
                    (configures(CompilerPass::Compiling), vec!["-O2"]),
                    (configures(CompilerPass::Compiling), vec!["--use_fast_math"]),
                    (source(), vec!["kernel.cu"]),
                ],
            );
        }

        #[test]
        fn flag_formats() {
            let sut = CompilerInterpreter::default();

            for args in [
                vec!["nvcc", "--gpu-architecture=sm_80", "-c", "kernel.cu"],
                vec!["nvcc", "--gpu-architecture", "sm_80", "-c", "kernel.cu"],
            ] {
                let execution = create_execution("nvcc", args, "/test");
                let result = sut.recognize(execution);
                if let RecognizeResult::Recognized(recognized) = result {
                    let cmd = recognized.interpretation.items();
                    assert_eq!(cmd.len(), 4);
                    assert_eq!(cmd[1].0, configures(CompilerPass::Compiling));
                }
            }
        }

        /// Each row is one option (as tokens) and the item it becomes in
        /// `nvcc <option> a.cu`. A value must stay with its option, so the
        /// source after it is still `a.cu`.
        // Requirements: output-compilation-entries
        #[test]
        fn documented_options() {
            use CompilerPass::*;
            let rows: Vec<(Vec<&str>, Item)> = vec![
                // Phases (4.2.2)
                (vec!["--cuda"], stops_at(Compiling)),
                (vec!["-cuda"], stops_at(Compiling)),
                (vec!["--optix-ir"], stops_at(Compiling)),
                (vec!["-optix-ir"], stops_at(Compiling)),
                (vec!["--ltoir"], stops_at(Compiling)),
                (vec!["-ltoir"], stops_at(Compiling)),
                (vec!["--tilefatbin"], stops_at(Compiling)),
                (vec!["-tilefatbin"], stops_at(Compiling)),
                (vec!["--tilecubin"], stops_at(Compiling)),
                (vec!["-tilecubin"], stops_at(Compiling)),
                (vec!["--tilebc"], stops_at(Compiling)),
                (vec!["-tilebc"], stops_at(Compiling)),
                (vec!["-link"], configures(Linking)),
                (vec!["-lib"], configures(Linking)),
                (vec!["-lto"], configures(Compiling)),
                (vec!["--generate-dependencies"], stops_at(Preprocessing)),
                (vec!["--generate-nonsystem-dependencies"], stops_at(Preprocessing)),
                (vec!["--generate-dependencies-with-compile"], configures(Preprocessing)),
                // Files and paths (4.2.1)
                (vec!["-odir", "build"], driver()),
                (vec!["-odir=build"], driver()),
                (vec!["--output-directory", "build"], driver()),
                (vec!["--pre-include", "pre.h"], configures(Preprocessing)),
                (vec!["--define-macro", "X=1"], configures(Preprocessing)),
                (vec!["--system-include", "inc"], configures(Preprocessing)),
                (vec!["-isystem=inc"], configures(Preprocessing)),
                (vec!["--library", "m"], configures(Linking)),
                (vec!["--library-path", "lib"], configures(Linking)),
                (vec!["-MF", "a.d"], configures(Preprocessing)),
                (vec!["-MF=a.d"], configures(Preprocessing)),
                (vec!["-MT", "a.o"], configures(Preprocessing)),
                (vec!["-arbin", "ar"], configures(Linking)),
                (vec!["-cudart", "static"], configures(Linking)),
                (vec!["-cudart=static"], configures(Linking)),
                (vec!["-cudadevrt", "none"], configures(Linking)),
                (vec!["-ldir", "libdevice"], configures(Compiling)),
                (vec!["--libdevice-directory=libdevice"], configures(Compiling)),
                (vec!["-target-dir", "x86_64-linux"], driver()),
                (vec!["-allow-unsupported-compiler"], driver()),
                // Behavior (4.2.3)
                (vec!["-Ofc", "max"], configures(Compiling)),
                (vec!["-dopt", "on"], configures(Compiling)),
                (vec!["-dopt=on"], configures(Compiling)),
                (vec!["-compress-mode", "size"], configures(Compiling)),
                (vec!["-opt-info", "inline"], configures(Compiling)),
                (vec!["-split-compile", "4"], configures(Compiling)),
                (vec!["-split-compile=4"], configures(Compiling)),
                (vec!["-ftemplate-depth", "512"], configures(Compiling)),
                (vec!["-ftemplate-backtrace-limit", "0"], configures(Compiling)),
                (vec!["-hls", "use-lcs"], configures(Linking)),
                (vec!["--host-linker-script=gen-lcs"], configures(Linking)),
                (vec!["-noeh"], configures(Compiling)),
                (vec!["-nohdinitlist"], configures(Compiling)),
                (vec!["-expt-relaxed-constexpr"], configures(Compiling)),
                (vec!["--m64"], configures(Compiling)),
                (vec!["--shared"], configures(Linking)),
                (vec!["--frandom-seed=7"], configures(Compiling)),
                // Options for the tools (4.2.4)
                (vec!["-Xcompiler=-Wall"], configures(Compiling)),
                (vec!["-Xlinker=-rpath"], configures(Linking)),
                (vec!["--compiler-options", "-Wall"], configures(Compiling)),
                (vec!["--compiler-options=-Wall"], configures(Compiling)),
                (vec!["--linker-options", "-rpath"], configures(Linking)),
                (vec!["-Xptxas", "-v"], configures(Assembling)),
                (vec!["-Xptxas", "-c"], configures(Assembling)),
                (vec!["-Xptxas=-v"], configures(Assembling)),
                (vec!["--ptxas-options", "-v"], configures(Assembling)),
                (vec!["-Xnvlink", "--verbose"], configures(Linking)),
                (vec!["-Xarchive", "-s"], configures(Linking)),
                (vec!["-Xtileiras", "-v"], configures(Assembling)),
                // Driver (4.2.5)
                (vec!["--threads", "4"], driver()),
                (vec!["--threads=4"], driver()),
                (vec!["-t", "4"], driver()),
                (vec!["-t4"], driver()),
                (vec!["-keep"], driver()),
                (vec!["-keep-dir", "tmp"], driver()),
                (vec!["--save-temps"], driver()),
                (vec!["--run-args", "1,2"], driver()),
                (vec!["-dp", "/cygdrive"], driver()),
                (vec!["-idp", "/cygdrive"], driver()),
                (vec!["-ddp", "/cygdrive"], driver()),
                (vec!["-default-stream", "per-thread"], configures(Compiling)),
                (vec!["-nodlink"], configures(Linking)),
                (vec!["-forward-unknown-opts"], driver()),
                (vec!["--clean-targets"], info()),
                (vec!["--static-global-template-stub=false"], configures(Compiling)),
                (vec!["-static-global-template-stub", "false"], configures(Compiling)),
                // Code generation (4.2.7)
                (vec!["-rdc=true"], configures(Compiling)),
                (vec!["-rdc", "true"], configures(Compiling)),
                (vec!["-ftz=true"], configures(Compiling)),
                (vec!["--ftz=true"], configures(Compiling)),
                (vec!["-prec-div", "false"], configures(Compiling)),
                (vec!["--fmad=false"], configures(Compiling)),
                (vec!["-e", "_Z3foov"], configures(Compiling)),
                (vec!["--entries", "_Z3foov"], configures(Compiling)),
                (vec!["-jtd", "50"], configures(Compiling)),
                // Generic (4.2.8)
                (vec!["-Werror", "cross-execution-space-call"], none()),
                (vec!["--Werror=all-warnings"], none()),
                (vec!["-diag-suppress", "177"], none()),
                (vec!["--diag-error=177"], none()),
                (vec!["-w"], none()),
                (vec!["-fmax-errors", "5"], configures(Compiling)),
                (vec!["-device-stack-protector", "true"], configures(Compiling)),
                (vec!["-optf", "opts.txt"], driver()),
                (vec!["-time", "t.csv"], driver()),
                (vec!["-h"], info()),
                (vec!["-V"], info()),
                (vec!["--list-gpu-arch"], info()),
                (vec!["-arch-ls"], info()),
                (vec!["--list-gpu-code"], info()),
                (vec!["-code-ls"], info()),
            ];
            let table = rows
                .into_iter()
                .map(|(option, item)| {
                    let mut argv = vec!["nvcc"];
                    argv.extend(&option);
                    argv.push("a.cu");
                    (argv, vec![(Compiler, vec!["nvcc"]), (item, option), (source(), vec!["a.cu"])])
                })
                .collect();
            assert_calls(table);
        }

        // Requirements: output-compilation-entries
        #[test]
        fn output_options() {
            assert_calls(vec![
                (
                    vec!["nvcc", "-o=a.o", "-c", "a.cu"],
                    vec![
                        (Compiler, vec!["nvcc"]),
                        (Output, vec!["-o=a.o"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (source(), vec!["a.cu"]),
                    ],
                ),
                (
                    vec!["nvcc", "--output-file=a.o", "-c", "a.cu"],
                    vec![
                        (Compiler, vec!["nvcc"]),
                        (Output, vec!["--output-file=a.o"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (source(), vec!["a.cu"]),
                    ],
                ),
            ]);
        }

        #[test]
        fn specific_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("nvcc", vec!["nvcc", "--compile", "kernel.cu"], "/test");
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["nvcc"]),
                    (stops_at(CompilerPass::Assembling), vec!["--compile"]),
                    (source(), vec!["kernel.cu"]),
                ],
            );
        }
    }

    mod intel_fortran {
        use super::*;

        #[test]
        fn basic_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("ifort", vec!["ifort", "-c", "test.f90"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 3);
                assert_eq!(parsed[1].0, stops_at(CompilerPass::Assembling));
            }
        }

        #[test]
        fn preprocessing_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "ifort",
                vec!["ifort", "-fpp", "-DDEBUG", "-I/usr/include", "test.f90"],
                "/project",
            );
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed[1].0, configures(CompilerPass::Preprocessing));
                assert_eq!(parsed[2].0, configures(CompilerPass::Preprocessing));
            }
        }

        #[test]
        fn linking_flags() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("ifort", vec!["ifort", "-shared-intel", "-lm", "test.o"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed[1].0, configures(CompilerPass::Linking));
                assert_eq!(parsed[2].0, configures(CompilerPass::Linking));
            }
        }

        #[test]
        fn info_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("ifort", vec!["ifort", "--version"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed[1].0, info());
            }
        }
    }

    mod cray_fortran {
        use super::*;

        #[test]
        fn basic_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("crayftn", vec!["crayftn", "-c", "test.f90"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 3);
                assert_eq!(parsed[1].0, stops_at(CompilerPass::Assembling));
            }
        }

        #[test]
        fn preprocessing_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "crayftn",
                vec!["crayftn", "-DDEBUG", "-I/usr/include", "test.f90"],
                "/project",
            );
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed[1].0, configures(CompilerPass::Preprocessing));
                assert_eq!(parsed[2].0, configures(CompilerPass::Preprocessing));
            }
        }

        #[test]
        fn linking_flags() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("crayftn", vec!["crayftn", "-add-rpath", "-lm", "test.o"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed[1].0, configures(CompilerPass::Linking));
                assert_eq!(parsed[2].0, configures(CompilerPass::Linking));
            }
        }

        #[test]
        fn cray_specific_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "crayftn",
                vec!["crayftn", "-craylibs", "-target-cpu=x86_64", "test.f90"],
                "/project",
            );
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 4);
                assert_eq!(parsed[1].0, none());
                assert_eq!(parsed[2].0, none());
            }
        }

        #[test]
        fn openmp_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("crayftn", vec!["crayftn", "-openmp", "test.f90"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 3);
                assert_eq!(parsed[1].0, none());
            }
        }
    }

    mod mpi {
        use super::*;

        // Requirements: recognition-compiler-names
        #[test]
        fn basic_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("mpicc", vec!["mpicc", "-c", "hello.c"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 3);
                assert_eq!(parsed[1].0, stops_at(CompilerPass::Assembling));
                assert_eq!(parsed[2].0, Input(FileType::Source));
            }
        }

        /// Watch-out from the requirement: the glued form `-cc=gcc` must stay
        /// a single token, and must not swallow the source file that follows.
        // Requirements: recognition-compiler-names
        #[test]
        fn compiler_override_glued_form_keeps_single_token_and_source() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("mpicc", vec!["mpicc", "-cc=gcc", "-c", "hello.c"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 4);
                assert_eq!(parsed[1].0, driver());
                assert_eq!(
                    parsed[1].1,
                    vec!["-cc=gcc".to_string()],
                    "-cc=gcc must be retained as a single token"
                );
                assert_eq!(parsed[2].0, stops_at(CompilerPass::Assembling));
                assert_eq!(parsed[3].0, Input(FileType::Source));
                assert_eq!(parsed[3].1, vec!["hello.c".to_string()]);
            }
        }

        /// The separate-token spelling (`-cc gcc`) must consume the value too,
        /// or "gcc" would be misread as a phantom source file.
        // Requirements: recognition-compiler-names
        #[test]
        fn compiler_override_separate_form_consumes_value() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("mpicc", vec!["mpicc", "-cc", "gcc", "-c", "hello.c"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                let source_count = parsed.iter().filter(|a| matches!(a.0, Input(_))).count();
                assert_eq!(source_count, 1, "only hello.c must be a source, got {:?}", parsed);
                assert_eq!(parsed[1].0, driver());
                assert_eq!(parsed[1].1, vec!["-cc".to_string(), "gcc".to_string()]);
            }
        }

        /// Launcher-info invocations classify as info-and-exit, which the
        /// output converter uses to skip emitting a database entry.
        // Requirements: recognition-compiler-names
        #[test]
        fn launcher_info_flags_are_info_and_exit() {
            let sut = CompilerInterpreter::default();
            for args in [vec!["mpicc", "-showme"], vec!["mpicc", "-show"], vec!["mpicc", "-compile_info"]] {
                let execution = create_execution("mpicc", args.clone(), "/project");
                let result = sut.recognize(execution);
                assert!(matches!(result, RecognizeResult::Recognized(_)), "args: {:?}", args);
                if let RecognizeResult::Recognized(recognized) = result {
                    let parsed = recognized.interpretation.items();
                    assert_eq!(parsed[1].0, info(), "args: {:?}", args);
                }
            }
        }
    }

    mod qnx {
        use super::*;

        // Requirements: recognition-compiler-names
        #[test]
        fn basic_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("qcc", vec!["qcc", "-c", "hello.c"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 3);
                assert_eq!(parsed[1].0, stops_at(CompilerPass::Assembling));
                assert_eq!(parsed[2].0, Input(FileType::Source));
            }
        }

        /// QNX's variant selector is attached-value only (`-Vgcc_ntoaarch64le`);
        /// a bare `-V` (no attached value) lists variants. Both spellings are
        /// modeled as a prefix pattern with 0 extra args, so the token is never
        /// split and never swallows a following source file.
        // Requirements: recognition-compiler-names
        #[test]
        fn variant_selector_is_retained_and_does_not_swallow_source() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("qcc", vec!["qcc", "-Vgcc_ntoaarch64le", "-c", "hello.c"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 4);
                assert_eq!(parsed[1].0, driver());
                assert_eq!(
                    parsed[1].1,
                    vec!["-Vgcc_ntoaarch64le".to_string()],
                    "-Vgcc_ntoaarch64le must be retained as a single token"
                );
                assert_eq!(parsed[2].0, stops_at(CompilerPass::Assembling));
                assert_eq!(parsed[3].0, Input(FileType::Source));
                assert_eq!(parsed[3].1, vec!["hello.c".to_string()]);
            }
        }

        /// A bare `-V` (no attached value) must also be treated as a driver
        /// option, never as a source file.
        // Requirements: recognition-compiler-names
        #[test]
        fn bare_variant_listing_flag_is_a_driver_option() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("qcc", vec!["qcc", "-V", "-c", "hello.c"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed[1].0, driver());
                let source_count = parsed.iter().filter(|a| matches!(a.0, Input(_))).count();
                assert_eq!(source_count, 1, "only hello.c must be a source, got {:?}", parsed);
            }
        }
    }

    mod nasm {
        use super::*;

        /// The separate-token form of `-f` (output format) must consume its
        /// value so it is never mis-classified as a second source file, and
        /// the `-o` output pair must not swallow the assembly source that
        /// precedes it.
        // Requirements: recognition-compiler-names
        #[test]
        fn separate_format_value_is_consumed_not_classified_as_source() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "nasm",
                vec!["nasm", "-f", "elf64", "hello.asm", "-o", "hello.o"],
                "/project",
            );
            let result = sut.recognize(execution);
            assert_command(
                result,
                vec![
                    (Compiler, vec!["nasm"]),
                    (configures(CompilerPass::Compiling), vec!["-f", "elf64"]),
                    (Input(FileType::Assembly), vec!["hello.asm"]),
                    (Output, vec!["-o", "hello.o"]),
                ],
            );
        }

        /// NASM's canonical lowercase `-d` define must consume its value even
        /// when that value ends in a source extension (`-d NAME=release.asm`
        /// parameterizes a %include); leaking it into source detection would
        /// fabricate a second compilation entry.
        // Requirements: recognition-compiler-names
        #[test]
        fn lowercase_define_value_with_source_extension_is_not_a_source() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "nasm",
                vec!["nasm", "-d", "CONFIG=release.asm", "-f", "elf64", "hello.asm"],
                "/project",
            );
            let result = sut.recognize(execution);
            assert_command(
                result,
                vec![
                    (Compiler, vec!["nasm"]),
                    (configures(CompilerPass::Preprocessing), vec!["-d", "CONFIG=release.asm"]),
                    (configures(CompilerPass::Compiling), vec!["-f", "elf64"]),
                    (Input(FileType::Assembly), vec!["hello.asm"]),
                ],
            );
        }

        /// The glued form (`-felf64`) must be recognized the same way as the
        /// separate-token form.
        // Requirements: recognition-compiler-names
        #[test]
        fn glued_format_value_is_consumed_not_classified_as_source() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("nasm", vec!["nasm", "-felf64", "hello.asm"], "/project");
            let result = sut.recognize(execution);
            assert_command(
                result,
                vec![
                    (Compiler, vec!["nasm"]),
                    (configures(CompilerPass::Compiling), vec!["-felf64"]),
                    (Input(FileType::Assembly), vec!["hello.asm"]),
                ],
            );
        }

        /// `nasm -v` prints version info and exits; there is no source
        /// argument, so no compilation entry can be synthesized from it.
        // Requirements: recognition-compiler-names
        #[test]
        fn version_flag_has_no_source_argument() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("nasm", vec!["nasm", "-v"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed[1].0, info());
                assert!(!parsed.iter().any(|a| matches!(a.0, Input(_))), "got {:?}", parsed);
            }
        }

        /// YASM's long `--version` option is covered by the `--*` catch-all
        /// (no separate-token value ever follows a YASM long option), and
        /// still has no source argument to build an entry from.
        // Requirements: recognition-compiler-names
        #[test]
        fn yasm_long_version_option_has_no_source_argument() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("yasm", vec!["yasm", "--version"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert!(!parsed.iter().any(|a| matches!(a.0, Input(_))), "got {:?}", parsed);
            }
        }
    }

    mod fasm {
        use super::*;

        /// `-m`'s memory-limit value is always a separate token; it must be
        /// consumed so it is never mistaken for a source file, and the
        /// trailing output positional (`hello.o`, not a recognized source
        /// extension) must not turn into a second compilation entry.
        // Requirements: recognition-compiler-names
        #[test]
        fn memory_limit_value_is_consumed_and_output_positional_is_not_a_source() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("fasm", vec!["fasm", "-m", "65536", "hello.asm", "hello.o"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 4);
                assert_eq!(parsed[1].0, none());
                assert_eq!(parsed[1].1, vec!["-m".to_string(), "65536".to_string()]);
                assert_eq!(parsed[2].0, Input(FileType::Assembly));
                assert_eq!(parsed[3].0, Input(FileType::Object), "got {:?}", parsed);
            }
        }
    }

    mod swift {
        use super::*;

        // Requirements: recognition-compiler-names
        #[test]
        fn basic_compilation() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution("swiftc", vec!["swiftc", "-c", "hello.swift"], "/project");
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                assert_eq!(parsed.len(), 3);
                assert_eq!(parsed[1].0, stops_at(CompilerPass::Assembling));
                assert_eq!(parsed[2].0, Input(FileType::Source));
            }
        }

        /// The motivating whole-module shape: several `.swift` sources in one
        /// invocation. Recognition/parsing must classify both as compilable
        /// sources and consume `-module-name`'s separate-token value without
        /// treating it (or "App") as a source; the converter (tested
        /// separately) is what fans this into one entry per source, each
        /// keeping every token.
        // Requirements: recognition-compiler-names
        #[test]
        fn whole_module_invocation_keeps_all_sources_and_flags() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "swiftc",
                vec!["swiftc", "-module-name", "App", "-emit-object", "a.swift", "b.swift"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["swiftc"]),
                    (configures(CompilerPass::Compiling), vec!["-module-name", "App"]),
                    (stops_at(CompilerPass::Assembling), vec!["-emit-object"]),
                    (source(), vec!["a.swift"]),
                    (source(), vec!["b.swift"]),
                ],
            );
        }

        /// swiftc spawns per-file `swift-frontend` jobs the way gcc spawns
        /// `cc1`; the internal executable name is filtered via `ignore_when`.
        // Requirements: recognition-compiler-names
        #[test]
        fn swift_frontend_executable_is_ignored() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "swift-frontend",
                vec!["swift-frontend", "-frontend", "-c", "a.swift"],
                "/project",
            );
            assert_ignored(sut.recognize(execution), "internal executable");
        }

        /// A legacy toolchain re-invoking itself as `swiftc -frontend` must
        /// also be filtered, via the `ignore_when.flags` list.
        // Requirements: recognition-compiler-names
        #[test]
        fn frontend_flag_execution_is_ignored() {
            let sut = CompilerInterpreter::default();
            let execution =
                create_execution("swiftc", vec!["swiftc", "-frontend", "-c", "a.swift"], "/project");
            assert_ignored(sut.recognize(execution), "internal invocation");
        }

        /// `swiftc --version`/`-version` print info and exit; there is no
        /// source argument, so no compilation entry can be synthesized.
        // Requirements: recognition-compiler-names
        #[test]
        fn version_flags_are_info_and_exit() {
            let sut = CompilerInterpreter::default();
            for args in [vec!["swiftc", "--version"], vec!["swiftc", "-version"]] {
                let execution = create_execution("swiftc", args.clone(), "/project");
                let result = sut.recognize(execution);
                assert!(matches!(result, RecognizeResult::Recognized(_)), "args: {:?}", args);
                if let RecognizeResult::Recognized(recognized) = result {
                    let parsed = recognized.interpretation.items();
                    assert_eq!(parsed[1].0, info(), "args: {:?}", args);
                    assert!(!parsed.iter().any(|a| matches!(a.0, Input(_))), "got {:?}", parsed);
                }
            }
        }

        /// `-Xcc`/`-Xlinker`/`-Xfrontend` each forward exactly one separate
        /// token to a downstream tool; that token often starts with '-'
        /// (`-Xlinker -rpath`), so `count: 1` must consume it unconditionally
        /// or it would leak in as a phantom source.
        // Requirements: recognition-compiler-names
        #[test]
        fn forwarded_flags_consume_dash_prefixed_value_not_a_source() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "swiftc",
                vec![
                    "swiftc",
                    "-Xlinker",
                    "-rpath",
                    "-Xcc",
                    "-DFOO",
                    "-Xfrontend",
                    "-enable-cross-import-overlays",
                    "a.swift",
                ],
                "/project",
            );
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                let source_count = parsed.iter().filter(|a| matches!(a.0, Input(_))).count();
                assert_eq!(source_count, 1, "only a.swift must be a source, got {:?}", parsed);
                assert_eq!(parsed[1].0, configures(CompilerPass::Linking));
                assert_eq!(parsed[1].1, vec!["-Xlinker".to_string(), "-rpath".to_string()]);
                assert_eq!(parsed[2].0, configures(CompilerPass::Compiling));
                assert_eq!(parsed[2].1, vec!["-Xcc".to_string(), "-DFOO".to_string()]);
                assert_eq!(parsed[3].0, configures(CompilerPass::Compiling));
                assert_eq!(
                    parsed[3].1,
                    vec!["-Xfrontend".to_string(), "-enable-cross-import-overlays".to_string()]
                );
            }
        }

        /// `-D`/`-I` are JoinedOrSeparate in swiftc (unlike the Separate-only
        /// `-target`/`-module-name`); both the glued and separate spellings
        /// must be recognized so their value never leaks in as a source.
        // Requirements: recognition-compiler-names
        #[test]
        fn define_and_import_path_accept_glued_or_separate_value() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "swiftc",
                vec!["swiftc", "-DDEBUG", "-I", "/usr/local/include", "a.swift"],
                "/project",
            );
            assert_command(
                sut.recognize(execution),
                vec![
                    (Compiler, vec!["swiftc"]),
                    (configures(CompilerPass::Preprocessing), vec!["-DDEBUG"]),
                    (configures(CompilerPass::Preprocessing), vec!["-I", "/usr/local/include"]),
                    (source(), vec!["a.swift"]),
                ],
            );
        }

        /// `-import-objc-header`'s value is a `.h` path -- and `.h` IS a
        /// recognized source extension for other families (headers are
        /// translation units elsewhere), so an unmatched (0-arg) rule here
        /// would leak the bridging header in as a phantom compilable
        /// source, corrupting entry count. `count: 1` must consume it.
        // Requirements: recognition-compiler-names
        #[test]
        fn bridging_header_value_is_consumed_not_a_phantom_source() {
            let sut = CompilerInterpreter::default();
            let execution = create_execution(
                "swiftc",
                vec!["swiftc", "-import-objc-header", "Bridging.h", "-module-name", "App", "a.swift"],
                "/project",
            );
            let result = sut.recognize(execution);
            assert!(matches!(result, RecognizeResult::Recognized(_)));
            if let RecognizeResult::Recognized(recognized) = result {
                let parsed = recognized.interpretation.items();
                let source_count = parsed.iter().filter(|a| matches!(a.0, Input(_))).count();
                assert_eq!(source_count, 1, "only a.swift must be a source, got {:?}", parsed);
                assert_eq!(parsed[1].0, configures(CompilerPass::Compiling));
                assert_eq!(parsed[1].1, vec!["-import-objc-header".to_string(), "Bridging.h".to_string()]);
            }
        }
    }

    mod msvc {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["cl", "/c", "/Fo:x.obj", "/I", "inc", "/DX=1", "/O2", "/W4", "/EHsc", "a.cpp"],
                    vec![
                        (Compiler, vec!["cl"]),
                        (stops_at(CompilerPass::Assembling), vec!["/c"]),
                        (Output, vec!["/Fo:x.obj"]),
                        (configures(CompilerPass::Preprocessing), vec!["/I", "inc"]),
                        (configures(CompilerPass::Preprocessing), vec!["/DX=1"]),
                        (configures(CompilerPass::Compiling), vec!["/O2"]),
                        (none(), vec!["/W4"]),
                        (configures(CompilerPass::Compiling), vec!["/EHsc"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (
                    vec![
                        "cl",
                        "/nologo",
                        "/Foa.obj",
                        "/Iinc",
                        "/DX",
                        "a.c",
                        "b.c",
                        "/link",
                        "/OUT:a.exe",
                        "user32.lib",
                    ],
                    vec![
                        (Compiler, vec!["cl"]),
                        (driver(), vec!["/nologo"]),
                        (Output, vec!["/Foa.obj"]),
                        (configures(CompilerPass::Preprocessing), vec!["/Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["/DX"]),
                        (source(), vec!["a.c"]),
                        (source(), vec!["b.c"]),
                        (configures(CompilerPass::Linking), vec!["/link", "/OUT:a.exe", "user32.lib"]),
                    ],
                ),
                (
                    vec!["cl", "/c", "/Fra.sbr", "a.c"],
                    vec![
                        (Compiler, vec!["cl"]),
                        (stops_at(CompilerPass::Assembling), vec!["/c"]),
                        (configures(CompilerPass::Compiling), vec!["/Fra.sbr"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["cl", "/P", "/Fia.i", "/Fi", "a.c"],
                    vec![
                        (Compiler, vec!["cl"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["/P"]),
                        (Output, vec!["/Fia.i"]),
                        (none(), vec!["/Fi"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["cl", "/nologo", "/Fe:a.exe", "a.c", "/MD"],
                    vec![
                        (Compiler, vec!["cl"]),
                        (driver(), vec!["/nologo"]),
                        (Output, vec!["/Fe:a.exe"]),
                        (source(), vec!["a.c"]),
                        (configures(CompilerPass::Compiling), vec!["/MD"]),
                    ],
                ),
                (
                    vec!["cl", "/E", "/Iinc", "a.c"],
                    vec![
                        (Compiler, vec!["cl"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["/E"]),
                        (configures(CompilerPass::Preprocessing), vec!["/Iinc"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["cl", "-c", "-O2", "-I", "inc", "-Iinc2", "-DX", "-Fo:x.obj", "a.c"],
                    vec![
                        (Compiler, vec!["cl"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (configures(CompilerPass::Preprocessing), vec!["-I", "inc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc2"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (Output, vec!["-Fo:x.obj"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (vec!["cl", "/?"], vec![(Compiler, vec!["cl"]), (info(), vec!["/?"])]),
            ]);
        }
    }

    mod clang_cl {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec![
                        "clang-cl",
                        "/c",
                        "/Fo:x.obj",
                        "/I",
                        "inc",
                        "/DX",
                        "/O2",
                        "--target=x86_64-pc-windows-msvc",
                        "a.cpp",
                    ],
                    vec![
                        (Compiler, vec!["clang-cl"]),
                        (stops_at(CompilerPass::Assembling), vec!["/c"]),
                        (Output, vec!["/Fo:x.obj"]),
                        (configures(CompilerPass::Preprocessing), vec!["/I", "inc"]),
                        (configures(CompilerPass::Preprocessing), vec!["/DX"]),
                        (configures(CompilerPass::Compiling), vec!["/O2"]),
                        (configures(CompilerPass::Compiling), vec!["--target=x86_64-pc-windows-msvc"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (
                    vec!["clang-cl", "/Fe:a.exe", "a.cpp", "/link", "/DEBUG"],
                    vec![
                        (Compiler, vec!["clang-cl"]),
                        (Output, vec!["/Fe:a.exe"]),
                        (source(), vec!["a.cpp"]),
                        (configures(CompilerPass::Linking), vec!["/link", "/DEBUG"]),
                    ],
                ),
                (
                    vec!["clang-cl", "/E", "a.c"],
                    vec![
                        (Compiler, vec!["clang-cl"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["/E"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec![
                        "clang-cl",
                        "-c",
                        "-I",
                        "inc",
                        "-DX",
                        "-Fo:x.obj",
                        "-fms-extensions",
                        "-m64",
                        "a.cpp",
                    ],
                    vec![
                        (Compiler, vec!["clang-cl"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-I", "inc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (Output, vec!["-Fo:x.obj"]),
                        (configures(CompilerPass::Compiling), vec!["-fms-extensions"]),
                        (configures(CompilerPass::Compiling), vec!["-m64"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (
                    vec!["clang-cl", "-c", "-o", "a.obj", "a.c"],
                    vec![
                        (Compiler, vec!["clang-cl"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (Output, vec!["-o", "a.obj"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["clang-cl", "--version"],
                    vec![(Compiler, vec!["clang-cl"]), (info(), vec!["--version"])],
                ),
            ]);
        }
    }

    mod intel_cl {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["icx-cl", "/c", "/Fo:x.obj", "/Iinc", "/DX", "/O2", "a.cpp"],
                    vec![
                        (Compiler, vec!["icx-cl"]),
                        (stops_at(CompilerPass::Assembling), vec!["/c"]),
                        (Output, vec!["/Fo:x.obj"]),
                        (configures(CompilerPass::Preprocessing), vec!["/Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["/DX"]),
                        (configures(CompilerPass::Compiling), vec!["/O2"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (
                    vec!["icx-cl", "/E", "a.cpp"],
                    vec![
                        (Compiler, vec!["icx-cl"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["/E"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (vec!["icx-cl", "--version"], vec![(Compiler, vec!["icx-cl"]), (info(), vec!["--version"])]),
            ]);
        }
    }

    mod intel_cc {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["icx", "-c", "-Iinc", "-DX", "-O2", "-fiopenmp", "-o", "a.o", "a.c"],
                    vec![
                        (Compiler, vec!["icx"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (configures(CompilerPass::Compiling), vec!["-fiopenmp"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["icx", "-o", "a", "a.c", "-lm"],
                    vec![
                        (Compiler, vec!["icx"]),
                        (Output, vec!["-o", "a"]),
                        (source(), vec!["a.c"]),
                        (configures(CompilerPass::Linking), vec!["-lm"]),
                    ],
                ),
                (
                    vec!["icx", "-MD", "-MF", "a.d", "-c", "a.c"],
                    vec![
                        (Compiler, vec!["icx"]),
                        (configures(CompilerPass::Preprocessing), vec!["-MD"]),
                        (configures(CompilerPass::Preprocessing), vec!["-MF", "a.d"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["icpc", "-c", "-xHost", "-qopenmp", "-Iinc", "-o", "a.o", "a.cpp"],
                    vec![
                        (Compiler, vec!["icpc"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Compiling), vec!["-xHost"]),
                        (configures(CompilerPass::Compiling), vec!["-qopenmp"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (vec!["icx", "--version"], vec![(Compiler, vec!["icx"]), (info(), vec!["--version"])]),
            ]);
        }
    }

    mod nvidia_hpc {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["nvc", "-c", "-Iinc", "-DX", "-O2", "-acc=gpu", "-gpu=cc80", "-o", "a.o", "a.c"],
                    vec![
                        (Compiler, vec!["nvc"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (configures(CompilerPass::Compiling), vec!["-acc=gpu"]),
                        (configures(CompilerPass::Compiling), vec!["-gpu=cc80"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["nvc", "-o", "a", "a.c", "-lm"],
                    vec![
                        (Compiler, vec!["nvc"]),
                        (Output, vec!["-o", "a"]),
                        (source(), vec!["a.c"]),
                        (configures(CompilerPass::Linking), vec!["-lm"]),
                    ],
                ),
                (
                    vec!["nvc", "-acc", "-o", "a", "a.c"],
                    vec![
                        (Compiler, vec!["nvc"]),
                        (configures(CompilerPass::Compiling), vec!["-acc"]),
                        (Output, vec!["-o", "a"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["nvc", "-E", "a.c"],
                    vec![
                        (Compiler, vec!["nvc"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["-E"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["nvfortran", "-Mcuda", "a.f90"],
                    vec![
                        (Compiler, vec!["nvfortran"]),
                        (configures(CompilerPass::Compiling), vec!["-Mcuda"]),
                        (source(), vec!["a.f90"]),
                    ],
                ),
                (
                    vec!["pgfortran", "-Mcuda=cc70", "a.f90"],
                    vec![
                        (Compiler, vec!["pgfortran"]),
                        (configures(CompilerPass::Compiling), vec!["-Mcuda=cc70"]),
                        (source(), vec!["a.f90"]),
                    ],
                ),
                (
                    vec!["pgfortran", "-Mipa", "a.f90"],
                    vec![
                        (Compiler, vec!["pgfortran"]),
                        (configures(CompilerPass::Compiling), vec!["-Mipa"]),
                        (source(), vec!["a.f90"]),
                    ],
                ),
                (
                    vec!["pgfortran", "-Mipa=fast", "a.f90"],
                    vec![
                        (Compiler, vec!["pgfortran"]),
                        (configures(CompilerPass::Compiling), vec!["-Mipa=fast"]),
                        (source(), vec!["a.f90"]),
                    ],
                ),
                (
                    vec!["pgcc", "-Mprof", "a.c"],
                    vec![
                        (Compiler, vec!["pgcc"]),
                        (configures(CompilerPass::Compiling), vec!["-Mprof"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["pgcc", "-Mprof=ccff", "a.c"],
                    vec![
                        (Compiler, vec!["pgcc"]),
                        (configures(CompilerPass::Compiling), vec!["-Mprof=ccff"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (vec!["nvc", "--version"], vec![(Compiler, vec!["nvc"]), (info(), vec!["--version"])]),
            ]);
        }
    }

    mod armclang {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (vec!["armclang", "--vsn"], vec![(Compiler, vec!["armclang"]), (info(), vec!["--vsn"])]),
                (
                    vec!["armclang", "--version_number"],
                    vec![(Compiler, vec!["armclang"]), (info(), vec!["--version_number"])],
                ),
                (
                    vec![
                        "armclang",
                        "--target=arm-arm-none-eabi",
                        "-mcpu=cortex-m4",
                        "-c",
                        "-Iinc",
                        "-DX",
                        "-O2",
                        "-o",
                        "a.o",
                        "a.c",
                    ],
                    vec![
                        (Compiler, vec!["armclang"]),
                        (configures(CompilerPass::Compiling), vec!["--target=arm-arm-none-eabi"]),
                        (configures(CompilerPass::Compiling), vec!["-mcpu=cortex-m4"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec![
                        "armclang",
                        "--target=arm-arm-none-eabi",
                        "-o",
                        "a.axf",
                        "a.c",
                        "-Wl,--library_type=microlib",
                    ],
                    vec![
                        (Compiler, vec!["armclang"]),
                        (configures(CompilerPass::Compiling), vec!["--target=arm-arm-none-eabi"]),
                        (Output, vec!["-o", "a.axf"]),
                        (source(), vec!["a.c"]),
                        (configures(CompilerPass::Linking), vec!["-Wl,--library_type=microlib"]),
                    ],
                ),
                (
                    vec!["armclang", "-E", "a.c"],
                    vec![
                        (Compiler, vec!["armclang"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["-E"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["armclang", "--target=arm-arm-none-eabi", "-MD", "-MF", "a.d", "-c", "a.c"],
                    vec![
                        (Compiler, vec!["armclang"]),
                        (configures(CompilerPass::Compiling), vec!["--target=arm-arm-none-eabi"]),
                        (configures(CompilerPass::Preprocessing), vec!["-MD"]),
                        (configures(CompilerPass::Preprocessing), vec!["-MF", "a.d"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
            ]);
        }
    }

    mod arm_flang {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["armflang", "-c", "-Iinc", "-O3", "-o", "a.o", "a.f90"],
                    vec![
                        (Compiler, vec!["armflang"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Compiling), vec!["-O3"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.f90"]),
                    ],
                ),
                (
                    vec!["armflang", "-o", "a", "a.f90", "-lm"],
                    vec![
                        (Compiler, vec!["armflang"]),
                        (Output, vec!["-o", "a"]),
                        (source(), vec!["a.f90"]),
                        (configures(CompilerPass::Linking), vec!["-lm"]),
                    ],
                ),
                (
                    vec!["armflang", "-E", "a.F90"],
                    vec![
                        (Compiler, vec!["armflang"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["-E"]),
                        (source(), vec!["a.F90"]),
                    ],
                ),
                (
                    vec!["armflang", "--version"],
                    vec![(Compiler, vec!["armflang"]), (info(), vec!["--version"])],
                ),
            ]);
        }
    }

    mod cray_cc {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["craycc", "-c", "-Iinc", "-DX", "-O2", "-o", "a.o", "a.c"],
                    vec![
                        (Compiler, vec!["craycc"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["craycc", "-o", "a", "a.c", "-lm"],
                    vec![
                        (Compiler, vec!["craycc"]),
                        (Output, vec!["-o", "a"]),
                        (source(), vec!["a.c"]),
                        (configures(CompilerPass::Linking), vec!["-lm"]),
                    ],
                ),
                (
                    vec!["craycc", "-E", "a.c"],
                    vec![
                        (Compiler, vec!["craycc"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["-E"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (vec!["craycc", "--version"], vec![(Compiler, vec!["craycc"]), (info(), vec!["--version"])]),
            ]);
        }
    }

    mod ibm_xl {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["ibm-clang", "-c", "-Iinc", "-DX", "-O2", "-mcpu=pwr9", "-o", "a.o", "a.c"],
                    vec![
                        (Compiler, vec!["ibm-clang"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (configures(CompilerPass::Compiling), vec!["-mcpu=pwr9"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["xlclang", "-qaltivec", "-c", "-O3", "-o", "a.o", "a.c"],
                    vec![
                        (Compiler, vec!["xlclang"]),
                        (configures(CompilerPass::Compiling), vec!["-qaltivec"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Compiling), vec!["-O3"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["xlclang", "-o", "a", "a.c", "-lm"],
                    vec![
                        (Compiler, vec!["xlclang"]),
                        (Output, vec!["-o", "a"]),
                        (source(), vec!["a.c"]),
                        (configures(CompilerPass::Linking), vec!["-lm"]),
                    ],
                ),
                (
                    vec!["xlclang", "-E", "a.c"],
                    vec![
                        (Compiler, vec!["xlclang"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["-E"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["ibm-clang", "--version"],
                    vec![(Compiler, vec!["ibm-clang"]), (info(), vec!["--version"])],
                ),
            ]);
        }
    }

    mod embarcadero {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec!["bcc64x", "-c", "-Iinc", "-DX", "-O2", "-o", "a.o", "a.cpp"],
                    vec![
                        (Compiler, vec!["bcc64x"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (
                    vec!["bcc64x", "-o", "a", "a.cpp", "-lm"],
                    vec![
                        (Compiler, vec!["bcc64x"]),
                        (Output, vec!["-o", "a"]),
                        (source(), vec!["a.cpp"]),
                        (configures(CompilerPass::Linking), vec!["-lm"]),
                    ],
                ),
                (
                    vec!["bcc64x", "-E", "a.cpp"],
                    vec![
                        (Compiler, vec!["bcc64x"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["-E"]),
                        (source(), vec!["a.cpp"]),
                    ],
                ),
                (vec!["bcc64x", "--version"], vec![(Compiler, vec!["bcc64x"]), (info(), vec!["--version"])]),
            ]);
        }
    }

    mod ti_cgt {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (
                    vec![
                        "armcl",
                        "--compile_only",
                        "--include_path=inc",
                        "--define=X",
                        "-O2",
                        "--output_file=a.obj",
                        "a.c",
                    ],
                    vec![
                        (Compiler, vec!["armcl"]),
                        (stops_at(CompilerPass::Assembling), vec!["--compile_only"]),
                        (configures(CompilerPass::Preprocessing), vec!["--include_path=inc"]),
                        (configures(CompilerPass::Preprocessing), vec!["--define=X"]),
                        (configures(CompilerPass::Compiling), vec!["-O2"]),
                        (Output, vec!["--output_file=a.obj"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["armcl", "-mv7M4", "-c", "-Iinc", "-DX", "--output_file=a.obj", "a.c"],
                    vec![
                        (Compiler, vec!["armcl"]),
                        (configures(CompilerPass::Compiling), vec!["-mv7M4"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Preprocessing), vec!["-Iinc"]),
                        (configures(CompilerPass::Preprocessing), vec!["-DX"]),
                        (Output, vec!["--output_file=a.obj"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["armcl", "-mv7M4", "a.c", "-z", "-o", "a.out", "lnk.cmd"],
                    vec![
                        (Compiler, vec!["armcl"]),
                        (configures(CompilerPass::Compiling), vec!["-mv7M4"]),
                        (source(), vec!["a.c"]),
                        (configures(CompilerPass::Linking), vec!["-z", "-o", "a.out", "lnk.cmd"]),
                    ],
                ),
                (
                    vec!["armcl", "-mv7M4", "--preproc_only", "a.c"],
                    vec![
                        (Compiler, vec!["armcl"]),
                        (configures(CompilerPass::Compiling), vec!["-mv7M4"]),
                        (stops_at(CompilerPass::Preprocessing), vec!["--preproc_only"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (
                    vec!["armcl", "--silicon_version=7M4", "-c", "a.c"],
                    vec![
                        (Compiler, vec!["armcl"]),
                        (configures(CompilerPass::Compiling), vec!["--silicon_version=7M4"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (source(), vec!["a.c"]),
                    ],
                ),
                (vec!["armcl", "--help"], vec![(Compiler, vec!["armcl"]), (info(), vec!["--help"])]),
            ]);
        }
    }

    mod vala {
        use super::*;

        // Requirements: output-compilation-entries
        #[test]
        fn classifies_typical_calls() {
            assert_calls(vec![
                (vec!["valac", "--version"], vec![(Compiler, vec!["valac"]), (info(), vec!["--version"])]),
                (vec!["valac", "--help"], vec![(Compiler, vec!["valac"]), (info(), vec!["--help"])]),
                (vec!["valac", "-?"], vec![(Compiler, vec!["valac"]), (info(), vec!["-?"])]),
                (
                    vec!["valac", "--api-version"],
                    vec![(Compiler, vec!["valac"]), (info(), vec!["--api-version"])],
                ),
                (
                    vec!["valac", "-C", "--pkg", "gtk4", "-d", "out", "a.vala"],
                    vec![
                        (Compiler, vec!["valac"]),
                        (stops_at(CompilerPass::Compiling), vec!["-C"]),
                        (configures(CompilerPass::Compiling), vec!["--pkg", "gtk4"]),
                        (none(), vec!["-d", "out"]),
                        (source(), vec!["a.vala"]),
                    ],
                ),
                (
                    vec!["valac", "-c", "--pkg=gio-2.0", "-o", "a.o", "a.vala", "b.vala"],
                    vec![
                        (Compiler, vec!["valac"]),
                        (stops_at(CompilerPass::Assembling), vec!["-c"]),
                        (configures(CompilerPass::Compiling), vec!["--pkg=gio-2.0"]),
                        (Output, vec!["-o", "a.o"]),
                        (source(), vec!["a.vala"]),
                        (source(), vec!["b.vala"]),
                    ],
                ),
                (
                    vec!["valac", "--pkg", "gtk4", "-o", "app", "a.vala", "--vapidir", "vapi", "-X", "-O2"],
                    vec![
                        (Compiler, vec!["valac"]),
                        (configures(CompilerPass::Compiling), vec!["--pkg", "gtk4"]),
                        (Output, vec!["-o", "app"]),
                        (source(), vec!["a.vala"]),
                        (configures(CompilerPass::Compiling), vec!["--vapidir", "vapi"]),
                        (configures(CompilerPass::Compiling), vec!["-X", "-O2"]),
                    ],
                ),
            ]);
        }
    }
}
