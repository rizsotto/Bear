// SPDX-License-Identifier: GPL-3.0-or-later

//! Generic flag-based compiler interpreter.
//!
//! One interpreter type serves every compiler family. Each family is parameterized
//! by its generated flag table and optional ignore filters.

use super::super::matchers::source::{file_type_of, file_type_of_language};
use super::super::matchers::{
    EnvMapping, EnvPosition, EnvRule, EnvSeparator, FlagAnalyzer, FlagPattern, FlagRule, RuleKind,
};
use super::response_file::{Syntax, read, tokenize};
use crate::interpretation::Provenance;
use crate::{
    Argument, CompilerPass, Execution, FileType, Interpretation, PassEffect, RecognizeResult, Recognized,
    Role, SourceMode, Tool, ToolKind,
};
use std::path::{Path, PathBuf};

// Flag tables and the family registry, generated at build time from
// compilers/*.yaml. families.rs include!s each per-family flag-table file
// (bringing that family's X_FLAGS / X_IGNORE_* / X_SLASH_PREFIX / X_ENV_RULES
// statics into scope) and then defines FAMILIES, one row per family in
// recognition order.
include!(concat!(env!("OUT_DIR"), "/families.rs"));

/// One compiler family's generated data: references to its flag-table statics
/// plus the per-family behavior selectors (`slash_prefix`, `source_mode`,
/// `kind`, `response_file_syntax`). The generated `FAMILIES` array
/// is a slice of these; `register_all` (in the parent module) loops over it,
/// and `FlagBasedInterpreter::new` reads `response_file_syntax` to split
/// response files and environment-derived words.
pub(super) struct FamilyDef {
    pub(super) id: &'static str,
    pub(super) flags: &'static [FlagRule],
    pub(super) ignore_executables: &'static [&'static str],
    pub(super) ignore_flags: &'static [&'static str],
    pub(super) slash_prefix: bool,
    pub(super) env_rules: &'static [EnvRule],
    pub(super) source_mode: SourceMode,
    pub(super) kind: ToolKind,
    pub(super) response_file_syntax: Syntax,
}

/// Build the interpreter for one family.
pub(super) fn interpreter(def: &FamilyDef, from_environment: bool) -> FlagBasedInterpreter {
    FlagBasedInterpreter::new(def, from_environment)
}

/// A run of tokens and where it came from.
type Item = (Provenance, Parsed);

/// A generic compiler interpreter parameterized by a flag table and ignore filters.
pub(super) struct FlagBasedInterpreter {
    /// The family id this interpreter was built for.
    id: &'static str,
    analyzer: FlagAnalyzer,
    ignore_executables: &'static [&'static str],
    ignore_flags: &'static [&'static str],
    /// When true, arguments starting with '/' are treated as flags (MSVC-style).
    /// When false (default), only '-' prefixed arguments are treated as flags.
    slash_prefix: bool,
    env_rules: &'static [EnvRule],
    /// When true, environment variables in `env_rules` are folded into the
    /// recognized arguments (`format.arguments.from_environment`).
    from_environment: bool,
    /// How `env_rules` values that expand to words are split.
    syntax: Syntax,
    /// How this family's invocations map to compilation database entries.
    /// See [`SourceMode`]. Comes from the family's YAML `source_mode:` (via the
    /// generated [`FamilyDef`]); it is a per-family datum, consumed by
    /// [`Recognized::steps`].
    source_mode: SourceMode,
    kind: ToolKind,
}

/// One call handed to a family interpreter.
pub(super) struct Call {
    /// The execution as observed. It goes back in the result.
    pub execution: Execution,
    /// How many argv tokens come before the compiler (a launcher and its options).
    pub launcher_len: usize,
    /// Whether `@file` response files are read and inlined.
    pub inline_response_files: bool,
}

impl FlagBasedInterpreter {
    /// Creates a new flag-based interpreter from one family's generated data.
    fn new(def: &FamilyDef, from_environment: bool) -> Self {
        Self {
            id: def.id,
            analyzer: FlagAnalyzer::new(def.flags),
            ignore_executables: def.ignore_executables,
            ignore_flags: def.ignore_flags,
            slash_prefix: def.slash_prefix,
            env_rules: def.env_rules,
            from_environment,
            syntax: def.response_file_syntax,
            source_mode: def.source_mode,
            kind: def.kind,
        }
    }

    /// `executable` and `arguments` are the compiler call as the family sees
    /// it: without the launcher, with the tokens of every response file read
    /// added.
    fn should_ignore(&self, executable: &Path, arguments: &[&String]) -> Option<&'static str> {
        if !self.ignore_executables.is_empty()
            && let Some(filename) = executable.file_name()
            && let Some(filename_str) = filename.to_str()
            && self.ignore_executables.contains(&filename_str)
        {
            return Some("internal executable");
        }

        // Check arguments against ignore flags
        if !self.ignore_flags.is_empty()
            && self.ignore_flags.iter().any(|flag| arguments.iter().any(|arg| *arg == flag))
        {
            return Some("internal invocation");
        }

        None
    }

    /// Reads the call as an [`Interpretation`].
    pub(super) fn recognize(&self, call: Call) -> RecognizeResult {
        let Call { execution, launcher_len, inline_response_files } = call;
        let argv = execution.arguments.get(launcher_len..).unwrap_or_default();

        // The compiler token, then everything after it. Under a launcher the
        // compiler runs as the token was written.
        let executable = match argv.first() {
            Some(token) if launcher_len > 0 => PathBuf::from(token),
            _ => execution.executable.clone(),
        };
        // Response files are read after classification, only where it found an
        // `@file`. Their tokens are classified on their own.
        let mut items: Vec<Item> = Vec::with_capacity(argv.len());
        let mut parsed = classify(&self.analyzer, argv, self.slash_prefix).into_iter();
        let compiler = parsed.next();
        if inline_response_files {
            for item in parsed {
                self.resolve(item, &execution.working_dir, 1, &Provenance::CommandLine, &mut items);
            }
        } else {
            items.extend(parsed.map(|item| (Provenance::CommandLine, item)));
        }

        // The ignore check sees argv and the tokens of every file that was read.
        let seen: Vec<&String> = compiler
            .iter()
            .map(|parsed| &parsed.tokens)
            .chain(items.iter().map(|(_, parsed)| &parsed.tokens))
            .flatten()
            .collect();
        if let Some(reason) = self.should_ignore(&executable, &seen) {
            return RecognizeResult::Ignored { execution, reason };
        }

        let interpretation = self.interpretation(&execution, launcher_len, &executable, compiler, items);
        let tool = Tool { id: self.id, kind: self.kind, source_mode: self.source_mode };
        RecognizeResult::Recognized(Recognized { execution, interpretation, tool })
    }

    /// Puts `item` into `out`. An `@file` item is replaced by the classified
    /// tokens of the file, tagged with that file; one that cannot be read stays
    /// as it is, tagged with `parent`.
    fn resolve(
        &self,
        item: Parsed,
        working_dir: &Path,
        depth: usize,
        parent: &Provenance,
        out: &mut Vec<Item>,
    ) {
        let Class::ArgumentsFile(path) = &item.class else {
            out.push((parent.clone(), item));
            return;
        };
        let Some(tokens) = read(path, working_dir, self.syntax, depth) else {
            out.push((parent.clone(), item));
            return;
        };
        let provenance = Provenance::ResponseFile(PathBuf::from(path));
        for inner in classify_tokens(&self.analyzer, &tokens, self.slash_prefix) {
            self.resolve(inner, working_dir, depth + 1, &provenance, out);
        }
    }

    fn interpretation(
        &self,
        execution: &Execution,
        launcher_len: usize,
        executable: &Path,
        compiler: Option<Parsed>,
        items: Vec<Item>,
    ) -> Interpretation {
        let (before, after) = if self.from_environment {
            environment_items(
                &execution.environment,
                self.env_rules,
                self.syntax,
                &self.analyzer,
                self.slash_prefix,
            )
        } else {
            (Vec::new(), Vec::new())
        };

        let mut arguments: Vec<Argument> = Vec::with_capacity(items.len() + before.len() + after.len() + 1);
        let mut languages = Languages::new(before.iter().chain(&items).chain(&after).map(|(_, item)| item));
        if launcher_len > 0 {
            let launcher = execution.arguments.get(..launcher_len).unwrap_or_default().to_vec();
            arguments.push(Argument {
                tokens: launcher,
                role: Role::Launcher,
                provenance: Provenance::CommandLine,
            });
        }
        // The compiler stays first (a launcher always has one after it);
        // environment words that go first follow it.
        if let Some(compiler) = compiler {
            arguments.push(compiler.into_arguments(executable, Provenance::CommandLine, None));
        }
        for (provenance, item) in before.into_iter().chain(items).chain(after) {
            let language = languages.next_for(&item, &provenance);
            arguments.push(item.into_arguments(executable, provenance, language));
        }

        Interpretation::new(arguments)
    }
}

/// What the flag tables say about one run of tokens.
enum Class {
    Compiler,
    /// A file named on the command line, with its path as written.
    Source(String),
    Output {
        path: String,
        pass: Option<CompilerPass>,
    },
    /// A file named on the command line that is a source of this type,
    /// whatever its extension.
    ForcedSource {
        path: String,
        file_type: FileType,
    },
    /// A flag that sets the type of the inputs after it. `None` brings back
    /// the extension rule.
    SetsLanguage(Option<FileType>),
    /// A flag that sets the type of every input of the call.
    SetsCallLanguage(FileType),
    Flag(PassEffect),
    /// A `@file` token, with the path as written after the `@`.
    ArgumentsFile(String),
}

/// A run of argv tokens that mean one thing.
struct Parsed {
    tokens: Vec<String>,
    class: Class,
}

impl Parsed {
    /// `language` is the type a language flag gives a plain input, in place
    /// of the one its extension tells.
    fn into_arguments(
        self,
        executable: &Path,
        provenance: Provenance,
        language: Option<FileType>,
    ) -> Argument {
        let role = match self.class {
            Class::Compiler => Role::Compiler { path: executable.to_path_buf() },
            Class::Source(path) => {
                let file_type = language.unwrap_or_else(|| file_type_of(&path));
                Role::Input { path: PathBuf::from(path), file_type }
            }
            Class::ForcedSource { path, file_type } => Role::Input { path: PathBuf::from(path), file_type },
            Class::SetsLanguage(_) | Class::SetsCallLanguage(_) => {
                Role::Flag(PassEffect::Configures(CompilerPass::Compiling))
            }
            Class::Output { path, pass } => {
                return Argument::output(self.tokens, PathBuf::from(path), pass, provenance);
            }
            Class::Flag(effect) => Role::Flag(effect),
            Class::ArgumentsFile(path) => Role::ArgumentsFile { path: PathBuf::from(path) },
        };
        Argument { tokens: self.tokens, role, provenance }
    }
}

/// The language flags of one call, in the order of its items. The type they
/// give a plain input: the call-wide one, else the latest `-x` of the same
/// stream (the command line, a response file, or an environment variable),
/// else none.
struct Languages {
    call: Option<FileType>,
    streams: Vec<(Provenance, Option<FileType>)>,
}

impl Languages {
    /// `items` are all the items of the call, in order.
    fn new<'a>(items: impl Iterator<Item = &'a Parsed>) -> Self {
        let call = items
            .filter_map(|item| match item.class {
                Class::SetsCallLanguage(file_type) => Some(file_type),
                _ => None,
            })
            .last();
        Self { call, streams: Vec::new() }
    }

    /// The type for `item`, called for each item in order. A language flag
    /// updates its stream.
    fn next_for(&mut self, item: &Parsed, provenance: &Provenance) -> Option<FileType> {
        let position = match self.streams.iter().position(|(seen, _)| seen == provenance) {
            Some(position) => position,
            None => {
                self.streams.push((provenance.clone(), None));
                self.streams.len() - 1
            }
        };
        let latest = &mut self.streams[position].1;
        match item.class {
            Class::SetsLanguage(file_type) => {
                *latest = file_type;
                None
            }
            Class::Source(_) => self.call.or(*latest),
            _ => None,
        }
    }
}

/// Split argv (compiler first) into runs of tokens, each with its meaning.
fn classify(flag_analyzer: &FlagAnalyzer, args: &[String], slash_prefix: bool) -> Vec<Parsed> {
    let Some((compiler, rest)) = args.split_first() else {
        return Vec::new();
    };
    let mut result = vec![Parsed { tokens: vec![compiler.clone()], class: Class::Compiler }];
    result.extend(classify_tokens(flag_analyzer, rest, slash_prefix));
    result
}

/// Split tokens that have no compiler in front (the rest of argv, or the
/// contents of a response file) into runs of tokens, each with its meaning.
///
/// A token at a token position that starts with `@` and has more after it is
/// an `@file` item, checked before the flag table. A value a flag consumes
/// never reaches that check.
fn classify_tokens(flag_analyzer: &FlagAnalyzer, args: &[String], slash_prefix: bool) -> Vec<Parsed> {
    let mut result: Vec<Parsed> = Vec::with_capacity(args.len());
    let mut i = 0;

    while i < args.len() {
        let token = &args[i];
        if let Some(path) = token.strip_prefix('@') {
            // A bare `@` names no file; keep it as a plain flag so the entry
            // still holds it.
            let class = if path.is_empty() {
                Class::Flag(PassEffect::Unknown)
            } else {
                Class::ArgumentsFile(path.to_string())
            };
            result.push(Parsed { tokens: vec![token.clone()], class });
            i += 1;
            continue;
        }

        let matched = if slash_prefix {
            flag_analyzer.match_flag_dash_or_slash(&args[i..])
        } else {
            flag_analyzer.match_flag(&args[i..])
        };
        if let Some(match_result) = matched {
            let consumed_count = match_result.consumed_count;
            let tokens = args[i..i + consumed_count].to_vec();
            let class = match match_result.rule.kind {
                RuleKind::SetsLanguage => {
                    // The language is glued to the flag (`-xc`) or the next token.
                    let language = if consumed_count == 1 {
                        token.get(match_result.rule.pattern.flag().len()..)
                    } else {
                        args.get(i + 1).map(String::as_str)
                    };
                    match language.and_then(file_type_of_language) {
                        Some(file_type) => Class::SetsLanguage(file_type),
                        None => Class::Flag(PassEffect::Configures(CompilerPass::Compiling)),
                    }
                }
                RuleKind::SetsCallLanguage(language) => Class::SetsCallLanguage(forced_type(language)),
                RuleKind::Output(_) | RuleKind::Input(_) => {
                    let path = match consumed_count {
                        1 => {
                            let flag_str = match_result.rule.pattern.flag();
                            let after_flag = &token[flag_str.len()..];
                            after_flag
                                .strip_prefix('=')
                                .or_else(|| after_flag.strip_prefix(':'))
                                .unwrap_or(after_flag)
                                .to_string()
                        }
                        2 => args[i + 1].clone(),
                        _ => {
                            unreachable!(
                                "Output or input file should be specified with glued or separate value"
                            )
                        }
                    };
                    match match_result.rule.kind {
                        RuleKind::Output(pass) => Class::Output { path, pass },
                        RuleKind::Input(Some(language)) => {
                            Class::ForcedSource { path, file_type: forced_type(language) }
                        }
                        _ => Class::Source(path),
                    }
                }
                RuleKind::Effect(effect) => Class::Flag(effect),
            };

            result.push(Parsed { tokens, class });
            i += consumed_count;
        } else if token.starts_with('-') || (slash_prefix && token.starts_with('/')) {
            result.push(Parsed { tokens: vec![token.clone()], class: Class::Flag(PassEffect::Unknown) });
            i += 1;
        } else {
            result.push(Parsed { tokens: vec![token.clone()], class: Class::Source(token.clone()) });
            i += 1;
        }
    }

    result
}

/// The type a rule's `language` gives. Codegen rejects `none` there.
fn forced_type(language: &str) -> FileType {
    file_type_of_language(language).flatten().expect("a rule names a known language")
}

/// The words of one occurrence of an environment variable. They are
/// classified together, like one stretch of argv.
struct EnvWords {
    variable: &'static str,
    position: EnvPosition,
    words: Vec<String>,
}

/// Turn the rules' variables into words, in rule order. `Flag` rules make a
/// `flag value` pair per element, `Expand` rules one stream of shell words.
fn environment_words(
    environment: &std::collections::HashMap<String, String>,
    rules: &[EnvRule],
    syntax: Syntax,
) -> Vec<EnvWords> {
    let mut result = Vec::new();

    for rule in rules {
        let Some(value) = environment.get(rule.variable) else {
            continue;
        };
        match rule.mapping {
            EnvMapping::Flag { flag, separator } => {
                for part in split_env_value(value, separator) {
                    if !part.is_empty() {
                        result.push(EnvWords {
                            variable: rule.variable,
                            position: EnvPosition::Append,
                            words: vec![flag.to_string(), part],
                        });
                    }
                }
            }
            EnvMapping::Expand { position } => {
                let words = tokenize(value, syntax);
                if !words.is_empty() {
                    result.push(EnvWords { variable: rule.variable, position, words });
                }
            }
        }
    }

    result
}

/// Environment words, classified with the family's flag table and tagged
/// with their variable, as `(before, after)`. Words that go before the
/// command line args (e.g. MSVC `CL`) are `before`; the rest (include paths,
/// MSVC `_CL_`) are `after`. An `@file` word stays an `ArgumentsFile` item:
/// response files named in the environment are not read.
///
/// Each variable's words are classified on their own, apart from argv, so a
/// flag at the end of `CL` does not take its value from argv and a `/link` in
/// `CL` does not reach argv (the same rule as response files).
fn environment_items(
    environment: &std::collections::HashMap<String, String>,
    rules: &[EnvRule],
    syntax: Syntax,
    analyzer: &FlagAnalyzer,
    slash_prefix: bool,
) -> (Vec<Item>, Vec<Item>) {
    let mut before = Vec::new();
    let mut after = Vec::new();

    for item in environment_words(environment, rules, syntax) {
        let target = match item.position {
            EnvPosition::Prepend => &mut before,
            EnvPosition::Append => &mut after,
        };
        for parsed in classify_tokens(analyzer, &item.words, slash_prefix) {
            target.push((Provenance::Environment(item.variable.to_string()), parsed));
        }
    }

    (before, after)
}

/// Split an environment variable value by the given separator type.
fn split_env_value(value: &str, separator: EnvSeparator) -> Vec<String> {
    match separator {
        EnvSeparator::Path => std::env::split_paths(value).map(|p| p.to_string_lossy().to_string()).collect(),
        EnvSeparator::Fixed(sep) => value.split(sep).map(|s| s.to_string()).collect(),
    }
}

#[cfg(test)]
mod flag_table_invariants {
    use super::*;

    fn assert_invariants(flags: &[FlagRule]) {
        assert!(!flags.is_empty(), "Flag table must not be empty");

        // Sorted by flag length descending
        for window in flags.windows(2) {
            assert!(
                window[0].pattern.flag().len() >= window[1].pattern.flag().len(),
                "Flags not sorted by length: {:?} (len {}) before {:?} (len {})",
                window[0].pattern.flag(),
                window[0].pattern.flag().len(),
                window[1].pattern.flag(),
                window[1].pattern.flag().len(),
            );
        }

        for rule in flags {
            let flag = rule.pattern.flag();
            assert!(
                flag.starts_with('-') || flag.starts_with('/'),
                "Flag {:?} must start with '-' or '/'",
                flag
            );

            if matches!(rule.kind, RuleKind::Output(_) | RuleKind::Input(_)) {
                match rule.pattern {
                    FlagPattern::Exactly(_, n) => {
                        assert!(n <= 1, "Output or input rule {:?} must take 0 or 1 extra args", flag)
                    }
                    FlagPattern::ExactlyWithEq(_)
                    | FlagPattern::ExactlyWithEqOrSep(_)
                    | FlagPattern::ExactlyWithColon(_)
                    | FlagPattern::ExactlyWithColonOrSep(_)
                    | FlagPattern::ExactlyWithGluedOrSep(_) => {}
                    FlagPattern::Prefix(_, n) => {
                        assert!(n <= 1, "Output or input rule {:?} must take 0 or 1 extra args", flag)
                    }
                    FlagPattern::Rest(_) => panic!("Output or input rule {:?} must not take the rest", flag),
                }
            }
        }
    }

    #[test]
    fn gcc() {
        assert_invariants(&GCC_FLAGS);
    }

    #[test]
    fn clang() {
        assert_invariants(&CLANG_FLAGS);
    }

    #[test]
    fn flang() {
        assert_invariants(&FLANG_FLAGS);
    }

    #[test]
    fn cuda() {
        assert_invariants(&CUDA_FLAGS);
    }

    #[test]
    fn intel_fortran() {
        assert_invariants(&INTEL_FORTRAN_FLAGS);
    }

    #[test]
    fn cray_fortran() {
        assert_invariants(&CRAY_FORTRAN_FLAGS);
    }

    #[test]
    fn msvc() {
        assert_invariants(&MSVC_FLAGS);
    }

    #[test]
    fn clang_cl() {
        assert_invariants(&CLANG_CL_FLAGS);
    }

    #[test]
    fn intel_cc() {
        assert_invariants(&INTEL_CC_FLAGS);
    }

    #[test]
    fn nvidia_hpc() {
        assert_invariants(&NVIDIA_HPC_FLAGS);
    }

    #[test]
    fn armclang() {
        assert_invariants(&ARMCLANG_FLAGS);
    }

    #[test]
    fn ibm_xl() {
        assert_invariants(&IBM_XL_FLAGS);
    }

    #[test]
    fn vala() {
        assert_invariants(&VALA_FLAGS);
    }

    #[test]
    fn mpi() {
        assert_invariants(&MPI_FLAGS);
    }

    #[test]
    fn cray_cc() {
        assert_invariants(&CRAY_CC_FLAGS);
    }

    #[test]
    fn qnx() {
        assert_invariants(&QNX_FLAGS);
    }

    #[test]
    fn nasm() {
        assert_invariants(&NASM_FLAGS);
    }

    #[test]
    fn fasm() {
        assert_invariants(&FASM_FLAGS);
    }

    #[test]
    fn swift() {
        assert_invariants(&SWIFT_FLAGS);
    }

    #[test]
    fn clang_inherits_all_gcc_flags() {
        let gcc_flag_strings: std::collections::HashSet<&str> =
            GCC_FLAGS.iter().map(|f| f.pattern.flag()).collect();
        let clang_flag_strings: std::collections::HashSet<&str> =
            CLANG_FLAGS.iter().map(|f| f.pattern.flag()).collect();

        assert!(
            CLANG_FLAGS.len() > GCC_FLAGS.len(),
            "Clang should have more flags than GCC, got gcc: {}, clang: {}",
            GCC_FLAGS.len(),
            CLANG_FLAGS.len()
        );

        let missing_flags: Vec<&str> = gcc_flag_strings.difference(&clang_flag_strings).cloned().collect();
        assert!(missing_flags.is_empty(), "These GCC flags are missing from Clang: {:?}", missing_flags);
    }
}

#[cfg(test)]
mod count_rest_tests {
    use super::*;
    use crate::interpreters::matchers::{FlagAnalyzer, FlagPattern, FlagRule};

    #[test]
    fn test_rest_flag_takes_every_remaining_token() {
        static REST_FLAGS: std::sync::LazyLock<Vec<FlagRule>> = std::sync::LazyLock::new(|| {
            let mut flags = vec![
                FlagRule::new(
                    FlagPattern::Exactly("-c", 0),
                    RuleKind::Effect(PassEffect::StopsAt(CompilerPass::Assembling)),
                ),
                FlagRule::new(
                    FlagPattern::Rest("/link"),
                    RuleKind::Effect(PassEffect::Configures(CompilerPass::Linking)),
                ),
                FlagRule::new(FlagPattern::Exactly("-o", 1), RuleKind::Output(None)),
            ];
            flags.sort_by_key(|b| std::cmp::Reverse(b.pattern.flag().len()));
            flags
        });

        let analyzer = FlagAnalyzer::new(&REST_FLAGS);
        let args = vec![
            "cl".to_string(),
            "-c".to_string(),
            "foo.c".to_string(),
            "/link".to_string(),
            "/SUBSYSTEM:CONSOLE".to_string(),
            "/OUT:foo.exe".to_string(),
        ];

        let sut = classify(&analyzer, &args, false);

        // cl (compiler)
        assert!(matches!(sut[0].class, Class::Compiler));
        // -c (stops at assembling)
        assert!(
            matches!(sut[1].class, Class::Flag(effect) if effect == PassEffect::StopsAt(CompilerPass::Assembling))
        );
        // foo.c (source)
        assert!(matches!(sut[2].class, Class::Source(_)));
        // /link and its tail (one argument)
        assert_eq!(sut.len(), 4);
        assert_eq!(sut[3].tokens, ["/link", "/SUBSYSTEM:CONSOLE", "/OUT:foo.exe"]);
        assert!(
            matches!(sut[3].class, Class::Flag(effect) if effect == PassEffect::Configures(CompilerPass::Linking))
        );
    }
}

#[cfg(test)]
mod vala_tests {
    use super::*;
    use crate::interpreters::matchers::FlagAnalyzer;

    // `-X` forwards exactly one token to the C compiler, and that token usually
    // starts with '-' (e.g. `-X -lm`). Because Bear treats any bare argument as
    // a source file, the danger is that the value leaks in as a phantom source.
    // `count: 1` must consume it regardless of its leading dash.
    #[test]
    fn dash_prefixed_x_value_is_consumed_not_a_source() {
        let analyzer = FlagAnalyzer::new(&VALA_FLAGS);
        let args = vec!["valac".to_string(), "-X".to_string(), "-lm".to_string(), "foo.vala".to_string()];

        let result = classify(&analyzer, &args, false);

        // valac (compiler), [-X -lm] (one option), foo.vala (the only source)
        assert_eq!(result.len(), 3, "expected exactly 3 parsed arguments, got {}", result.len());
        assert!(matches!(result[0].class, Class::Compiler));
        assert!(
            matches!(&result[1], Parsed { tokens, .. } if tokens == &vec!["-X".to_string(), "-lm".to_string()]),
            "-X must consume -lm as its value, got {:?}",
            result[1].tokens
        );
        assert!(
            matches!(&result[2].class, Class::Source(path) if path == "foo.vala"),
            "foo.vala must be the sole source, got {:?}",
            result[2].tokens
        );
    }
}

#[cfg(test)]
mod slash_prefix_tests {
    use super::*;
    use crate::interpreters::matchers::{FlagAnalyzer, FlagRule};

    #[test]
    fn slash_prefixed_args_treated_as_source_without_slash_support() {
        let flags: &[FlagRule] = &[];
        let analyzer = FlagAnalyzer::new(flags);
        let args = vec!["cl".to_string(), "/c".to_string(), "foo.c".to_string()];
        let result = classify(&analyzer, &args, false);
        // /c should be a source file since slash_prefix is false
        assert!(matches!(result[1].class, Class::Source(_)));
    }

    #[test]
    fn slash_prefixed_args_treated_as_flags_with_slash_support() {
        let flags: &[FlagRule] = &[];
        let analyzer = FlagAnalyzer::new(flags);
        let args = vec!["cl".to_string(), "/c".to_string(), "foo.c".to_string()];
        let result = classify(&analyzer, &args, true);
        assert!(matches!(result[1].class, Class::Flag(PassEffect::Unknown)));
    }

    #[test]
    fn output_extraction_works_with_glued_eq() {
        use crate::interpreters::matchers::FlagPattern;
        use std::sync::LazyLock;

        static OUTPUT_FLAGS: LazyLock<Vec<FlagRule>> =
            LazyLock::new(|| vec![FlagRule::new(FlagPattern::ExactlyWithEq("-o"), RuleKind::Output(None))]);

        let analyzer = FlagAnalyzer::new(&OUTPUT_FLAGS);
        let args = vec!["gcc".to_string(), "-o=foo.o".to_string()];
        let result = classify(&analyzer, &args, false);
        assert!(matches!(result[1].class, Class::Output { ref path, .. } if path == "foo.o"));
    }

    #[test]
    fn input_flag_gives_a_source_with_the_flag_in_its_tokens() {
        use crate::interpreters::matchers::FlagPattern;
        use std::sync::LazyLock;

        static INPUT_FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
            vec![FlagRule::new(FlagPattern::ExactlyWithGluedOrSep("/Tc"), RuleKind::Input(None))]
        });

        let analyzer = FlagAnalyzer::new(&INPUT_FLAGS);
        let glued = classify(&analyzer, &["cl".to_string(), "/Tcfoo.c".to_string()], true);
        assert!(matches!(&glued[1].class, Class::Source(path) if path == "foo.c"));
        assert_eq!(glued[1].tokens, ["/Tcfoo.c"]);

        let args = ["cl", "/Tc", "foo.c"].map(String::from);
        let separate = classify(&analyzer, &args, true);
        assert!(matches!(&separate[1].class, Class::Source(path) if path == "foo.c"));
        assert_eq!(separate[1].tokens, ["/Tc", "foo.c"]);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn dash_tokens_match_slash_rules_only_with_slash_support() {
        use crate::interpreters::matchers::FlagPattern;
        use std::sync::LazyLock;

        static FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
            vec![
                FlagRule::new(
                    FlagPattern::Exactly("/c", 0),
                    RuleKind::Effect(PassEffect::StopsAt(CompilerPass::Assembling)),
                ),
                FlagRule::new(FlagPattern::ExactlyWithColon("/Fo"), RuleKind::Output(None)),
                FlagRule::new(FlagPattern::ExactlyWithGluedOrSep("/I"), RuleKind::Input(None)),
            ]
        });
        let analyzer = FlagAnalyzer::new(&FLAGS);
        let args = ["cl", "-c", "-I", "inc", "-Fo:a.obj"].map(String::from);

        let sut = classify(&analyzer, &args, true);
        let gcc_like = classify(&analyzer, &args, false);

        assert!(matches!(sut[1].class, Class::Flag(PassEffect::StopsAt(CompilerPass::Assembling))));
        assert_eq!(sut[1].tokens, ["-c"]);
        assert!(matches!(&sut[2].class, Class::Source(path) if path == "inc"));
        assert_eq!(sut[2].tokens, ["-I", "inc"]);
        assert!(matches!(&sut[3].class, Class::Output { path, .. } if path == "a.obj"));
        assert_eq!(sut[3].tokens, ["-Fo:a.obj"]);
        assert!(matches!(gcc_like[1].class, Class::Flag(PassEffect::Unknown)));
    }

    #[test]
    fn output_extraction_works_with_glued_colon() {
        use crate::interpreters::matchers::FlagPattern;
        use std::sync::LazyLock;

        static OUTPUT_FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
            vec![FlagRule::new(FlagPattern::ExactlyWithColon("/Fo"), RuleKind::Output(None))]
        });

        let analyzer = FlagAnalyzer::new(&OUTPUT_FLAGS);
        let args = vec!["cl".to_string(), "/Fo:foo.obj".to_string()];
        let result = classify(&analyzer, &args, true);
        assert!(matches!(result[1].class, Class::Output { ref path, .. } if path == "foo.obj"));
    }

    #[test]
    fn output_extraction_works_with_glued_value() {
        use crate::interpreters::matchers::FlagPattern;
        use std::sync::LazyLock;

        static OUTPUT_FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
            vec![FlagRule::new(FlagPattern::ExactlyWithGluedOrSep("-o"), RuleKind::Output(None))]
        });

        let analyzer = FlagAnalyzer::new(&OUTPUT_FLAGS);
        let args = vec!["gcc".to_string(), "-ofoo.o".to_string()];
        let result = classify(&analyzer, &args, false);
        assert!(matches!(result[1].class, Class::Output { ref path, .. } if path == "foo.o"));
    }

    #[test]
    fn output_extraction_works_with_separate_value() {
        use crate::interpreters::matchers::FlagPattern;
        use std::sync::LazyLock;

        static OUTPUT_FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
            vec![FlagRule::new(FlagPattern::ExactlyWithGluedOrSep("-o"), RuleKind::Output(None))]
        });

        let analyzer = FlagAnalyzer::new(&OUTPUT_FLAGS);
        let args = vec!["gcc".to_string(), "-o".to_string(), "foo.o".to_string()];
        let result = classify(&analyzer, &args, false);
        assert!(matches!(result[1].class, Class::Output { ref path, .. } if path == "foo.o"));
    }
}

#[cfg(test)]
mod environment_mapping_tests {
    use super::*;

    fn interpret_environment(
        environment: &std::collections::HashMap<String, String>,
        rules: &[EnvRule],
        syntax: Syntax,
        analyzer: &FlagAnalyzer,
        slash_prefix: bool,
    ) -> (Vec<Argument>, Vec<Argument>) {
        let (before, after) = environment_items(environment, rules, syntax, analyzer, slash_prefix);
        let arguments = |items: Vec<(Provenance, Parsed)>| {
            items
                .into_iter()
                .map(|(provenance, item)| item.into_arguments(Path::new(""), provenance, None))
                .collect()
        };
        (arguments(before), arguments(after))
    }
    use std::collections::HashMap;

    fn collect_args(words: &[Argument]) -> Vec<String> {
        words.iter().flat_map(|item| item.tokens.clone()).collect()
    }

    #[test]
    fn path_separator_mapping() {
        let rules = &[EnvRule::new("CPATH", EnvMapping::Flag { flag: "-I", separator: EnvSeparator::Path })];
        let mut env = HashMap::new();
        // std::env::split_paths uses `:` on Unix, `;` on Windows
        let (value, expected_a, expected_b) =
            if cfg!(windows) { (r"C:\a;C:\b", r"C:\a", r"C:\b") } else { ("/a:/b", "/a", "/b") };
        env.insert("CPATH".to_string(), value.to_string());

        let (prepend, append) = interpret_environment(&env, rules, Syntax::GnuClang, &analyzer("gcc"), false);
        assert!(prepend.is_empty());
        let args = collect_args(&append);
        assert_eq!(args, vec!["-I", expected_a, "-I", expected_b]);
    }

    #[test]
    fn path_separator_filters_empty_elements() {
        let rules = &[EnvRule::new("CPATH", EnvMapping::Flag { flag: "-I", separator: EnvSeparator::Path })];
        let mut env = HashMap::new();
        // Leading/trailing/double separators produce empty elements that must be filtered
        let (value, expected_a, expected_b) =
            if cfg!(windows) { (r";C:\a;;C:\b;", r"C:\a", r"C:\b") } else { (":/a::/b:", "/a", "/b") };
        env.insert("CPATH".to_string(), value.to_string());

        let (_prepend, append) =
            interpret_environment(&env, rules, Syntax::GnuClang, &analyzer("gcc"), false);
        let args = collect_args(&append);
        assert_eq!(args, vec!["-I", expected_a, "-I", expected_b]);
    }

    #[test]
    fn fixed_separator_mapping() {
        let rules =
            &[EnvRule::new("INCLUDE", EnvMapping::Flag { flag: "/I", separator: EnvSeparator::Fixed(";") })];
        let mut env = HashMap::new();
        env.insert("INCLUDE".to_string(), r"C:\a;C:\b".to_string());

        let (_prepend, append) = interpret_environment(&env, rules, Syntax::Msvc, &analyzer("msvc"), true);
        let args = collect_args(&append);
        assert_eq!(args, vec!["/I", r"C:\a", "/I", r"C:\b"]);
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn expand_prepend() {
        let rules = &[EnvRule::new("CL", EnvMapping::Expand { position: EnvPosition::Prepend })];
        let mut env = HashMap::new();
        env.insert("CL".to_string(), "/O2 /W4".to_string());

        let (prepend, append) = interpret_environment(&env, rules, Syntax::Msvc, &analyzer("msvc"), true);
        assert!(append.is_empty());
        let args = collect_args(&prepend);
        assert_eq!(args, vec!["/O2", "/W4"]);
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn expand_append() {
        let rules = &[EnvRule::new("_CL_", EnvMapping::Expand { position: EnvPosition::Append })];
        let mut env = HashMap::new();
        env.insert("_CL_".to_string(), "/link foo.lib".to_string());

        let (prepend, append) = interpret_environment(&env, rules, Syntax::Msvc, &analyzer("msvc"), true);
        assert!(prepend.is_empty());
        let args = collect_args(&append);
        assert_eq!(args, vec!["/link", "foo.lib"]);
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn expand_gnu_splits_like_a_response_file() {
        let rules =
            &[EnvRule::new("ARMCOMPILER6_CLANGOPT", EnvMapping::Expand { position: EnvPosition::Prepend })];
        let cases: &[(&str, &[&str])] = &[
            ("-O2   -Wall\t-g", &["-O2", "-Wall", "-g"]),
            ("-DNAME='a b' -Wall", &["-DNAME=a b", "-Wall"]),
            (r#"-DNAME="a b" -Wall"#, &["-DNAME=a b", "-Wall"]),
            ("-DNAME='a b -Wall", &["-DNAME=a b -Wall"]),
            (r#"-O2 "-DNAME=a b"#, &["-O2", "-DNAME=a b"]),
        ];

        for (value, expected) in cases {
            let mut env = HashMap::new();
            env.insert("ARMCOMPILER6_CLANGOPT".to_string(), value.to_string());

            let sut = interpret_environment(&env, rules, Syntax::GnuClang, &analyzer("gcc"), false);

            assert_eq!(collect_args(&sut.0), *expected, "input: {value}");
        }
    }

    fn family(id: &str) -> &'static FamilyDef {
        FAMILIES.iter().find(|def| def.id == id).unwrap()
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn every_flag_mapping_flag_is_in_its_family_table() {
        for def in FAMILIES {
            let analyzer = FlagAnalyzer::new(def.flags);
            for rule in def.env_rules {
                let EnvMapping::Flag { flag, .. } = rule.mapping else { continue };
                let words = vec![flag.to_string(), "x".to_string()];

                let sut = classify_tokens(&analyzer, &words, def.slash_prefix);

                assert!(
                    sut.len() == 1 && matches!(sut[0].class, Class::Flag(_)) && sut[0].tokens == words,
                    "{}: flag {flag:?} of {} is not in the flag table",
                    def.id,
                    rule.variable
                );
            }
        }
    }

    fn analyzer(id: &str) -> FlagAnalyzer {
        FlagAnalyzer::new(family(id).flags)
    }

    #[test]
    fn response_file_syntax_follows_compiler_family() {
        for id in ["msvc", "clang_cl"] {
            assert!(matches!(family(id).response_file_syntax, Syntax::Msvc), "{id} should use MSVC syntax");
        }
        for id in ["gcc", "clang", "cuda", "vala"] {
            assert!(
                matches!(family(id).response_file_syntax, Syntax::GnuClang),
                "{id} should use GNU/Clang syntax"
            );
        }
    }

    fn msvc() -> FlagBasedInterpreter {
        FlagBasedInterpreter::new(family("msvc"), true)
    }

    fn armclang() -> FlagBasedInterpreter {
        FlagBasedInterpreter::new(family("armclang"), true)
    }

    // Requirements: output-env-derived-flags, output-json-compilation-database
    #[test]
    fn prepended_environment_words_follow_the_compiler() {
        let cases: Vec<(FlagBasedInterpreter, Execution, Vec<&str>)> = vec![
            (
                msvc(),
                Execution::from_strings(
                    "cl",
                    vec!["cl", "/c", "foo.c"],
                    "/home/user",
                    HashMap::from([("CL", "/O2 /W4"), ("_CL_", "/DX")]),
                ),
                vec!["cl", "/O2", "/W4", "/c", "foo.c", "/DX"],
            ),
            (
                armclang(),
                Execution::from_strings(
                    "armclang",
                    vec!["armclang", "-c", "foo.c"],
                    "/home/user",
                    HashMap::from([("ARMCOMPILER6_CLANGOPT", "-O2")]),
                ),
                vec!["armclang", "-O2", "-c", "foo.c"],
            ),
        ];

        for (interpreter, execution, expected) in cases {
            let input = execution.to_string();

            let call = Call { execution, launcher_len: 0, inline_response_files: false };
            let sut: Vec<String> = match interpreter.recognize(call) {
                RecognizeResult::Recognized(Recognized { interpretation, .. }) => {
                    interpretation.arguments().flat_map(|item| item.tokens.clone()).collect()
                }
                _ => panic!("expected a recognized command for {input}"),
            };

            assert_eq!(sut, expected, "argument order for {input}");
        }
    }

    // Requirements: output-env-derived-flags
    #[test]
    fn environment_words_split_with_the_family_syntax() {
        let cl = |value: &str| {
            Execution::from_strings(
                "cl",
                vec!["cl", "/c", "foo.c"],
                "/home/user",
                HashMap::from([("CL", value)]),
            )
        };
        let armclang_opt = |value: &str| {
            Execution::from_strings(
                "armclang",
                vec!["armclang", "-c", "foo.c"],
                "/home/user",
                HashMap::from([("ARMCOMPILER6_CLANGOPT", value)]),
            )
        };
        let cases: Vec<(FlagBasedInterpreter, Execution, Vec<&str>)> = vec![
            (msvc(), cl(r"/IC:\foo /W4"), vec!["cl", r"/IC:\foo", "/W4", "/c", "foo.c"]),
            (
                msvc(),
                cl(r#"/I"C:\Program Files\x" /W4"#),
                vec!["cl", r"/IC:\Program Files\x", "/W4", "/c", "foo.c"],
            ),
            (msvc(), cl(r#"/DNAME=\"v\""#), vec!["cl", r#"/DNAME="v""#, "/c", "foo.c"]),
            (
                armclang(),
                armclang_opt(r#"-I/a\ b -DX=\"v\""#),
                vec!["armclang", "-I/a b", r#"-DX="v""#, "-c", "foo.c"],
            ),
        ];

        for (interpreter, execution, expected) in cases {
            let input = execution.to_string();

            let call = Call { execution, launcher_len: 0, inline_response_files: false };
            let sut: Vec<String> = match interpreter.recognize(call) {
                RecognizeResult::Recognized(Recognized { interpretation, .. }) => {
                    interpretation.arguments().flat_map(|item| item.tokens.clone()).collect()
                }
                _ => panic!("expected a recognized command for {input}"),
            };

            assert_eq!(sut, expected, "environment words for {input}");
        }
    }

    #[test]
    fn missing_variable_produces_no_args() {
        let rules = &[EnvRule::new("CPATH", EnvMapping::Flag { flag: "-I", separator: EnvSeparator::Path })];
        let env = HashMap::new();

        let (prepend, append) = interpret_environment(&env, rules, Syntax::GnuClang, &analyzer("gcc"), false);
        assert!(prepend.is_empty());
        assert!(append.is_empty());
    }

    #[test]
    fn nvidia_hpc_has_no_gcc_env_rules() {
        assert!(
            NVIDIA_HPC_ENV_RULES.is_empty(),
            "NVIDIA HPC should not inherit GCC environment variables, got {} rules",
            NVIDIA_HPC_ENV_RULES.len()
        );
    }

    #[test]
    fn clang_inherits_gcc_env_rules() {
        let gcc_vars: std::collections::HashSet<&str> = GCC_ENV_RULES.iter().map(|r| r.variable).collect();
        let clang_vars: std::collections::HashSet<&str> =
            CLANG_ENV_RULES.iter().map(|r| r.variable).collect();

        let missing: Vec<&str> = gcc_vars.difference(&clang_vars).cloned().collect();
        assert!(missing.is_empty(), "Clang should inherit all GCC env vars, missing: {:?}", missing);
    }

    #[test]
    fn armclang_inherits_gcc_env_rules_transitively() {
        let gcc_vars: std::collections::HashSet<&str> = GCC_ENV_RULES.iter().map(|r| r.variable).collect();
        let arm_vars: std::collections::HashSet<&str> =
            ARMCLANG_ENV_RULES.iter().map(|r| r.variable).collect();

        let missing: Vec<&str> = gcc_vars.difference(&arm_vars).cloned().collect();
        assert!(
            missing.is_empty(),
            "ARMClang should transitively inherit all GCC env vars, missing: {:?}",
            missing
        );
        // Also has its own variable
        assert!(arm_vars.contains("ARMCOMPILER6_CLANGOPT"));
    }

    #[test]
    fn msvc_env_rules_present() {
        let vars: Vec<&str> = MSVC_ENV_RULES.iter().map(|r| r.variable).collect();
        assert!(vars.contains(&"CL"));
        assert!(vars.contains(&"_CL_"));
        assert!(vars.contains(&"INCLUDE"));
        assert!(vars.contains(&"LIB"));
    }

    #[test]
    fn clang_cl_inherits_msvc_env_rules() {
        let msvc_vars: std::collections::HashSet<&str> = MSVC_ENV_RULES.iter().map(|r| r.variable).collect();
        let clang_cl_vars: std::collections::HashSet<&str> =
            CLANG_CL_ENV_RULES.iter().map(|r| r.variable).collect();

        let missing: Vec<&str> = msvc_vars.difference(&clang_cl_vars).cloned().collect();
        assert!(missing.is_empty(), "Clang-CL should inherit all MSVC env vars, missing: {:?}", missing);
    }

    #[test]
    fn expand_with_quoted_values() {
        let rules = &[EnvRule::new("CL", EnvMapping::Expand { position: EnvPosition::Prepend })];
        let mut env = HashMap::new();
        env.insert("CL".to_string(), r#"/DPATH="C:\Program Files" /W4"#.to_string());

        let (prepend, _append) = interpret_environment(&env, rules, Syntax::Msvc, &analyzer("msvc"), true);
        let args = collect_args(&prepend);
        assert_eq!(args, vec![r"/DPATH=C:\Program Files", "/W4"]);
    }
}

#[cfg(test)]
mod language_flag_tests {
    use super::*;
    use std::collections::HashMap;

    fn interpreter(id: &str) -> FlagBasedInterpreter {
        FlagBasedInterpreter::new(FAMILIES.iter().find(|def| def.id == id).unwrap(), true)
    }

    type Input = (String, FileType);

    /// The inputs of the call, as `(path, type)`.
    fn inputs(
        id: &str,
        argv: &[&str],
        environment: &[(&str, &str)],
        working_dir: &str,
        inline_response_files: bool,
    ) -> Vec<Input> {
        let environment: HashMap<&str, &str> = environment.iter().copied().collect();
        let execution = Execution::from_strings(argv[0], argv.to_vec(), working_dir, environment);
        let call = Call { execution, launcher_len: 0, inline_response_files };
        match interpreter(id).recognize(call) {
            RecognizeResult::Recognized(Recognized { interpretation, .. }) => interpretation
                .arguments()
                .filter_map(|item| match &item.role {
                    Role::Input { path, file_type } => Some((path.to_string_lossy().to_string(), *file_type)),
                    _ => None,
                })
                .collect(),
            _ => panic!("expected a recognized command for {argv:?}"),
        }
    }

    fn input(path: &str, file_type: FileType) -> Input {
        (path.to_string(), file_type)
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_dash_x_language_covers_the_inputs_after_it() {
        let cases: Vec<(&[&str], Vec<Input>)> = vec![
            (&["gcc", "-x", "c", "a.inc"], vec![input("a.inc", FileType::Source)]),
            (
                &["gcc", "a.inc", "-x", "c", "b.inc"],
                vec![input("a.inc", FileType::Object), input("b.inc", FileType::Source)],
            ),
            (
                &["gcc", "-x", "c", "a.inc", "-x", "none", "b.inc"],
                vec![input("a.inc", FileType::Source), input("b.inc", FileType::Object)],
            ),
            (
                &["gcc", "-x", "c", "a.inc", "-x", "c++-header", "b.inc"],
                vec![input("a.inc", FileType::Source), input("b.inc", FileType::SourceHeader)],
            ),
            (&["gcc", "-x", "assembler", "a.inc"], vec![input("a.inc", FileType::Assembly)]),
            (&["gcc", "-x", "none", "a.c"], vec![input("a.c", FileType::Source)]),
            (&["gcc", "-x", "c++", "a.c"], vec![input("a.c", FileType::Source)]),
            (&["gcc", "-x", "assembler", "a.c"], vec![input("a.c", FileType::Assembly)]),
            (&["gcc", "-xc", "a.inc"], vec![input("a.inc", FileType::Source)]),
            (
                &["gcc", "-xc", "a.inc", "-xnone", "b.inc"],
                vec![input("a.inc", FileType::Source), input("b.inc", FileType::Object)],
            ),
            (&["gcc", "-xc++-header", "a.inc"], vec![input("a.inc", FileType::SourceHeader)]),
            (&["gcc", "-xHost", "a.inc"], vec![input("a.inc", FileType::Object)]),
            (&["gcc", "-x", "c", "-xHost", "b.inc"], vec![input("b.inc", FileType::Source)]),
        ];

        for (argv, expected) in cases {
            let sut = inputs("gcc", argv, &[], "/w", false);

            assert_eq!(sut, expected, "case {argv:?}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn the_families_that_extend_gcc_read_dash_x() {
        let families = [
            ("clang", "clang"),
            ("cuda", "nvcc"),
            ("flang", "flang"),
            ("mpi", "mpicc"),
            ("qnx", "qcc"),
            ("armclang", "armclang"),
            ("embarcadero", "bcc64"),
            ("cray_cc", "craycc"),
        ];
        for (id, executable) in families {
            let sut = inputs(id, &[executable, "-x", "c", "a.inc"], &[], "/w", false);

            assert_eq!(sut, vec![input("a.inc", FileType::Source)], "family {id}");

            let glued = inputs(id, &[executable, "-xc", "a.inc"], &[], "/w", false);

            assert_eq!(glued, vec![input("a.inc", FileType::Source)], "family {id}, glued");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_forced_file_is_a_source_whatever_its_extension() {
        let cases: Vec<(&[&str], Vec<Input>)> = vec![
            (&["cl", "/Tcgen.inc"], vec![input("gen.inc", FileType::Source)]),
            (&["cl", "/Tp", "gen.inc"], vec![input("gen.inc", FileType::Source)]),
            (
                &["cl", "/Tcgen.obj", "b.inc"],
                vec![input("gen.obj", FileType::Source), input("b.inc", FileType::Object)],
            ),
        ];

        for (argv, expected) in cases {
            for family in ["msvc", "clang_cl", "intel_cl"] {
                let sut = inputs(family, argv, &[], "/w", false);

                assert_eq!(sut, expected, "case {argv:?} for {family}");
            }
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_call_language_covers_the_inputs_before_and_after_it() {
        let cases: Vec<(&[&str], Vec<Input>)> = vec![
            (&["cl", "/TC", "a.inc"], vec![input("a.inc", FileType::Source)]),
            (
                &["cl", "a.inc", "/TP", "b.inc"],
                vec![input("a.inc", FileType::Source), input("b.inc", FileType::Source)],
            ),
            (&["cl", "/TC", "/TP", "a.inc"], vec![input("a.inc", FileType::Source)]),
        ];

        for (argv, expected) in cases {
            for family in ["msvc", "clang_cl", "intel_cl"] {
                let sut = inputs(family, argv, &[], "/w", false);

                assert_eq!(sut, expected, "case {argv:?} for {family}");
            }
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_call_language_from_the_environment_covers_the_command_line() {
        let sut = inputs("msvc", &["cl", "a.inc"], &[("CL", "/TC")], "/w", false);

        assert_eq!(sut, vec![input("a.inc", FileType::Source)]);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_call_language_from_a_response_file_covers_the_command_line() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lang.rsp"), "/TC").unwrap();
        let dir = dir.path().to_str().unwrap();

        let sut = inputs("msvc", &["cl", "a.inc", "@lang.rsp"], &[], dir, true);

        assert_eq!(sut, vec![input("a.inc", FileType::Source)]);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_dash_x_in_a_response_file_covers_only_that_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lang.rsp"), "-x c a.inc").unwrap();
        let dir = dir.path().to_str().unwrap();

        let sut = inputs("gcc", &["gcc", "@lang.rsp", "b.inc"], &[], dir, true);

        assert_eq!(sut, vec![input("a.inc", FileType::Source), input("b.inc", FileType::Object)]);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_dash_x_on_the_command_line_does_not_reach_a_response_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("files.rsp"), "a.inc").unwrap();
        let dir = dir.path().to_str().unwrap();

        let sut = inputs("gcc", &["gcc", "-x", "c", "@files.rsp", "b.inc"], &[], dir, true);

        assert_eq!(sut, vec![input("a.inc", FileType::Object), input("b.inc", FileType::Source)]);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn the_call_language_beats_the_latest_dash_x() {
        let parsed = |class| Parsed { tokens: Vec::new(), class };
        let items = [
            parsed(Class::SetsLanguage(Some(FileType::Assembly))),
            parsed(Class::Source("a.inc".to_string())),
            parsed(Class::SetsCallLanguage(FileType::Source)),
        ];
        let mut languages = Languages::new(items.iter());

        let sut: Vec<Option<FileType>> =
            items.iter().map(|item| languages.next_for(item, &Provenance::CommandLine)).collect();

        assert_eq!(sut, [None, Some(FileType::Source), None]);
    }

    // Requirements: output-compilation-entries
    #[test]
    fn a_forced_file_keeps_its_type_under_a_call_language() {
        let items = [
            Parsed { tokens: Vec::new(), class: Class::SetsCallLanguage(FileType::Assembly) },
            Parsed {
                tokens: Vec::new(),
                class: Class::ForcedSource { path: "a.inc".to_string(), file_type: FileType::Source },
            },
            Parsed { tokens: Vec::new(), class: Class::Source("b.inc".to_string()) },
        ];
        let mut languages = Languages::new(items.iter());

        let sut: Vec<Option<FileType>> = items
            .into_iter()
            .map(|item| {
                let language = languages.next_for(&item, &Provenance::CommandLine);
                match item.into_arguments(Path::new(""), Provenance::CommandLine, language).role {
                    Role::Input { file_type, .. } => Some(file_type),
                    _ => None,
                }
            })
            .collect();

        assert_eq!(sut, [None, Some(FileType::Source), Some(FileType::Assembly)]);
    }
}
