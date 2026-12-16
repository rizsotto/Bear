// SPDX-License-Identifier: GPL-3.0-or-later

//! The interpretation of a recognized compiler call.
//!
//! An [`Interpretation`] keeps the call as a list of [`Argument`], each with
//! its raw tokens and its [`Role`]. Everything a consumer wants to know is a
//! view over that list: the arguments in output order, where each came from,
//! the inputs and outputs, the passes each input goes through, and the
//! [`Step`]s the call performs. Facts about the whole call, such as the
//! family that read it, live on [`Tool`](crate::Tool).

use std::borrow::Cow;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::ToolKind;

/// A recognized call, read as a list of classified arguments.
#[derive(Debug)]
pub(crate) struct Interpretation {
    /// Every item in output order, each with where it came from: launcher
    /// (if any), compiler, environment words that go first, the command line
    /// with read response files spliced in where the `@file` stood,
    /// environment words that go last.
    arguments: Vec<Argument>,
}

/// One item of a call: the raw tokens as written, what they mean, and where
/// they came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Argument {
    pub tokens: Vec<String>,
    pub role: Role,
    pub(crate) provenance: Provenance,
}

/// What an item means in the call.
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    /// A compiler launcher and its own options (`distcc -j 4`).
    Launcher,
    /// The compiler token. `path` is the observed executable, or the token as
    /// written when a launcher runs it.
    Compiler {
        path: PathBuf,
    },
    /// An `@file` that was not read. `path` is as written, without the `@`.
    ArgumentsFile {
        path: PathBuf,
    },
    /// A file the compiler is asked to process.
    Input {
        path: PathBuf,
        file_type: FileType,
    },
    /// An output flag with its path. The `tokens` hold the flag and the path as
    /// written, and the path is its last match in them. `pass` is the pass
    /// that writes the file, or `None` for the last pass of the call.
    Output {
        path: PathBuf,
        pass: Option<CompilerPass>,
    },
    Flag(PassEffect),
}

/// Where an item came from. For an item whose tokens come from two places
/// (a flag at the end of a response file, its value on the command line),
/// it is where the first token came from.
#[derive(Clone, Debug, PartialEq)]
pub enum Provenance {
    CommandLine,
    /// A response file, as written after the `@`. The innermost one when
    /// files nest.
    ResponseFile(PathBuf),
    /// An environment variable, by name.
    Environment(String),
}

/// What a file is, told by its extension from one table shared by every
/// compiler family. An unknown extension is an `Object`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileType {
    Source,
    SourceHeader,
    SourceModule,
    PreprocessedSource,
    Assembly,
    AssemblyWithCpp,
    Object,
}

/// A thing the call does. A compile step's `output` is the first output that
/// belongs before linking, else the first output of the call, so
/// `cc -o a.out a.c` keeps `a.out`. A link step's is the first output that
/// belongs to linking, else the first with no pass.
#[derive(Debug)]
pub enum Step<'a> {
    /// One compilation of `source`, with the arguments that belong to it.
    Compile { source: &'a Path, arguments: Vec<&'a Argument>, output: Option<&'a Path> },
    /// The link of `inputs`, with the arguments that belong to it.
    Link { inputs: Vec<&'a Path>, arguments: Vec<&'a Argument>, output: Option<&'a Path> },
}

/// Represents how an argument affects the compilation pipeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PassEffect {
    Configures(CompilerPass),
    StopsAt(CompilerPass),
    InfoAndExit,
    DriverOption,
    /// A known flag the flag table says has no effect.
    None,
    /// No rule matched these tokens.
    Unknown,
}

/// Represents different compiler passes that an argument might affect.
/// The declared order is the pipeline order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CompilerPass {
    Preprocessing,
    Compiling,
    Assembling,
    Linking,
}

/// How the sources named in one invocation map to compile steps, and so to
/// compilation database entries. Set per compiler family by the family
/// YAML's top-level `source_mode:` key (default `per-source-stripped`). Not
/// used at parse time; [`Recognized::steps`](crate::Recognized::steps) consumes it.
/// See the `output-compilation-entries` requirement for the full contract.
#[derive(Copy, Clone, Debug)]
pub enum SourceMode {
    /// Each source is a separable translation unit: one compile step per
    /// source, and each step's arguments keep only that source
    /// (sibling sources in the same invocation are stripped). The default
    /// for GCC, Clang, and most other families.
    PerSourceStripped,
    /// Every source in the invocation is analyzed together as a single
    /// "whole module", but per-file consuming tooling still looks up a
    /// compile command by file path: one compile step per source, and every
    /// step's arguments are the complete invocation (no
    /// sibling stripping). Used by Swift's whole-module compilation
    /// (`swiftc`).
    PerSourceFull,
    /// All sources in the invocation form a single translation unit and
    /// produce one combined output: one compile step per invocation, for the
    /// first source, with every source retained. Used by `valac`.
    Combined,
}

impl FileType {
    fn first_pass(self) -> CompilerPass {
        match self {
            Self::Source | Self::SourceHeader | Self::SourceModule | Self::AssemblyWithCpp => {
                CompilerPass::Preprocessing
            }
            Self::PreprocessedSource => CompilerPass::Compiling,
            Self::Assembly => CompilerPass::Assembling,
            Self::Object => CompilerPass::Linking,
        }
    }
}

impl PassEffect {
    /// The steps this flag belongs to.
    fn pass_scope(self) -> PassScope {
        match self {
            Self::Configures(CompilerPass::Linking) => PassScope::Link,
            Self::Configures(_) | Self::StopsAt(_) => PassScope::Compile,
            _ => PassScope::Both,
        }
    }
}

impl Argument {
    /// Where the item came from.
    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }

    /// An output argument. `path` must appear in `tokens` as written, so it can
    /// be swapped when the tokens are written back.
    pub(crate) fn output(
        tokens: Vec<String>,
        path: PathBuf,
        pass: Option<CompilerPass>,
        provenance: Provenance,
    ) -> Self {
        debug_assert!(
            tokens.iter().any(|token| token.contains(&*path.to_string_lossy())),
            "the output path {path:?} is not in the tokens {tokens:?}"
        );
        Self { tokens, role: Role::Output { path, pass }, provenance }
    }

    /// Appends the tokens to write for this item to `out`. Input and output
    /// paths go through `path_updater`; the rest is written as it came.
    pub fn push_arguments(&self, path_updater: &dyn Fn(&Path) -> Cow<Path>, out: &mut Vec<String>) {
        match &self.role {
            Role::Input { path, .. } | Role::Output { path, .. } => {
                out.extend(replace_path(&self.tokens, path, &path_updater(path)))
            }
            _ => out.extend(self.tokens.iter().cloned()),
        }
    }
}

impl Interpretation {
    pub(crate) fn new(arguments: Vec<Argument>) -> Self {
        Self { arguments }
    }

    /// The items in output order: launcher, compiler, environment words that
    /// go first, the command line, environment words that go last.
    pub(crate) fn arguments(&self) -> impl Iterator<Item = &Argument> {
        self.arguments.iter()
    }

    fn outputs(&self) -> impl Iterator<Item = &Path> {
        self.arguments().filter_map(|item| match &item.role {
            Role::Output { path, .. } => Some(path.as_path()),
            _ => None,
        })
    }

    /// The output a compile step names: the first one that belongs to a pass
    /// before linking, else the first output of the call.
    fn compile_output(&self) -> Option<&Path> {
        self.output_by_pass(|pass| pass.is_some_and(|pass| pass < CompilerPass::Linking))
            .or_else(|| self.outputs().next())
    }

    /// The output the link step names: the first one that belongs to linking,
    /// else the first with no pass.
    fn link_output(&self) -> Option<&Path> {
        self.output_by_pass(|pass| pass == Some(CompilerPass::Linking))
            .or_else(|| self.output_by_pass(|pass| pass.is_none()))
    }

    fn output_by_pass(&self, wanted: impl Fn(Option<CompilerPass>) -> bool) -> Option<&Path> {
        self.arguments().find_map(|item| match &item.role {
            Role::Output { path, pass } if wanted(*pass) => Some(path.as_path()),
            _ => None,
        })
    }

    /// The last pass that runs: the earliest `StopsAt`, else linking (assembling
    /// for an assembler). `None` when a flag asks for information only, so
    /// nothing runs.
    pub(crate) fn last_pass(&self, kind: ToolKind) -> Option<CompilerPass> {
        let mut last = match kind {
            ToolKind::Compiler => CompilerPass::Linking,
            ToolKind::Assembler => CompilerPass::Assembling,
        };
        for item in self.arguments() {
            match item.role {
                Role::Flag(PassEffect::InfoAndExit) => return None,
                Role::Flag(PassEffect::StopsAt(pass)) => last = last.min(pass),
                _ => {}
            }
        }
        Some(last)
    }

    /// The passes `input` goes through. `None` when it goes through none.
    /// It is found by its path, the first input with that path. `None` as
    /// well when no input has that path.
    #[cfg(test)]
    pub(crate) fn passes(&self, input: &Path, kind: ToolKind) -> Option<RangeInclusive<CompilerPass>> {
        let file_type = self.arguments().find_map(|item| match &item.role {
            Role::Input { path, file_type } if path == input => Some(*file_type),
            _ => None,
        })?;
        self.passes_from(file_type.first_pass(), kind)
    }

    /// The passes a file of this type goes through in this call.
    pub(crate) fn passes_of(
        &self,
        file_type: FileType,
        kind: ToolKind,
    ) -> Option<RangeInclusive<CompilerPass>> {
        self.passes_from(file_type.first_pass(), kind)
    }

    fn passes_from(&self, first: CompilerPass, kind: ToolKind) -> Option<RangeInclusive<CompilerPass>> {
        let last = self.last_pass(kind)?;
        (first <= last).then_some(first..=last)
    }

    /// The compile steps first, then one link step when an input reaches linking.
    ///
    /// These steps decide which entries the compilation database gets: one per
    /// compile step. An input is compiled when it starts before linking and
    /// its passes go past preprocessing. So these calls have no compile step:
    ///
    /// - information only (`--version`, `--help`)
    /// - preprocessing only (`-E`), including a dependency scan (`-M`)
    /// - link only: objects and libraries, with no source to compile
    /// - an input that starts after the last pass (`-c a.o`, `-S foo.s`)
    ///
    /// A call that stops early (`-c`, `-S`) has one compile step per source.
    /// So does a compile-and-link call, and the link-only flags and libraries
    /// stay out of its steps. The source mode decides what happens to the
    /// call's other inputs: each step keeps only its own input
    /// (`PerSourceStripped`), keeps every input (`PerSourceFull`), or the
    /// whole call is one step for the first source (`Combined`).
    pub(crate) fn steps(&self, mode: SourceMode, kind: ToolKind) -> Vec<Step<'_>> {
        let compiled: Vec<(usize, &Path)> = self
            .arguments
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match &item.role {
                Role::Input { path, file_type } => Some((index, path.as_path(), file_type.first_pass())),
                _ => None,
            })
            .filter(|(_, _, first)| *first < CompilerPass::Linking)
            .filter(|(_, path, _)| !is_null_device(path))
            .filter(|(_, _, first)| {
                self.passes_from(*first, kind).is_some_and(|range| *range.end() > CompilerPass::Preprocessing)
            })
            .map(|(index, path, _)| (index, path))
            .collect();
        let compile_output = self.compile_output();
        let link_output = self.link_output();
        let take = if matches!(mode, SourceMode::Combined) { 1 } else { usize::MAX };
        let mut steps: Vec<Step<'_>> = compiled
            .into_iter()
            .take(take)
            .map(|(index, source)| {
                let only = matches!(mode, SourceMode::PerSourceStripped).then_some(index);
                Step::Compile { source, arguments: self.compile_arguments(only), output: compile_output }
            })
            .collect();
        let reaches_linking = |first: CompilerPass| {
            self.passes_from(first, kind).is_some_and(|range| range.contains(&CompilerPass::Linking))
        };
        let linked: Vec<&Path> = self
            .arguments()
            .filter_map(|item| match &item.role {
                Role::Input { path, file_type } if reaches_linking(file_type.first_pass()) => {
                    Some(path.as_path())
                }
                _ => None,
            })
            .collect();
        if !linked.is_empty() {
            let arguments = self.link_arguments(reaches_linking);
            steps.push(Step::Link { inputs: linked, arguments, output: link_output });
        }
        steps
    }

    /// The arguments of a compile step. Link-only items and libraries are
    /// left out. With `only`, the other inputs, given by position, are left
    /// out too.
    fn compile_arguments(&self, only: Option<usize>) -> Vec<&Argument> {
        self.arguments
            .iter()
            .enumerate()
            .filter(|(index, item)| match &item.role {
                Role::Input { .. } => only.is_none_or(|keep| keep == *index),
                Role::Flag(effect) => effect.pass_scope() != PassScope::Link,
                _ => true,
            })
            .map(|(_, item)| item)
            .collect()
    }

    /// The arguments of the link step: the inputs that reach linking, and the
    /// items that belong to linking.
    fn link_arguments(&self, reaches_linking: impl Fn(CompilerPass) -> bool) -> Vec<&Argument> {
        self.arguments()
            .filter(|item| match &item.role {
                Role::Input { file_type, .. } => reaches_linking(file_type.first_pass()),
                Role::Flag(effect) => effect.pass_scope() != PassScope::Compile,
                _ => true,
            })
            .collect()
    }
}

/// The steps an argument belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PassScope {
    Compile,
    Link,
    Both,
}

/// The null device, which option probes compile (`cc -x c -c /dev/null`).
/// It is never a translation unit, whatever the language flags say.
fn is_null_device(path: &Path) -> bool {
    path == Path::new("/dev/null") || path.to_str().is_some_and(|p| p.eq_ignore_ascii_case("NUL"))
}

/// The `tokens` with `current` replaced by `updated`. The path is its last
/// match in the tokens, and that span is replaced, so a glued or `=` joined
/// flag keeps the form the build wrote.
fn replace_path(tokens: &[String], current: &Path, updated: &Path) -> Vec<String> {
    let old = current.to_string_lossy();
    // From the end: in `-o o` the path is also a part of the flag.
    let found =
        tokens.iter().enumerate().rev().find_map(|(index, token)| token.rfind(&*old).map(|at| (index, at)));
    let Some((index, at)) = found else {
        log::warn!("the path {current:?} is not in the tokens {tokens:?}, writing them as they are");
        return tokens.to_vec();
    };
    let new = updated.to_string_lossy();
    let mut result = tokens.to_vec();
    result[index] = format!("{}{}{}", &tokens[index][..at], new, &tokens[index][at + old.len()..]);
    result
}

#[cfg(test)]
mod tests {
    //! Requirements: output-compilation-entries
    use super::*;
    use crate::interpreters::compilers::CompilerInterpreter;
    use crate::{Interpreter, RecognizeResult};
    use CompilerPass::*;
    use intercept::Execution;
    use std::collections::HashMap;

    fn recognize(sut: &CompilerInterpreter, execution: Execution) -> Interpretation {
        match sut.recognize(execution) {
            RecognizeResult::Recognized(recognized) => recognized.interpretation,
            other => panic!("expected Recognized, got {other:?}"),
        }
    }

    fn interpret(executable: &str, argv: &[&str]) -> Interpretation {
        let execution = Execution::from_strings(executable, argv.to_vec(), "/work", HashMap::new());
        recognize(&CompilerInterpreter::default(), execution)
    }

    fn kinds(interpretation: &Interpretation) -> Vec<&'static str> {
        interpretation
            .steps(SourceMode::PerSourceStripped, ToolKind::Compiler)
            .iter()
            .map(|step| match step {
                Step::Compile { .. } => "compile",
                Step::Link { .. } => "link",
            })
            .collect()
    }

    fn compiled_files(interpretation: &Interpretation) -> Vec<String> {
        interpretation
            .steps(SourceMode::PerSourceStripped, ToolKind::Compiler)
            .iter()
            .filter_map(|step| match step {
                Step::Compile { source, .. } => Some(source.display().to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn steps_follow_the_call_shape() {
        let cases: &[(&[&str], &[&str])] = &[
            (&["gcc", "-c", "a.c"], &["compile"]),
            (&["gcc", "a.c", "-o", "app"], &["compile", "link"]),
            (&["gcc", "-o", "app", "a.o", "b.o"], &["link"]),
            (&["gcc", "-o", "app", "a.c", "b.o", "-lm"], &["compile", "link"]),
        ];

        for (argv, expected) in cases {
            let result = interpret("/usr/bin/gcc", argv);

            assert_eq!(kinds(&result), *expected, "case {argv:?}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn an_assembler_assembles_and_never_links() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("/usr/bin/nasm", &["nasm", "-f", "elf64", "-o", "a.o", "a.asm"], &["compile"]),
            ("/usr/bin/yasm", &["yasm", "-f", "elf64", "-o", "a.o", "a.asm"], &["compile"]),
            ("/usr/bin/nasm", &["nasm", "-E", "a.asm"], &[]),
            ("/usr/bin/fasm", &["fasm", "a.asm", "a.bin"], &["compile"]),
            ("/usr/bin/gcc", &["gcc", "a.c", "-o", "app"], &["compile", "link"]),
        ];

        for (executable, argv, expected) in cases {
            let execution = Execution::from_strings(executable, argv.to_vec(), "/work", HashMap::new());
            let recognized = match CompilerInterpreter::default().recognize(execution) {
                RecognizeResult::Recognized(recognized) => recognized,
                other => panic!("expected Recognized, got {other:?}"),
            };
            let steps: Vec<&str> = recognized
                .steps()
                .iter()
                .map(|step| match step {
                    Step::Compile { .. } => "compile",
                    Step::Link { .. } => "link",
                })
                .collect();

            assert_eq!(steps, *expected, "case {argv:?}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn nvcc_device_code_output_compiles_and_links_nothing() {
        for flag in ["--ptx", "-ptx", "--cubin", "-cubin", "--fatbin", "-fatbin"] {
            let result = interpret("/usr/local/cuda/bin/nvcc", &["nvcc", flag, "a.cu"]);

            assert_eq!(kinds(&result), ["compile"], "case {flag}");
        }
    }

    #[test]
    fn link_step_names_inputs_and_first_output() {
        let result = interpret("/usr/bin/gcc", &["gcc", "-o", "app", "a.o", "b.o"]);

        let steps = result.steps(SourceMode::PerSourceStripped, ToolKind::Compiler);

        let [Step::Link { inputs, output, .. }] = steps.as_slice() else { panic!("expected one link step") };
        assert_eq!(inputs.len(), 2);
        assert_eq!(*output, Some(Path::new("app")));
    }

    fn link_tokens(interpretation: &Interpretation) -> Vec<String> {
        let steps = interpretation.steps(SourceMode::PerSourceStripped, ToolKind::Compiler);
        let Some(Step::Link { arguments, .. }) = steps.last() else { panic!("expected a link step") };
        arguments.iter().flat_map(|item| item.tokens.iter().cloned()).collect()
    }

    #[test]
    fn link_step_keeps_link_and_shared_arguments() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                "/usr/bin/gcc",
                &["gcc", "-O2", "-pipe", "-Wl,-z,now", "a.c", "b.o", "-L/opt", "-lm", "-o", "app"],
                &["gcc", "-pipe", "-Wl,-z,now", "a.c", "b.o", "-L/opt", "-lm", "-o", "app"],
            ),
            (
                "/usr/bin/gcc",
                &["gcc", "-DX", "a.c", "-Zunknown", "-o", "a.out", "b.o"],
                &["gcc", "a.c", "-Zunknown", "-o", "a.out", "b.o"],
            ),
            (
                "/usr/bin/cl",
                &["cl", "/Fofoo.obj", "a.c", "/link", "/OUT:x.exe", "user32.lib"],
                &["cl", "/Fofoo.obj", "a.c", "/link", "/OUT:x.exe", "user32.lib"],
            ),
        ];

        for (executable, argv, expected) in cases {
            let result = interpret(executable, argv);

            assert_eq!(link_tokens(&result), *expected, "case {argv:?}");
        }
    }

    #[test]
    fn step_output_is_the_first_output_of_the_call() {
        let modes = [SourceMode::PerSourceStripped, SourceMode::PerSourceFull, SourceMode::Combined];
        let cases: &[(&[&str], Option<&str>)] = &[
            (&["gcc", "-c", "a.c", "b.c", "-o", "a.o", "-o", "b.o"], Some("a.o")),
            (&["gcc", "a.c", "b.o", "-o", "app"], Some("app")),
            (&["gcc", "-c", "a.c"], None),
        ];

        for mode in modes {
            for (argv, expected) in cases {
                let result = interpret("/usr/bin/gcc", argv);

                let steps = result.steps(mode, ToolKind::Compiler);

                assert!(!steps.is_empty(), "case {argv:?}");
                for step in &steps {
                    let (Step::Compile { output, .. } | Step::Link { output, .. }) = step;
                    assert_eq!(*output, expected.map(Path::new), "case {argv:?} {mode:?}");
                }
            }
        }
    }

    #[test]
    fn step_output_follows_the_pass_the_output_flag_names() {
        type Case<'a> = (&'a str, &'a [&'a str], &'a [(&'a str, Option<&'a str>)]);
        let cases: &[Case] = &[
            ("/usr/bin/gcc", &["gcc", "-c", "a.c", "-o", "x.o"], &[("compile", Some("x.o"))]),
            (
                "/usr/bin/gcc",
                &["gcc", "-o", "app", "a.c"],
                &[("compile", Some("app")), ("link", Some("app"))],
            ),
            ("/usr/bin/gcc", &["gcc", "-o", "app", "a.o"], &[("link", Some("app"))]),
            (
                "/usr/bin/cl",
                &["cl", "/Feapp.exe", "/Foa.obj", "a.c"],
                &[("compile", Some("a.obj")), ("link", Some("app.exe"))],
            ),
            (
                "/usr/bin/cl",
                &["cl", "/Foa.obj", "/Feapp.exe", "a.c"],
                &[("compile", Some("a.obj")), ("link", Some("app.exe"))],
            ),
            (
                "/usr/bin/cl",
                &["cl", "/Fe:app.exe", "/Fo:a.obj", "a.c"],
                &[("compile", Some("a.obj")), ("link", Some("app.exe"))],
            ),
            (
                "/usr/bin/cl",
                &["cl", "/Feapp.exe", "a.c"],
                &[("compile", Some("app.exe")), ("link", Some("app.exe"))],
            ),
            (
                "/usr/bin/cl",
                &["cl", "/Fea.exe", "/Fob.obj", "/Foc.obj", "a.c"],
                &[("compile", Some("b.obj")), ("link", Some("a.exe"))],
            ),
            ("/usr/bin/cl", &["cl", "/Foa.obj", "/OUT:x.exe", "b.obj"], &[("link", None)]),
        ];

        for (executable, argv, expected) in cases {
            let result = interpret(executable, argv);

            let steps: Vec<(&str, Option<&str>)> = result
                .steps(SourceMode::PerSourceStripped, ToolKind::Compiler)
                .iter()
                .map(|step| match step {
                    Step::Compile { output, .. } => ("compile", output.and_then(Path::to_str)),
                    Step::Link { output, .. } => ("link", output.and_then(Path::to_str)),
                })
                .collect();

            assert_eq!(steps, *expected, "case {argv:?}");
        }
    }

    // The rules of the entry list, written as the files that get a compile step.
    #[test]
    fn compile_steps_follow_the_entry_rules() {
        let cases: &[(&[&str], &[&str])] = &[
            (&["gcc", "-c", "a.c", "b.c"], &["a.c", "b.c"]),
            (&["gcc", "-o", "a.out", "a.c", "b.c"], &["a.c", "b.c"]),
            (&["gcc", "-o", "a.out", "a.o", "b.o"], &[]),
            (&["gcc", "--version"], &[]),
            (&["gcc", "-E", "a.c"], &[]),
            (&["gcc", "-c", "foo.s"], &["foo.s"]),
            (&["gcc", "-E", "foo.S"], &[]),
            (&["gcc", "-c", "a.i"], &["a.i"]),
            (&["gcc", "-fsyntax-only", "a.c"], &["a.c"]),
            (&["gcc", "-c", "a.o"], &[]),
            // gcc does nothing for `-S foo.s`, so it has no compile step.
            (&["gcc", "-S", "foo.s"], &[]),
        ];

        for (argv, expected) in cases {
            let result = interpret("/usr/bin/gcc", argv);

            assert_eq!(compiled_files(&result), *expected, "case {argv:?}");
        }
    }

    #[test]
    fn passes_follow_type_and_stop_flags() {
        type Case<'a> = (&'a [&'a str], &'a str, Option<(CompilerPass, CompilerPass)>);
        let cases: &[Case] = &[
            (&["gcc", "a.c"], "a.c", Some((Preprocessing, Linking))),
            (&["gcc", "-c", "a.c"], "a.c", Some((Preprocessing, Assembling))),
            (&["gcc", "-S", "a.c"], "a.c", Some((Preprocessing, Compiling))),
            (&["gcc", "-E", "a.c"], "a.c", Some((Preprocessing, Preprocessing))),
            (&["gcc", "-c", "a.i"], "a.i", Some((Compiling, Assembling))),
            (&["gcc", "-c", "a.s"], "a.s", Some((Assembling, Assembling))),
            (&["gcc", "a.o"], "a.o", Some((Linking, Linking))),
            (&["gcc", "-c", "a.o"], "a.o", None),
            (&["gcc", "--version", "a.c"], "a.c", None),
            (&["gcc", "-S", "a.s"], "a.s", None),
        ];

        for (argv, file, expected) in cases {
            let result = interpret("/usr/bin/gcc", argv);
            let passes = result
                .passes(Path::new(file), ToolKind::Compiler)
                .map(|range| (*range.start(), *range.end()));

            assert_eq!(passes, *expected, "case {argv:?}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn passes_follow_stop_flags_in_other_families() {
        type Case<'a> = (&'a str, &'a [&'a str], &'a str, Option<(CompilerPass, CompilerPass)>);
        let cases: &[Case] = &[
            ("cl", &["cl", "/c", "a.c"], "a.c", Some((Preprocessing, Assembling))),
            ("cl", &["cl", "/E", "a.c"], "a.c", Some((Preprocessing, Preprocessing))),
            ("cl", &["cl", "/P", "a.c"], "a.c", Some((Preprocessing, Preprocessing))),
            ("cl", &["cl", "/c", "a.obj"], "a.obj", None),
            ("cl", &["cl", "a.c"], "a.c", Some((Preprocessing, Linking))),
            ("nvc", &["nvc", "-c", "a.c"], "a.c", Some((Preprocessing, Assembling))),
            ("nvc", &["nvc", "-S", "a.c"], "a.c", Some((Preprocessing, Compiling))),
            ("nvc", &["nvc", "-E", "a.c"], "a.c", Some((Preprocessing, Preprocessing))),
            ("nvc", &["nvc", "-c", "a.o"], "a.o", None),
            ("nvc", &["nvc", "a.c"], "a.c", Some((Preprocessing, Linking))),
        ];

        for (executable, argv, file, expected) in cases {
            let result = interpret(executable, argv);
            let passes = result
                .passes(Path::new(file), ToolKind::Compiler)
                .map(|range| (*range.start(), *range.end()));

            assert_eq!(passes, *expected, "case {argv:?}");
        }
    }

    #[test]
    fn file_type_follows_the_extension() {
        let cases = [
            ("a.c", FileType::Source),
            ("a.cu", FileType::Source),
            ("a.h", FileType::SourceHeader),
            ("a.ixx", FileType::SourceModule),
            ("a.i", FileType::PreprocessedSource),
            ("a.mii", FileType::PreprocessedSource),
            ("a.s", FileType::Assembly),
            ("a.asm", FileType::Assembly),
            ("a.S", FileType::AssemblyWithCpp),
            ("a.sx", FileType::AssemblyWithCpp),
            ("a.o", FileType::Object),
            ("liba.a", FileType::Object),
            ("noextension", FileType::Object),
        ];

        for (file, expected) in cases {
            let result = interpret("/usr/bin/gcc", &["gcc", file]);

            let types: Vec<FileType> = result
                .arguments()
                .filter_map(|item| match &item.role {
                    Role::Input { file_type, .. } => Some(*file_type),
                    _ => None,
                })
                .collect();
            assert_eq!(types, [expected], "file {file}");
        }
    }

    #[test]
    fn libraries_and_siblings_stay_out_of_a_stripped_compile_step() {
        let result = interpret("/usr/bin/gcc", &["gcc", "-O2", "-lm", "a.c", "b.c", "c.o", "-o", "app"]);

        let steps = result.steps(SourceMode::PerSourceStripped, ToolKind::Compiler);

        let Step::Compile { arguments, .. } = &steps[0] else { panic!("expected a compile step") };
        let tokens: Vec<&str> = arguments.iter().flat_map(|a| a.tokens.iter().map(String::as_str)).collect();
        assert_eq!(tokens, ["gcc", "-O2", "a.c", "-o", "app"]);
    }

    #[test]
    fn a_path_that_is_no_input_has_no_passes() {
        let result = interpret("/usr/bin/gcc", &["gcc", "-c", "a.c"]);

        assert_eq!(result.passes(Path::new("b.c"), ToolKind::Compiler), None);
    }

    fn output(path: &str, tokens: &[&str]) -> Argument {
        Argument::output(
            tokens.iter().map(|s| s.to_string()).collect(),
            PathBuf::from(path),
            None,
            Provenance::CommandLine,
        )
    }

    fn written(argument: &Argument, updater: &dyn Fn(&Path) -> Cow<Path>) -> Vec<String> {
        let mut tokens = Vec::new();
        argument.push_arguments(updater, &mut tokens);
        tokens
    }

    // Requirements: output-compilation-entries
    #[test]
    fn replace_path_swaps_the_last_match() {
        let cases: [(&[&str], &str, &[&str]); 7] = [
            (&["-o", "main.o"], "main.o", &["-o", "/b/main.o"]),
            (&["-omain.o"], "main.o", &["-o/b/main.o"]),
            (&["--output_file=x.obj"], "x.obj", &["--output_file=/b/x.obj"]),
            (&["/Fo:X.obj"], "X.obj", &["/Fo:/b/X.obj"]),
            (&["-o", "o"], "o", &["-o", "/b/o"]),
            (&["-oo"], "o", &["-o/b/o"]),
            (&["-o", "main.o"], "other.o", &["-o", "main.o"]),
        ];

        for (tokens, current, expected) in cases {
            let tokens: Vec<String> = tokens.iter().map(|s| s.to_string()).collect();
            // Joined by hand so the expected strings hold on every platform;
            // `Path::join` would put a `\` between them on Windows.
            let updated = PathBuf::from(format!("/b/{current}"));

            let result = replace_path(&tokens, Path::new(current), &updated);

            assert_eq!(result, expected, "case {tokens:?} {current}");
        }
    }

    #[test]
    fn push_arguments_rewrites_inputs_and_outputs_and_keeps_the_rest() {
        let updater: &dyn Fn(&Path) -> Cow<Path> = &|path| Cow::Owned(Path::new("/b").join(path));
        let input = Argument {
            tokens: vec!["a.c".to_string()],
            role: Role::Input { path: PathBuf::from("a.c"), file_type: FileType::Source },
            provenance: Provenance::CommandLine,
        };
        let output = output("main.o", &["-omain.o"]);
        let flag = Argument {
            tokens: vec!["-O2".to_string()],
            role: Role::Flag(PassEffect::None),
            provenance: Provenance::CommandLine,
        };
        let file = Argument {
            tokens: vec!["@x.rsp".to_string()],
            role: Role::ArgumentsFile { path: PathBuf::from("x.rsp") },
            provenance: Provenance::CommandLine,
        };
        let compiler = Argument {
            tokens: vec!["gcc".to_string()],
            role: Role::Compiler { path: PathBuf::from("/usr/bin/gcc") },
            provenance: Provenance::CommandLine,
        };

        assert_eq!(written(&input, updater), [Path::new("/b").join("a.c").display().to_string()]);
        assert_eq!(written(&output, updater), [format!("-o{}", Path::new("/b").join("main.o").display())]);
        assert_eq!(written(&flag, updater), ["-O2"]);
        assert_eq!(written(&file, updater), ["@x.rsp"]);
        assert_eq!(written(&compiler, updater), ["gcc"]);
    }

    fn words(interpretation: &Interpretation) -> Vec<String> {
        interpretation.arguments().flat_map(|item| item.tokens.iter().cloned()).collect()
    }

    fn execution(executable: &str, argv: &[&str]) -> Execution {
        Execution::from_strings(executable, argv.to_vec(), "/work", HashMap::new())
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn a_launcher_is_an_item_before_the_compiler() {
        let execution = Execution::from_strings(
            "/usr/bin/distcc",
            vec!["distcc", "-j", "4", "gcc", "-c", "a.c"],
            "/work",
            HashMap::new(),
        );
        let RecognizeResult::Recognized(result) = CompilerInterpreter::default().recognize(execution) else {
            panic!("expected Recognized")
        };

        let items: Vec<&Argument> = result.interpretation.arguments().take(3).collect();

        assert_eq!(items[0].tokens, ["distcc", "-j", "4"]);
        assert_eq!(items[0].role, Role::Launcher);
        assert_eq!(items[1].tokens, ["gcc"]);
        assert_eq!(items[1].role, Role::Compiler { path: PathBuf::from("gcc") });
        assert_eq!(items[2].tokens, ["-c"]);
        assert_eq!(result.tool.id, "gcc");
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn the_compiler_path_is_observed_without_a_launcher_and_as_written_with_one() {
        let cases = [
            ("/usr/bin/gcc", vec!["gcc", "-c", "a.c"], "gcc", "/usr/bin/gcc"),
            ("/usr/bin/ccache", vec!["ccache", "gcc", "-c", "a.c"], "gcc", "gcc"),
            ("/usr/bin/ccache", vec!["ccache", "/opt/bin/gcc", "-c", "a.c"], "/opt/bin/gcc", "/opt/bin/gcc"),
            ("/usr/lib/ccache/gcc", vec!["gcc", "-c", "a.c"], "gcc", "/usr/lib/ccache/gcc"),
        ];

        for (executable, argv, token, path) in cases {
            let result = interpret(executable, &argv);

            let compiler = result
                .arguments()
                .find(|item| matches!(item.role, Role::Compiler { .. }))
                .expect("a compiler item");
            assert_eq!(compiler.tokens, [token], "case {argv:?}");
            assert_eq!(compiler.role, Role::Compiler { path: PathBuf::from(path) }, "case {argv:?}");
        }
    }

    fn provenance_of(interpretation: &Interpretation) -> Vec<(String, String)> {
        let name = |provenance: &Provenance| match provenance {
            Provenance::CommandLine => "argv".to_string(),
            Provenance::ResponseFile(path) => format!("file {}", path.display()),
            Provenance::Environment(variable) => format!("env {variable}"),
        };
        interpretation.arguments().map(|item| (name(&item.provenance), item.tokens.join(" "))).collect()
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn msvc_environment_words_go_before_and_after_the_command_line() {
        let env = HashMap::from([("CL", "/O2 /W4"), ("_CL_", "/DX")]);
        let execution = Execution::from_strings("cl", vec!["cl", "/c", "a.cpp"], "/work", env);

        let result = recognize(&CompilerInterpreter::default(), execution);

        let pairs = |items: &[(&str, &str)]| -> Vec<(String, String)> {
            items.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
        };
        assert_eq!(
            provenance_of(&result),
            pairs(&[
                ("argv", "cl"),
                ("env CL", "/O2"),
                ("env CL", "/W4"),
                ("argv", "/c"),
                ("argv", "a.cpp"),
                ("env _CL_", "/DX"),
            ])
        );
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn gcc_path_variable_becomes_include_flags_after_the_command_line() {
        let env = HashMap::from([("CPATH", "/a")]);
        let execution = Execution::from_strings("/usr/bin/gcc", vec!["gcc", "-c", "a.c"], "/work", env);

        let result = recognize(&CompilerInterpreter::default(), execution);

        assert_eq!(words(&result), ["gcc", "-c", "a.c", "-I", "/a"]);
        let item = result.arguments().last().expect("an item");
        assert_eq!(item.provenance, Provenance::Environment("CPATH".to_string()));
        assert_eq!(item.role, Role::Flag(PassEffect::Configures(Preprocessing)));
    }

    fn cl_items(variable: &str, value: &str) -> Vec<Argument> {
        let env = HashMap::from([(variable, value)]);
        let execution = Execution::from_strings("cl", vec!["cl", "a.cpp"], "/work", env);

        let result = recognize(&CompilerInterpreter::default(), execution);

        result.arguments().cloned().collect()
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn environment_words_are_classified_like_argv() {
        let env_cl = || Provenance::Environment("CL".to_string());

        let result = cl_items("CL", "/c /Fofoo.obj");

        assert_eq!(result[0].tokens, ["cl"]);
        assert_eq!(result[1].tokens, ["/c"]);
        assert_eq!(result[1].role, Role::Flag(PassEffect::StopsAt(Assembling)));
        assert_eq!(result[1].provenance, env_cl());
        assert_eq!(result[2].tokens, ["/Fofoo.obj"]);
        assert_eq!(result[2].role, Role::Output { path: PathBuf::from("foo.obj"), pass: Some(Compiling) });
        assert_eq!(result[2].provenance, env_cl());
        assert_eq!(result[3].tokens, ["a.cpp"]);
        assert_eq!(result[3].provenance, Provenance::CommandLine);
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn an_unknown_environment_word_is_unknown() {
        let result = cl_items("CL", "/nosuchflag");

        assert_eq!(result[1].tokens, ["/nosuchflag"]);
        assert_eq!(result[1].role, Role::Flag(PassEffect::Unknown));
        assert_eq!(result[1].provenance, Provenance::Environment("CL".to_string()));
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn a_file_in_an_environment_variable_is_an_input() {
        let result = cl_items("CL", "foo.cpp");

        assert_eq!(result[1].tokens, ["foo.cpp"]);
        assert!(matches!(&result[1].role, Role::Input { path, .. } if path == Path::new("foo.cpp")));
        assert_eq!(result[1].provenance, Provenance::Environment("CL".to_string()));
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn an_environment_response_file_stays_an_item_and_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("f.rsp"), "/c").unwrap();
        let env = HashMap::from([("CL", "@f.rsp")]);
        let execution = Execution::from_strings("cl", vec!["cl", "a.cpp"], dir.path().to_str().unwrap(), env);

        let result =
            recognize(&CompilerInterpreter::new_with_format(Default::default(), true, true), execution);

        let item = result.arguments().nth(1).expect("an item");
        assert_eq!(item.tokens, ["@f.rsp"]);
        assert_eq!(item.role, Role::ArgumentsFile { path: PathBuf::from("f.rsp") });
        assert_eq!(item.provenance, Provenance::Environment("CL".to_string()));
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn a_path_variable_makes_one_include_flag_per_directory() {
        // The list separator is the platform's (`:`, or `;` on Windows).
        let value = std::env::join_paths(["/a", "/b"]).unwrap().into_string().unwrap();
        let env = HashMap::from([("CPATH", value.as_str())]);
        let execution = Execution::from_strings("/usr/bin/gcc", vec!["gcc", "-c", "a.c"], "/work", env);

        let result = recognize(&CompilerInterpreter::default(), execution);

        let items: Vec<&Argument> = result.arguments().skip(3).collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].tokens, ["-I", "/a"]);
        assert_eq!(items[1].tokens, ["-I", "/b"]);
        for item in items {
            assert_eq!(item.role, Role::Flag(PassEffect::Configures(Preprocessing)));
        }
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn a_read_response_file_is_spliced_in_with_its_provenance() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("f.rsp"), "-I/opt extra.c").unwrap();
        let execution = Execution::from_strings(
            "/usr/bin/gcc",
            vec!["gcc", "-DBASE=1", "@f.rsp", "-c", "a.c"],
            dir.path().to_str().unwrap(),
            HashMap::new(),
        );

        let result =
            recognize(&CompilerInterpreter::new_with_format(Default::default(), true, true), execution);

        let pairs = |items: &[(&str, &str)]| -> Vec<(String, String)> {
            items.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
        };
        assert_eq!(
            provenance_of(&result),
            pairs(&[
                ("argv", "gcc"),
                ("argv", "-DBASE=1"),
                ("file f.rsp", "-I/opt"),
                ("file f.rsp", "extra.c"),
                ("argv", "-c"),
                ("argv", "a.c"),
            ])
        );
    }

    /// Recognizes `argv` with response files read, in `dir`.
    fn inlined(dir: &tempfile::TempDir, executable: &str, argv: &[&str]) -> Interpretation {
        let execution =
            Execution::from_strings(executable, argv.to_vec(), dir.path().to_str().unwrap(), HashMap::new());
        recognize(&CompilerInterpreter::new_with_format(Default::default(), true, true), execution)
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn a_flag_at_the_end_of_a_file_does_not_take_its_value_from_argv() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("m.rsp"), "-c -o").unwrap();

        let result = inlined(&dir, "/usr/bin/gcc", &["gcc", "@m.rsp", "mixed.o", "a.c"]);

        // The lone -o is a plain flag; the next argv token is classified on its own.
        let items: Vec<(&Role, &[String])> =
            result.arguments().skip(1).map(|i| (&i.role, &i.tokens[..])).collect();
        assert_eq!(items[1].0, &Role::Flag(PassEffect::Unknown));
        assert_eq!(items[1].1, ["-o"]);
        assert_eq!(result.outputs().count(), 0);
        assert_eq!(items[2].1, ["mixed.o"]);
        assert!(matches!(items[2].0, Role::Input { .. }));
        assert_eq!(compiled_files(&result), ["a.c"]);
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn a_flag_value_starting_with_at_is_not_read_even_when_the_file_exists() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("rpath")).unwrap();
        std::fs::write(dir.path().join("rpath/libfoo.dylib"), "-DFROM_FILE").unwrap();
        let argv = ["clang", "-dynamiclib", "-install_name", "@rpath/libfoo.dylib", "a.c"];

        let present = inlined(&dir, "/usr/bin/clang", &argv);
        let absent = inlined(&tempfile::tempdir().unwrap(), "/usr/bin/clang", &argv);

        for result in [present, absent] {
            let item = result
                .arguments()
                .find(|item| item.tokens.first().map(String::as_str) == Some("-install_name"));
            assert_eq!(item.expect("the flag item").tokens, ["-install_name", "@rpath/libfoo.dylib"]);
            assert!(result.arguments().all(|item| !matches!(item.role, Role::ArgumentsFile { .. })));
            assert!(provenance_of(&result).iter().all(|(origin, _)| origin == "argv"));
        }
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn an_rpath_value_starting_with_at_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("loader_path"), "-DFROM_FILE").unwrap();

        let result =
            inlined(&dir, "/usr/bin/clang", &["clang", "-rpath", "@loader_path", "a.o", "-o", "app"]);

        let item = result.arguments().find(|item| item.tokens.first().map(String::as_str) == Some("-rpath"));
        assert_eq!(item.expect("the flag item").tokens, ["-rpath", "@loader_path"]);
        assert!(result.arguments().all(|item| !matches!(item.role, Role::ArgumentsFile { .. })));
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn a_response_file_after_link_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.rsp"), "/DFROM_FILE").unwrap();

        let result = inlined(&dir, "cl", &["cl", "/c", "a.cpp", "/link", "@x.rsp"]);

        let last = result.arguments().last().expect("an item");
        assert_eq!(last.tokens, ["/link", "@x.rsp"]);
        assert_eq!(last.role, Role::Flag(PassEffect::Configures(Linking)));
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn nested_files_carry_the_innermost_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("outer.rsp"), "-DOUTER @inner.rsp -DTAIL").unwrap();
        std::fs::write(dir.path().join("inner.rsp"), "-DINNER b.c").unwrap();

        let result = inlined(&dir, "/usr/bin/gcc", &["gcc", "@outer.rsp", "-c", "a.c"]);

        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            provenance_of(&result),
            [
                pair("argv", "gcc"),
                pair("file outer.rsp", "-DOUTER"),
                pair("file inner.rsp", "-DINNER"),
                pair("file inner.rsp", "b.c"),
                pair("file outer.rsp", "-DTAIL"),
                pair("argv", "-c"),
                pair("argv", "a.c"),
            ]
        );
        assert_eq!(compiled_files(&result), ["b.c", "a.c"]);
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn a_missing_file_stays_an_item_with_the_provenance_of_where_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("outer.rsp"), "-DOUTER @gone.rsp").unwrap();

        let result = inlined(&dir, "/usr/bin/gcc", &["gcc", "@outer.rsp", "@gone2.rsp", "-c", "a.c"]);

        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            provenance_of(&result),
            [
                pair("argv", "gcc"),
                pair("file outer.rsp", "-DOUTER"),
                pair("file outer.rsp", "@gone.rsp"),
                pair("argv", "@gone2.rsp"),
                pair("argv", "-c"),
                pair("argv", "a.c"),
            ]
        );
        let kept: Vec<&Role> =
            result.arguments().filter(|i| i.tokens[0].starts_with('@')).map(|i| &i.role).collect();
        assert_eq!(
            kept,
            [
                &Role::ArgumentsFile { path: PathBuf::from("gone.rsp") },
                &Role::ArgumentsFile { path: PathBuf::from("gone2.rsp") },
            ]
        );
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn a_file_that_names_itself_is_read_up_to_the_depth_limit() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("loop.rsp"), "-DBEFORE @loop.rsp").unwrap();

        let result = inlined(&dir, "/usr/bin/gcc", &["gcc", "@loop.rsp", "-c", "a.c"]);

        let words = words(&result);
        assert_eq!(words.iter().filter(|w| *w == "-DBEFORE").count(), 16);
        assert_eq!(words.iter().filter(|w| *w == "@loop.rsp").count(), 1);
        assert_eq!(compiled_files(&result), ["a.c"]);
        let last = result.arguments().find(|i| i.tokens[0] == "@loop.rsp").expect("the left over reference");
        assert_eq!(last.role, Role::ArgumentsFile { path: PathBuf::from("loop.rsp") });
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn link_in_a_file_affects_only_the_rest_of_that_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("l.rsp"), "/c /link foo.lib").unwrap();

        let result = inlined(&dir, "cl", &["cl", "@l.rsp", "a.cpp"]);

        let roles: Vec<&Role> = result.arguments().skip(1).map(|item| &item.role).collect();
        assert_eq!(roles[1], &Role::Flag(PassEffect::Configures(Linking)));
        assert!(matches!(roles[2], Role::Input { .. }));
        assert_eq!(compiled_files(&result), ["a.cpp"]);
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn an_ignore_flag_inside_a_response_file_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("s.rsp"), "-frontend -c a.swift").unwrap();
        let execution = Execution::from_strings(
            "/usr/bin/swiftc",
            vec!["swiftc", "@s.rsp"],
            dir.path().to_str().unwrap(),
            HashMap::new(),
        );

        let result =
            CompilerInterpreter::new_with_format(Default::default(), true, true).recognize(execution);

        assert!(matches!(result, RecognizeResult::Ignored { .. }), "got {result:?}");
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn an_unread_response_file_is_an_item_in_every_family() {
        let cases = [
            ("cl", vec!["cl", "@args.rsp", "/c", "a.cpp"]),
            ("/usr/bin/gcc", vec!["gcc", "@args.rsp", "-c", "a.c"]),
        ];

        for (executable, argv) in cases {
            let result = recognize(&CompilerInterpreter::default(), execution(executable, &argv));

            let item = result.arguments().nth(1).expect("the second item");
            assert_eq!(item.tokens, ["@args.rsp"], "case {argv:?}");
            assert_eq!(item.role, Role::ArgumentsFile { path: PathBuf::from("args.rsp") }, "case {argv:?}");
            assert_eq!(compiled_files(&result).len(), 1, "case {argv:?}");
        }
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn a_flag_value_that_looks_like_a_response_file_stays_a_value() {
        let result = interpret("/usr/bin/clang", &["clang", "-install_name", "@rpath/x", "a.o"]);

        let items: Vec<&Argument> = result.arguments().collect();

        assert_eq!(items[1].tokens, ["-install_name", "@rpath/x"]);
        assert!(matches!(items[1].role, Role::Flag(_)));
    }

    // Requirements: output-response-file-inlining
    #[test]
    fn after_link_every_token_is_one_link_flag_a_response_file_included() {
        let result = interpret("cl", &["cl", "/c", "a.cpp", "/link", "@x.rsp", "foo.lib"]);

        let items: Vec<&Argument> = result.arguments().skip(3).collect();

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].tokens, ["/link", "@x.rsp", "foo.lib"]);
        assert_eq!(items[0].role, Role::Flag(PassEffect::Configures(Linking)));
    }

    fn link_view(executable: &str, argv: &[&str]) -> (Vec<String>, Vec<String>, Option<String>) {
        let result = interpret(executable, argv);
        let steps = result.steps(SourceMode::PerSourceStripped, ToolKind::Compiler);
        let mut links = steps.iter().filter_map(|step| match step {
            Step::Link { inputs, arguments, output } => Some((inputs, arguments, output)),
            _ => None,
        });
        let (inputs, arguments, output) = links.next().expect("a link step");
        assert!(links.next().is_none(), "case {argv:?}");
        (
            inputs.iter().map(|path| path.display().to_string()).collect(),
            arguments.iter().flat_map(|item| item.tokens.iter().cloned()).collect(),
            output.map(|path| path.display().to_string()),
        )
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_plain_link_call_is_one_link_step_with_libraries_as_written() {
        let argv = ["gcc", "-o", "app", "a.o", "b.o", "-lfoo", "-L/opt/lib"];
        let result = interpret("/usr/bin/gcc", &argv);
        assert_eq!(kinds(&result), ["link"]);

        let (inputs, arguments, output) = link_view("/usr/bin/gcc", &argv);

        assert_eq!(inputs, ["a.o", "b.o"]);
        assert_eq!(output.as_deref(), Some("app"));
        for token in ["-lfoo", "-L/opt/lib", "-o", "app", "a.o", "b.o"] {
            assert!(arguments.iter().any(|item| item == token), "missing {token} in {arguments:?}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn compile_and_link_keeps_libraries_out_of_the_compile_step() {
        let result = interpret("/usr/bin/gcc", &["gcc", "a.c", "-o", "app", "-lm"]);

        let steps = result.steps(SourceMode::PerSourceStripped, ToolKind::Compiler);

        let [Step::Compile { source, arguments: compile, .. }, Step::Link { inputs, arguments: link, .. }] =
            steps.as_slice()
        else {
            panic!("expected a compile and a link step")
        };
        assert_eq!(*source, Path::new("a.c"));
        assert!(compile.iter().all(|item| !item.tokens.iter().any(|token| token == "-lm")));
        assert_eq!(inputs, &[Path::new("a.c")]);
        assert!(link.iter().any(|item| item.tokens.iter().any(|token| token == "-lm")));
    }

    // Requirements: output-compilation-entries
    #[test]
    fn msvc_link_call_has_object_and_library_inputs() {
        let (inputs, _, output) = link_view("cl", &["cl", "a.obj", "b.obj", "/Fe:app.exe", "user32.lib"]);

        assert_eq!(inputs, ["a.obj", "b.obj", "user32.lib"]);
        assert_eq!(output.as_deref(), Some("app.exe"));
    }

    // Requirements: output-compilation-entries
    #[test]
    fn syntax_only_checks_compile_and_never_link() {
        let cases: &[(&str, &[&str])] = &[
            ("/usr/bin/gcc", &["gcc", "-fsyntax-only", "a.c"]),
            ("/usr/bin/clang", &["clang", "-fsyntax-only", "a.c"]),
            ("cl", &["cl", "/Zs", "a.cpp"]),
        ];

        for (executable, argv) in cases {
            let result = interpret(executable, argv);

            assert_eq!(kinds(&result), ["compile"], "case {argv:?}");
        }
    }
}
