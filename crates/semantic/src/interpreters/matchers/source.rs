// SPDX-License-Identifier: GPL-3.0-or-later

//! Source-file detection by extension, from one table shared by every compiler.

use crate::FileType;
use std::path::Path;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum FileKind {
    CFamilyHeader,
    CFamilySource,
    ObjCSource,
    CxxModule,
    OtherCompilable,
}

/// The kind and the type of every known extension. The kind tells who may
/// donate flags; the type is what the entry records. They differ for
/// `mi`/`mii` (Objective-C donors, but preprocessed).
#[rustfmt::skip]
fn classify(extension: &str) -> Option<(FileKind, FileType)> {
    use FileKind::*;
    match extension {
        // header files
        "h" | "hh" | "H" | "hp" | "hxx" | "hpp" | "HPP" | "h++" | "tcc" =>
            Some((CFamilyHeader, FileType::SourceHeader)),
        // C / C++
        "c" | "C" | "cc" | "CC" | "c++" | "C++" | "cxx" | "cpp" | "cp" =>
            Some((CFamilySource, FileType::Source)),
        // ObjectiveC
        "m" | "mm" | "M" =>
            Some((ObjCSource, FileType::Source)),
        "mi" | "mii" =>
            Some((ObjCSource, FileType::PreprocessedSource)),
        // C++20 module interfaces
        "cppm" | "ixx" | "mxx" | "ccm" | "cxxm" | "c++m" =>
            Some((CxxModule, FileType::SourceModule)),
        // Preprocessed
        "i" | "ii" =>
            Some((OtherCompilable, FileType::PreprocessedSource)),
        // Assembly
        "s" | "asm" =>
            Some((OtherCompilable, FileType::Assembly)),
        "S" | "sx" =>
            Some((OtherCompilable, FileType::AssemblyWithCpp)),
        // CUDA
        "cu" |
        // Fortran
        "f" | "for" | "fpp" | "ftn" |
        "F" | "FOR" | "FPP" | "FTN" |
        "f90" | "f95" | "f03" | "f08" |
        "F90" | "F95" | "F03" | "F08" |
        // go
        "go" |
        // brig
        "brig" |
        // D
        "d" | "di" | "dd" |
        // Ada
        "ads" | "adb" |
        // Vala / Genie (valac translation units; .vapi/.gir are bindings, not TUs)
        "vala" | "gs" |
        // Swift
        "swift" =>
            Some((OtherCompilable, FileType::Source)),
        _ => None,
    }
}

fn file_kind(extension: &str) -> Option<FileKind> {
    classify(extension).map(|(kind, _)| kind)
}

/// Whether the argument ends in an extension that some compiler treats as a
/// source or a header.
pub fn looks_like_a_source_file(argument: &str) -> bool {
    argument.rsplit_once('.').is_some_and(|(_, extension)| classify(extension).is_some())
}

/// The type of an input, by extension, from the one table every compiler
/// family shares. An extension outside the table is an object.
pub(crate) fn file_type_of(argument: &str) -> FileType {
    argument
        .rsplit_once('.')
        .and_then(|(_, extension)| classify(extension))
        .map_or(FileType::Object, |(_, file_type)| file_type)
}

/// The type of an input in the language a flag names. The names are gcc's
/// `-x` languages, clang's (its `Types.def`) and nvcc's `cu`. `Some(None)` is `none`:
/// the extension rule applies again. `None` is a name not listed here (a
/// glued `-xHost` is not a language): the flag changes nothing.
pub(crate) fn file_type_of_language(language: &str) -> Option<Option<FileType>> {
    let known = |file_type| Some(Some(file_type));
    match language {
        "none" => Some(None),
        "assembler" => known(FileType::Assembly),
        "assembler-with-cpp" => known(FileType::AssemblyWithCpp),
        "c" | "c++" | "objective-c" | "objective-c++" | "ada" | "d" | "f77" | "f77-cpp-input" | "f95"
        | "f95-cpp-input" | "go" | "brig" | "modula-2" | "cobol" | "rust" | "lto" | "cuda" | "hip" | "cl"
        | "clcpp" | "cu" | "hlsl" => known(FileType::Source),
        "c++-module" => known(FileType::SourceModule),
        _ => match language.strip_suffix("-header") {
            Some(
                "c" | "c++" | "objective-c" | "objective-c++" | "cuda" | "hip" | "cl" | "c++-system"
                | "c++-user" | "c++-header-unit",
            ) => known(FileType::SourceHeader),
            Some(_) => None,
            None => match language.strip_suffix("cpp-output") {
                Some(
                    ""
                    | "c-"
                    | "c++-"
                    | "objective-c-"
                    | "objective-c++-"
                    | "objc-"
                    | "objc++-"
                    | "cl-"
                    | "clcpp-"
                    | "cuda-"
                    | "hip-"
                    | "c-header-"
                    | "c++-header-"
                    | "objective-c-header-"
                    | "objective-c++-header-"
                    | "c++-header-unit-"
                    | "c++-module-",
                ) => known(FileType::PreprocessedSource),
                _ => None,
            },
        },
    }
}

/// True when the path's extension is a C-family header (.h, .hpp, ...).
pub fn is_header_file(path: &Path) -> bool {
    matches!(kind_of(path), Some(FileKind::CFamilyHeader))
}

/// True when the path is a C, C++, or Objective-C translation unit - the file
/// types eligible to donate compile flags to a synthesized header entry.
///
/// C++20 module interfaces (`.cppm`, `.ixx`, ...) are intentionally excluded:
/// a module-interface compile carries module-specific flags (e.g.
/// `--precompile`) that would be wrong to clone onto a plain header entry, so
/// they never donate.
pub fn is_c_family_source(path: &Path) -> bool {
    matches!(kind_of(path), Some(FileKind::CFamilySource | FileKind::ObjCSource))
}

fn kind_of(path: &Path) -> Option<FileKind> {
    path.extension().and_then(|ext| ext.to_str()).and_then(file_kind)
}

#[cfg(test)]
mod test {
    use super::*;

    // Requirements: output-compilation-entries
    #[test]
    fn language_values_map_to_file_types() {
        let cases = [
            ("none", Some(None)),
            ("c", Some(Some(FileType::Source))),
            ("c++", Some(Some(FileType::Source))),
            ("objective-c", Some(Some(FileType::Source))),
            ("f95", Some(Some(FileType::Source))),
            ("cuda", Some(Some(FileType::Source))),
            ("c-header", Some(Some(FileType::SourceHeader))),
            ("c++-header", Some(Some(FileType::SourceHeader))),
            ("cpp-output", Some(Some(FileType::PreprocessedSource))),
            ("c++-cpp-output", Some(Some(FileType::PreprocessedSource))),
            ("assembler", Some(Some(FileType::Assembly))),
            ("assembler-with-cpp", Some(Some(FileType::AssemblyWithCpp))),
            ("objective-c-header", Some(Some(FileType::SourceHeader))),
            ("objective-c++-cpp-output", Some(Some(FileType::PreprocessedSource))),
            ("cu", Some(Some(FileType::Source))),
            ("hlsl", Some(Some(FileType::Source))),
            ("c++-module", Some(Some(FileType::SourceModule))),
            ("c++-system-header", Some(Some(FileType::SourceHeader))),
            ("c++-user-header", Some(Some(FileType::SourceHeader))),
            ("c++-header-unit-header", Some(Some(FileType::SourceHeader))),
            ("cl-header", Some(Some(FileType::SourceHeader))),
            ("objc-cpp-output", Some(Some(FileType::PreprocessedSource))),
            ("cuda-cpp-output", Some(Some(FileType::PreprocessedSource))),
            ("c++-module-cpp-output", Some(Some(FileType::PreprocessedSource))),
            ("Host", None),
            ("CORE-AVX2", None),
            ("foo", None),
            ("foo-header", None),
            ("foo-cpp-output", None),
            ("", None),
        ];

        for (language, expected) in cases {
            let sut = file_type_of_language(language);

            assert_eq!(sut, expected, "case {language}");
        }
    }

    // Requirements: recognition-cpp20-modules
    #[test]
    fn test_filenames() {
        assert!(looks_like_a_source_file("source.c"));
        assert!(looks_like_a_source_file("source.cpp"));
        assert!(looks_like_a_source_file("source.cxx"));
        assert!(looks_like_a_source_file("source.cc"));

        assert!(looks_like_a_source_file("source.h"));
        assert!(looks_like_a_source_file("source.hpp"));

        assert!(looks_like_a_source_file("mod.cppm"));
        assert!(looks_like_a_source_file("mod.ixx"));
        // Precompiled module artifacts must never be treated as sources.
        assert!(!looks_like_a_source_file("foo.pcm"));

        assert!(looks_like_a_source_file("source.vala"));
        assert!(looks_like_a_source_file("source.gs"));
        // .vapi/.gir are bindings consumed by valac, not translation units
        assert!(!looks_like_a_source_file("gio-2.0.vapi"));
        assert!(!looks_like_a_source_file("Gtk.gir"));

        assert!(looks_like_a_source_file("source.swift"));

        assert!(!looks_like_a_source_file("gcc"));
        assert!(!looks_like_a_source_file("clang"));
        assert!(!looks_like_a_source_file("-o"));
        assert!(!looks_like_a_source_file("-Wall"));
        assert!(!looks_like_a_source_file("/o"));
    }

    // Requirements: recognition-cpp20-modules
    #[test]
    fn test_file_kind() {
        let cases = [
            ("h", Some(FileKind::CFamilyHeader)),
            ("hpp", Some(FileKind::CFamilyHeader)),
            ("cpp", Some(FileKind::CFamilySource)),
            ("C", Some(FileKind::CFamilySource)),
            ("c", Some(FileKind::CFamilySource)),
            ("mm", Some(FileKind::ObjCSource)),
            ("m", Some(FileKind::ObjCSource)),
            ("cppm", Some(FileKind::CxxModule)),
            ("ixx", Some(FileKind::CxxModule)),
            ("mxx", Some(FileKind::CxxModule)),
            ("ccm", Some(FileKind::CxxModule)),
            ("cxxm", Some(FileKind::CxxModule)),
            ("c++m", Some(FileKind::CxxModule)),
            ("swift", Some(FileKind::OtherCompilable)),
            ("cu", Some(FileKind::OtherCompilable)),
            ("f90", Some(FileKind::OtherCompilable)),
            ("o", None),
            ("vapi", None),
            ("pcm", None),
        ];

        for (extension, expected) in cases {
            let sut = file_kind(extension);

            assert_eq!(sut, expected, "extension: {extension}");
        }
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_file_type_agrees_with_the_source_list() {
        let cases = [
            ("a.h", FileType::SourceHeader),
            ("a.c", FileType::Source),
            ("a.mm", FileType::Source),
            ("a.cppm", FileType::SourceModule),
            ("a.ii", FileType::PreprocessedSource),
            ("a.mi", FileType::PreprocessedSource),
            ("a.asm", FileType::Assembly),
            ("a.sx", FileType::AssemblyWithCpp),
            ("a.swift", FileType::Source),
            ("a.vapi", FileType::Object),
            ("a.o", FileType::Object),
            ("a", FileType::Object),
        ];

        for (file, expected) in cases {
            let sut = file_type_of(file);

            assert_eq!(sut, expected, "file: {file}");
            assert_eq!(looks_like_a_source_file(file), expected != FileType::Object, "file: {file}");
        }
        // `mi` and `mii` are preprocessed, and still count as Objective-C donors.
        assert!(is_c_family_source(Path::new("a.mi")));
    }

    // Requirements: output-compilation-entries
    #[test]
    fn test_every_extension_in_the_table() {
        use FileKind::*;
        use FileType::*;
        let groups: [(&[&str], FileKind, FileType); 10] = [
            (&["h", "hh", "H", "hp", "hxx", "hpp", "HPP", "h++", "tcc"], CFamilyHeader, SourceHeader),
            (&["c", "C", "cc", "CC", "c++", "C++", "cxx", "cpp", "cp"], CFamilySource, Source),
            (&["m", "mm", "M"], ObjCSource, Source),
            (&["mi", "mii"], ObjCSource, PreprocessedSource),
            (&["cppm", "ixx", "mxx", "ccm", "cxxm", "c++m"], CxxModule, SourceModule),
            (&["i", "ii"], OtherCompilable, PreprocessedSource),
            (&["s", "asm"], OtherCompilable, Assembly),
            (&["S", "sx"], OtherCompilable, AssemblyWithCpp),
            (
                &[
                    "cu", "f", "for", "fpp", "ftn", "F", "FOR", "FPP", "FTN", "f90", "f95", "f03", "f08",
                    "F90", "F95", "F03", "F08", "go", "brig", "d", "di", "dd", "ads", "adb", "vala", "gs",
                    "swift",
                ],
                OtherCompilable,
                Source,
            ),
            (
                &["o", "a", "pcm", "vapi", "gir", "txt", "", "Mi", "I", "ASM", "SX", "Cpp", "hPP"],
                OtherCompilable,
                Object,
            ),
        ];

        for (extensions, kind, file_type) in groups {
            for extension in extensions {
                let file = format!("a.{extension}");
                let expected_kind = (file_type != Object).then_some(kind);

                assert_eq!(file_kind(extension), expected_kind, "extension: {extension}");
                assert_eq!(file_type_of(&file), file_type, "file: {file}");
                assert_eq!(looks_like_a_source_file(&file), file_type != Object, "file: {file}");
            }
        }
    }

    // Requirements: recognition-cpp20-modules
    #[test]
    fn test_is_header_file_and_is_c_family_source() {
        let cases = [
            ("util.h", true, false),
            ("main.c", false, true),
            ("a.mm", false, true),
            ("a.swift", false, false),
            ("a.o", false, false),
            // Module interfaces are recognized as sources (looks_like_a_source_file)
            // but are deliberately excluded as header-synthesis donors.
            ("mod.cppm", false, false),
        ];

        for (path, expected_header, expected_source) in cases {
            let sut = std::path::Path::new(path);

            assert_eq!(is_header_file(sut), expected_header, "path: {path}");
            assert_eq!(is_c_family_source(sut), expected_source, "path: {path}");
        }
    }
}
