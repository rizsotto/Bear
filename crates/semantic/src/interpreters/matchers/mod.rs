// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiler flag pattern matching and semantic analysis system.
//!
//! This module provides a comprehensive framework for recognizing and categorizing
//! compiler command-line flags. It separates the concerns of flag pattern matching
//! (HOW to consume arguments) from semantic meaning (WHAT the flag represents).
//!
//! The system supports various flag patterns including exact matches, prefix matches,
//! and flags that require additional arguments in different forms (separate, glued, etc.).

pub(crate) mod source;

use crate::{CompilerPass, PassEffect};

pub use source::{is_c_family_source, is_header_file, looks_like_a_source_file};

/// Flag pattern definitions that describe HOW to consume arguments from the command line.
/// These patterns define the syntactic structure of compiler flags and their arguments.
#[derive(Debug, Clone, Copy)]
pub(super) enum FlagPattern {
    /// Match the flag exactly with specified number of required separate arguments: "-c", "-o file"
    /// The u32 represents how many additional arguments are required (0 for no additional args)
    Exactly(&'static str, u32),

    /// Match the flag exactly with 1 required argument glued with '=': "-std=c99"
    ExactlyWithEq(&'static str),

    /// Match exactly with 1 required argument, glued with '=' OR separate: "-std=c99", "-std c99"
    ExactlyWithEqOrSep(&'static str),

    /// Match the flag exactly with 1 required argument glued with ':': "/std:c++20"
    ExactlyWithColon(&'static str),

    /// Match exactly with 1 required argument, glued with ':' OR separate: "/std:c++20", "/std c++20"
    ExactlyWithColonOrSep(&'static str),

    /// Match exactly with 1 required argument in any form: "-Dname=value", "-D name=value", "-Dname", "-D name"
    ExactlyWithGluedOrSep(&'static str),

    /// Match as prefix with specified number of additional arguments: anything starting with flag
    /// The u32 represents how many additional arguments to consume beyond the flag itself
    Prefix(&'static str, u32),

    /// Match the flag exactly and consume it with every remaining argument: "/link"
    Rest(&'static str),
}

impl FlagPattern {
    /// Get the flag string from the pattern
    pub fn flag(&self) -> &'static str {
        match self {
            FlagPattern::Exactly(flag, _) => flag,
            FlagPattern::ExactlyWithEq(flag) => flag,
            FlagPattern::ExactlyWithEqOrSep(flag) => flag,
            FlagPattern::ExactlyWithColon(flag) => flag,
            FlagPattern::ExactlyWithColonOrSep(flag) => flag,
            FlagPattern::ExactlyWithGluedOrSep(flag) => flag,
            FlagPattern::Prefix(flag, _) => flag,
            FlagPattern::Rest(flag) => flag,
        }
    }
}

/// What a flag table rule says about the flag it matches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RuleKind {
    /// An output flag. `None` means the file belongs to the pass the call
    /// stops at.
    Output(Option<CompilerPass>),
    /// The value is an input file. With a language it is a source of that
    /// language whatever its extension (`/Tc`); without one the extension
    /// types it.
    Input(Option<&'static str>),
    /// The value names the language of the inputs after the flag, until the
    /// next such flag (`-x`).
    SetsLanguage,
    /// The flag sets the language of every input of the call (`/TC`).
    SetsCallLanguage(&'static str),
    Effect(PassEffect),
}

/// A flag definition combining the flag pattern and what the flag means.
/// This combines syntactic pattern matching with semantic meaning for compiler flags.
#[derive(Debug, Clone)]
pub(super) struct FlagRule {
    /// The flag pattern including name and matching instruction
    pub pattern: FlagPattern,

    /// What this flag represents semantically
    pub kind: RuleKind,
}

/// Result of matching a flag against command line arguments.
/// Contains only metadata (which rule matched and how many args it consumed),
/// avoiding string clones in the matching phase.
#[derive(Debug)]
pub(super) struct FlagMatch {
    /// The flag definition that matched
    pub rule: FlagRule,

    /// Number of arguments consumed from the command line (including the flag itself)
    pub consumed_count: usize,
}

/// Check if `arg` starts with `prefix` followed by '='.
/// Zero-allocation alternative to `arg.starts_with(&format!("{}=", prefix))`.
fn starts_with_eq(arg: &str, prefix: &str) -> bool {
    arg.len() > prefix.len() && arg.as_bytes()[prefix.len()] == b'=' && arg.starts_with(prefix)
}

/// Check if `arg` starts with `prefix` followed by ':'.
/// Zero-allocation alternative to `arg.starts_with(&format!("{}:", prefix))`.
fn starts_with_colon(arg: &str, prefix: &str) -> bool {
    arg.len() > prefix.len() && arg.as_bytes()[prefix.len()] == b':' && arg.starts_with(prefix)
}

/// A flag matcher that contains flag definitions for a specific compiler
pub(super) struct FlagAnalyzer {
    /// All flag definitions, sorted by priority (longer flags first for better matching)
    rules: &'static [FlagRule],
}

impl FlagAnalyzer {
    /// Create a new flag matcher from pre-sorted flag definitions
    ///
    /// The rules slice must already be sorted by flag length in descending order
    /// for proper matching behavior (longer flags matched first).
    pub fn new(rules: &'static [FlagRule]) -> Self {
        Self { rules }
    }

    /// Try to match a flag against the remaining command line arguments
    pub fn match_flag(&self, args: &[String]) -> Option<FlagMatch> {
        if args.is_empty() {
            return None;
        }
        self.match_first_as(&args[0], args)
    }

    /// Like `match_flag`, for tables that spell options with `/`. Cl and
    /// clang-cl take `-` for `/` ("-c" is "/c"), so a single-dash token that
    /// matches no rule as written is matched again with its dash replaced by
    /// a slash. A `--` token is not retried. The consumed tokens stay as
    /// written.
    pub fn match_flag_dash_or_slash(&self, args: &[String]) -> Option<FlagMatch> {
        let first = args.first()?;
        if let Some(found) = self.match_first_as(first, args) {
            return Some(found);
        }
        let rest = first.strip_prefix('-')?;
        if rest.starts_with('-') {
            return None;
        }
        self.match_first_as(&format!("/{rest}"), args)
    }

    /// Match the rules against `args`, reading its first token as `first`.
    fn match_first_as(&self, first: &str, args: &[String]) -> Option<FlagMatch> {
        for definition in self.rules {
            if let Some(result) = self.try_match_definition(definition, first, args) {
                return Some(result);
            }
        }

        None
    }

    /// Try to match a specific flag definition against the arguments
    fn try_match_definition(
        &self,
        definition: &FlagRule,
        current_arg: &str,
        args: &[String],
    ) -> Option<FlagMatch> {
        let flag = definition.pattern.flag();

        match &definition.pattern {
            FlagPattern::Exactly(_, required_count) => {
                let required_args = *required_count as usize;
                if current_arg == flag {
                    if required_args == 0 {
                        Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                    } else if args.len() > required_args {
                        Some(FlagMatch { rule: definition.clone(), consumed_count: 1 + required_args })
                    } else {
                        None
                    }
                } else {
                    None
                }
            }

            FlagPattern::ExactlyWithEq(_) => {
                if starts_with_eq(current_arg, flag) {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                } else {
                    None
                }
            }

            FlagPattern::ExactlyWithEqOrSep(_) => {
                if current_arg == flag && args.len() > 1 {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 2 })
                } else if starts_with_eq(current_arg, flag) {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                } else {
                    None
                }
            }

            FlagPattern::ExactlyWithColon(_) => {
                if starts_with_colon(current_arg, flag) {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                } else {
                    None
                }
            }

            FlagPattern::ExactlyWithColonOrSep(_) => {
                if current_arg == flag && args.len() > 1 {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 2 })
                } else if starts_with_colon(current_arg, flag) {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                } else {
                    None
                }
            }

            FlagPattern::ExactlyWithGluedOrSep(_) => {
                if current_arg == flag && args.len() > 1 {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 2 })
                } else if current_arg.starts_with(flag) && current_arg.len() > flag.len() {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                } else {
                    None
                }
            }

            FlagPattern::Rest(_) => {
                if current_arg == flag {
                    Some(FlagMatch { rule: definition.clone(), consumed_count: args.len() })
                } else {
                    None
                }
            }

            FlagPattern::Prefix(_, required_count) => {
                if current_arg.starts_with(flag) {
                    let required_args = *required_count as usize;

                    if required_args == 0 {
                        Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                    } else if args.len() > required_args {
                        let all_args_valid =
                            args.iter().take(required_args + 1).skip(1).all(|arg| !arg.starts_with('-'));

                        if all_args_valid {
                            Some(FlagMatch { rule: definition.clone(), consumed_count: 1 + required_args })
                        } else {
                            Some(FlagMatch { rule: definition.clone(), consumed_count: 1 })
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
        }
    }
}

impl FlagRule {
    /// Create a new flag definition
    pub const fn new(pattern: FlagPattern, kind: RuleKind) -> Self {
        Self { pattern, kind }
    }
}

/// Separator type for splitting environment variable values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EnvSeparator {
    /// Platform path separator (`:` on Unix, `;` on Windows) via `std::env::split_paths`.
    Path,
    /// Fixed separator string.
    Fixed(&'static str),
}

/// Position for expanded environment variable arguments relative to command-line args.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EnvPosition {
    Prepend,
    Append,
}

/// How an environment variable value maps to compiler arguments.
#[derive(Debug, Clone, Copy)]
pub(super) enum EnvMapping {
    /// Split value by separator, emit `flag <entry>` per element.
    Flag { flag: &'static str, separator: EnvSeparator },
    /// Shell-split value and insert as raw arguments at the given position.
    Expand { position: EnvPosition },
}

/// A rule mapping an environment variable to compiler arguments.
#[derive(Debug)]
pub(super) struct EnvRule {
    pub variable: &'static str,
    pub mapping: EnvMapping,
}

impl EnvRule {
    pub const fn new(variable: &'static str, mapping: EnvMapping) -> Self {
        Self { variable, mapping }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompilerPass, PassEffect};
    use std::sync::LazyLock;

    // Create test-specific flags (not compiler-specific)
    static TEST_FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
        let mut flags = vec![
            FlagRule::new(
                FlagPattern::Exactly("-c", 0),
                RuleKind::Effect(PassEffect::StopsAt(CompilerPass::Assembling)),
            ),
            FlagRule::new(
                FlagPattern::ExactlyWithEqOrSep("-std"),
                RuleKind::Effect(PassEffect::Configures(CompilerPass::Compiling)),
            ),
            FlagRule::new(
                FlagPattern::ExactlyWithGluedOrSep("-I"),
                RuleKind::Effect(PassEffect::Configures(CompilerPass::Preprocessing)),
            ),
            FlagRule::new(FlagPattern::Prefix("-W", 0), RuleKind::Effect(PassEffect::None)),
            FlagRule::new(FlagPattern::Exactly("-o", 1), RuleKind::Output(None)),
            FlagRule::new(
                FlagPattern::Rest("/link"),
                RuleKind::Effect(PassEffect::Configures(CompilerPass::Linking)),
            ),
        ];

        // Sort by flag length descending to ensure longer matches are tried first
        flags.sort_by_key(|b| std::cmp::Reverse(b.pattern.flag().len()));

        flags
    });

    fn test_flags() -> &'static [FlagRule] {
        &TEST_FLAGS
    }

    #[test]
    fn test_exactly_matching() {
        let matcher = FlagAnalyzer::new(test_flags());

        let args = vec!["-c".to_string()];
        let result = matcher.match_flag(&args).unwrap();

        assert_eq!(result.consumed_count, 1);
    }

    #[test]
    fn test_rest_matching() {
        let matcher = FlagAnalyzer::new(test_flags());
        let cases: [(&[&str], Option<usize>); 3] =
            [(&["/link"], Some(1)), (&["/link", "-c", "@x"], Some(3)), (&["/linkx", "-c"], None)];

        for (args, expected) in cases {
            let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();

            let sut = matcher.match_flag(&args).map(|m| m.consumed_count);

            assert_eq!(sut, expected, "case {args:?}");
        }
    }

    #[test]
    fn test_equal_matching() {
        let matcher = FlagAnalyzer::new(test_flags());

        // Test glued with =
        let args = vec!["-std=c99".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 1);

        // Test separate form
        let args = vec!["-std".to_string(), "c99".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 2);
    }

    #[test]
    fn test_glued_or_separate_matching() {
        let matcher = FlagAnalyzer::new(test_flags());

        // Test glued form
        let args = vec!["-I/usr/include".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 1);

        // Test separate form
        let args = vec!["-I".to_string(), "/usr/include".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 2);

        // Test flag only (should not match since -I requires an argument)
        let args = vec!["-I".to_string()];
        let result = matcher.match_flag(&args);
        assert!(result.is_none());
    }

    #[test]
    fn test_prefix_matching() {
        let matcher = FlagAnalyzer::new(test_flags());

        let args = vec!["-Wall".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 1);
    }

    #[test]
    fn test_colon_matching() {
        use std::sync::LazyLock;

        static COLON_FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
            let mut flags = vec![
                FlagRule::new(
                    FlagPattern::ExactlyWithColon("/std"),
                    RuleKind::Effect(PassEffect::Configures(CompilerPass::Compiling)),
                ),
                FlagRule::new(FlagPattern::ExactlyWithColonOrSep("/Fe"), RuleKind::Output(None)),
            ];
            flags.sort_by_key(|b| std::cmp::Reverse(b.pattern.flag().len()));
            flags
        });

        let matcher = FlagAnalyzer::new(&COLON_FLAGS);

        // Test colon-glued form
        let args = vec!["/std:c++20".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 1);

        // Test that plain /std does NOT match ExactlyWithColon
        let args = vec!["/std".to_string()];
        let result = matcher.match_flag(&args);
        assert!(result.is_none());

        // Test colon-or-sep glued form
        let args = vec!["/Fe:prog.exe".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 1);

        // Test colon-or-sep separate form
        let args = vec!["/Fe".to_string(), "prog.exe".to_string()];
        let result = matcher.match_flag(&args).unwrap();
        assert_eq!(result.consumed_count, 2);
    }

    #[test]
    fn test_no_match() {
        let matcher = FlagAnalyzer::new(test_flags());

        let args = vec!["--unknown".to_string()];
        let result = matcher.match_flag(&args);
        assert!(result.is_none());
    }

    // Requirements: output-compilation-entries
    #[test]
    fn dash_or_slash_retries_a_single_dash_token_as_a_slash() {
        static SLASH_FLAGS: LazyLock<Vec<FlagRule>> = LazyLock::new(|| {
            let mut flags = vec![
                FlagRule::new(
                    FlagPattern::Exactly("/c", 0),
                    RuleKind::Effect(PassEffect::StopsAt(CompilerPass::Assembling)),
                ),
                FlagRule::new(
                    FlagPattern::ExactlyWithGluedOrSep("/I"),
                    RuleKind::Effect(PassEffect::Configures(CompilerPass::Preprocessing)),
                ),
                FlagRule::new(FlagPattern::ExactlyWithColon("/Fo"), RuleKind::Output(None)),
                FlagRule::new(FlagPattern::Exactly("/Zx", 0), RuleKind::Effect(PassEffect::None)),
                FlagRule::new(
                    FlagPattern::Exactly("-Zx", 0),
                    RuleKind::Effect(PassEffect::Configures(CompilerPass::Compiling)),
                ),
                FlagRule::new(FlagPattern::Exactly("--long", 0), RuleKind::Effect(PassEffect::None)),
                FlagRule::new(FlagPattern::Exactly("/-long", 0), RuleKind::Effect(PassEffect::None)),
                FlagRule::new(
                    FlagPattern::Rest("/link"),
                    RuleKind::Effect(PassEffect::Configures(CompilerPass::Linking)),
                ),
            ];
            flags.sort_by_key(|b| std::cmp::Reverse(b.pattern.flag().len()));
            flags
        });
        let matcher = FlagAnalyzer::new(&SLASH_FLAGS);
        let cases = [
            (&["-c"][..], Some(("/c", 1))),
            (&["-Iinc"], Some(("/I", 1))),
            (&["-I", "inc"], Some(("/I", 2))),
            (&["-Fo:a.obj"], Some(("/Fo", 1))),
            (&["-Zx"], Some(("-Zx", 1))),
            (&["/Zx"], Some(("/Zx", 1))),
            (&["-long"], None),
            (&["--long"], Some(("--long", 1))),
            (&["-link", "user32.lib", "/DEBUG"], Some(("/link", 3))),
        ];

        for (args, expected) in cases {
            let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();

            let sut =
                matcher.match_flag_dash_or_slash(&args).map(|m| (m.rule.pattern.flag(), m.consumed_count));

            assert_eq!(sut, expected, "case {args:?}");
        }
        assert!(matcher.match_flag(&["-c".to_string()]).is_none());
    }
}
