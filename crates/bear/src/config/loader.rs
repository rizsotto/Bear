// SPDX-License-Identifier: GPL-3.0-or-later

use super::Main;
use super::validation::validate_loaded;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub struct Loader {}

impl Loader {
    /// Loads the configuration from the specified file or the default locations.
    ///
    /// If the configuration file is specified, it will be used. Otherwise, the default locations
    /// will be searched for the configuration file. If the configuration file is not found, the
    /// default configuration will be returned.
    ///
    /// With `local_lookups` off (the input comes from another machine) the
    /// configured compiler paths need not exist, and the settings that read
    /// this machine's files are rejected.
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    pub fn load(
        context: &intercept_supervisor::context::Context,
        filename: &Option<String>,
        local_lookups: bool,
    ) -> Result<Main, ConfigError> {
        if let Some(path) = filename {
            // If the configuration file is specified, use it.
            Self::from_file(Path::new(path), local_lookups)
        } else {
            // Otherwise, try to find the configuration file in the default locations.
            let locations = Self::file_locations(context);
            for location in locations {
                log::debug!("Checking configuration file: {}", location.display());
                if location.exists() {
                    return Self::from_file(location.as_path(), local_lookups);
                }
            }
            // If the configuration file is not found, return the default configuration.
            log::debug!("Configuration file not found. Using the default configuration.");
            Ok(Main::default())
        }
    }

    /// The default locations searched for the configuration file.
    ///
    /// The search order is:
    /// - the current working directory
    /// - on Unix:
    ///   - `$XDG_CONFIG_HOME` if set, else `$HOME/.config`
    ///   - `<above>/Bear/`
    /// - on Windows:
    ///   - `%LOCALAPPDATA%`
    ///   - `%LOCALAPPDATA%\Bear`
    ///   - `%APPDATA%`
    ///   - `%APPDATA%\Bear`
    ///
    /// Each directory is probed for a `bear.yml` file. The first existing file
    /// is used; remaining locations are not consulted.
    fn file_locations(context: &intercept_supervisor::context::Context) -> Vec<PathBuf> {
        let mut locations: Vec<PathBuf> = Vec::new();

        locations.push(context.current_directory.clone().join("bear.yml"));

        #[cfg(unix)]
        {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .filter(|v| !v.is_empty())
                        .map(|home| PathBuf::from(home).join(".config"))
                });
            if let Some(dir) = base {
                locations.push(dir.join("bear.yml"));
                locations.push(dir.join("Bear").join("bear.yml"));
            }
        }

        #[cfg(windows)]
        {
            for var in &["LOCALAPPDATA", "APPDATA"] {
                if let Some(value) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                    let dir = PathBuf::from(value);
                    locations.push(dir.join("bear.yml"));
                    locations.push(dir.join("Bear").join("bear.yml"));
                }
            }
        }

        // Drop adjacent duplicates (e.g. when $XDG_CONFIG_HOME == $HOME/.config).
        locations.dedup();
        locations
    }

    /// Loads the configuration from the specified file.
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    pub fn from_file(path: &Path, local_lookups: bool) -> Result<Main, ConfigError> {
        log::info!("Loading configuration file: {}", path.display());

        let reader = OpenOptions::new()
            .read(true)
            .open(path)
            .map_err(|source| ConfigError::FileAccess { path: path.to_path_buf(), source })?;

        let content: Main = Self::from_reader(reader)
            .map_err(|source| ConfigError::ParseError { path: path.to_path_buf(), source })?;

        // Validate the loaded configuration
        validate_loaded(&content, local_lookups)
            .map_err(|source| ConfigError::ValidationError { path: path.to_path_buf(), source })?;

        Ok(content)
    }

    /// Define the deserialization format of the config file.
    pub(crate) fn from_reader<R, T>(rdr: R) -> Result<T, serde_saphyr::Error>
    where
        R: std::io::Read,
        T: serde::de::DeserializeOwned,
    {
        serde_saphyr::from_reader(rdr)
    }
}

/// Renders a parse error without the source snippet, which would spread one
/// diagnostic over several lines.
fn one_line(error: &serde_saphyr::Error) -> String {
    let mut options = serde_saphyr::RenderOptions::default();
    options.snippets = serde_saphyr::SnippetMode::Off;
    error.render_with_options(options)
}

/// Represents all possible configuration-related errors.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Error when opening or reading a configuration file.
    #[error("cannot read {path}: {source}", path = path.display())]
    FileAccess {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// Error when parsing the configuration file format.
    #[error("cannot parse {path}: {}", one_line(source), path = path.display())]
    ParseError {
        path: PathBuf,
        #[source]
        source: serde_saphyr::Error,
    },
    /// Error when the schema version is not supported.
    #[error("Unsupported schema version: {found}. Expected: {expected}")]
    UnsupportedSchema { found: String, expected: String },
    /// Error when configuration validation fails.
    #[error("invalid configuration in {path}: {source}", path = path.display())]
    ValidationError {
        path: PathBuf,
        #[source]
        source: crate::config::validation::ValidationError,
    },
}

#[cfg(test)]
mod test {

    use super::super::*;
    use super::*;
    use std::fs;

    // Requirements: output-generated-file-filter
    #[test]
    fn test_wrapper_config() {
        let content: &[u8] = br#"
            schema: 4.2

            intercept:
                mode: wrapper

            compilers:
              - path: /usr/local/bin/cc
                as: gcc
              - path: /usr/bin/cc
                ignore: true
              - path: /usr/bin/clang++
                flags:
                    add: ["-I/opt/MPI/include"]
                    remove: ["-Wall"]

            sources:
                directories:
                  - path: "/opt/project/sources"
                    action: include
                  - path: "/opt/project/tests"
                    action: exclude
                files:
                  - pattern: "moc_*.cpp"
                    action: exclude

            duplicates:
                match_on: [file, directory]

            format:
                paths:
                    directory: canonical
                    file: canonical
                entries:
                    use_array_format: true
                    include_output_field: true
            "#;

        let result = Loader::from_reader(content).unwrap();

        let expected = Main {
            schema: String::from("4.2"),
            intercept: Intercept { mode: InterceptMode::Wrapper, socket: None },
            compilers: vec![
                Compiler {
                    path: PathBuf::from("/usr/local/bin/cc"),
                    as_: Some(String::from("gcc")),
                    ignore: false,
                },
                Compiler { path: PathBuf::from("/usr/bin/cc"), as_: None, ignore: true },
                Compiler { path: PathBuf::from("/usr/bin/clang++"), as_: None, ignore: false },
            ],
            sources: SourceFilter {
                only_existing_files: true,
                directories: vec![
                    DirectoryRule {
                        path: PathBuf::from("/opt/project/sources"),
                        action: DirectoryAction::Include,
                    },
                    DirectoryRule {
                        path: PathBuf::from("/opt/project/tests"),
                        action: DirectoryAction::Exclude,
                    },
                ],
                files: vec![FileRule {
                    pattern: String::from("moc_*.cpp"),
                    action: DirectoryAction::Exclude,
                }],
            },
            duplicates: DuplicateFilter { match_on: vec![OutputFields::File, OutputFields::Directory] },
            format: Format {
                paths: PathFormat { directory: PathResolver::Canonical, file: PathResolver::Canonical },
                entries: EntryFormat { use_array_format: true, include_output_field: true },
                arguments: ArgumentsFormat::default(),
            },
            headers: Headers::default(),
        };

        assert_eq!(expected, result);
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_incomplete_wrapper_config() {
        let content: &[u8] = br#"
            schema: 4.2

            intercept:
              mode: wrapper

            format:
              paths:
                directory: as-is
                file: as-is
            "#;

        let result = Loader::from_reader(content).unwrap();

        let expected = Main {
            schema: String::from("4.2"),
            intercept: Intercept { mode: InterceptMode::Wrapper, socket: None },
            compilers: vec![],
            sources: SourceFilter { only_existing_files: true, directories: vec![], files: vec![] },
            duplicates: DuplicateFilter { match_on: vec![OutputFields::Directory, OutputFields::File] },
            format: Format {
                paths: PathFormat { directory: PathResolver::AsIs, file: PathResolver::AsIs },
                entries: EntryFormat { use_array_format: true, include_output_field: true },
                arguments: ArgumentsFormat::default(),
            },
            headers: Headers::default(),
        };

        assert_eq!(expected, result);
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_incomplete_preload_config() {
        let content: &[u8] = br#"
            schema: 4.2

            intercept:
              mode: preload
            format:
              paths:
                directory: absolute
                file: absolute
            "#;

        let result = Loader::from_reader(content).unwrap();

        let expected = Main {
            schema: String::from("4.2"),
            intercept: Intercept { mode: InterceptMode::Preload, socket: None },
            compilers: vec![],
            sources: SourceFilter { only_existing_files: true, directories: vec![], files: vec![] },
            duplicates: DuplicateFilter { match_on: vec![OutputFields::Directory, OutputFields::File] },
            format: Format {
                paths: PathFormat { directory: PathResolver::Absolute, file: PathResolver::Absolute },
                entries: EntryFormat { use_array_format: true, include_output_field: true },
                arguments: ArgumentsFormat::default(),
            },
            headers: Headers::default(),
        };

        assert_eq!(expected, result);
    }

    // Requirements: output-header-entries
    #[test]
    fn test_header_entries_config_round_trips_through_loader() {
        let content: &[u8] = br#"
            schema: 4.2

            intercept:
                mode: wrapper

            headers:
                enabled: true
                strategy: dependency-files
            "#;

        let result = Loader::from_reader(content).unwrap();

        let expected = Main {
            schema: String::from("4.2"),
            intercept: Intercept { mode: InterceptMode::Wrapper, socket: None },
            compilers: vec![],
            sources: SourceFilter::default(),
            duplicates: DuplicateFilter::default(),
            format: Format::default(),
            headers: Headers { enabled: true, strategy: HeaderStrategy::DependencyFiles },
        };

        assert_eq!(expected, result);
    }

    // Requirements: output-missing-source-filter
    #[test]
    fn test_only_existing_files_key() {
        let cases: Vec<(&str, bool)> = vec![
            ("schema: 4.2\n", true),
            ("schema: 4.2\nsources:\n  directories: []\n", true),
            ("schema: 4.2\nsources:\n  only_existing_files: true\n", true),
            ("schema: 4.2\nsources:\n  only_existing_files: false\n", false),
        ];

        for (content, expected) in cases {
            let result: Main = Loader::from_reader(content.as_bytes()).unwrap();

            assert_eq!(result.sources.only_existing_files, expected, "content: {content:?}");
        }
    }

    #[test]
    fn test_response_file_inlining_parses_unset_false_and_true() {
        let cases = [
            ("schema: \"4.2\"\n", None),
            ("schema: \"4.2\"\nformat:\n  arguments:\n    from_response_files: false\n", Some(false)),
            ("schema: \"4.2\"\nformat:\n  arguments:\n    from_response_files: true\n", Some(true)),
        ];

        for (yaml, expected) in cases {
            let result: Main = Loader::from_reader(yaml.as_bytes()).unwrap();

            assert_eq!(result.format.arguments.from_response_files, expected, "yaml: {yaml:?}");
        }
        assert_eq!(Main::default().format.arguments.from_response_files, None);
    }

    #[test]
    fn test_default_config() {
        let result = Main::default();

        let expected = Main {
            schema: String::from("4.2"),
            intercept: Intercept::default(),
            compilers: vec![],
            sources: SourceFilter::default(),
            duplicates: DuplicateFilter::default(),
            format: Format::default(),
            headers: Headers::default(),
        };

        assert_eq!(expected, result);
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_default_duplicate_filter_matches_directory_and_file_only() {
        let result = DuplicateFilter::default();

        assert_eq!(result.match_on, vec![OutputFields::Directory, OutputFields::File]);
    }

    #[test]
    fn test_invalid_schema_version() {
        let content: &[u8] = br#"
            schema: 3.0

            intercept:
              mode: wrapper
              directory: /tmp
            "#;

        let result: Result<Main, serde_saphyr::Error> = Loader::from_reader(content);

        assert!(result.is_err());

        let message = result.unwrap_err().to_string();
        assert!(
            message.contains("Unsupported schema version: 3.0. Expected: 4.2"),
            "unexpected error message: {message}"
        );
    }

    #[test]
    fn test_failing_config() {
        let content: &[u8] = br#"{
                "output": {
                    "format": {
                        "command_as_array": false
                    },
                    "content": {
                        "duplicates": "files"
                    }
                }
            }"#;

        let result: Result<Main, serde_saphyr::Error> = Loader::from_reader(content);

        assert!(result.is_err());
    }

    #[test]
    fn test_validation_error_on_invalid_config() {
        use tempfile;

        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("bear.yml");

        let invalid_config = r#"
            schema: "4.2"

            intercept:
                mode: wrapper
                path: /nonexistent/wrapper/path
                directory: /nonexistent/directory

            compilers:
              - path: /nonexistent/compiler
                as: "invalid_compiler_type"
            "#;

        fs::write(&config_file, invalid_config).unwrap();

        // The `as:` spelling is not the schema layer's business: this config
        // fails because the compiler path does not exist. The unknown
        // spelling is caught later, in `Mode::configure` (see
        // `configure_rejects_an_unknown_compiler_as_spelling`).
        let result = Loader::from_file(&config_file, true);
        assert!(result.is_err());

        match result.unwrap_err() {
            ConfigError::ValidationError { source, .. } => {
                let error_msg = source.to_string();
                assert!(error_msg.contains("/nonexistent/compiler"), "message: {error_msg}");
            }
            other => panic!("Expected ValidationError for the missing compiler path, got: {:?}", other),
        }
    }

    #[test]
    fn test_compiler_config_with_type_hints() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("bear.yml");

        // Create temporary compiler files for validation
        let gcc_wrapper = temp_dir.path().join("custom-gcc-wrapper");
        let clang_wrapper = temp_dir.path().join("custom-clang");
        let fortran_wrapper = temp_dir.path().join("my-fortran");
        let intel_wrapper = temp_dir.path().join("ifort-wrapper");
        let cray_wrapper = temp_dir.path().join("ftn-wrapper");

        fs::write(&gcc_wrapper, "#!/bin/sh\necho gcc wrapper").unwrap();
        fs::write(&clang_wrapper, "#!/bin/sh\necho clang wrapper").unwrap();
        fs::write(&fortran_wrapper, "#!/bin/sh\necho fortran wrapper").unwrap();
        fs::write(&intel_wrapper, "#!/bin/sh\necho intel wrapper").unwrap();
        fs::write(&cray_wrapper, "#!/bin/sh\necho cray wrapper").unwrap();

        // Create wrapper executable and directory for validation
        let wrapper_dir = temp_dir.path().join("wrapper");
        std::fs::create_dir(&wrapper_dir).unwrap();
        let wrapper_exe = wrapper_dir.join("wrapper");
        fs::write(&wrapper_exe, "#!/bin/sh\necho wrapper").unwrap();

        let config_with_hints = format!(
            r#"
                schema: "4.2"

                intercept:
                    mode: wrapper
                    path: {}
                    directory: {}

                compilers:
                  - path: {}
                    as: "gcc"
                  - path: {}
                    as: "clang"
                  - path: {}
                    as: "flang"
                  - path: {}
                    as: "intel_fortran"
                  - path: {}
                    as: "cray_fortran"
                "#,
            wrapper_exe.display(),
            wrapper_dir.display(),
            gcc_wrapper.display(),
            clang_wrapper.display(),
            fortran_wrapper.display(),
            intel_wrapper.display(),
            cray_wrapper.display()
        );

        fs::write(&config_file, config_with_hints).unwrap();

        let result = Loader::from_file(&config_file, true);

        assert!(result.is_ok());

        let config = result.unwrap();
        assert_eq!(config.compilers.len(), 5);

        // Verify compiler type hints are kept verbatim
        assert_eq!(config.compilers[0].as_.as_deref(), Some("gcc"));
        assert_eq!(config.compilers[1].as_.as_deref(), Some("clang"));
        assert_eq!(config.compilers[2].as_.as_deref(), Some("flang"));
        assert_eq!(config.compilers[3].as_.as_deref(), Some("intel_fortran"));
        assert_eq!(config.compilers[4].as_.as_deref(), Some("cray_fortran"));
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn test_local_lookups_off_skips_compiler_path_check() {
        let cases = [
            ("an active entry", "- path: /nonexistent/cc\n    as: gcc\n"),
            ("an ignored entry", "- path: /nonexistent/cc\n    ignore: true\n"),
        ];

        for (case, compiler) in cases {
            let temp_dir = tempfile::tempdir().unwrap();
            let config_file = temp_dir.path().join("bear.yml");
            fs::write(&config_file, format!("schema: \"4.2\"\ncompilers:\n  {compiler}")).unwrap();

            let with_lookups = Loader::from_file(&config_file, true);
            let result = Loader::from_file(&config_file, false);

            assert!(with_lookups.is_err(), "{case}");
            assert!(result.is_ok(), "{case}: {result:?}");
        }
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn test_local_lookups_off_rejects_settings_naming_key_and_file() {
        let cases = [
            ("format.paths.directory", "format:\n  paths:\n    directory: canonical\n"),
            ("format.paths.file", "format:\n  paths:\n    file: canonical\n"),
            ("headers.enabled", "headers:\n  enabled: true\n"),
            (
                "format.arguments.from_response_files",
                "format:\n  arguments:\n    from_response_files: true\n",
            ),
        ];

        for (key, yaml) in cases {
            let temp_dir = tempfile::tempdir().unwrap();
            let config_file = temp_dir.path().join("bear.yml");
            fs::write(&config_file, format!("schema: \"4.2\"\n{yaml}")).unwrap();

            let result = Loader::from_file(&config_file, false);

            let message = result.expect_err(key).to_string();
            assert!(message.contains(key), "{key}: {message}");
            assert!(message.contains(&config_file.display().to_string()), "{key}: {message}");
        }
    }
}
