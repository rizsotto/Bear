// SPDX-License-Identifier: GPL-3.0-or-later

use super::source_rule::anchor;
use super::validation::validate_loaded;
use super::{Main, SUPPORTED_SCHEMA_VERSION, SourceFilter, keys};
use crate::lexical::lexical_normalize;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub struct Loader {}

/// The migration guide a schema 4 file is pointed to.
const MIGRATION_GUIDE: &str = "https://rizsotto.github.io/Bear/guides/migrate-to-schema-5.html";

/// Where a found file lives. A file in the user configuration directory
/// belongs to no project, so it has nowhere to start relative paths from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Origin {
    Project,
    UserDir,
}

impl Loader {
    /// Loads the configuration from the specified file or the default locations.
    ///
    /// If the configuration file is specified, it will be used. Otherwise, the default locations
    /// will be searched for the configuration file. If the configuration file is not found, the
    /// default configuration will be returned. The path of the file that was read comes back
    /// with the configuration, so later errors can name it.
    ///
    /// With `local_lookups` off (the input comes from another machine) the
    /// settings that read this machine's files are rejected.
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    pub fn load(
        context: &intercept_supervisor::context::Context,
        filename: &Option<String>,
        local_lookups: bool,
    ) -> Result<(Main, Option<PathBuf>), ConfigError> {
        let cwd = context.current_directory.as_path();
        if let Some(path) = filename {
            // A named file starts relative paths at its own directory, as a project file does.
            let path = PathBuf::from(path);
            Ok((Self::read(&path, Origin::Project, cwd, local_lookups)?, Some(path)))
        } else {
            let locations = Self::candidates(cwd, &|name| std::env::var_os(name));
            let found = Self::select(&locations, |path| {
                log::debug!("Checking configuration file: {}", path.display());
                // An entry that is not a directory is the file, even a dangling link: reading it fails loudly.
                path.symlink_metadata().is_ok_and(|meta| !meta.is_dir())
            });
            if let Some((path, origin)) = found {
                return Ok((Self::read(&path, origin, cwd, local_lookups)?, Some(path)));
            }
            // If the configuration file is not found, return the default configuration.
            log::debug!("Configuration file not found. Using the default configuration.");
            Ok((Main::default(), None))
        }
    }

    /// The locations searched for the configuration file, nearest first.
    ///
    /// The search order is:
    /// - the current working directory, then each directory above it up to
    ///   the file system root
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
    /// is used; remaining locations are not consulted. A variable that is set
    /// to an empty value counts as unset.
    fn candidates(cwd: &Path, env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Vec<(PathBuf, Origin)> {
        let mut locations: Vec<(PathBuf, Origin)> =
            cwd.ancestors().map(|dir| (dir.join("bear.yml"), Origin::Project)).collect();

        let env = |name: &str| env(name).filter(|value| !value.is_empty());
        #[cfg(unix)]
        {
            let base = env("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".config")));
            if let Some(dir) = base {
                locations.push((dir.join("bear.yml"), Origin::UserDir));
                locations.push((dir.join("Bear").join("bear.yml"), Origin::UserDir));
            }
        }

        #[cfg(windows)]
        {
            for var in &["LOCALAPPDATA", "APPDATA"] {
                if let Some(value) = env(var) {
                    let dir = PathBuf::from(value);
                    locations.push((dir.join("bear.yml"), Origin::UserDir));
                    locations.push((dir.join("Bear").join("bear.yml"), Origin::UserDir));
                }
            }
        }

        // Drop adjacent duplicates (e.g. when $XDG_CONFIG_HOME == $HOME/.config).
        locations.dedup();
        locations
    }

    /// The first candidate that is a file. A broken file is still the one
    /// found: the search never skips it.
    fn select(locations: &[(PathBuf, Origin)], is_file: impl Fn(&Path) -> bool) -> Option<(PathBuf, Origin)> {
        locations.iter().find(|(path, _)| is_file(path)).cloned()
    }

    /// Loads the configuration from the specified file. Relative paths in it
    /// start from the directory of the file, or from `base` when it is set.
    #[cfg(test)]
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    pub fn from_file(path: &Path, local_lookups: bool) -> Result<Main, ConfigError> {
        let cwd = std::env::current_dir().unwrap_or_default();
        Self::read(path, Origin::Project, &cwd, local_lookups)
    }

    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    fn read(path: &Path, origin: Origin, cwd: &Path, local_lookups: bool) -> Result<Main, ConfigError> {
        log::info!("Loading configuration file: {}", path.display());

        let content = std::fs::read_to_string(path)
            .map_err(|source| ConfigError::FileAccess { path: path.to_path_buf(), source })?;

        let mut main = Self::from_text(&content, path)?;

        let start = start_directory(&main, path, origin, cwd);
        validate_loaded(&main, local_lookups, start.as_deref())
            .map_err(|source| ConfigError::ValidationError { path: path.to_path_buf(), source })?;
        if let Some(start) = &start {
            log::info!("relative paths start from: {}", start.display());
            anchor_source_rules(&mut main.filter.sources, start);
        }
        Ok(main)
    }

    /// Reads the file in three passes: the YAML, then the schema (so an old
    /// file gets the migration error, not an unknown key), then the keys
    /// and the typed structs.
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    fn from_text(content: &str, path: &Path) -> Result<Main, ConfigError> {
        let file = || path.to_path_buf();

        let mut tree: serde_json::Value = serde_saphyr::from_str(content)
            .map_err(|source| ConfigError::ParseError { path: file(), source })?;

        check_schema(&tree, path)?;
        keys::check(&tree).map_err(|error| match error {
            keys::KeyError::Unknown { key, suggestion } => {
                ConfigError::UnknownKey { path: file(), key, suggestion }
            }
            keys::KeyError::Value { key, allowed } => {
                ConfigError::InvalidValue { path: file(), key, allowed }
            }
            keys::KeyError::Type { key, expected } => {
                ConfigError::InvalidType { path: file(), key, expected }
            }
            keys::KeyError::Missing { key } => ConfigError::MissingKey { path: file(), key },
        })?;
        // A section with nothing under it is the same as an empty one.
        if let Some(headers) = tree.get_mut("headers").filter(|headers| headers.is_null()) {
            *headers = serde_json::Value::Object(Default::default());
        }
        // `5` and `"5"` both pass the check; the typed struct wants the number.
        tree["schema"] = serde_json::Value::from(SUPPORTED_SCHEMA_VERSION);

        serde_json::from_value(tree).map_err(|source| ConfigError::InvalidStructure { path: file(), source })
    }
}

/// The directory relative paths in the file start from: `base` when it is a
/// usable absolute path, else the directory of the file. A file found in the
/// user configuration directory has no such directory.
fn start_directory(main: &Main, path: &Path, origin: Origin, cwd: &Path) -> Option<PathBuf> {
    if let Some(base) = main.base.as_ref().filter(|base| base.is_absolute()) {
        return Some(lexical_normalize(base));
    }
    if origin == Origin::UserDir {
        return None;
    }
    let parent = path.parent().unwrap_or(Path::new(""));
    Some(lexical_normalize(&cwd.join(parent)))
}

/// Rewrites the relative source rules to absolute ones, so the output filter
/// never sees a relative rule.
fn anchor_source_rules(sources: &mut SourceFilter, start: &Path) {
    for item in sources.include.iter_mut().chain(sources.exclude.iter_mut()) {
        *item = anchor(item, start);
    }
}

/// Checks the `schema` key before anything else is read from the file.
/// Only the integer 5 or the string "5" is accepted.
#[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
fn check_schema(tree: &serde_json::Value, path: &Path) -> Result<(), ConfigError> {
    use serde_json::Value;

    let file = || path.to_path_buf();
    let found = match tree {
        Value::Object(map) => map.get("schema").ok_or_else(|| ConfigError::SchemaMissing { path: file() })?,
        Value::Null => return Err(ConfigError::SchemaMissing { path: file() }),
        _ => return Err(ConfigError::NotAMapping { path: file() }),
    };
    // The text of a number is how the file wrote it: an unquoted `4.2` is a float.
    let text = match found {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        _ => return Err(ConfigError::SchemaInvalid { path: file() }),
    };
    let supported = SUPPORTED_SCHEMA_VERSION.to_string();
    let plain_number =
        !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) && !text.starts_with('0');
    if text == supported {
        Ok(())
    } else if text == "4" || text.starts_with("4.") {
        Err(ConfigError::SchemaFromBear4 { path: file() })
    } else if plain_number && (text.len() > supported.len() || text > supported) {
        Err(ConfigError::SchemaTooNew { path: file(), found: text })
    } else {
        Err(ConfigError::SchemaInvalid { path: file() })
    }
}

/// Renders a parse error without the source snippet, which would spread one
/// diagnostic over several lines.
fn one_line(error: &serde_saphyr::Error) -> String {
    let mut options = serde_saphyr::RenderOptions::default();
    options.snippets = serde_saphyr::SnippetMode::Off;
    error.render_with_options(options)
}

/// Represents all possible configuration-related errors. Each one names the file.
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
    #[error("{path}: the file has no `schema` key; write `schema: 5`", path = path.display())]
    SchemaMissing { path: PathBuf },
    #[error("{path}: the file is not a mapping of keys; it starts with `schema: 5`", path = path.display())]
    NotAMapping { path: PathBuf },
    #[error(
        "{path}: this file is from Bear 4 (schema 4.x); Bear 5 reads schema 5. Migrate it: {MIGRATION_GUIDE}",
        path = path.display()
    )]
    SchemaFromBear4 { path: PathBuf },
    #[error(
        "{path}: schema {found} needs a newer Bear; this Bear reads schema {SUPPORTED_SCHEMA_VERSION}",
        path = path.display()
    )]
    SchemaTooNew { path: PathBuf, found: String },
    #[error("{path}: the schema is not valid; write `schema: 5`", path = path.display())]
    SchemaInvalid { path: PathBuf },
    #[error(
        "{path}: unknown key `{key}`{}",
        suggestion.as_ref().map(|name| format!(", did you mean `{name}`?")).unwrap_or_default(),
        path = path.display()
    )]
    UnknownKey { path: PathBuf, key: String, suggestion: Option<String> },
    #[error("{path}: invalid value for `{key}`, expected one of: {}", allowed.join(", "), path = path.display())]
    InvalidValue { path: PathBuf, key: String, allowed: &'static [&'static str] },
    #[error("{path}: invalid value for `{key}`, expected {expected}", path = path.display())]
    InvalidType { path: PathBuf, key: String, expected: &'static str },
    #[error("{path}: missing required key `{key}`", path = path.display())]
    MissingKey { path: PathBuf, key: String },
    /// A key has the wrong kind of value, or a required key is missing.
    #[error("{path}: {source}", path = path.display())]
    InvalidStructure {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    /// Error when configuration validation fails.
    #[error("{path}: {source}", path = path.display())]
    ValidationError {
        path: PathBuf,
        #[source]
        source: crate::config::validation::ValidationError,
    },
}

#[cfg(test)]
mod test {

    use super::super::*;
    use std::fs;

    fn load(yaml: &str) -> Main {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bear.yml");
        fs::write(&path, yaml).unwrap();
        Loader::from_file(&path, true).unwrap()
    }

    // Requirements: output-source-filter, output-tool-filter, recognition-compiler-names
    #[test]
    fn test_wrapper_config() {
        let content = r#"
            schema: 5

            intercept:
                mode: wrapper

            recognize:
              - match: /usr/local/bin/cc
                as: gcc
              - match: my-clang.sh
                as: clang

            filter:
                tools:
                    exclude: [nvcc]
                duplicates: [file, directory]

            entry:
                paths:
                    directory: canonical
                    file: canonical
                fields:
                    arguments:
                        write_as: arguments
                    output: true
            "#;

        let result = load(content);

        let expected = Main {
            schema: 5,
            base: None,
            intercept: Intercept { mode: InterceptMode::Wrapper, socket: None, wrap: vec![] },
            recognize: vec![
                Hint { match_: String::from("/usr/local/bin/cc"), as_: Some(String::from("gcc")) },
                Hint { match_: String::from("my-clang.sh"), as_: Some(String::from("clang")) },
            ],
            filter: Filter {
                tools: ToolFilter { exclude: vec![String::from("nvcc")] },
                sources: SourceFilter::default(),
                duplicates: vec![OutputFields::File, OutputFields::Directory],
                missing_sources: MissingSources::Drop,
            },
            entry: Entry {
                paths: Paths { directory: PathResolver::Canonical, file: PathResolver::Canonical },
                fields: Fields { arguments: ArgumentsFields::default(), output: true },
            },
            headers: None,
        };
        assert_eq!(expected, result);
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_incomplete_config_keeps_the_defaults() {
        let content = r#"
            schema: 5

            intercept:
              mode: preload
            entry:
              paths:
                directory: absolute
                file: absolute
            "#;

        let result = load(content);

        let expected = Main {
            intercept: Intercept { mode: InterceptMode::Preload, socket: None, wrap: vec![] },
            entry: Entry {
                paths: Paths { directory: PathResolver::Absolute, file: PathResolver::Absolute },
                fields: Fields::default(),
            },
            ..Main::default()
        };
        assert_eq!(expected, result);
    }

    // Requirements: output-header-entries
    #[test]
    fn test_header_entries_config_round_trips_through_loader() {
        let content = "schema: 5\nheaders:\n  from: dependency-files\n";

        let result = load(content);

        let expected = Main {
            headers: Some(Headers { from: Some(HeaderStrategy::DependencyFiles) }),
            ..Main::default()
        };
        assert_eq!(expected, result);
    }

    // Requirements: output-missing-source-filter
    #[test]
    fn test_missing_sources_key() {
        let cases = [
            ("schema: 5\n", MissingSources::Drop),
            ("schema: 5\nfilter:\n  tools: {}\n", MissingSources::Drop),
            ("schema: 5\nfilter:\n  missing_sources: drop\n", MissingSources::Drop),
            ("schema: 5\nfilter:\n  missing_sources: keep\n", MissingSources::Keep),
        ];

        for (content, expected) in cases {
            let result = load(content);

            assert_eq!(result.filter.missing_sources, expected, "content: {content:?}");
        }
    }

    #[test]
    fn test_response_file_inlining_parses_unset_false_and_true() {
        let cases = [
            ("schema: 5\n", None),
            ("schema: 5\nentry:\n  fields:\n    arguments:\n      from_response_files: false\n", Some(false)),
            ("schema: 5\nentry:\n  fields:\n    arguments:\n      from_response_files: true\n", Some(true)),
        ];

        for (yaml, expected) in cases {
            let result = load(yaml);

            assert_eq!(result.entry.fields.arguments.from_response_files, expected, "yaml: {yaml:?}");
        }
        assert_eq!(Main::default().entry.fields.arguments.from_response_files, None);
    }

    #[test]
    fn test_default_config() {
        let result = Main::default();

        let expected = load("schema: 5\n");
        assert_eq!(expected, result);
        assert_eq!(result.schema, 5);
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn test_default_duplicates_match_directory_and_file_only() {
        let result = Filter::default();

        assert_eq!(result.duplicates, vec![OutputFields::Directory, OutputFields::File]);
    }
}

/// Schema 5 loader tests (bear-7lb.4, written before the implementation).
/// They go through `Loader::from_file` and look at the outcome and the
/// message only, so they do not depend on the new types.
#[cfg(test)]
mod schema5_tests {
    use super::*;

    const GUIDE: &str = "https://rizsotto.github.io/Bear/guides/migrate-to-schema-5.html";

    fn load(yaml: &str, local_lookups: bool) -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bear.yml");
        std::fs::write(&path, yaml).unwrap();
        let result = Loader::from_file(&path, local_lookups).map(|_| ()).map_err(|e| e.to_string());
        result.map_err(|message| {
            assert!(message.contains("bear.yml"), "error does not name the file: {message}");
            message
        })
    }

    fn rejected(yaml: &str, local_lookups: bool) -> String {
        match load(yaml, local_lookups) {
            Ok(()) => panic!("expected an error for:\n{yaml}"),
            Err(message) => message,
        }
    }

    fn accepted(yaml: &str) {
        if let Err(message) = load(yaml, true) {
            panic!("expected success for:\n{yaml}\ngot: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn schema_5_accepted_as_number_and_string() {
        for text in ["schema: 5\n", "schema: \"5\"\n"] {
            accepted(text);
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn schema_4_points_to_the_migration_guide() {
        for text in ["schema: 4.2\n", "schema: \"4.2\"\n", "schema: \"4.0\"\n"] {
            let message = rejected(text, true);
            assert!(message.contains("Bear 4"), "{text}: {message}");
            assert!(message.contains(GUIDE), "{text}: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn schema_4_file_reports_the_schema_not_the_unknown_key() {
        let message = rejected("schema: 4.2\ncompilers:\n  - path: /usr/bin/gcc\n", true);

        assert!(message.contains(GUIDE), "{message}");
        assert!(!message.contains("unknown key"), "{message}");
    }

    // Requirements: cli-configuration-file
    #[test]
    fn schema_newer_names_the_version_this_bear_reads() {
        for text in ["schema: 6\n", "schema: \"6\"\n", "schema: 17\n"] {
            let message = rejected(text, true);
            assert!(message.contains("newer Bear"), "{text}: {message}");
            assert!(message.contains("schema 5"), "{text}: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn schema_other_values_say_what_to_write() {
        let cases = [
            "schema: abc\n",
            "schema: [5]\n",
            "schema: 5.5\n",
            "schema: -1\n",
            "schema: \"05\"\n",
            "schema: 5.0\n",
        ];
        for text in cases {
            let message = rejected(text, true);
            assert!(message.contains("schema: 5"), "{text}: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn schema_missing_is_an_error() {
        let message = rejected("intercept:\n  mode: wrapper\n", true);

        assert!(message.contains("schema"), "{message}");
    }

    // Requirements: cli-configuration-file
    #[test]
    fn unknown_key_names_the_full_path() {
        let cases = [
            ("schema: 5\nfoo: 1\n", "foo"),
            ("schema: 5\nfilter:\n  sources:\n    includes: [./src]\n", "filter.sources.includes"),
            (
                "schema: 5\nentry:\n  fields:\n    arguments:\n      bogus: true\n",
                "entry.fields.arguments.bogus",
            ),
            (
                "schema: 5\nrecognize:\n  - match: a\n    as: gcc\n  - match: b\n    as: gcc\n    mach: c\n",
                "recognize[1].mach",
            ),
        ];
        for (text, key) in cases {
            let message = rejected(text, true);
            assert!(message.contains(key), "{text}: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn unknown_key_suggests_the_closest_sibling() {
        let cases = [
            ("schema: 5\nfilter:\n  source:\n    exclude: [a]\n", "filter.source", "sources"),
            ("schema: 5\nrecognize:\n  - mach: a\n    as: gcc\n", "recognize[0].mach", "match"),
            ("schema: 5\nentry:\n  path:\n    file: as-is\n", "entry.path", "paths"),
        ];
        for (text, key, hint) in cases {
            let message = rejected(text, true);
            assert!(message.contains(key), "{text}: {message}");
            assert!(message.contains("did you mean") && message.contains(hint), "{text}: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn unknown_key_without_a_close_sibling_makes_no_suggestion() {
        let message = rejected("schema: 5\nzzzzqqq: 1\n", true);

        assert!(message.contains("zzzzqqq"), "{message}");
        assert!(!message.contains("did you mean"), "{message}");
    }

    // Requirements: cli-configuration-file
    #[test]
    fn schema_4_keys_in_a_5_file_are_unknown() {
        let cases = [
            ("schema: 5\ncompilers:\n  - path: /usr/bin/gcc\n", "compilers"),
            ("schema: 5\nsources:\n  only_existing_files: true\n", "sources"),
            ("schema: 5\nformat:\n  paths:\n    file: as-is\n", "format"),
            ("schema: 5\nduplicates:\n  match_on: [file]\n", "duplicates"),
            ("schema: 5\nheaders:\n  enabled: true\n", "headers.enabled"),
        ];
        for (text, key) in cases {
            let message = rejected(text, true);
            assert!(message.contains(key), "{text}: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn bad_enum_value_lists_the_allowed_values() {
        let cases = [
            ("schema: 5\nintercept:\n  mode: magic\n", "intercept.mode", vec!["preload", "wrapper"]),
            (
                "schema: 5\nentry:\n  paths:\n    file: nowhere\n",
                "entry.paths.file",
                vec!["as-is", "absolute", "canonical", "relative"],
            ),
            (
                "schema: 5\nentry:\n  fields:\n    arguments:\n      write_as: text\n",
                "write_as",
                vec!["arguments", "command"],
            ),
            (
                "schema: 5\nfilter:\n  missing_sources: maybe\n",
                "filter.missing_sources",
                vec!["drop", "keep"],
            ),
            (
                "schema: 5\nfilter:\n  duplicates: [directory, nope]\n",
                "filter.duplicates",
                vec!["directory", "file", "arguments", "command", "output"],
            ),
        ];
        for (text, key, allowed) in cases {
            let message = rejected(text, true);
            assert!(message.contains(key), "{text}: {message}");
            for value in allowed {
                assert!(message.contains(value), "{text} lacks {value}: {message}");
            }
        }
    }

    // Requirements: cli-configuration-file, output-duplicate-detection, output-missing-source-filter
    #[test]
    fn file_with_only_the_schema_uses_defaults() {
        accepted("schema: 5\n");
    }

    // Requirements: output-duplicate-detection
    #[test]
    fn duplicates_accepts_a_field_list() {
        accepted("schema: 5\nfilter:\n  duplicates: [directory, file, arguments]\n");
    }

    // Requirements: output-missing-source-filter
    #[test]
    fn missing_sources_accepts_drop_and_keep() {
        for value in ["drop", "keep"] {
            accepted(&format!("schema: 5\nfilter:\n  missing_sources: {value}\n"));
        }
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn hint_requires_as() {
        let message = rejected("schema: 5\nrecognize:\n  - match: my-gcc.sh\n", true);

        assert!(message.contains("my-gcc.sh"), "{message}");
        assert!(message.contains("as"), "{message}");
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn hint_accepts_a_name_and_a_path_that_does_not_exist() {
        accepted(
            "schema: 5\nrecognize:\n  - match: my-gcc.sh\n    as: gcc\n  - match: /nonexistent/sdk/bin/cc\n    as: clang\n",
        );
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn hint_with_the_same_match_twice_is_an_error() {
        let message = rejected(
            "schema: 5\nrecognize:\n  - match: my-gcc.sh\n    as: gcc\n  - match: my-gcc.sh\n    as: clang\n",
            true,
        );

        assert!(message.contains("my-gcc.sh"), "{message}");
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn hint_path_with_glob_characters_is_an_error() {
        let message = rejected("schema: 5\nrecognize:\n  - match: /opt/*/bin/cc\n    as: gcc\n", true);

        assert!(message.contains("/opt/*/bin/cc"), "{message}");
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn hint_name_glob_is_not_supported_yet() {
        let message = rejected("schema: 5\nrecognize:\n  - match: \"xtensa-*-elf-gcc\"\n    as: gcc\n", true);

        assert!(message.contains("not supported yet"), "{message}");
    }

    // Requirements: output-tool-filter
    #[test]
    fn tool_exclude_accepts_a_masquerade_and_a_missing_path() {
        accepted(
            "schema: 5\nfilter:\n  tools:\n    exclude: [/usr/lib/ccache/gcc, nvcc, /nonexistent/bin/icc]\n",
        );
    }

    // Requirements: output-header-entries
    #[test]
    fn empty_headers_section_lists_both_choices() {
        let message = rejected("schema: 5\nheaders: {}\n", true);

        assert!(message.contains("siblings"), "{message}");
        assert!(message.contains("dependency-files"), "{message}");
    }

    // Requirements: output-header-entries
    #[test]
    fn headers_with_nothing_under_it_is_the_same_error_as_empty() {
        for text in ["schema: 5\nheaders:\n", "schema: 5\nheaders: null\n"] {
            let message = rejected(text, true);

            assert!(
                message.contains("siblings") && message.contains("dependency-files"),
                "{text}: {message}"
            );
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn wrong_types_and_missing_match_name_the_key() {
        let cases = [
            ("schema: 5\nfilter:\n  tools:\n    exclude: nvcc\n", "filter.tools.exclude", "list of strings"),
            (
                "schema: 5\nentry:\n  fields:\n    output: yes please\n",
                "entry.fields.output",
                "true or false",
            ),
            ("schema: 5\nintercept:\n  mode:\n", "intercept.mode", "preload"),
            ("schema: 5\nrecognize:\n  - as: gcc\n", "recognize[0].match", "missing"),
        ];
        for (text, key, expected) in cases {
            let message = rejected(text, true);

            assert!(message.contains(key) && message.contains(expected), "{text}: {message}");
        }
    }

    // Requirements: cli-configuration-file, output-duplicate-detection
    #[test]
    fn duplicates_list_errors_name_the_file() {
        for text in [
            "schema: 5\nfilter:\n  duplicates: []\n",
            "schema: 5\nfilter:\n  duplicates: [command, arguments]\n",
        ] {
            let message = rejected(text, true);

            assert!(message.contains("filter.duplicates"), "{text}: {message}");
        }
    }

    // Requirements: output-header-entries
    #[test]
    fn headers_from_accepts_both_choices() {
        for value in ["siblings", "dependency-files"] {
            accepted(&format!("schema: 5\nheaders:\n  from: {value}\n"));
        }
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn settings_that_read_this_machine_are_rejected_without_local_lookups() {
        let cases = [
            ("schema: 5\nentry:\n  paths:\n    directory: canonical\n", "entry.paths.directory"),
            ("schema: 5\nentry:\n  paths:\n    file: canonical\n", "entry.paths.file"),
            ("schema: 5\nheaders:\n  from: siblings\n", "headers"),
            (
                "schema: 5\nentry:\n  fields:\n    arguments:\n      from_response_files: true\n",
                "from_response_files",
            ),
        ];
        for (text, key) in cases {
            let message = rejected(text, false);
            assert!(message.contains(key), "{text}: {message}");
        }
    }

    // Requirements: cli-input-from-another-machine
    #[test]
    fn hint_path_is_not_probed_without_local_lookups() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bear.yml");
        std::fs::write(&path, "schema: 5\nrecognize:\n  - match: /nonexistent/bin/cc\n    as: gcc\n")
            .unwrap();

        let result = Loader::from_file(&path, false);

        assert!(result.is_ok(), "{:?}", result.err());
    }

    // The full example of ux/config-design.md 2.1, minus `entry.paths.remap`
    // (bear-b1k.2), so a drift in key names shows up here.
    // Requirements: cli-configuration-file
    #[test]
    #[cfg(unix)]
    fn the_design_example_loads() {
        accepted(
            r#"
schema: 5
base: /home/me/project

intercept:
  mode: wrapper
  socket:
    dir: /tmp
    access: all
recognize:
  - match: my-gcc.sh
    as: gcc
  - match: /opt/sdk/bin/cc
    as: clang

filter:
  tools:
    exclude: [nvcc]
  sources:
    include: [/home/me/project/src, /home/me/project/src/test/integration]
    exclude: [/home/me/project/src/test, "moc_*.cpp", third_party]
  duplicates: [directory, file]
  missing_sources: drop

entry:
  paths:
    directory: canonical
    file: relative
  fields:
    arguments:
      write_as: arguments
      from_response_files: true
      from_environment: true
    output: true

headers:
  from: dependency-files
"#,
        );
    }
}

/// Discovery and relative paths (bear-7lb.6).
#[cfg(test)]
mod discovery_tests {
    use super::*;
    use std::ffi::OsString;

    fn root() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" })
    }

    fn at(parts: &[&str]) -> PathBuf {
        parts.iter().fold(root(), |path, part| path.join(part))
    }

    fn env_of(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs = pairs.to_vec();
        move |name| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| OsString::from(value))
    }

    fn project(dir: &[&str]) -> (PathBuf, Origin) {
        let mut parts = dir.to_vec();
        parts.push("bear.yml");
        (at(&parts), Origin::Project)
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_candidates_walk_up_to_the_root_then_the_user_directory() {
        let cwd = at(&["p", "build"]);
        let env = if cfg!(windows) {
            env_of(&[("LOCALAPPDATA", r"C:\local"), ("APPDATA", r"C:\roaming")])
        } else {
            env_of(&[("XDG_CONFIG_HOME", "/xdg")])
        };

        let result = Loader::candidates(&cwd, &env);

        let mut expected = vec![project(&["p", "build"]), project(&["p"]), project(&[])];
        if cfg!(windows) {
            for dir in [r"C:\local", r"C:\roaming"] {
                expected.push((PathBuf::from(dir).join("bear.yml"), Origin::UserDir));
                expected.push((PathBuf::from(dir).join("Bear").join("bear.yml"), Origin::UserDir));
            }
        } else {
            expected.push((PathBuf::from("/xdg/bear.yml"), Origin::UserDir));
            expected.push((PathBuf::from("/xdg/Bear/bear.yml"), Origin::UserDir));
        }
        assert_eq!(result, expected);
    }

    // Requirements: cli-configuration-file
    #[test]
    #[cfg(unix)]
    fn test_candidates_user_directory_variables() {
        type Case = (&'static str, Vec<(&'static str, &'static str)>, Vec<&'static str>);
        let cases: Vec<Case> = vec![
            ("xdg wins over home", vec![("XDG_CONFIG_HOME", "/x"), ("HOME", "/h")], vec!["/x"]),
            ("home when xdg is unset", vec![("HOME", "/h")], vec!["/h/.config"]),
            ("empty xdg is unset", vec![("XDG_CONFIG_HOME", ""), ("HOME", "/h")], vec!["/h/.config"]),
            ("empty home is unset", vec![("HOME", "")], vec![]),
            ("nothing set", vec![], vec![]),
            (
                "same directory twice",
                vec![("XDG_CONFIG_HOME", "/h/.config"), ("HOME", "/h")],
                vec!["/h/.config"],
            ),
        ];

        for (case, pairs, dirs) in cases {
            let result = Loader::candidates(&at(&["p"]), &env_of(&pairs));

            let user: Vec<PathBuf> = result
                .iter()
                .filter(|(_, origin)| *origin == Origin::UserDir)
                .map(|(path, _)| path.clone())
                .collect();
            let expected: Vec<PathBuf> = dirs
                .iter()
                .flat_map(|dir| {
                    [PathBuf::from(dir).join("bear.yml"), PathBuf::from(dir).join("Bear/bear.yml")]
                })
                .collect();
            assert_eq!(user, expected, "case: {case}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_select_takes_the_first_file_that_exists() {
        let locations = vec![project(&["p", "build"]), project(&["p"]), project(&[])];
        let cases = [
            ("nearest", vec![project(&["p", "build"]).0, project(&["p"]).0], Some(project(&["p", "build"]))),
            ("parent only", vec![project(&["p"]).0, project(&[]).0], Some(project(&["p"]))),
            ("none", vec![], None),
        ];

        for (case, files, expected) in cases {
            let result = Loader::select(&locations, |path| files.iter().any(|file| file == path));

            assert_eq!(result, expected, "case: {case}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_start_directory() {
        let cwd = at(&["p", "build"]);
        let with_base = Main { base: Some(at(&["b", "..", "base"])), ..Main::default() };
        let relative_base = Main { base: Some(PathBuf::from("rel")), ..Main::default() };
        let none = Main::default();
        let cases = [
            ("file in a parent", &none, at(&["p", "bear.yml"]), Origin::Project, Some(at(&["p"]))),
            (
                "named, relative",
                &none,
                PathBuf::from("conf/bear.yml"),
                Origin::Project,
                Some(at(&["p", "build", "conf"])),
            ),
            ("named, no directory", &none, PathBuf::from("bear.yml"), Origin::Project, Some(cwd.clone())),
            ("named, dot dot", &none, PathBuf::from("../bear.yml"), Origin::Project, Some(at(&["p"]))),
            ("user dir, no base", &none, at(&["u", "bear.yml"]), Origin::UserDir, None),
            ("user dir, base", &with_base, at(&["u", "bear.yml"]), Origin::UserDir, Some(at(&["base"]))),
            ("project, base wins", &with_base, at(&["p", "bear.yml"]), Origin::Project, Some(at(&["base"]))),
            (
                "relative base is ignored",
                &relative_base,
                at(&["p", "bear.yml"]),
                Origin::Project,
                Some(at(&["p"])),
            ),
        ];

        for (case, main, path, origin, expected) in cases {
            let result = start_directory(main, &path, origin, &cwd);

            assert_eq!(result, expected, "case: {case}");
        }
    }

    fn write_config(dir: &Path, name: &str, yaml: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, yaml).unwrap();
        path
    }

    const RULES: &str = "schema: 5\nfilter:\n  sources:\n    exclude: [./src/test, 'gen/*.c', third_party, '**/x', moc_*.cpp]\n";

    // Requirements: cli-configuration-file, output-source-filter
    #[test]
    fn test_read_starts_relative_rules_at_the_directory_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().canonicalize().unwrap();
        let path = write_config(&project, "bear.yml", RULES);
        let cwd = project.join("build");

        let result = Loader::read(&path, Origin::Project, &cwd, true).unwrap();

        let start = project.to_string_lossy().into_owned();
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            result.filter.sources.exclude,
            vec![
                project.join("src").join("test").to_string_lossy().into_owned(),
                format!("{}{sep}*.c", glob::Pattern::escape(&project.join("gen").to_string_lossy())),
                "third_party".to_string(),
                "**/x".to_string(),
                "moc_*.cpp".to_string(),
            ],
            "start: {start}"
        );
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_read_a_user_directory_file_needs_a_base_for_relative_rules() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().canonicalize().unwrap();
        let base = user.join("proj");
        let with_base = format!("{}base: {}\n", RULES, base.to_str().unwrap().replace('\\', "/"));
        let without = write_config(&user, "a/bear.yml", RULES);
        let with = write_config(&user, "b/bear.yml", &with_base);

        let failed = Loader::read(&without, Origin::UserDir, &user, true).unwrap_err().to_string();
        let worked = Loader::read(&with, Origin::UserDir, &user, true).unwrap();

        assert!(failed.contains("a") && failed.contains("bear.yml"), "{failed}");
        assert!(failed.contains("filter.sources.exclude[0]") && failed.contains("set base"), "{failed}");
        assert_eq!(worked.filter.sources.exclude[0], base.join("src").join("test").to_string_lossy());
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_read_a_user_directory_file_without_relative_rules_loads() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().canonicalize().unwrap();
        let path =
            write_config(&user, "bear.yml", "schema: 5\nfilter:\n  sources:\n    exclude: [third_party]\n");

        let result = Loader::read(&path, Origin::UserDir, &user, true);

        assert!(result.is_ok(), "{result:?}");
    }
}
