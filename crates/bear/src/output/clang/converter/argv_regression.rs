// SPDX-License-Identifier: GPL-3.0-or-later

//! Argv-driven regression tests for the converter: real argv goes through the
//! interpreters, and the entries the converter writes are checked against
//! literal expected entries.
//!
//! Requirements: output-compilation-entries, recognition-compiler-launchers, output-response-file-inlining, output-env-derived-flags

use super::super::Entry;
use super::super::path_format::FormatError;
use super::CommandConverter;
use crate::config::EntryFormat;
use intercept::Execution;
use semantic::interpreters::create;
use semantic::{CompilerHints, Interpreter, RecognizeResult, Recognized};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn resolver_identity(_base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
    Ok(path.to_path_buf())
}

/// A scratch directory with the response files the cases refer to, used as
/// the working directory of every case.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("flags.rsp"), "-DFROM_FILE -c b.c").unwrap();
        std::fs::write(dir.path().join("args.rsp"), "/DFROM_FILE").unwrap();
        Self { dir }
    }

    fn directory(&self) -> &str {
        self.dir.path().to_str().unwrap()
    }

    fn recognize(
        &self,
        executable: &str,
        argv: &[&str],
        environment: &[(&str, &str)],
        inline_response_files: bool,
    ) -> Recognized {
        let environment: HashMap<&str, &str> = environment.iter().copied().collect();
        let execution = Execution::from_strings(executable, argv.to_vec(), self.directory(), environment);
        let sut = create(CompilerHints::new(), vec![], inline_response_files, true);
        match sut.recognize(execution) {
            RecognizeResult::Recognized(recognized) => recognized,
            other => panic!("expected Recognized for {argv:?}, got {other:?}"),
        }
    }

    /// The entries the converter writes, with the default format.
    fn convert(&self, recognized: &Recognized) -> Vec<Entry> {
        CommandConverter::from_resolvers(EntryFormat::default(), resolver_identity, resolver_identity)
            .convert(recognized)
    }

    /// The entries as `(file, arguments, output)`.
    fn entries(
        &self,
        executable: &str,
        argv: &[&str],
        environment: &[(&str, &str)],
        inline_response_files: bool,
    ) -> Vec<Expected> {
        let recognized = self.recognize(executable, argv, environment, inline_response_files);
        let directory = self.directory();
        self.convert(&recognized)
            .into_iter()
            .map(|entry| {
                assert_eq!(entry.directory, Path::new(directory));
                (
                    entry.file.to_string_lossy().to_string(),
                    entry.arguments,
                    entry.output.map(|output| output.to_string_lossy().to_string()),
                )
            })
            .collect()
    }
}

type Expected = (String, Vec<String>, Option<String>);

fn entry(file: &str, arguments: &[&str], output: Option<&str>) -> Expected {
    (file.to_string(), arguments.iter().map(|arg| arg.to_string()).collect(), output.map(String::from))
}

struct Case {
    name: &'static str,
    executable: &'static str,
    argv: Vec<&'static str>,
    environment: Vec<(&'static str, &'static str)>,
    expected: Vec<Expected>,
}

fn case(
    name: &'static str,
    executable: &'static str,
    argv: &[&'static str],
    expected: Vec<Expected>,
) -> Case {
    Case { name, executable, argv: argv.to_vec(), environment: Vec::new(), expected }
}

fn with_environment(mut case: Case, environment: &[(&'static str, &'static str)]) -> Case {
    case.environment = environment.to_vec();
    case
}

/// Cases whose entries do not depend on whether response files are read.
fn cases() -> Vec<Case> {
    let gcc = "/usr/bin/gcc";
    vec![
        case(
            "gcc multi-source",
            gcc,
            &["gcc", "-c", "a.c", "b.c"],
            vec![entry("a.c", &[gcc, "-c", "a.c"], None), entry("b.c", &[gcc, "-c", "b.c"], None)],
        ),
        case(
            "gcc compile and link",
            gcc,
            &["gcc", "-L/x", "-lm", "-O2", "-o", "app", "a.c", "b.c"],
            vec![
                entry("a.c", &[gcc, "-O2", "-o", "app", "a.c"], Some("app")),
                entry("b.c", &[gcc, "-O2", "-o", "app", "b.c"], Some("app")),
            ],
        ),
        case(
            "nasm assemble",
            "/usr/bin/nasm",
            &["nasm", "-f", "elf64", "-o", "a.o", "a.asm"],
            vec![entry("a.asm", &["/usr/bin/nasm", "-f", "elf64", "-o", "a.o", "a.asm"], Some("a.o"))],
        ),
        case("gcc link only", gcc, &["gcc", "-o", "app", "a.o", "b.o", "-lm"], vec![]),
        case("gcc preprocess only", gcc, &["gcc", "-E", "a.c"], vec![]),
        case("gcc version", gcc, &["gcc", "--version"], vec![]),
        case("gcc dependencies only", gcc, &["gcc", "-M", "a.c"], vec![]),
        case(
            "gcc dependency file and compile",
            gcc,
            &["gcc", "-MD", "-c", "a.c"],
            vec![entry("a.c", &[gcc, "-MD", "-c", "a.c"], None)],
        ),
        case("gcc header", gcc, &["gcc", "-c", "a.h"], vec![entry("a.h", &[gcc, "-c", "a.h"], None)]),
        case(
            "gcc header beside a source",
            gcc,
            &["gcc", "-c", "a.c", "util.h"],
            vec![entry("a.c", &[gcc, "-c", "a.c"], None), entry("util.h", &[gcc, "-c", "util.h"], None)],
        ),
        case(
            "gcc object beside sources",
            gcc,
            &["gcc", "-o", "app", "a.c", "b.o", "c.c"],
            vec![
                entry("a.c", &[gcc, "-o", "app", "a.c"], Some("app")),
                entry("c.c", &[gcc, "-o", "app", "c.c"], Some("app")),
            ],
        ),
        case(
            "gcc glued output",
            gcc,
            &["gcc", "-omain.o", "-c", "a.c"],
            vec![entry("a.c", &[gcc, "-omain.o", "-c", "a.c"], Some("main.o"))],
        ),
        case("gcc assembly", gcc, &["gcc", "-c", "foo.s"], vec![entry("foo.s", &[gcc, "-c", "foo.s"], None)]),
        case(
            "gcc assembly with preprocessor",
            gcc,
            &["gcc", "-c", "foo.S"],
            vec![entry("foo.S", &[gcc, "-c", "foo.S"], None)],
        ),
        case(
            "gcc preprocessed source",
            gcc,
            &["gcc", "-c", "a.i"],
            vec![entry("a.i", &[gcc, "-c", "a.i"], None)],
        ),
        case("gcc object with compile flag", gcc, &["gcc", "-c", "a.o"], vec![]),
        case(
            "gcc syntax only",
            gcc,
            &["gcc", "-fsyntax-only", "a.c"],
            vec![entry("a.c", &[gcc, "-fsyntax-only", "a.c"], None)],
        ),
        case(
            "swift link library stays out of the compile entry",
            "/usr/bin/swiftc",
            &["swiftc", "a.swift", "-lfoo", "-o", "app"],
            vec![entry("a.swift", &["/usr/bin/swiftc", "a.swift", "-o", "app"], Some("app"))],
        ),
        case(
            "msvc compile and link flags",
            "cl",
            &["cl", "/c", "/Fo:x.obj", "a.cpp", "/link", "foo.lib"],
            vec![entry("a.cpp", &["cl", "/c", "/Fo:x.obj", "a.cpp"], Some("x.obj"))],
        ),
        // Requirements: output-compilation-entries
        case(
            "msvc dash options are the slash options",
            "cl",
            &["cl", "-c", "-O2", "-Iinc", "a.c"],
            vec![entry("a.c", &["cl", "-c", "-O2", "-Iinc", "a.c"], None)],
        ),
        // Requirements: output-compilation-entries
        case(
            "clang-cl dash options with a separate value",
            "clang-cl",
            &["clang-cl", "-c", "-I", "inc", "-DX", "-Fo:a.obj", "a.c"],
            vec![entry("a.c", &["clang-cl", "-c", "-I", "inc", "-DX", "-Fo:a.obj", "a.c"], Some("a.obj"))],
        ),
        // Requirements: output-compilation-entries
        case(
            "clang-cl dash o names the object",
            "clang-cl",
            &["clang-cl", "-c", "-o", "a.obj", "a.c"],
            vec![entry("a.c", &["clang-cl", "-c", "-o", "a.obj", "a.c"], Some("a.obj"))],
        ),
        // Requirements: output-compilation-entries
        case(
            "clang-cl slash o names the object",
            "clang-cl",
            &["clang-cl", "/c", "/o", "a.obj", "a.c"],
            vec![entry("a.c", &["clang-cl", "/c", "/o", "a.obj", "a.c"], Some("a.obj"))],
        ),
        // Requirements: output-compilation-entries
        case(
            "msvc slash o is not documented, so a.obj is dropped as an object input",
            "cl",
            &["cl", "/c", "/o", "a.obj", "a.c"],
            vec![entry("a.c", &["cl", "/c", "/o", "a.c"], None)],
        ),
        // Requirements: output-compilation-entries
        case(
            "clang-cl slash o without a value names no output",
            "clang-cl",
            &["clang-cl", "/c", "a.c", "/o"],
            vec![entry("a.c", &["clang-cl", "/c", "a.c", "/o"], None)],
        ),
        case("msvc preprocess output names no entry", "cl", &["cl", "/P", "/Fia.i", "a.c"], vec![]),
        case(
            "msvc glued source flag",
            "cl",
            &["cl", "/c", "/Tcfoo.c"],
            vec![entry("foo.c", &["cl", "/c", "/Tcfoo.c"], None)],
        ),
        case(
            "msvc separate source flag",
            "cl",
            &["cl", "/c", "/Tc", "foo.c"],
            vec![entry("foo.c", &["cl", "/c", "/Tc", "foo.c"], None)],
        ),
        case(
            "msvc two source flags",
            "cl",
            &["cl", "/c", "/Tca.c", "/Tpb.cpp"],
            vec![
                entry("a.c", &["cl", "/c", "/Tca.c"], None),
                entry("b.cpp", &["cl", "/c", "/Tpb.cpp"], None),
            ],
        ),
        with_environment(
            case(
                "msvc environment",
                "cl",
                &["cl", "/c", "a.cpp"],
                vec![entry("a.cpp", &["cl", "/O2", "/W4", "/c", "a.cpp", "/DX"], None)],
            ),
            &[("CL", "/O2 /W4"), ("_CL_", "/DX")],
        ),
        with_environment(
            case(
                "msvc environment define",
                "cl",
                &["cl", "/c", "a.cpp"],
                vec![entry("a.cpp", &["cl", "/DX", "/c", "a.cpp"], None)],
            ),
            &[("CL", "/DX")],
        ),
        with_environment(
            case(
                "msvc environment output",
                "cl",
                &["cl", "/c", "a.cpp"],
                vec![entry("a.cpp", &["cl", "/Fofoo.obj", "/c", "a.cpp"], Some("foo.obj"))],
            ),
            &[("CL", "/Fofoo.obj")],
        ),
        with_environment(
            case("msvc environment preprocess only", "cl", &["cl", "/c", "a.cpp"], vec![]),
            &[("CL", "/E")],
        ),
        with_environment(
            case(
                "gcc include path variable",
                gcc,
                &["gcc", "-c", "a.c"],
                vec![entry("a.c", &[gcc, "-c", "a.c", "-I", "/inc"], None)],
            ),
            &[("CPATH", "/inc")],
        ),
        case(
            "gcc language flag names a file",
            gcc,
            &["gcc", "-x", "c", "-c", "gen.inc"],
            vec![entry("gen.inc", &[gcc, "-x", "c", "-c", "gen.inc"], None)],
        ),
        case(
            "gcc glued language flag names a file",
            gcc,
            &["gcc", "-xc", "-c", "gen.inc"],
            vec![entry("gen.inc", &[gcc, "-xc", "-c", "gen.inc"], None)],
        ),
        case(
            "clang glued language flag names a file",
            "clang",
            &["clang", "-xc++", "-c", "gen.inc"],
            vec![entry("gen.inc", &["clang", "-xc++", "-c", "gen.inc"], None)],
        ),
        case(
            "icc language flag names a file",
            "icc",
            &["icc", "-x", "c", "-c", "gen.inc"],
            vec![entry("gen.inc", &["icc", "-x", "c", "-c", "gen.inc"], None)],
        ),
        case(
            "icc language flag is kept in the arguments",
            "icc",
            &["icc", "-x", "c", "-c", "a.c"],
            vec![entry("a.c", &["icc", "-x", "c", "-c", "a.c"], None)],
        ),
        case(
            "icc code generation flag is not a language",
            "icc",
            &["icc", "-xHost", "-c", "a.c", "gen.inc"],
            vec![entry("a.c", &["icc", "-xHost", "-c", "a.c"], None)],
        ),
        case(
            "icc code generation flag leaves an include file alone",
            "icc",
            &["icc", "-xHost", "-c", "gen.inc"],
            vec![],
        ),
        case("gcc glued unknown language names no file", gcc, &["gcc", "-xfoo", "-c", "gen.inc"], vec![]),
        case(
            "mpicc glued code generation flag names no object",
            "mpicc",
            &["mpicc", "-xHost", "a.o", "b.o", "-o", "prog"],
            vec![],
        ),
        case(
            "gcc language flag covers the files after it",
            gcc,
            &["gcc", "-c", "a.inc", "-x", "c", "b.inc"],
            vec![entry("b.inc", &[gcc, "-c", "-x", "c", "b.inc"], None)],
        ),
        case(
            "gcc language none brings back the extension rule",
            gcc,
            &["gcc", "-x", "c", "-c", "a.inc", "-x", "none", "b.inc"],
            vec![entry("a.inc", &[gcc, "-x", "c", "-c", "a.inc", "-x", "none"], None)],
        ),
        case(
            "gcc option probe on the null device",
            gcc,
            &["gcc", "-x", "c", "-c", "/dev/null", "-o", "/dev/null"],
            vec![],
        ),
        case(
            "gcc output to the null device keeps the entry",
            gcc,
            &["gcc", "-c", "a.c", "-o", "/dev/null"],
            vec![entry("a.c", &[gcc, "-c", "a.c", "-o", "/dev/null"], Some("/dev/null"))],
        ),
        case("msvc option probe on the null device", "cl", &["cl", "/c", "/TC", "NUL"], vec![]),
        case(
            "intel fortran source flag names a file",
            "ifx",
            &["ifx", "-c", "-Tf", "gen.inc"],
            vec![entry("gen.inc", &["ifx", "-c", "-Tf", "gen.inc"], None)],
        ),
        case(
            "msvc source flag names a file",
            "cl",
            &["cl", "/c", "/Tcgen.inc"],
            vec![entry("gen.inc", &["cl", "/c", "/Tcgen.inc"], None)],
        ),
        case(
            "msvc language flag covers every file",
            "cl",
            &["cl", "/c", "/TC", "gen.inc"],
            vec![entry("gen.inc", &["cl", "/c", "/TC", "gen.inc"], None)],
        ),
        with_environment(
            case(
                "msvc language variable covers every file",
                "cl",
                &["cl", "/c", "gen.inc"],
                vec![entry("gen.inc", &["cl", "/TC", "/c", "gen.inc"], None)],
            ),
            &[("CL", "/TC")],
        ),
        case(
            "swift multi-source",
            "/usr/bin/swiftc",
            &["swiftc", "-module-name", "m", "a.swift", "b.swift", "-o", "app"],
            vec![
                entry(
                    "a.swift",
                    &["/usr/bin/swiftc", "-module-name", "m", "a.swift", "b.swift", "-o", "app"],
                    Some("app"),
                ),
                entry(
                    "b.swift",
                    &["/usr/bin/swiftc", "-module-name", "m", "a.swift", "b.swift", "-o", "app"],
                    Some("app"),
                ),
            ],
        ),
        case("valac version", "/usr/bin/valac", &["valac", "--version", "a.vala"], vec![]),
        case(
            "valac combined",
            "/usr/bin/valac",
            &["valac", "--library", "foo", "a.vala", "b.vala"],
            vec![entry("a.vala", &["/usr/bin/valac", "--library", "foo", "a.vala", "b.vala"], None)],
        ),
        case(
            "ccache",
            "/usr/bin/ccache",
            &["ccache", "gcc", "-c", "a.c"],
            vec![entry("a.c", &["gcc", "-c", "a.c"], None)],
        ),
        case(
            "distcc",
            "/usr/bin/distcc",
            &["distcc", "-j", "4", "gcc", "-c", "a.c"],
            vec![entry("a.c", &["gcc", "-c", "a.c"], None)],
        ),
        // Requirements: output-compilation-entries
        case(
            "nvc bare -acc keeps the output",
            "/usr/bin/nvc",
            &["nvc", "-acc", "-o", "a", "a.c"],
            vec![entry("a.c", &["/usr/bin/nvc", "-acc", "-o", "a", "a.c"], Some("a"))],
        ),
        // Requirements: output-compilation-entries
        case(
            "nvfortran bare -Minfo in NVIDIA's own example",
            "/usr/bin/nvfortran",
            &["nvfortran", "-fast", "-Minfo", "vadd.f", "-Mfree", "-o", "vadd"],
            vec![entry(
                "vadd.f",
                &["/usr/bin/nvfortran", "-fast", "-Minfo", "vadd.f", "-Mfree", "-o", "vadd"],
                Some("vadd"),
            )],
        ),
        // Requirements: output-compilation-entries
        case(
            "pgfortran bare -Mipa before a source",
            "/usr/bin/pgfortran",
            &["pgfortran", "-Mipa", "a.f90"],
            vec![entry("a.f90", &["/usr/bin/pgfortran", "-Mipa", "a.f90"], None)],
        ),
        // Requirements: output-compilation-entries
        case(
            "pgcc bare -Mprof before a source",
            "/usr/bin/pgcc",
            &["pgcc", "-Mprof", "a.c"],
            vec![entry("a.c", &["/usr/bin/pgcc", "-Mprof", "a.c"], None)],
        ),
        // Requirements: output-compilation-entries
        case(
            "nvc -acc=gpu with a value",
            "/usr/bin/nvc",
            &["nvc", "-acc=gpu", "-c", "a.c"],
            vec![entry("a.c", &["/usr/bin/nvc", "-acc=gpu", "-c", "a.c"], None)],
        ),
    ]
}

#[test]
fn the_converter_writes_the_same_entries_whether_or_not_response_files_are_read() {
    for case in cases() {
        for inline in [false, true] {
            let fixture = Fixture::new();

            let sut = fixture.entries(case.executable, &case.argv, &case.environment, inline);

            assert_eq!(sut, case.expected, "case {:?} with response files inlined: {inline}", case.name);
        }
    }
}

#[test]
fn the_cases_are_not_all_empty() {
    // A guard against the comparison passing because every expectation is empty.
    let total: usize = cases().iter().map(|case| case.expected.len()).sum();

    assert!(total >= 20, "only {total} entries across all cases");
}

// Requirements: output-response-file-inlining
#[test]
fn a_read_response_file_is_part_of_the_entries() {
    let gcc = "/usr/bin/gcc";
    let fixture = Fixture::new();

    let sut = fixture.entries(gcc, &["gcc", "@flags.rsp", "a.c"], &[], true);

    assert_eq!(
        sut,
        [
            entry("b.c", &[gcc, "-DFROM_FILE", "-c", "b.c"], None),
            entry("a.c", &[gcc, "-DFROM_FILE", "-c", "a.c"], None),
        ]
    );
}

// Requirements: output-response-file-inlining
#[test]
fn an_unread_response_file_stays_in_the_entry_for_gcc() {
    let fixture = Fixture::new();

    let sut = fixture.entries("/usr/bin/gcc", &["gcc", "@flags.rsp", "a.c"], &[], false);

    assert_eq!(sut, [entry("a.c", &["/usr/bin/gcc", "@flags.rsp", "a.c"], None)]);
}

// Requirements: output-response-file-inlining
#[test]
fn a_read_response_file_is_part_of_the_entry_for_msvc() {
    let fixture = Fixture::new();

    let sut = fixture.entries("cl", &["cl", "@args.rsp", "/c", "a.cpp"], &[], true);

    assert_eq!(sut, [entry("a.cpp", &["cl", "/DFROM_FILE", "/c", "a.cpp"], None)]);
}

// Requirements: output-response-file-inlining
#[test]
fn an_unread_response_file_stays_in_the_entry_for_msvc() {
    let fixture = Fixture::new();

    let sut = fixture.entries("cl", &["cl", "@args.rsp", "/c", "a.cpp"], &[], false);

    assert_eq!(sut, [entry("a.cpp", &["cl", "@args.rsp", "/c", "a.cpp"], None)]);
}

// Requirements: output-compilation-entries
// `-S` stops before the assembler, so gcc does nothing for `foo.s`.
#[test]
fn assembling_an_assembly_file_gets_no_entry() {
    for inline in [false, true] {
        let fixture = Fixture::new();

        let sut = fixture.entries("/usr/bin/gcc", &["gcc", "-S", "foo.s"], &[], inline);

        assert!(sut.is_empty(), "entries: {sut:?}");
    }
}

// Requirements: output-compilation-entries
// `-Mcuda` takes no value, so the source after it is still compiled.
#[test]
fn nvidia_mcuda_does_not_swallow_the_source() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvfortran", &["nvfortran", "-Mcuda", "a.f90"], &[], false);

    assert_eq!(sut, [entry("a.f90", &["nvfortran", "-Mcuda", "a.f90"], None)]);
}

// Requirements: output-compilation-entries
// `-odir` is an nvcc option with a value, not gcc's `-o` glued to "dir".
#[test]
fn nvcc_odir_keeps_its_value_and_is_not_the_output() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "-odir", "build", "-c", "a.cu"], &[], false);

    assert_eq!(sut, [entry("a.cu", &["nvcc", "-odir", "build", "-c", "a.cu"], None)]);
}

// Requirements: output-compilation-entries
// `-Werror` takes a kind in nvcc.
#[test]
fn nvcc_werror_keeps_its_value() {
    let fixture = Fixture::new();

    let sut =
        fixture.entries("nvcc", &["nvcc", "-Werror", "cross-execution-space-call", "-c", "a.cu"], &[], false);

    assert_eq!(sut, [entry("a.cu", &["nvcc", "-Werror", "cross-execution-space-call", "-c", "a.cu"], None)]);
}

// Requirements: output-compilation-entries
#[test]
fn nvcc_threads_keeps_its_value() {
    for threads in [&["--threads", "4"][..], &["-t", "4"][..]] {
        let fixture = Fixture::new();
        let mut argv = vec!["nvcc"];
        argv.extend(threads);
        argv.extend(["-c", "a.cu"]);

        let sut = fixture.entries("nvcc", &argv, &[], false);

        assert_eq!(sut, [entry("a.cu", &argv, None)]);
    }
}

// Requirements: output-compilation-entries
// `--cuda` writes a `.cu.cpp.ii` file and stops after compiling.
#[test]
fn nvcc_cuda_phase_keeps_its_entry() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "--cuda", "a.cu"], &[], false);

    assert_eq!(sut, [entry("a.cu", &["nvcc", "--cuda", "a.cu"], None)]);
}

// Requirements: output-compilation-entries
// `-ldir` is the libdevice directory, not the library "dir".
#[test]
fn nvcc_ldir_keeps_its_value() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "-ldir", "libdevice", "-c", "a.cu"], &[], false);

    assert_eq!(sut, [entry("a.cu", &["nvcc", "-ldir", "libdevice", "-c", "a.cu"], None)]);
}

// Requirements: output-compilation-entries
// A value joined with `=` stays in its option; the source after it is kept.
#[test]
fn nvcc_tool_options_with_equals_do_not_swallow_the_source() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "-Xcompiler=-Wall", "-c", "a.cu"], &[], false);

    assert_eq!(sut, [entry("a.cu", &["nvcc", "-Xcompiler=-Wall", "-c", "a.cu"], None)]);
}

// Requirements: output-compilation-entries
// `-Xptxas -c` is a ptxas option, so it does not stop nvcc.
#[test]
fn nvcc_ptxas_options_do_not_stop_the_call() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "-Xptxas", "-c", "-o", "a.o", "a.cu"], &[], false);

    assert_eq!(sut, [entry("a.cu", &["nvcc", "-Xptxas", "-c", "-o", "a.o", "a.cu"], Some("a.o"))]);
}

// Requirements: output-compilation-entries
// `--clean-targets` runs no phase.
#[test]
fn nvcc_clean_targets_gets_no_entry() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "--clean-targets", "a.cu"], &[], false);

    assert!(sut.is_empty(), "entries: {sut:?}");
}

// Requirements: output-compilation-entries
// `--generate-dependencies` only writes a dependency file, like `-M`.
#[test]
fn nvcc_generate_dependencies_gets_no_entry() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "--generate-dependencies", "a.cu"], &[], false);

    assert!(sut.is_empty(), "entries: {sut:?}");
}

// Requirements: output-compilation-entries
// `--dryrun` lists the commands without running them, like `-###`.
#[test]
fn nvcc_dryrun_gets_no_entry() {
    let fixture = Fixture::new();

    let sut = fixture.entries("nvcc", &["nvcc", "--dryrun", "-c", "a.cu"], &[], false);

    assert!(sut.is_empty(), "entries: {sut:?}");
}

// Requirements: output-compilation-entries
// `gcc -###` prints the commands without running them, so it gets no entry.
#[test]
fn gcc_print_commands_gets_no_entry() {
    let fixture = Fixture::new();

    let sut = fixture.entries("gcc", &["gcc", "-###", "-c", "a.c"], &[], false);

    assert!(sut.is_empty(), "entries: {sut:?}");
}
