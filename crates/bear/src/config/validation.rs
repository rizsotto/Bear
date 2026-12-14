// SPDX-License-Identifier: GPL-3.0-or-later

use super::SourceRule;
use super::source_rule::{anchor, needs_start};
use super::types::*;
use std::path::Path;
use thiserror::Error;

/// Trait for validating configuration objects
pub(super) trait Validator<T> {
    type Error: std::error::Error;

    fn validate(config: &T) -> Result<(), Self::Error>;
}

/// Validation errors for configuration
#[derive(Debug, Error)]
pub enum ValidationError {
    #[error("empty string value for field '{field}'")]
    EmptyString { field: String },
    #[error("duplicate {field} entry at: {idx}")]
    DuplicateEntry { field: &'static str, idx: usize },
    #[error("recognize[{idx}]: '{item}' needs an `as` family")]
    HintWithoutFamily { idx: usize, item: String },
    #[error("recognize[{idx}]: '{item}' is listed twice")]
    DuplicateHint { idx: usize, item: String },
    #[error("{key}[{idx}]: '{item}' is a path, it cannot hold glob characters")]
    GlobInPath { key: &'static str, idx: usize, item: String },
    #[error(
        "intercept.wrap[{idx}]: '{item}' is a relative path or a pattern; write a name or an absolute path"
    )]
    WrapItemNotNameOrAbsolutePath { idx: usize, item: String },
    #[error(
        "{key}[{idx}]: '{item}' is relative, and a file in the user configuration directory has no project to start from; set base or write an absolute path"
    )]
    RelativeWithoutBase { key: &'static str, idx: usize, item: String },
    #[error("{key}[{idx}]: '{item}' is a pattern or a name; the include list takes paths only")]
    SourceRuleNotPath { key: &'static str, idx: usize, item: String },
    #[error("{key}[{idx}]: '{item}' is not a valid pattern: {message}")]
    BadSourcePattern { key: &'static str, idx: usize, item: String, message: String },
    #[error("filter.sources: '{path}' is in both the include and the exclude list")]
    SourcePathInBothLists { path: String },
    #[error("base must be an absolute path: '{path}'")]
    BaseNotAbsolute { path: String },
    #[error("filter.duplicates is empty; list at least one field")]
    EmptyDuplicates,
    #[error("filter.duplicates cannot hold both command and arguments")]
    CommandAndArguments,
    #[error("headers needs `from`: one of siblings, dependency-files")]
    HeadersWithoutFrom,
    #[error("setting {key} needs files on this machine; it cannot be used with --no-local-lookups")]
    NeedsLocalFiles { key: &'static str },
    #[error("setting intercept.socket is not supported on this platform")]
    SocketUnsupported,
    #[error("setting intercept.socket.dir must be an absolute path: '{path}'")]
    SocketDirNotAbsolute { path: String },
    #[error("path format error: {message}")]
    PathFormatError { message: &'static str },
    #[error("{}", errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    Multiple { errors: Vec<ValidationError> },
}

impl ValidationError {
    /// The configuration key the error is about, so a diagnostic can name
    /// where its value came from.
    pub(super) fn key(&self) -> String {
        let text = |what: &str| what.split(':').next().unwrap_or_default().to_string();
        match self {
            Self::EmptyString { field } => field.clone(),
            Self::DuplicateEntry { field, .. } => field.to_string(),
            Self::HintWithoutFamily { .. } | Self::DuplicateHint { .. } => "recognize".to_string(),
            Self::GlobInPath { key, .. }
            | Self::RelativeWithoutBase { key, .. }
            | Self::SourceRuleNotPath { key, .. }
            | Self::BadSourcePattern { key, .. } => key.to_string(),
            Self::WrapItemNotNameOrAbsolutePath { .. } => "intercept.wrap".to_string(),
            Self::NeedsLocalFiles { key } => text(key),
            Self::SourcePathInBothLists { .. } => "filter.sources".to_string(),
            Self::BaseNotAbsolute { .. } => "base".to_string(),
            Self::EmptyDuplicates | Self::CommandAndArguments => "filter.duplicates".to_string(),
            Self::HeadersWithoutFrom => "headers".to_string(),
            Self::SocketUnsupported | Self::SocketDirNotAbsolute { .. } => "intercept.socket".to_string(),
            Self::PathFormatError { .. } => "entry.paths".to_string(),
            Self::Multiple { .. } => String::new(),
        }
    }
}

/// The directory relative rules of each source list start from. A list
/// that came from a one-off override starts elsewhere than one from the file.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Starts<'a> {
    pub include: Option<&'a Path>,
    pub exclude: Option<&'a Path>,
}

/// Validates a loaded configuration. With `local_lookups` off (the input
/// comes from another machine) the settings that read this machine's files
/// are rejected. All problems are reported together. `starts` are the
/// directories relative paths start from, when there are any.
pub(super) fn validate_loaded(
    config: &Main,
    local_lookups: bool,
    starts: Starts,
) -> Result<(), ValidationError> {
    let mut errors = Vec::new();
    if !local_lookups {
        extend_with(&mut errors, reject_local_file_settings(config));
    }
    extend_with(&mut errors, validate_main(config, starts));
    collapse(errors)
}

/// Collapse a list of errors into a single `Result`.
///
/// Returns `Ok` for an empty list, the lone error directly for a singleton,
/// and wraps two-or-more in `ValidationError::Multiple`.
fn collapse(mut errors: Vec<ValidationError>) -> Result<(), ValidationError> {
    match errors.len() {
        0 => Ok(()),
        1 => Err(errors.pop().expect("the match arm guarantees one error")),
        _ => Err(ValidationError::Multiple { errors }),
    }
}

/// Append a sub-validator's outcome to `target`, flattening `Multiple` so the
/// final error list stays flat (avoids ugly nested `Multiple { [Multiple ...] }`).
fn extend_with(target: &mut Vec<ValidationError>, result: Result<(), ValidationError>) {
    match result {
        Ok(()) => {}
        Err(ValidationError::Multiple { errors }) => target.extend(errors),
        Err(single) => target.push(single),
    }
}

impl Validator<Main> for Main {
    type Error = ValidationError;

    fn validate(config: &Main) -> Result<(), Self::Error> {
        validate_main(config, Starts::default())
    }
}

fn validate_main(config: &Main, starts: Starts) -> Result<(), ValidationError> {
    let mut errors = Vec::new();

    if let Some(base) = config.base.as_ref().filter(|base| !base.is_absolute()) {
        errors.push(ValidationError::BaseNotAbsolute { path: base.display().to_string() });
    }
    extend_with(&mut errors, check_hints(&config.recognize));
    extend_with(&mut errors, check_tool_names(&config.filter.tools.exclude));
    extend_with(&mut errors, check_wrap_items(&config.intercept.wrap));
    extend_with(&mut errors, check_source_rules(&config.filter.sources, starts));
    extend_with(&mut errors, check_socket(&config.intercept, cfg!(unix)));
    extend_with(&mut errors, check_duplicates(&config.filter.duplicates));
    extend_with(&mut errors, Paths::validate(&config.entry.paths));
    if matches!(config.headers, Some(Headers { from: None })) {
        errors.push(ValidationError::HeadersWithoutFrom);
    }

    collapse(errors)
}

/// The report socket needs UNIX sockets, and its directory must not depend on where Bear starts.
fn check_socket(intercept: &Intercept, unix: bool) -> Result<(), ValidationError> {
    let Some(socket) = intercept.effective_socket() else {
        return Ok(());
    };
    if !unix {
        return Err(ValidationError::SocketUnsupported);
    }
    match &socket.dir {
        Some(dir) if !dir.is_absolute() => {
            Err(ValidationError::SocketDirNotAbsolute { path: dir.display().to_string() })
        }
        _ => Ok(()),
    }
}

/// A name or a path, as `recognize.match` and `filter.tools.exclude` take.
/// A path need not exist. A name pattern must compile.
fn check_name_or_path(key: &'static str, idx: usize, item: &str) -> Result<(), ValidationError> {
    if item.is_empty() {
        return Err(ValidationError::EmptyString { field: format!("{key}[{idx}]") });
    }
    match (is_path(item), is_pattern(item)) {
        (true, true) => Err(ValidationError::GlobInPath { key, idx, item: item.to_string() }),
        (false, true) => glob::Pattern::new(item).map(drop).map_err(|error| {
            ValidationError::BadSourcePattern { key, idx, item: item.to_string(), message: error.to_string() }
        }),
        _ => Ok(()),
    }
}

/// Every hint has a match and an `as`, and no match is listed twice.
fn check_hints(hints: &[Hint]) -> Result<(), ValidationError> {
    let mut seen = std::collections::HashSet::new();
    let mut errors = Vec::new();
    for (idx, hint) in hints.iter().enumerate() {
        extend_with(&mut errors, check_name_or_path("recognize", idx, &hint.match_));
        if hint.as_.is_none() {
            errors.push(ValidationError::HintWithoutFamily { idx, item: hint.match_.clone() });
        }
        if !seen.insert(hint.match_.as_str()) {
            errors.push(ValidationError::DuplicateHint { idx, item: hint.match_.clone() });
        }
    }
    collapse(errors)
}

fn check_tool_names(items: &[String]) -> Result<(), ValidationError> {
    let errors = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| check_name_or_path("filter.tools.exclude", idx, item).err())
        .collect();
    collapse(errors)
}

/// The extra programs to wrap are names or absolute paths. A relative path
/// or a pattern has nothing to resolve against or to name a wrapper after.
fn check_wrap_items(wrap: &[String]) -> Result<(), ValidationError> {
    let mut errors = Vec::new();
    for (idx, item) in wrap.iter().enumerate() {
        if item.is_empty() {
            errors.push(ValidationError::EmptyString { field: format!("intercept.wrap[{idx}]") });
        } else if is_pattern(item) || (is_path(item) && !Path::new(item).is_absolute()) {
            errors.push(ValidationError::WrapItemNotNameOrAbsolutePath { idx, item: item.clone() });
        }
    }
    collapse(errors)
}

/// The include list holds paths. Both lists hold well-formed rules, and no
/// path is in both. A relative rule is joined to the start of its list first,
/// so `/p/src` and `./src` collide. Without a start a relative rule is an error.
fn check_source_rules(sources: &SourceFilter, starts: Starts) -> Result<(), ValidationError> {
    let mut errors = Vec::new();
    let mut paths: [Vec<std::path::PathBuf>; 2] = [Vec::new(), Vec::new()];
    let lists = [
        ("filter.sources.include", &sources.include, true, starts.include),
        ("filter.sources.exclude", &sources.exclude, false, starts.exclude),
    ];
    for (list, (key, items, paths_only, start)) in lists.into_iter().enumerate() {
        for (idx, item) in items.iter().enumerate() {
            if item.is_empty() {
                errors.push(ValidationError::EmptyString { field: format!("{key}[{idx}]") });
                continue;
            }
            let text = match (needs_start(item), start) {
                (false, _) => item.clone(),
                (true, Some(start)) => anchor(item, start),
                (true, None) => {
                    errors.push(ValidationError::RelativeWithoutBase { key, idx, item: item.clone() });
                    continue;
                }
            };
            match SourceRule::parse(&text) {
                Err(error) => errors.push(ValidationError::BadSourcePattern {
                    key,
                    idx,
                    item: item.clone(),
                    message: error.to_string(),
                }),
                Ok(SourceRule::Path(path)) => paths[list].push(path),
                Ok(_) if paths_only => {
                    errors.push(ValidationError::SourceRuleNotPath { key, idx, item: item.clone() });
                }
                Ok(_) => {}
            }
        }
    }
    for path in paths[0].iter().filter(|path| paths[1].contains(path)) {
        errors.push(ValidationError::SourcePathInBothLists { path: path.display().to_string() });
    }
    collapse(errors)
}

fn check_duplicates(fields: &[OutputFields]) -> Result<(), ValidationError> {
    // The closure mutates `seen_fields`, which is intentional: `collect` drives
    // the iterator to completion in order, so each entry is visited exactly once.
    let mut seen_fields = std::collections::HashSet::new();
    let mut errors: Vec<ValidationError> = fields
        .iter()
        .enumerate()
        .filter(|(_, field)| !seen_fields.insert(**field))
        .map(|(idx, _)| ValidationError::DuplicateEntry { field: "filter.duplicates", idx })
        .collect();
    if fields.is_empty() {
        errors.push(ValidationError::EmptyDuplicates);
    }
    if seen_fields.contains(&OutputFields::Command) && seen_fields.contains(&OutputFields::Arguments) {
        errors.push(ValidationError::CommandAndArguments);
    }
    collapse(errors)
}

/// Rejects the settings that read this machine's files to shape an entry.
/// Used when the input comes from another machine.
fn reject_local_file_settings(config: &Main) -> Result<(), ValidationError> {
    let settings = [
        ("entry.paths.directory: canonical", config.entry.paths.directory == PathResolver::Canonical),
        ("entry.paths.file: canonical", config.entry.paths.file == PathResolver::Canonical),
        ("headers.from", config.headers.is_some()),
        (
            "entry.fields.arguments.from_response_files: true",
            config.entry.fields.arguments.from_response_files == Some(true),
        ),
    ];
    let errors = settings
        .iter()
        .filter(|(_, on)| *on)
        .map(|(key, _)| ValidationError::NeedsLocalFiles { key })
        .collect();
    collapse(errors)
}

impl Validator<Paths> for Paths {
    type Error = ValidationError;

    /// Validates the path format configuration according to the rules:
    /// - The relative format is not supported for directory
    /// - When directory is canonical, file can't be absolute
    /// - When directory is absolute, file can't be canonical
    /// - When directory is as-is, file must be as-is too
    fn validate(config: &Paths) -> Result<(), Self::Error> {
        use PathResolver::*;

        match (&config.directory, &config.file) {
            (Relative, _) => Err(ValidationError::PathFormatError {
                message: "The relative format is not supported for entry.paths.directory; use absolute",
            }),
            (Canonical, Absolute) => Err(ValidationError::PathFormatError {
                message: "When directory is canonical, file can't be absolute",
            }),
            (Absolute, Canonical) => Err(ValidationError::PathFormatError {
                message: "When directory is absolute, file can't be canonical",
            }),
            (AsIs, Absolute | Relative | Canonical) => Err(ValidationError::PathFormatError {
                message: "When directory as-is, file should be the same",
            }),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(unix)]
    fn starts_at(start: &Path) -> Starts<'_> {
        Starts { include: Some(start), exclude: Some(start) }
    }

    fn hint(item: &str, family: Option<&str>) -> Hint {
        Hint { match_: item.to_string(), as_: family.map(String::from) }
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn test_check_hints() {
        let cases: Vec<(&str, Vec<Hint>, Option<&str>)> = vec![
            ("none", vec![], None),
            (
                "a name and a missing path",
                vec![hint("my-gcc.sh", Some("gcc")), hint("/nonexistent/cc", Some("clang"))],
                None,
            ),
            ("no family", vec![hint("my-gcc.sh", None)], Some("needs an `as`")),
            (
                "same match twice",
                vec![hint("my-gcc.sh", Some("gcc")), hint("my-gcc.sh", Some("clang"))],
                Some("listed twice"),
            ),
            ("glob in a path", vec![hint("/opt/*/cc", Some("gcc"))], Some("glob characters")),
            ("name pattern", vec![hint("arm-*-gcc", Some("gcc"))], None),
            ("bad name pattern", vec![hint("[abc", Some("gcc"))], Some("not a valid pattern")),
            ("empty match", vec![hint("", Some("gcc"))], Some("empty string")),
        ];

        for (case, hints, expected) in cases {
            let result = check_hints(&hints);

            match (result, expected) {
                (Ok(()), None) => {}
                (Err(error), Some(text)) => {
                    let message = error.to_string();
                    assert!(message.contains(text), "{case}: {message}");
                }
                (other, _) => panic!("{case}: unexpected {other:?}"),
            }
        }
    }

    // Requirements: output-header-entries
    #[test]
    fn test_validate_rejects_headers_without_from() {
        let config = Main { headers: Some(Headers { from: None }), ..Main::default() };

        let result = Main::validate(&config);

        match result {
            Err(ValidationError::HeadersWithoutFrom) => {}
            other => panic!("Expected HeadersWithoutFrom, got: {other:?}"),
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_validate_base_must_be_absolute() {
        let absolute = if cfg!(windows) { r"C:\me\project" } else { "/home/me/project" };
        let cases = [(absolute, true), ("project", false)];

        for (base, ok) in cases {
            let config = Main { base: Some(PathBuf::from(base)), ..Main::default() };

            let result = Main::validate(&config);

            assert_eq!(result.is_ok(), ok, "case: {base}");
        }
    }

    fn intercept_with_socket(dir: Option<&str>, access: Option<SocketAccess>) -> Intercept {
        Intercept {
            socket: Some(Socket { dir: dir.map(std::path::PathBuf::from), access }),
            ..Intercept::default()
        }
    }

    // Requirements: interception-report-channel
    #[test]
    fn test_check_socket() {
        let absent = Intercept::default();
        let empty = intercept_with_socket(None, None);
        let access = intercept_with_socket(None, Some(SocketAccess::All));
        let absolute =
            intercept_with_socket(Some(if cfg!(windows) { "C:\\run\\build" } else { "/run/build" }), None);
        let relative = intercept_with_socket(Some("run/build"), None);
        let cases = [
            ("absent, unix", &absent, true, true),
            ("empty, windows", &empty, false, true),
            ("access, unix", &access, true, true),
            ("access, windows", &access, false, false),
            ("absolute dir, unix", &absolute, true, true),
            ("relative dir, unix", &relative, true, false),
        ];

        for (case, intercept, unix, ok) in cases {
            let result = check_socket(intercept, unix);

            assert_eq!(result.is_ok(), ok, "case: {case}");
        }
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn test_reject_local_file_settings() {
        fn with(edit: impl FnOnce(&mut Main)) -> Main {
            let mut config = Main::default();
            edit(&mut config);
            config
        }

        let cases: Vec<(&str, Main, Vec<&str>)> = vec![
            ("defaults", Main::default(), vec![]),
            (
                "canonical directory",
                with(|c| c.entry.paths.directory = PathResolver::Canonical),
                vec!["entry.paths.directory"],
            ),
            (
                "canonical file",
                with(|c| c.entry.paths.file = PathResolver::Canonical),
                vec!["entry.paths.file"],
            ),
            (
                "headers",
                with(|c| c.headers = Some(Headers { from: Some(HeaderStrategy::Siblings) })),
                vec!["headers"],
            ),
            (
                "response files",
                with(|c| c.entry.fields.arguments.from_response_files = Some(true)),
                vec!["entry.fields.arguments.from_response_files"],
            ),
            ("response files unset", with(|c| c.entry.fields.arguments.from_response_files = None), vec![]),
            (
                "response files off",
                with(|c| c.entry.fields.arguments.from_response_files = Some(false)),
                vec![],
            ),
            (
                "several",
                with(|c| {
                    c.headers = Some(Headers { from: Some(HeaderStrategy::Siblings) });
                    c.entry.fields.arguments.from_response_files = Some(true);
                }),
                vec!["headers", "entry.fields.arguments.from_response_files"],
            ),
        ];

        for (case, config, keys) in cases {
            let result = reject_local_file_settings(&config);

            match (result, keys.is_empty()) {
                (Ok(()), true) => {}
                (Err(error), false) => {
                    let message = error.to_string();
                    for key in keys {
                        assert!(message.contains(key), "{case}: {message}");
                    }
                }
                (other, _) => panic!("{case}: unexpected {other:?}"),
            }
        }
    }

    // Requirements: cli-configuration-file, interception-wrapper-mechanism
    #[test]
    fn test_intercept_wrap_takes_names_and_absolute_paths() {
        let absolute = std::env::temp_dir().join("arm-none-eabi-gcc").display().to_string();
        let config = Main {
            intercept: Intercept {
                wrap: vec!["arm-none-eabi-gcc".to_string(), absolute],
                ..Intercept::default()
            },
            ..Main::default()
        };

        let result = Main::validate(&config);

        assert!(result.is_ok(), "{result:?}");
    }

    // Requirements: cli-configuration-file, interception-wrapper-mechanism
    #[test]
    fn test_intercept_wrap_rejects_relative_paths_and_patterns() {
        let cases = ["./gcc", "tools/gcc", "arm-*-gcc", "gcc?", "[gcc"];

        for item in cases {
            let config = Main {
                intercept: Intercept { wrap: vec![item.to_string()], ..Intercept::default() },
                ..Main::default()
            };

            let result = Main::validate(&config);

            let error = result.expect_err(item);
            let message = error.to_string();
            assert!(message.contains("intercept.wrap[0]") && message.contains(item), "{item}: {message}");
            assert_eq!(error.key(), "intercept.wrap", "case: {item}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_intercept_wrap_rejects_an_empty_item() {
        let config = Main {
            intercept: Intercept { wrap: vec![String::new()], ..Intercept::default() },
            ..Main::default()
        };

        let result = Main::validate(&config);

        let message = result.expect_err("empty").to_string();
        assert!(message.contains("intercept.wrap[0]"), "{message}");
    }

    // Requirements: output-source-filter
    #[test]
    #[cfg(unix)]
    fn test_check_source_rules() {
        fn sources(include: &[&str], exclude: &[&str]) -> SourceFilter {
            SourceFilter {
                include: include.iter().map(|item| item.to_string()).collect(),
                exclude: exclude.iter().map(|item| item.to_string()).collect(),
            }
        }

        let cases: Vec<(&str, SourceFilter, Option<&str>)> = vec![
            ("no rules", sources(&[], &[]), None),
            ("paths", sources(&["/p/src", "/p/src/test/integration"], &["/p/src/test"]), None),
            ("exclude pattern and name", sources(&[], &["moc_*.cpp", "third_party", "**/gen/*.c"]), None),
            ("full-path pattern", sources(&[], &["/p/generated/*.cpp"]), None),
            ("empty include", sources(&[""], &[]), Some("filter.sources.include[0]")),
            ("empty exclude", sources(&[], &["/p", ""]), Some("filter.sources.exclude[1]")),
            (
                "pattern in include",
                sources(&["moc_*.cpp"], &[]),
                Some("filter.sources.include[0]: 'moc_*.cpp'"),
            ),
            (
                "name in include",
                sources(&["third_party"], &[]),
                Some("filter.sources.include[0]: 'third_party'"),
            ),
            ("malformed pattern", sources(&[], &["/p/[abc"]), Some("filter.sources.exclude[0]: '/p/[abc'")),
            ("same path in both", sources(&["/p/src"], &["/p/src/"]), Some("'/p/src'")),
            ("same path after folding", sources(&["/p/src"], &["/p/x/../src"]), Some("'/p/src'")),
            (
                "relative path",
                sources(&["./src"], &[]),
                Some("filter.sources.include[0]: './src' is relative"),
            ),
            (
                "relative exclude",
                sources(&[], &["src/test"]),
                Some("filter.sources.exclude[0]: 'src/test' is relative"),
            ),
            ("dot", sources(&["."], &[]), Some("is relative")),
            ("dot dot", sources(&[], &[".."]), Some("is relative")),
            ("relative pattern with a slash", sources(&[], &["src/*.c"]), Some("'src/*.c' is relative")),
        ];

        for (case, filter, expected) in cases {
            let result = check_source_rules(&filter, Starts::default());

            match (result, expected) {
                (Ok(()), None) => {}
                (Err(error), Some(text)) => {
                    let message = error.to_string();
                    assert!(message.contains(text), "{case}: {message}");
                }
                (other, _) => panic!("{case}: unexpected {other:?}"),
            }
        }
    }

    // Requirements: output-source-filter, cli-configuration-file
    #[test]
    #[cfg(unix)]
    fn test_check_source_rules_with_a_start() {
        fn sources(include: &[&str], exclude: &[&str]) -> SourceFilter {
            SourceFilter {
                include: include.iter().map(|item| item.to_string()).collect(),
                exclude: exclude.iter().map(|item| item.to_string()).collect(),
            }
        }

        let cases: Vec<(&str, SourceFilter, Option<&str>)> = vec![
            ("relative paths", sources(&["./src"], &["src/test", "../lib"]), None),
            ("relative pattern", sources(&[], &["gen/*.c"]), None),
            ("relative include pattern", sources(&["gen/*.c"], &[]), Some("filter.sources.include[0]")),
            ("absolute and relative collide", sources(&["/p/src"], &["./src"]), Some("'/p/src'")),
            ("two relative collide", sources(&["./src"], &["src/"]), Some("'/p/src'")),
        ];

        for (case, filter, expected) in cases {
            let result = check_source_rules(&filter, starts_at(Path::new("/p")));

            match (result, expected) {
                (Ok(()), None) => {}
                (Err(error), Some(text)) => {
                    let message = error.to_string();
                    assert!(message.contains(text), "{case}: {message}");
                }
                (other, _) => panic!("{case}: unexpected {other:?}"),
            }
        }
    }

    // Requirements: output-source-filter, cli-configuration-file
    #[test]
    #[cfg(unix)]
    fn test_check_source_rules_with_glob_characters_in_the_start() {
        let filter =
            SourceFilter { include: vec!["./src".to_string()], exclude: vec!["./src/test".to_string()] };

        let result = check_source_rules(&filter, starts_at(Path::new("/tmp/p[1]")));

        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_validate_duplicates_no_duplicates() {
        let fields = [OutputFields::File, OutputFields::Arguments, OutputFields::Directory];

        let result = check_duplicates(&fields);

        assert!(result.is_ok());
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_validate_duplicates_with_duplicates() {
        let fields = [OutputFields::File, OutputFields::Arguments, OutputFields::File];

        let result = check_duplicates(&fields);

        match result.unwrap_err() {
            ValidationError::DuplicateEntry { field, idx } => {
                assert_eq!(field, "filter.duplicates");
                assert_eq!(idx, 2);
            }
            _ => panic!("Expected DuplicateEntry validation error"),
        }
    }

    // Requirements: cli-configuration-file, output-duplicate-detection
    #[test]
    fn test_validate_duplicates_rejects_empty_and_command_with_arguments() {
        let cases: [(&str, Vec<OutputFields>, &str); 2] = [
            ("empty", vec![], "is empty"),
            ("both", vec![OutputFields::Command, OutputFields::Arguments], "both command and arguments"),
        ];

        for (case, fields, text) in cases {
            let result = check_duplicates(&fields);

            let message = result.expect_err(case).to_string();
            assert!(message.contains(text), "{case}: {message}");
        }
    }

    #[test]
    fn test_validate_duplicates_multiple_duplicates() {
        let fields = [
            OutputFields::File,
            OutputFields::Arguments,
            OutputFields::File,
            OutputFields::Directory,
            OutputFields::Arguments,
        ];

        let result = check_duplicates(&fields);

        match result.unwrap_err() {
            ValidationError::Multiple { errors } => {
                assert_eq!(errors.len(), 2);
            }
            _ => panic!("Expected multiple validation errors"),
        }
    }

    #[test]
    fn test_validate_paths_success() {
        let valid_configs = vec![
            Paths { directory: PathResolver::AsIs, file: PathResolver::AsIs },
            Paths { directory: PathResolver::Canonical, file: PathResolver::Relative },
            Paths { directory: PathResolver::Absolute, file: PathResolver::Relative },
            Paths { directory: PathResolver::Absolute, file: PathResolver::Absolute },
        ];

        for config in valid_configs {
            assert!(Paths::validate(&config).is_ok(), "Config should be valid: {:?}", config);
        }
    }

    // Requirements: output-path-format
    #[test]
    fn test_validate_paths_failures() {
        let invalid_configs = vec![
            (
                Paths { directory: PathResolver::Relative, file: PathResolver::AsIs },
                "The relative format is not supported for entry.paths.directory; use absolute",
            ),
            (
                Paths { directory: PathResolver::Relative, file: PathResolver::Relative },
                "The relative format is not supported for entry.paths.directory; use absolute",
            ),
            (
                Paths { directory: PathResolver::Canonical, file: PathResolver::Absolute },
                "When directory is canonical, file can't be absolute",
            ),
            (
                Paths { directory: PathResolver::Absolute, file: PathResolver::Canonical },
                "When directory is absolute, file can't be canonical",
            ),
            (
                Paths { directory: PathResolver::AsIs, file: PathResolver::Canonical },
                "When directory as-is, file should be the same",
            ),
        ];

        for (config, expected_error) in invalid_configs {
            let result = Paths::validate(&config);
            assert!(result.is_err(), "Config should be invalid: {:?}", config);
            if let Err(ValidationError::PathFormatError { message }) = result {
                assert_eq!(message, expected_error);
            } else {
                panic!("Expected PathFormatError, got: {:?}", result);
            }
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    #[cfg(unix)]
    fn test_check_source_rules_starts_each_list_on_its_own() {
        let filter = SourceFilter { include: vec!["./src".to_string()], exclude: vec!["./src".to_string()] };
        let apart = Starts { include: Some(Path::new("/a")), exclude: Some(Path::new("/b")) };
        let together = starts_at(Path::new("/a"));

        let separate = check_source_rules(&filter, apart);
        let same = check_source_rules(&filter, together);

        assert!(separate.is_ok(), "{separate:?}");
        assert!(same.unwrap_err().to_string().contains("'/a/src'"));
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_error_key_names_the_setting() {
        let cases = vec![
            (ValidationError::BaseNotAbsolute { path: ".".into() }, "base"),
            (ValidationError::EmptyDuplicates, "filter.duplicates"),
            (
                ValidationError::EmptyString { field: "filter.sources.exclude[2]".into() },
                "filter.sources.exclude[2]",
            ),
            (ValidationError::DuplicateHint { idx: 1, item: "a".into() }, "recognize"),
            (
                ValidationError::RelativeWithoutBase {
                    key: "filter.sources.include",
                    idx: 0,
                    item: "a".into(),
                },
                "filter.sources.include",
            ),
            (ValidationError::WrapItemNotNameOrAbsolutePath { idx: 0, item: "a".into() }, "intercept.wrap"),
            (ValidationError::NeedsLocalFiles { key: "entry.paths.file: canonical" }, "entry.paths.file"),
            (ValidationError::HeadersWithoutFrom, "headers"),
        ];

        for (error, expected) in cases {
            let result = error.key();

            assert_eq!(result, expected, "case: {error}");
        }
    }
}
