// SPDX-License-Identifier: GPL-3.0-or-later

use super::types::*;
use thiserror::Error;

/// Trait for validating configuration objects
pub(super) trait Validator<T> {
    type Error: std::error::Error;

    fn validate(config: &T) -> Result<(), Self::Error>;
}

/// Validation errors for configuration
#[derive(Debug, Error)]
pub enum ValidationError {
    #[error("Empty string value for field '{field}'")]
    EmptyString { field: String },
    #[error("Path does not exist: '{path}'")]
    PathNotFound { path: String },
    #[error("Duplicate {field} entry at: {idx}")]
    DuplicateEntry { field: &'static str, idx: usize },
    #[error("Setting {key} needs files on this machine; it cannot be used with --no-local-lookups")]
    NeedsLocalFiles { key: &'static str },
    #[error("Setting intercept.socket is not supported on this platform")]
    SocketUnsupported,
    #[error("Setting intercept.socket.dir must be an absolute path: '{path}'")]
    SocketDirNotAbsolute { path: String },
    #[error("Path format error: {message}")]
    PathFormatError { message: &'static str },
    #[error("Invalid glob pattern for field '{field}': {message}")]
    InvalidPattern { field: String, message: String },
    #[error("{}", errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    Multiple { errors: Vec<ValidationError> },
}

/// Validates a loaded configuration. With `local_lookups` off (the input
/// comes from another machine) the compiler paths need not exist, and the
/// settings that read this machine's files are rejected instead. All
/// problems are reported together.
pub(super) fn validate_loaded(config: &Main, local_lookups: bool) -> Result<(), ValidationError> {
    let mut errors = Vec::new();
    if local_lookups {
        extend_with(&mut errors, check_compiler_paths(config));
    } else {
        extend_with(&mut errors, reject_local_file_settings(config));
    }
    extend_with(&mut errors, Main::validate(config));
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
        let mut errors = Vec::new();

        // Check for duplicate compiler paths
        let mut seen_paths = std::collections::HashSet::new();
        for (idx, compiler) in config.compilers.iter().enumerate() {
            if !seen_paths.insert(&compiler.path) {
                errors.push(ValidationError::DuplicateEntry { field: "compiler", idx });
            }
        }

        extend_with(&mut errors, check_socket(&config.intercept, cfg!(unix)));
        extend_with(&mut errors, SourceFilter::validate(&config.sources));
        extend_with(&mut errors, DuplicateFilter::validate(&config.duplicates));
        extend_with(&mut errors, PathFormat::validate(&config.format.paths));

        collapse(errors)
    }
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

/// Every configured compiler path must exist on this machine. Skipped when
/// the input comes from another machine.
fn check_compiler_paths(config: &Main) -> Result<(), ValidationError> {
    let errors = config
        .compilers
        .iter()
        .filter(|compiler| !compiler.path.exists())
        .map(|compiler| ValidationError::PathNotFound { path: compiler.path.display().to_string() })
        .collect();
    collapse(errors)
}

/// Rejects the settings that read this machine's files to shape an entry.
/// Used when the input comes from another machine.
fn reject_local_file_settings(config: &Main) -> Result<(), ValidationError> {
    let settings = [
        ("format.paths.directory: canonical", config.format.paths.directory == PathResolver::Canonical),
        ("format.paths.file: canonical", config.format.paths.file == PathResolver::Canonical),
        ("headers.enabled: true", config.headers.enabled),
        (
            "format.arguments.from_response_files: true",
            config.format.arguments.from_response_files == Some(true),
        ),
    ];
    let errors = settings
        .iter()
        .filter(|(_, on)| *on)
        .map(|(key, _)| ValidationError::NeedsLocalFiles { key })
        .collect();
    collapse(errors)
}

impl Validator<SourceFilter> for SourceFilter {
    type Error = ValidationError;

    fn validate(config: &SourceFilter) -> Result<(), Self::Error> {
        let mut errors: Vec<ValidationError> = config
            .directories
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.path.as_os_str().is_empty())
            .map(|(idx, _)| ValidationError::EmptyString {
                field: format!("sources.directories[{}].path", idx),
            })
            .collect();

        for (idx, rule) in config.files.iter().enumerate() {
            if rule.pattern.is_empty() {
                errors
                    .push(ValidationError::EmptyString { field: format!("sources.files[{}].pattern", idx) });
                continue;
            }
            if let Err(source) = glob::Pattern::new(&rule.pattern) {
                errors.push(ValidationError::InvalidPattern {
                    field: format!("sources.files[{}].pattern", idx),
                    message: source.to_string(),
                });
            }
        }

        collapse(errors)
    }
}

impl Validator<DuplicateFilter> for DuplicateFilter {
    type Error = ValidationError;

    fn validate(config: &DuplicateFilter) -> Result<(), Self::Error> {
        // The closure mutates `seen_fields`, which is intentional: `collect` drives
        // the iterator to completion in order, so each entry is visited exactly once.
        let mut seen_fields = std::collections::HashSet::new();
        let errors = config
            .match_on
            .iter()
            .enumerate()
            .filter(|(_, field)| !seen_fields.insert(*field))
            .map(|(idx, _)| ValidationError::DuplicateEntry { field: "duplicates.match_on", idx })
            .collect();
        collapse(errors)
    }
}

impl Validator<PathFormat> for PathFormat {
    type Error = ValidationError;

    /// Validates the path format configuration according to the rules:
    /// - The relative format is not supported for directory
    /// - When directory is canonical, file can't be absolute
    /// - When directory is absolute, file can't be canonical
    /// - When directory is as-is, file must be as-is too
    fn validate(config: &PathFormat) -> Result<(), Self::Error> {
        use PathResolver::*;

        match (&config.directory, &config.file) {
            (Relative, _) => Err(ValidationError::PathFormatError {
                message: "The relative format is not supported for format.paths.directory; use absolute",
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

    fn main_with_compiler(path: &str, ignore: bool) -> Main {
        let compiler = Compiler { path: PathBuf::from(path), as_: Some("gcc".to_string()), ignore };
        Main { compilers: vec![compiler], ..Main::default() }
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn test_check_compiler_paths_rejects_missing_path() {
        let config = main_with_compiler("/nonexistent/compiler", false);

        let result = check_compiler_paths(&config);

        match result {
            Err(ValidationError::PathNotFound { path }) => assert_eq!(path, "/nonexistent/compiler"),
            other => panic!("Expected PathNotFound validation error, got: {other:?}"),
        }
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn test_validate_rejects_a_duplicate_compiler_path() {
        let mut config = main_with_compiler("/opt/toolchain/cc", false);
        config.compilers.extend(main_with_compiler("/opt/toolchain/cc", true).compilers);

        let result = Main::validate(&config);

        match result {
            Err(ValidationError::DuplicateEntry { field: "compiler", idx: 1 }) => {}
            other => panic!("Expected a duplicate compiler entry at 1, got: {other:?}"),
        }
    }

    #[test]
    fn test_validate_does_not_check_compiler_paths() {
        let cases = [("an active entry", false), ("an ignored entry", true)];

        for (case, ignore) in cases {
            let config = main_with_compiler("/nonexistent/compiler", ignore);

            let result = Main::validate(&config);

            assert!(result.is_ok(), "{case}: {result:?}");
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
                with(|c| c.format.paths.directory = PathResolver::Canonical),
                vec!["format.paths.directory"],
            ),
            (
                "canonical file",
                with(|c| c.format.paths.file = PathResolver::Canonical),
                vec!["format.paths.file"],
            ),
            ("headers", with(|c| c.headers.enabled = true), vec!["headers.enabled"]),
            (
                "response files",
                with(|c| c.format.arguments.from_response_files = Some(true)),
                vec!["format.arguments.from_response_files"],
            ),
            ("response files unset", with(|c| c.format.arguments.from_response_files = None), vec![]),
            ("response files off", with(|c| c.format.arguments.from_response_files = Some(false)), vec![]),
            (
                "several",
                with(|c| {
                    c.headers.enabled = true;
                    c.format.arguments.from_response_files = Some(true);
                }),
                vec!["headers.enabled", "format.arguments.from_response_files"],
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

    // Requirements: output-source-directory-filter
    #[test]
    fn test_validate_source_filter_empty_paths() {
        let config = SourceFilter {
            only_existing_files: true,
            directories: vec![
                DirectoryRule { path: PathBuf::from("valid/path"), action: DirectoryAction::Include },
                DirectoryRule { path: PathBuf::from(""), action: DirectoryAction::Exclude },
            ],
            files: vec![],
        };

        let result = SourceFilter::validate(&config);
        assert!(result.is_err());

        match result.unwrap_err() {
            ValidationError::EmptyString { field } => {
                assert_eq!(field, "sources.directories[1].path");
            }
            _ => panic!("Expected empty string validation error"),
        }
    }

    #[test]
    fn test_validate_source_filter_multiple_empty_paths() {
        let config = SourceFilter {
            only_existing_files: true,
            directories: vec![
                DirectoryRule { path: PathBuf::from(""), action: DirectoryAction::Include },
                DirectoryRule { path: PathBuf::from("valid/path"), action: DirectoryAction::Exclude },
                DirectoryRule { path: PathBuf::from(""), action: DirectoryAction::Include },
            ],
            files: vec![],
        };

        let result = SourceFilter::validate(&config);
        assert!(result.is_err());

        match result.unwrap_err() {
            ValidationError::Multiple { errors } => {
                assert_eq!(errors.len(), 2);
            }
            _ => panic!("Expected multiple validation errors"),
        }
    }

    #[test]
    fn test_validate_source_filter_valid_config() {
        let config = SourceFilter {
            only_existing_files: true,
            directories: vec![
                DirectoryRule { path: PathBuf::from("/usr/include"), action: DirectoryAction::Exclude },
                DirectoryRule { path: PathBuf::from("src"), action: DirectoryAction::Include },
            ],
            files: vec![],
        };

        let result = SourceFilter::validate(&config);
        assert!(result.is_ok());
    }

    // Requirements: output-generated-file-filter
    #[test]
    fn test_validate_source_filter_valid_file_rules() {
        let config = SourceFilter {
            only_existing_files: true,
            directories: vec![],
            files: vec![
                FileRule { pattern: "moc_*.cpp".to_string(), action: DirectoryAction::Exclude },
                FileRule { pattern: "generated/*.pb.cc".to_string(), action: DirectoryAction::Exclude },
            ],
        };

        let result = SourceFilter::validate(&config);
        assert!(result.is_ok());
    }

    // Requirements: output-generated-file-filter
    #[test]
    fn test_validate_source_filter_empty_pattern() {
        let config = SourceFilter {
            only_existing_files: true,
            directories: vec![],
            files: vec![FileRule { pattern: String::new(), action: DirectoryAction::Exclude }],
        };

        let result = SourceFilter::validate(&config);
        assert!(result.is_err());

        match result.unwrap_err() {
            ValidationError::EmptyString { field } => {
                assert_eq!(field, "sources.files[0].pattern");
            }
            other => panic!("Expected EmptyString validation error, got: {:?}", other),
        }
    }

    // Requirements: output-generated-file-filter
    #[test]
    fn test_validate_source_filter_invalid_pattern() {
        let config = SourceFilter {
            only_existing_files: true,
            directories: vec![],
            files: vec![FileRule { pattern: "moc_[.cpp".to_string(), action: DirectoryAction::Exclude }],
        };

        let result = SourceFilter::validate(&config);
        assert!(result.is_err());

        match result.unwrap_err() {
            ValidationError::InvalidPattern { field, .. } => {
                assert_eq!(field, "sources.files[0].pattern");
            }
            other => panic!("Expected InvalidPattern validation error, got: {:?}", other),
        }
    }

    #[test]
    fn test_validate_source_filter_empty_directories() {
        let config = SourceFilter { only_existing_files: true, directories: vec![], files: vec![] };

        let result = SourceFilter::validate(&config);
        assert!(result.is_ok());
    }

    #[test]
    fn test_validate_duplicate_filter_no_duplicates() {
        let config = DuplicateFilter {
            match_on: vec![OutputFields::File, OutputFields::Arguments, OutputFields::Directory],
        };

        let result = DuplicateFilter::validate(&config);
        assert!(result.is_ok());
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_validate_duplicate_filter_with_duplicates() {
        let config = DuplicateFilter {
            match_on: vec![OutputFields::File, OutputFields::Arguments, OutputFields::File],
        };

        let result = DuplicateFilter::validate(&config);
        assert!(result.is_err());

        match result.unwrap_err() {
            ValidationError::DuplicateEntry { field, idx } => {
                assert_eq!(field, "duplicates.match_on");
                assert_eq!(idx, 2);
            }
            _ => panic!("Expected DuplicateEntry validation error"),
        }
    }

    #[test]
    fn test_validate_duplicate_filter_multiple_duplicates() {
        let config = DuplicateFilter {
            match_on: vec![
                OutputFields::File,
                OutputFields::Arguments,
                OutputFields::File,
                OutputFields::Directory,
                OutputFields::Arguments,
            ],
        };

        let result = DuplicateFilter::validate(&config);
        assert!(result.is_err());

        match result.unwrap_err() {
            ValidationError::Multiple { errors } => {
                assert_eq!(errors.len(), 2);
            }
            _ => panic!("Expected multiple validation errors"),
        }
    }

    #[test]
    fn test_validate_duplicate_filter_empty_match_on() {
        let config = DuplicateFilter { match_on: vec![] };

        let result = DuplicateFilter::validate(&config);
        assert!(result.is_ok());
    }

    #[test]
    fn test_validate_path_format_success() {
        let valid_configs = vec![
            PathFormat { directory: PathResolver::AsIs, file: PathResolver::AsIs },
            PathFormat { directory: PathResolver::Canonical, file: PathResolver::Relative },
            PathFormat { directory: PathResolver::Absolute, file: PathResolver::Relative },
            PathFormat { directory: PathResolver::Absolute, file: PathResolver::Absolute },
        ];

        for config in valid_configs {
            assert!(PathFormat::validate(&config).is_ok(), "Config should be valid: {:?}", config);
        }
    }

    // Requirements: output-path-format
    #[test]
    fn test_validate_path_format_failures() {
        let invalid_configs = vec![
            (
                PathFormat { directory: PathResolver::Relative, file: PathResolver::AsIs },
                "The relative format is not supported for format.paths.directory; use absolute",
            ),
            (
                PathFormat { directory: PathResolver::Relative, file: PathResolver::Relative },
                "The relative format is not supported for format.paths.directory; use absolute",
            ),
            (
                PathFormat { directory: PathResolver::Relative, file: PathResolver::Absolute },
                "The relative format is not supported for format.paths.directory; use absolute",
            ),
            (
                PathFormat { directory: PathResolver::Relative, file: PathResolver::Canonical },
                "The relative format is not supported for format.paths.directory; use absolute",
            ),
            (
                PathFormat { directory: PathResolver::Canonical, file: PathResolver::Absolute },
                "When directory is canonical, file can't be absolute",
            ),
            (
                PathFormat { directory: PathResolver::Absolute, file: PathResolver::Canonical },
                "When directory is absolute, file can't be canonical",
            ),
            (
                PathFormat { directory: PathResolver::AsIs, file: PathResolver::Canonical },
                "When directory as-is, file should be the same",
            ),
        ];

        for (config, expected_error) in invalid_configs {
            let result = PathFormat::validate(&config);
            assert!(result.is_err(), "Config should be invalid: {:?}", config);
            if let Err(ValidationError::PathFormatError { message }) = result {
                assert_eq!(message, expected_error);
            } else {
                panic!("Expected PathFormatError, got: {:?}", result);
            }
        }
    }
}
