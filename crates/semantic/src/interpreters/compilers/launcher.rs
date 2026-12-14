// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiler launcher handling for ccache, distcc, sccache, and icecc.
//!
//! Launchers sit between the build system and the real compiler:
//! `ccache gcc -c main.c`. The job here is small: detect the launcher by
//! basename, locate the real compiler in argv (skipping launcher-specific
//! flags like `distcc -j 4`), and report how many argv tokens belong to the
//! launcher. The caller (`CompilerInterpreter::recognize`) keeps the launcher
//! as a fact about the call and dispatches on the inner compiler.
//!
//! This module is the authority on what counts as a launcher:
//! [`LAUNCHER_NAMES`] is shared with `compiler_recognition`, which consults
//! it to skip the `--version` probe for a launcher's own basename (the
//! recognizer's regex pattern itself comes from `RECOGNITION_PATTERNS`,
//! generated from each launcher file's own `recognize` entry). Both
//! `LAUNCHER_NAMES` and `LAUNCHER_OPTIONS` are generated from
//! `crates/semantic/compilers/*.yaml` (the `type: launcher` files) -- see
//! `build-support/compilers-codegen`.

use super::compiler_recognition::CompilerRecognizer;
use super::identity::CompilerType;
use intercept::Execution;

use std::path::Path;

include!(concat!(env!("OUT_DIR"), "/launchers.rs"));

/// Find the launcher in `execution`: how many argv tokens come before the
/// inner compiler, and the inner compiler's recognized [`CompilerType`] so the
/// caller can dispatch without re-running the recognizer.
///
/// Returns `None` when `execution` is not a launcher invocation we recognize,
/// or when the inner argv names no real compiler: missing inner argument,
/// inner not a compiler, or launcher-of-launcher (e.g. `ccache distcc gcc`).
pub(super) fn unwrap(
    execution: &Execution,
    recognizer: &CompilerRecognizer,
) -> Option<(usize, CompilerType)> {
    let launcher_name = detect_launcher_name(&execution.executable)?;
    let launcher_len = launcher_len(launcher_name, &execution.arguments)?;

    // The inner argv must name a real compiler; reject launcher-of-launcher
    // (which would otherwise loop) and unknown executables.
    match recognizer.recognize(Path::new(&execution.arguments[launcher_len])) {
        Some(CompilerType::Launcher) | None => None,
        Some(inner_type) => Some((launcher_len, inner_type)),
    }
}

/// Whether a file name is a launcher's own name (`ccache`, `ccache.exe`).
///
/// The driver uses it to refuse a launcher where a compiler is expected.
pub fn is_launcher_name(name: &str) -> bool {
    let stem = Path::new(name).file_stem().and_then(|stem| stem.to_str()).unwrap_or(name);
    LAUNCHER_NAMES.contains(&stem)
}

/// How many leading argv tokens belong to a launcher: the launcher and its
/// own options. Zero when the first token is not a launcher, or when no
/// token follows the launcher.
///
/// Unlike [`unwrap`], it does not ask what the next token is, so a launcher
/// in front of a compiler Bear does not recognize still has its prefix
/// counted.
pub fn launcher_prefix_len(arguments: &[String]) -> usize {
    arguments
        .first()
        .and_then(|first| detect_launcher_name(Path::new(first)))
        .and_then(|name| launcher_len(name, arguments))
        .unwrap_or(0)
}

/// Identify the launcher by basename. Returns the static name string so
/// callers can branch on it without allocating.
fn detect_launcher_name(executable: &Path) -> Option<&'static str> {
    let name = executable.file_stem()?.to_str()?;
    LAUNCHER_NAMES.iter().copied().find(|&w| w == name)
}

/// Count the argv tokens before the real compiler in a launcher invocation:
/// the launcher itself and its own options. The compiler is the token at that
/// index. Pure argv parsing -- does not consult the recognizer; callers are
/// responsible for validating that the token is actually a compiler.
///
/// Generic across every launcher: skip `launcher_name`'s own options (each
/// consuming `1 + arity` argv slots), then the next slot is the real
/// compiler. Most launchers (ccache, sccache, icecc) have no options of
/// their own, so the loop body never matches and the count stays 1 -- argv[1]
/// is the compiler.
fn launcher_len(launcher_name: &str, args: &[String]) -> Option<usize> {
    let opts = launcher_options(launcher_name);
    let mut i = 1;
    while i < args.len() {
        match opts.iter().find(|(flag, _)| *flag == args[i]) {
            Some((_, arity)) => i += 1 + *arity as usize,
            None => break,
        }
    }
    (i < args.len()).then_some(i)
}

/// The `(option, arity)` pairs `launcher_name` accepts before its inner
/// compiler argv, or an empty slice if it declares none.
fn launcher_options(launcher_name: &str) -> &'static [(&'static str, u32)] {
    LAUNCHER_OPTIONS.iter().find(|(name, _)| *name == launcher_name).map(|(_, opts)| *opts).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn create_execution(args: Vec<&str>) -> Execution {
        Execution::from_strings(args[0], args, "/project", HashMap::new())
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn test_is_launcher_name() {
        let cases =
            [("ccache", true), ("distcc", true), ("ccache.exe", true), ("gcc", false), ("ccache2", false)];

        for (name, expected) in cases {
            assert_eq!(is_launcher_name(name), expected, "case: {name}");
        }
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn test_detect_launcher_name() {
        let detect = |path_str| detect_launcher_name(Path::new(path_str));

        assert_eq!(detect("/usr/bin/ccache"), Some("ccache"));
        assert_eq!(detect("/opt/distcc"), Some("distcc"));
        assert_eq!(detect("sccache"), Some("sccache"));
        assert_eq!(detect("/usr/lib/icecc/bin/icecc"), Some("icecc"));
        assert_eq!(detect("/usr/bin/gcc"), None);
        assert_eq!(detect("make"), None);
        // icerun launches arbitrary commands on the icecream cluster, not
        // compiler invocations -- it is deliberately not a launcher here.
        assert_eq!(detect("icerun"), None);
    }

    #[test]
    fn test_distcc_options_have_expected_arity() {
        let opts = launcher_options("distcc");
        let cases: &[(&str, u32)] = &[
            ("-j", 1),
            ("--jobs", 1),
            ("-v", 0),
            ("--verbose", 0),
            ("-i", 0),
            ("--show-hosts", 0),
            ("--scan-avail", 0),
            ("--show-principal", 0),
        ];
        for (flag, expected_arity) in cases {
            let arity = opts.iter().find(|(f, _)| f == flag).map(|(_, a)| *a);
            assert_eq!(arity, Some(*expected_arity), "flag: {}", flag);
        }

        // Unknown flags (including compiler-own flags like -c/-Wall/--output
        // that distcc never claims) are not in the table.
        for unknown in ["-c", "-Wall", "--output"] {
            assert!(opts.iter().find(|(f, _)| *f == unknown).is_none(), "flag: {}", unknown);
        }
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn test_unwrap_extracts_real_compiler_for_valid_launcher_calls() {
        let recognizer = CompilerRecognizer::new();
        let cases: Vec<(Vec<&str>, &str)> = vec![
            (vec!["ccache", "gcc", "-c", "main.c"], "gcc"),
            (vec!["/usr/bin/ccache", "gcc", "-c", "main.c"], "gcc"),
            (vec!["ccache", "/usr/bin/gcc", "-c", "main.c"], "/usr/bin/gcc"),
            (vec!["ccache", "clang", "-c", "main.c"], "clang"),
            (vec!["ccache", "/usr/bin/clang", "-c", "main.c"], "/usr/bin/clang"),
            (vec!["sccache", "gcc", "-c", "main.c"], "gcc"),
            (vec!["sccache", "clang", "-c", "main.c"], "clang"),
            (vec!["distcc", "-j", "4", "gcc", "-c", "main.c"], "gcc"),
            (vec!["distcc", "clang", "-c", "main.c"], "clang"),
            (vec!["icecc", "gcc", "-c", "main.c"], "gcc"),
            (vec!["/usr/bin/icecc", "clang", "-c", "main.c"], "clang"),
        ];

        for (args, expected_inner) in cases {
            let exec = create_execution(args.clone());
            let (len, _ty) =
                unwrap(&exec, &recognizer).unwrap_or_else(|| panic!("unwrap should succeed for {:?}", args));
            assert_eq!(exec.arguments[len], expected_inner, "case {args:?}");
        }
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn test_unwrap_rejects_non_launcher_or_invalid_calls() {
        let recognizer = CompilerRecognizer::new();
        let cases: Vec<Vec<&str>> = vec![
            vec!["gcc", "-c", "main.c"],                     // not a launcher at all
            vec!["make", "all"],                             // not a launcher
            vec!["ccache"],                                  // launcher without inner argv
            vec!["ccache", "make", "all"],                   // inner is not a compiler
            vec!["ccache", "distcc", "gcc", "-c", "main.c"], // launcher-of-launcher
            vec!["icecc"],                                   // launcher without inner argv
            vec!["icecc", "make", "all"],                    // inner is not a compiler
            vec!["icecc", "ccache", "gcc", "-c", "main.c"],  // launcher-of-launcher
        ];

        for args in cases {
            let exec = create_execution(args.clone());
            assert!(unwrap(&exec, &recognizer).is_none(), "unwrap should reject {:?}", args);
        }
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn test_unwrap_returns_the_inner_compiler_type() {
        let recognizer = CompilerRecognizer::new();
        let exec = Execution::from_strings(
            "/usr/bin/ccache",
            vec!["ccache", "gcc", "-c", "main.c"],
            "/custom/dir",
            HashMap::new(),
        );

        let (len, ty) = unwrap(&exec, &recognizer).expect("unwrap should succeed");

        assert_eq!(len, 1);
        assert_eq!(ty, CompilerType::compiler("gcc"));
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn test_unwrap_counts_the_launcher_options() {
        let recognizer = CompilerRecognizer::new();
        let exec = Execution::from_strings(
            "/usr/bin/distcc",
            vec!["distcc", "-j", "4", "gcc", "-c", "main.c", "-o", "main.o"],
            "/project",
            HashMap::new(),
        );

        let (len, _ty) = unwrap(&exec, &recognizer).expect("unwrap should succeed");

        assert_eq!(len, 3);
        assert_eq!(exec.arguments[len..], ["gcc", "-c", "main.c", "-o", "main.o"]);
    }

    // Requirements: recognition-compiler-launchers
    #[test]
    fn test_launcher_prefix_len() {
        let cases: Vec<(Vec<&str>, usize)> = vec![
            (vec!["ccache", "gcc", "-c", "a.c"], 1),
            (vec!["/usr/bin/ccache", "iccarm", "a.c"], 1),
            (vec!["distcc", "-j", "4", "iccarm", "a.c"], 3),
            (vec!["sccache", "cl.exe", "/c", "a.c"], 1),
            (vec!["ccache", "ccache", "gcc"], 1),
            (vec!["iccarm", "a.c"], 0),
            (vec!["gcc", "-c", "a.c"], 0),
            (vec!["ccache"], 0),
            (vec!["distcc", "-j", "4"], 0),
            (vec![], 0),
        ];

        for (args, expected) in cases {
            let arguments: Vec<String> = args.iter().map(|word| word.to_string()).collect();
            assert_eq!(launcher_prefix_len(&arguments), expected, "case: {args:?}");
        }
    }
}
