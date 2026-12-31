// SPDX-License-Identifier: GPL-3.0-or-later

use super::source_rule::anchor;
use super::validation::{Starts, ValidationError, validate_loaded};
use super::{Main, Remap, SUPPORTED_SCHEMA_VERSION, SourceFilter, keys};
use crate::path::lexical_normalize;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub struct Loader {}

/// The migration guide a schema 4 file is pointed to.
const MIGRATION_GUIDE: &str = "https://rizsotto.github.io/Bear/guides/migrate-to-schema-5.html";

/// How the file was found. A file in the user configuration directory
/// belongs to no project, so it has nowhere to start relative paths from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Origin {
    Named,
    CurrentDir,
    Parent,
    UserDir,
}

/// Where the value of a setting came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// The file and the overrides leave it out.
    Default,
    /// A one-off override set it.
    Override,
    /// The file set it.
    File,
}

/// Where the configuration came from: the file, if any, and the keys that
/// one-off overrides set. Diagnostics use it to name the source of a value.
#[derive(Debug)]
pub struct Origins {
    file: Option<PathBuf>,
    origin: Option<Origin>,
    cwd: PathBuf,
    /// The directory relative paths in the file start from, when there is one.
    start: Option<PathBuf>,
    /// The key paths in the merged tree: the file, then the overrides.
    present: Vec<String>,
    set_keys: Vec<String>,
}

impl Origins {
    /// Names where the value of `key` came from: the last override that sets
    /// it or a section around it, else the file.
    pub fn name_of(&self, key: &str) -> String {
        self.name_of_any(&[key])
    }

    /// Names where the value of one of `keys` came from, the last override first.
    fn name_of_any(&self, keys: &[impl AsRef<str>]) -> String {
        let about = |set: &str| {
            keys.iter()
                .map(|key| key.as_ref().split('[').next().unwrap_or_default())
                .any(|key| covers(set, key) || covers(key, set))
        };
        self.set_keys
            .iter()
            .rev()
            .find(|set| about(set))
            .map(|set| format!("--set {set}"))
            .unwrap_or_else(|| self.file_name())
    }

    /// Names every source, for an error that cannot say which one it is about.
    fn name_of_all(&self) -> String {
        let mut names = vec![self.file_name()];
        names.extend(self.set_keys.iter().map(|set| format!("--set {set}")));
        names.join(", ")
    }

    fn file_name(&self) -> String {
        self.file.as_ref().map_or_else(|| String::from("configuration"), |path| path.display().to_string())
    }

    /// The comment lines that open the effective configuration: the file and
    /// how it was found, and where its relative paths start.
    pub fn header(&self) -> String {
        let mut header = match (&self.file, self.origin) {
            (Some(file), Some(origin)) => {
                let (shown, how) = match origin {
                    Origin::Named => (file.display().to_string(), "named with --config"),
                    Origin::CurrentDir => ("./bear.yml".to_string(), "found in the current directory"),
                    Origin::Parent => {
                        let dir = file.parent().unwrap_or(Path::new(""));
                        let up = self.cwd.ancestors().position(|ancestor| ancestor == dir).unwrap_or(1);
                        (
                            format!("{}bear.yml", "../".repeat(up)),
                            "found walking up from the current directory",
                        )
                    }
                    Origin::UserDir => {
                        (file.display().to_string(), "found in the user configuration directory")
                    }
                };
                format!("# file: {shown} ({how})")
            }
            _ => String::from("# file: none (built-in defaults)"),
        };
        if let Some(start) = &self.start {
            header.push_str(&format!("\n# relative paths start from: {}", start.display()));
        }
        header
    }

    /// Where the value at `key` came from. A key the merged tree lacks has
    /// its default, also when an override removed it.
    pub fn mark(&self, key: &str) -> Mark {
        if !self.present.iter().any(|present| present == key) {
            Mark::Default
        } else if self.set_keys.iter().any(|set| covers(set, key)) {
            Mark::Override
        } else {
            Mark::File
        }
    }

    /// The directory relative rules of the list at `key` start from. A list
    /// is replaced whole, so it came from an override exactly when an
    /// override key is `key` or a section around it. Such a list starts at
    /// the directory Bear runs in, not at the file.
    fn start_for<'a>(&'a self, key: &str, file_start: Option<&'a Path>) -> Option<&'a Path> {
        if self.set_keys.iter().any(|set| covers(set, key)) { Some(self.cwd.as_path()) } else { file_start }
    }
}

/// The dotted paths of every key that holds a value. A list is one path.
fn collect_paths(tree: &serde_json::Value, prefix: &str, found: &mut Vec<String>) {
    if let serde_json::Value::Object(map) = tree {
        for (name, value) in map.iter().filter(|(_, value)| !value.is_null()) {
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
            collect_paths(value, &path, found);
            found.push(path);
        }
    }
}

/// Whether `outer` is `inner` or a section around it.
fn covers(outer: &str, inner: &str) -> bool {
    inner == outer || inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('.'))
}

impl Loader {
    /// Loads the configuration from the specified file or the default locations,
    /// then applies the one-off overrides on top.
    ///
    /// If the configuration file is specified, it will be used. Otherwise, the default locations
    /// will be searched for the configuration file. If the configuration file is not found, the
    /// default configuration is the start. The origins come back with the configuration,
    /// so later errors can name where a value came from.
    ///
    /// With `local_lookups` off (the input comes from another machine) the
    /// settings that read this machine's files are rejected.
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    pub fn load(
        context: &intercept_supervisor::context::Context,
        filename: &Option<String>,
        overrides: &[(String, String)],
        local_lookups: bool,
    ) -> Result<(Main, Origins), ConfigError> {
        let cwd = context.current_directory.as_path();
        let file = if let Some(path) = filename {
            // A named file starts relative paths at its own directory, as a project file does.
            Some((PathBuf::from(path), Origin::Named))
        } else {
            let locations = Self::candidates(cwd, &|name| std::env::var_os(name));
            let found = Self::select(&locations, |path| {
                log::debug!("Checking configuration file: {}", path.display());
                // An entry that is not a directory is the file, even a dangling link: reading it fails loudly.
                path.symlink_metadata().is_ok_and(|meta| !meta.is_dir())
            });
            if found.is_none() {
                // If the configuration file is not found, the defaults are the start.
                log::debug!("Configuration file not found. Using the default configuration.");
            }
            found
        };
        Self::assemble(file, overrides, cwd, local_lookups)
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
        let mut locations: Vec<(PathBuf, Origin)> = cwd
            .ancestors()
            .enumerate()
            .map(|(up, dir)| {
                (dir.join("bear.yml"), if up == 0 { Origin::CurrentDir } else { Origin::Parent })
            })
            .collect();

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
        Self::read(path, Origin::Named, &cwd, local_lookups)
    }

    #[cfg(test)]
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    fn read(path: &Path, origin: Origin, cwd: &Path, local_lookups: bool) -> Result<Main, ConfigError> {
        Self::assemble(Some((path.to_path_buf(), origin)), &[], cwd, local_lookups).map(|(main, _)| main)
    }

    /// Builds the configuration in passes: the file's YAML, then its schema
    /// (so an old file gets the migration error, not an unknown key), then
    /// the overrides, then the keys of the merged tree, the typed structs
    /// and the validation. The relative rules are anchored last.
    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    fn assemble(
        file: Option<(PathBuf, Origin)>,
        overrides: &[(String, String)],
        cwd: &Path,
        local_lookups: bool,
    ) -> Result<(Main, Origins), ConfigError> {
        let mut tree = match &file {
            Some((path, _)) => Self::read_tree(path)?,
            None => serde_json::json!({ "schema": SUPPORTED_SCHEMA_VERSION }),
        };
        let mut origins = Origins {
            file: file.as_ref().map(|(path, _)| path.clone()),
            origin: file.as_ref().map(|(_, origin)| *origin),
            cwd: cwd.to_path_buf(),
            start: None,
            present: Vec::new(),
            set_keys: Vec::new(),
        };
        for (key, value) in overrides {
            apply_override(&mut tree, key, value)?;
            log::info!("Applied override: {key}");
            origins.set_keys.push(key.clone());
        }

        keys::check(&tree).map_err(|error| {
            let key = match &error {
                keys::KeyError::Unknown { key, .. }
                | keys::KeyError::Value { key, .. }
                | keys::KeyError::Type { key, .. }
                | keys::KeyError::Missing { key } => key,
            };
            key_error(origins.name_of(key), error)
        })?;
        // `headers` has a required key: a bare `headers:` is an error, not a section left out.
        if let Some(headers) = tree.get_mut("headers").filter(|headers| headers.is_null()) {
            *headers = serde_json::Value::Object(Default::default());
        }
        keys::drop_null_sections(&mut tree);
        collect_paths(&tree, "", &mut origins.present);
        // `5` and `"5"` both pass the check; the typed struct wants the number.
        tree["schema"] = serde_json::Value::from(SUPPORTED_SCHEMA_VERSION);
        let mut main: Main = serde_json::from_value(tree)
            .map_err(|source| ConfigError::InvalidStructure { label: origins.name_of_all(), source })?;

        let file_start = file.as_ref().and_then(|(path, origin)| start_directory(&main, path, *origin, cwd));
        let starts = Starts {
            include: origins.start_for("filter.sources.include", file_start.as_deref()),
            exclude: origins.start_for("filter.sources.exclude", file_start.as_deref()),
            remap: origins.start_for("entry.paths.remap", file_start.as_deref()),
        };
        validate_loaded(&main, local_lookups, starts).map_err(|error| {
            let errors = match error {
                ValidationError::Multiple { errors } => errors,
                single => vec![single],
            };
            ConfigError::Validation {
                errors: errors.into_iter().map(|error| (origins.name_of_any(&error.keys()), error)).collect(),
            }
        })?;
        if let Some(start) = &file_start {
            log::info!("relative paths start from: {}", start.display());
        }
        anchor_source_rules(&mut main.filter.sources, starts);
        anchor_remap_targets(&mut main.entry.paths.remap, starts);
        origins.start = file_start;
        Ok((main, origins))
    }

    #[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
    fn read_tree(path: &Path) -> Result<serde_json::Value, ConfigError> {
        log::info!("Loading configuration file: {}", path.display());

        let content = std::fs::read_to_string(path)
            .map_err(|source| ConfigError::FileAccess { path: path.to_path_buf(), source })?;
        let tree: serde_json::Value = serde_saphyr::from_str(&content)
            .map_err(|source| ConfigError::ParseError { path: path.to_path_buf(), source })?;
        check_schema(&tree, path)?;
        Ok(tree)
    }
}

fn key_error(label: String, error: keys::KeyError) -> ConfigError {
    match error {
        keys::KeyError::Unknown { key, suggestion } => ConfigError::UnknownKey { label, key, suggestion },
        keys::KeyError::Value { key, allowed } => ConfigError::InvalidValue { label, key, allowed },
        keys::KeyError::Type { key, expected } => ConfigError::InvalidType { label, key, expected },
        keys::KeyError::Missing { key } => ConfigError::MissingKey { label, key },
    }
}

/// Sets one override in the tree. The key is checked before the value is
/// read, so a typo in the key is the error even when the value is bad too.
/// A mapping or a list replaces what is at the key, and `null` removes it.
#[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
fn apply_override(tree: &mut serde_json::Value, key: &str, text: &str) -> Result<(), ConfigError> {
    use serde_json::Value;

    keys::check_path(key).map_err(|error| key_error(format!("--set {key}"), error))?;
    let value: Value = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_saphyr::from_str(text)
            .map_err(|error| ConfigError::SetParse { key: key.to_string(), message: one_line(&error) })?
    };

    let mut segments: Vec<&str> = key.split('.').collect();
    let last = segments.pop().unwrap_or_default();
    let mut node = tree;
    // A scalar on the path is replaced by a mapping. Removing a key that is not there changes nothing.
    for name in segments {
        if !node.is_object() {
            if value.is_null() {
                return Ok(());
            }
            *node = Value::Object(Default::default());
        }
        let map = node.as_object_mut().expect("the node is a mapping here");
        if value.is_null() && !map.contains_key(name) {
            return Ok(());
        }
        node = map.entry(name).or_insert(Value::Null);
    }
    if !node.is_object() {
        if value.is_null() {
            return Ok(());
        }
        *node = Value::Object(Default::default());
    }
    let map = node.as_object_mut().expect("the node is a mapping here");
    if value.is_null() {
        map.remove(last);
    } else {
        map.insert(last.to_string(), value);
    }
    Ok(())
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
fn anchor_source_rules(sources: &mut SourceFilter, starts: Starts) {
    for (items, start) in [(&mut sources.include, starts.include), (&mut sources.exclude, starts.exclude)] {
        if let Some(start) = start {
            for item in items.iter_mut() {
                let anchored = anchor(item, start);
                if anchored != *item {
                    sources.as_written.insert(anchored.clone(), std::mem::replace(item, anchored));
                }
            }
        }
    }
}

/// Makes the relative replacement of each remap rule absolute, so the
/// output stage never sees a relative one.
fn anchor_remap_targets(rules: &mut [Remap], starts: Starts) {
    if let Some(start) = starts.remap {
        for rule in rules.iter_mut().filter(|rule| !rule.to.is_absolute()) {
            rule.to = lexical_normalize(&start.join(&rule.to));
        }
    }
}

/// Checks the `schema` key before anything else is read from the file.
/// Only the integer 5 or the string "5" is accepted.
#[allow(clippy::result_large_err, reason = "config loading runs once at startup")]
fn check_schema(tree: &serde_json::Value, path: &Path) -> Result<(), ConfigError> {
    use serde_json::Value;

    let label = || path.display().to_string();
    let found = match tree {
        Value::Object(map) => {
            map.get("schema").ok_or_else(|| ConfigError::SchemaMissing { label: label() })?
        }
        Value::Null => return Err(ConfigError::SchemaMissing { label: label() }),
        _ => return Err(ConfigError::NotAMapping { label: label() }),
    };
    // The text of a number is how the file wrote it: an unquoted `4.2` is a float.
    let text = match found {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        _ => return Err(ConfigError::SchemaInvalid { label: label() }),
    };
    let supported = SUPPORTED_SCHEMA_VERSION.to_string();
    let plain_number =
        !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) && !text.starts_with('0');
    if text == supported {
        Ok(())
    } else if text == "4" || text.starts_with("4.") {
        Err(ConfigError::SchemaFromBear4 { label: label() })
    } else if plain_number && (text.len() > supported.len() || text > supported) {
        Err(ConfigError::SchemaTooNew { label: label(), found: text })
    } else {
        Err(ConfigError::SchemaInvalid { label: label() })
    }
}

/// Renders a parse error without the source snippet, which would spread one
/// diagnostic over several lines.
fn one_line(error: &serde_saphyr::Error) -> String {
    let mut options = serde_saphyr::RenderOptions::default();
    options.snippets = serde_saphyr::SnippetMode::Off;
    error.render_with_options(options)
}

/// One `label: a; b` part per source, in the order the sources first appear.
fn by_label(errors: &[(String, ValidationError)]) -> String {
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    for (label, error) in errors {
        match groups.iter_mut().find(|(known, _)| known == label) {
            Some((_, items)) => items.push(error.to_string()),
            None => groups.push((label, vec![error.to_string()])),
        }
    }
    groups
        .iter()
        .map(|(label, items)| format!("{label}: {}", items.join("; ")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Represents all possible configuration-related errors. Each one names the
/// file, or the override, the value came from.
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
    /// The value of an override is not YAML.
    #[error("--set {key}: cannot parse the value: {message}")]
    SetParse { key: String, message: String },
    #[error("{label}: the file has no `schema` key; write `schema: 5`")]
    SchemaMissing { label: String },
    #[error("{label}: the file is not a mapping of keys; it starts with `schema: 5`")]
    NotAMapping { label: String },
    #[error(
        "{label}: this file is from Bear 4 (schema 4.x); Bear 5 reads schema 5. Migrate it: {MIGRATION_GUIDE}"
    )]
    SchemaFromBear4 { label: String },
    #[error("{label}: schema {found} needs a newer Bear; this Bear reads schema {SUPPORTED_SCHEMA_VERSION}")]
    SchemaTooNew { label: String, found: String },
    #[error("{label}: the schema is not valid; write `schema: 5`")]
    SchemaInvalid { label: String },
    #[error(
        "{label}: unknown key `{key}`{}",
        suggestion.as_ref().map(|name| format!(", did you mean `{name}`?")).unwrap_or_default()
    )]
    UnknownKey { label: String, key: String, suggestion: Option<String> },
    #[error("{label}: invalid value for `{key}`, expected one of: {}", allowed.join(", "))]
    InvalidValue { label: String, key: String, allowed: &'static [&'static str] },
    #[error("{label}: invalid value for `{key}`, expected {expected}")]
    InvalidType { label: String, key: String, expected: &'static str },
    #[error("{label}: missing required key `{key}`")]
    MissingKey { label: String, key: String },
    /// A key has the wrong kind of value, or a required key is missing.
    #[error("{label}: {source}")]
    InvalidStructure {
        label: String,
        #[source]
        source: serde_json::Error,
    },
    /// Error when configuration validation fails. Each error names its own source.
    #[error("{}", by_label(errors))]
    Validation { errors: Vec<(String, ValidationError)> },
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
                directory:
                    path: canonical
                file:
                    path: canonical
                arguments:
                    write_as: arguments
                output:
                    include: true
            "#;

        let result = load(content);

        let expected = Main {
            schema: 5,
            base: None,
            intercept: Intercept { mode: InterceptMode::Wrapper, socket: None },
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
                directory: PathField { path: PathResolver::Canonical },
                file: PathField { path: PathResolver::Canonical },
                ..Entry::default()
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
              directory:
                path: absolute
              file:
                path: absolute
            "#;

        let result = load(content);

        let expected = Main {
            intercept: Intercept { mode: InterceptMode::Preload, socket: None },
            entry: Entry {
                directory: PathField { path: PathResolver::Absolute },
                file: PathField { path: PathResolver::Absolute },
                ..Entry::default()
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
    fn a_section_with_nothing_under_it_is_as_if_left_out() {
        for section in
            ["filter:", "filter:\n  sources:", "intercept:\n  socket:", "entry:", "entry:\n  file:"]
        {
            let result = load(&format!("schema: 5\n{section}\n"));

            assert_eq!(result, Main::default(), "section: {section}");
        }
    }

    #[test]
    fn test_response_file_inlining_parses_unset_false_and_true() {
        let cases = [
            ("schema: 5\n", None),
            ("schema: 5\nentry:\n  arguments:\n    from_response_files: false\n", Some(false)),
            ("schema: 5\nentry:\n  arguments:\n    from_response_files: true\n", Some(true)),
        ];

        for (yaml, expected) in cases {
            let result = load(yaml);

            assert_eq!(result.entry.arguments.from_response_files, expected, "yaml: {yaml:?}");
        }
        assert_eq!(Main::default().entry.arguments.from_response_files, None);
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
            ("schema: 5\nentry:\n  arguments:\n    bogus: true\n", "entry.arguments.bogus"),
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
            ("schema: 5\nentry:\n  path:\n    remap: []\n", "entry.path", "paths"),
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
    fn keys_that_belong_to_the_command_line_are_unknown() {
        let cases = [
            ("output: out.json\n", "output"),
            ("append: true\n", "append"),
            ("no_local_lookups: true\n", "no_local_lookups"),
            ("log_level: debug\n", "log_level"),
            ("entry:\n  paths:\n    output: out.json\n", "entry.paths.output"),
        ];
        for (body, key) in cases {
            let message = rejected(&format!("schema: 5\n{body}"), true);
            assert!(message.contains("unknown key") && message.contains(key), "{body}: {message}");
        }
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
                "schema: 5\nentry:\n  file:\n    path: nowhere\n",
                "entry.file.path",
                vec!["as-is", "absolute", "canonical", "relative"],
            ),
            (
                "schema: 5\nentry:\n  arguments:\n    write_as: text\n",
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
    fn hint_accepts_a_name_pattern() {
        accepted("schema: 5\nrecognize:\n  - match: \"xtensa-*-elf-gcc\"\n    as: gcc\n");
    }

    // Requirements: recognition-compiler-names
    #[test]
    fn hint_with_a_broken_name_pattern_is_an_error() {
        let message = rejected("schema: 5\nrecognize:\n  - match: \"[abc\"\n    as: gcc\n", true);

        assert!(message.contains("[abc"), "{message}");
        assert!(message.contains("recognize"), "{message}");
    }

    // Requirements: output-tool-filter
    #[test]
    fn tool_exclude_accepts_a_name_pattern() {
        accepted("schema: 5\nfilter:\n  tools:\n    exclude: [\"nv*\"]\n");
    }

    // Requirements: output-tool-filter
    #[test]
    fn tool_exclude_rejects_a_name_pattern_that_does_not_compile() {
        let message = rejected("schema: 5\nfilter:\n  tools:\n    exclude: [\"[abc\"]\n", true);

        assert!(message.contains("[abc"), "{message}");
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
                "schema: 5\nentry:\n  output:\n    include: yes please\n",
                "entry.output.include",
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

    // Requirements: cli-configuration-file
    #[test]
    fn path_format_error_names_the_override_of_either_field() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            ("schema: 5\nentry:\n  file:\n    path: absolute\n", "entry.directory.path", "canonical"),
            ("schema: 5\nentry:\n  directory:\n    path: canonical\n", "entry.file.path", "absolute"),
        ];
        for (file, key, value) in cases {
            std::fs::write(dir.path().join("bear.yml"), file).unwrap();
            let path = dir.path().join("bear.yml").display().to_string();
            let context = intercept_supervisor::context::Context::capture().unwrap();

            let result = Loader::load(&context, &Some(path), &[(key.to_string(), value.to_string())], true);

            let message = result.unwrap_err().to_string();
            assert!(message.contains(&format!("--set {key}")), "{message}");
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
            ("schema: 5\nentry:\n  directory:\n    path: canonical\n", "entry.directory.path"),
            ("schema: 5\nentry:\n  file:\n    path: canonical\n", "entry.file.path"),
            ("schema: 5\nheaders:\n  from: siblings\n", "headers"),
            ("schema: 5\nentry:\n  arguments:\n    from_response_files: true\n", "from_response_files"),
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
  directory:
    path: canonical
  file:
    path: relative
  arguments:
    write_as: arguments
    from_response_files: true
    from_environment: true
  output:
    include: true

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

    fn project_as(dir: &[&str], origin: Origin) -> (PathBuf, Origin) {
        let mut parts = dir.to_vec();
        parts.push("bear.yml");
        (at(&parts), origin)
    }

    fn project(dir: &[&str]) -> (PathBuf, Origin) {
        project_as(dir, Origin::Parent)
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

        let mut expected = vec![
            project_as(&["p", "build"], Origin::CurrentDir),
            project_as(&["p"], Origin::Parent),
            project_as(&[], Origin::Parent),
        ];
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
            ("file in a parent", &none, at(&["p", "bear.yml"]), Origin::Parent, Some(at(&["p"]))),
            (
                "named, relative",
                &none,
                PathBuf::from("conf/bear.yml"),
                Origin::Named,
                Some(at(&["p", "build", "conf"])),
            ),
            ("named, no directory", &none, PathBuf::from("bear.yml"), Origin::Named, Some(cwd.clone())),
            ("named, dot dot", &none, PathBuf::from("../bear.yml"), Origin::Named, Some(at(&["p"]))),
            ("user dir, no base", &none, at(&["u", "bear.yml"]), Origin::UserDir, None),
            ("user dir, base", &with_base, at(&["u", "bear.yml"]), Origin::UserDir, Some(at(&["base"]))),
            ("project, base wins", &with_base, at(&["p", "bear.yml"]), Origin::Named, Some(at(&["base"]))),
            (
                "relative base is ignored",
                &relative_base,
                at(&["p", "bear.yml"]),
                Origin::Named,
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
        let project = dir.path().to_path_buf();
        let path = write_config(&project, "bear.yml", RULES);
        let cwd = project.join("build");

        let result = Loader::read(&path, Origin::Named, &cwd, true).unwrap();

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
        let user = dir.path().to_path_buf();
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

/// One-off overrides (bear-7lb.2).
#[cfg(test)]
mod override_tests {
    use super::*;
    use crate::config::{Filter, MissingSources, OutputFields};
    use serde_json::{Value, json};

    fn parse(yaml: &str) -> Value {
        serde_saphyr::from_str(yaml).unwrap()
    }

    fn root() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" })
    }

    fn at(parts: &[&str]) -> PathBuf {
        parts.iter().fold(root(), |path, part| path.join(part))
    }

    fn pair(key: &str, value: &str) -> (String, String) {
        (key.to_string(), value.to_string())
    }

    fn origins(file: Option<PathBuf>, set_keys: &[&str]) -> Origins {
        Origins {
            file,
            origin: None,
            cwd: at(&["cwd"]),
            start: None,
            present: Vec::new(),
            set_keys: set_keys.iter().map(|key| key.to_string()).collect(),
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_apply_override_edits_the_tree() {
        let cases = [
            (
                "create the path",
                "schema: 5\n",
                "filter.sources.exclude",
                "[a]",
                "{schema: 5, filter: {sources: {exclude: [a]}}}",
            ),
            (
                "keep the siblings",
                "{schema: 5, filter: {missing_sources: keep, sources: {include: [x]}}}",
                "filter.sources.exclude",
                "[a]",
                "{schema: 5, filter: {missing_sources: keep, sources: {include: [x], exclude: [a]}}}",
            ),
            (
                "a list replaces the list",
                "{schema: 5, filter: {sources: {exclude: [a, b]}}}",
                "filter.sources.exclude",
                "[c]",
                "{schema: 5, filter: {sources: {exclude: [c]}}}",
            ),
            (
                "a mapping replaces the section",
                "{schema: 5, filter: {missing_sources: keep, duplicates: [file]}}",
                "filter",
                "{missing_sources: drop}",
                "{schema: 5, filter: {missing_sources: drop}}",
            ),
            (
                "null removes the key",
                "{schema: 5, filter: {missing_sources: keep, duplicates: [file]}}",
                "filter.missing_sources",
                "null",
                "{schema: 5, filter: {duplicates: [file]}}",
            ),
            ("an empty value is null", "{schema: 5, base: /x}", "base", "", "{schema: 5}"),
            (
                "null on a missing path changes nothing",
                "schema: 5\n",
                "filter.sources.exclude",
                "null",
                "schema: 5\n",
            ),
            (
                "a scalar on the path is replaced",
                "{schema: 5, filter: 3}",
                "filter.missing_sources",
                "keep",
                "{schema: 5, filter: {missing_sources: keep}}",
            ),
            (
                "a null section on the path is replaced",
                "{schema: 5, filter: null}",
                "filter.missing_sources",
                "keep",
                "{schema: 5, filter: {missing_sources: keep}}",
            ),
            (
                "the value is YAML",
                "schema: 5\n",
                "entry.output.include",
                "true",
                "{schema: 5, entry: {output: {include: true}}}",
            ),
        ];

        for (case, file, key, value, expected) in cases {
            let mut sut = parse(file);

            let result = apply_override(&mut sut, key, value);

            assert!(result.is_ok(), "case: {case}: {result:?}");
            assert_eq!(sut, parse(expected), "case: {case}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_apply_override_checks_the_key_before_the_value() {
        let mut sut = json!({"schema": 5});

        let result = apply_override(&mut sut, "filter.sourcez", "[unclosed");

        let message = result.unwrap_err().to_string();
        assert!(message.contains("--set filter.sourcez") && message.contains("unknown key"), "{message}");
        assert_eq!(sut, json!({"schema": 5}));
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_apply_override_names_a_value_that_is_not_yaml() {
        let mut sut = json!({"schema": 5});

        let result = apply_override(&mut sut, "filter.duplicates", "[file");

        let message = result.unwrap_err().to_string();
        assert!(message.starts_with("--set filter.duplicates:"), "{message}");
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_name_of_prefers_the_last_override_around_the_key() {
        let file = Some(at(&["p", "bear.yml"]));
        let cases = [
            (
                "no override",
                origins(file.clone(), &[]),
                "filter.missing_sources",
                at(&["p", "bear.yml"]).display().to_string(),
            ),
            (
                "the same key",
                origins(file.clone(), &["filter.missing_sources"]),
                "filter.missing_sources",
                "--set filter.missing_sources".to_string(),
            ),
            (
                "a section around",
                origins(file.clone(), &["filter"]),
                "filter.sources.exclude",
                "--set filter".to_string(),
            ),
            (
                "a key below the section",
                origins(file.clone(), &["filter.sources.exclude"]),
                "filter",
                "--set filter.sources.exclude".to_string(),
            ),
            (
                "a list item",
                origins(file.clone(), &["filter.sources.exclude"]),
                "filter.sources.exclude[2]",
                "--set filter.sources.exclude".to_string(),
            ),
            (
                "a sibling",
                origins(file.clone(), &["filter.sources.include"]),
                "filter.sources.exclude",
                at(&["p", "bear.yml"]).display().to_string(),
            ),
            (
                "a longer name",
                origins(file.clone(), &["filter.sources"]),
                "filter.sources_x",
                at(&["p", "bear.yml"]).display().to_string(),
            ),
            (
                "the last wins",
                origins(file.clone(), &["filter", "filter.sources"]),
                "filter.sources.exclude",
                "--set filter.sources".to_string(),
            ),
            ("no file, no override", origins(None, &[]), "base", "configuration".to_string()),
        ];

        for (case, sut, key, expected) in cases {
            let result = sut.name_of(key);

            assert_eq!(result, expected, "case: {case}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_start_for_a_list_from_an_override_is_the_current_directory() {
        let file_start = at(&["p"]);
        let cases = [
            ("no override", origins(None, &[]), Some(file_start.clone())),
            ("the list", origins(None, &["filter.sources.exclude"]), Some(at(&["cwd"]))),
            ("a section around", origins(None, &["filter.sources"]), Some(at(&["cwd"]))),
            ("the other list", origins(None, &["filter.sources.include"]), Some(file_start.clone())),
            ("base is not a list", origins(None, &["base"]), Some(file_start.clone())),
        ];

        for (case, sut, expected) in cases {
            let result = sut.start_for("filter.sources.exclude", Some(&file_start));

            assert_eq!(result.map(Path::to_path_buf), expected, "case: {case}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_start_for_without_a_file_start_is_none_for_a_file_list() {
        let sut = origins(None, &[]);

        let result = sut.start_for("filter.sources.exclude", None);

        assert_eq!(result, None);
    }

    #[allow(clippy::result_large_err, reason = "a test helper over the loader")]
    fn assemble_file(
        yaml: &str,
        overrides: &[(String, String)],
        cwd: &Path,
        dir: &Path,
    ) -> Result<(Main, Origins), ConfigError> {
        let path = dir.join("bear.yml");
        std::fs::write(&path, yaml).unwrap();
        Loader::assemble(Some((path, Origin::Named)), overrides, cwd, true)
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_assemble_overrides_the_file_and_names_the_origin() {
        let dir = tempfile::tempdir().unwrap();
        let file = "schema: 5\nfilter:\n  missing_sources: keep\n  duplicates: [file]\n";
        let overrides = [pair("filter.missing_sources", "drop"), pair("filter.missing_sources", "keep")];

        let result = assemble_file(file, &overrides, dir.path(), dir.path());

        let (main, origins) = result.unwrap();
        assert_eq!(main.filter.missing_sources, MissingSources::Keep);
        assert_eq!(main.filter.duplicates, vec![OutputFields::File]);
        assert_eq!(origins.name_of("filter.missing_sources"), "--set filter.missing_sources");
        assert_eq!(origins.name_of("filter.duplicates"), dir.path().join("bear.yml").display().to_string());
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_assemble_without_a_file_starts_from_the_defaults() {
        let overrides = [pair("filter.missing_sources", "keep")];

        let result = Loader::assemble(None, &overrides, &at(&["cwd"]), true);

        let (main, origins) = result.unwrap();
        let expected = Main {
            filter: Filter { missing_sources: MissingSources::Keep, ..Filter::default() },
            ..Main::default()
        };
        assert_eq!(main, expected);
        assert_eq!(origins.name_of("recognize"), "configuration");
    }

    // Requirements: cli-configuration-file, output-source-filter
    #[test]
    fn test_assemble_anchors_each_list_at_its_own_start() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_path_buf();
        let cwd = project.join("build");
        let file = "schema: 5\nfilter:\n  sources:\n    include: [./src]\n    exclude: [./src/test]\n";
        let overrides = [pair("filter.sources.exclude", "[./gen]")];

        let result = assemble_file(file, &overrides, &cwd, &project);

        let (main, _) = result.unwrap();
        assert_eq!(main.filter.sources.include, vec![project.join("src").to_string_lossy().into_owned()]);
        assert_eq!(main.filter.sources.exclude, vec![cwd.join("gen").to_string_lossy().into_owned()]);
        let written = |anchored: std::path::PathBuf| {
            main.filter.sources.as_written.get(anchored.to_str().unwrap()).map(String::as_str)
        };
        assert_eq!(written(project.join("src")), Some("./src"));
        assert_eq!(written(cwd.join("gen")), Some("./gen"));
    }

    // Requirements: cli-configuration-file, output-source-filter
    #[test]
    fn test_assemble_a_list_from_an_override_ignores_the_base() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("build");
        let file = format!("schema: 5\nbase: '{}'\n", at(&["b"]).to_str().unwrap());
        let overrides = [pair("filter.sources.exclude", "[./gen]")];

        let result = assemble_file(&file, &overrides, &cwd, dir.path());

        let (main, _) = result.unwrap();
        assert_eq!(main.filter.sources.exclude, vec![cwd.join("gen").to_string_lossy().into_owned()]);
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_assemble_a_relative_base_override_is_named() {
        let dir = tempfile::tempdir().unwrap();

        let result = assemble_file("schema: 5\n", &[pair("base", ".")], dir.path(), dir.path());

        let message = result.unwrap_err().to_string();
        assert!(message.starts_with("--set base:"), "{message}");
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_validation_errors_of_one_source_share_its_label() {
        let errors = vec![
            ("/p/bear.yml".to_string(), ValidationError::EmptyDuplicates),
            ("--set base".to_string(), ValidationError::BaseNotAbsolute { path: ".".into() }),
            ("/p/bear.yml".to_string(), ValidationError::HeadersWithoutFrom),
        ];

        let result = by_label(&errors);

        assert_eq!(
            result,
            "/p/bear.yml: filter.duplicates is empty; list at least one field; \
             headers needs `from`: one of siblings, dependency-files; \
             --set base: base must be an absolute path: '.'"
        );
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_assemble_names_each_validation_error_by_its_own_source() {
        let dir = tempfile::tempdir().unwrap();
        let file = "schema: 5\nfilter:\n  duplicates: [command, arguments]\n";
        let overrides = [pair("base", ".")];

        let result = assemble_file(file, &overrides, dir.path(), dir.path());

        let message = result.unwrap_err().to_string();
        assert!(message.contains("--set base: base must be an absolute path"), "{message}");
        assert!(message.contains("bear.yml: filter.duplicates cannot hold both"), "{message}");
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_assemble_names_the_override_for_a_bad_value_and_the_file_for_a_bad_file_key() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            (
                "schema: 5\n",
                pair("filter.missing_sources", "maybe"),
                "--set filter.missing_sources: invalid value",
            ),
            ("schema: 5\nfilter:\n  missing_sources: maybe\n", pair("base", "/x"), "bear.yml: invalid value"),
            ("schema: 5\n", pair("filter", "{missing_sources: maybe}"), "--set filter: invalid value"),
            ("schema: 5\n", pair("filter.sources", "3"), "--set filter.sources:"),
        ];

        for (file, over, expected) in cases {
            let result = assemble_file(file, std::slice::from_ref(&over), dir.path(), dir.path());

            let message = result.unwrap_err().to_string();
            assert!(message.contains(expected), "case: {over:?}: {message}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_assemble_checks_the_schema_of_the_file_before_the_overrides() {
        let dir = tempfile::tempdir().unwrap();

        let result = assemble_file("schema: 4.2\n", &[pair("filter.sourcez", "1")], dir.path(), dir.path());

        let message = result.unwrap_err().to_string();
        assert!(message.contains("Bear 4"), "{message}");
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_assemble_null_turns_a_section_off() {
        let dir = tempfile::tempdir().unwrap();
        let file = "schema: 5\nfilter:\n  tools:\n    exclude: [nvcc]\n  missing_sources: keep\n";

        let result = assemble_file(file, &[pair("filter", "null")], dir.path(), dir.path());

        let (main, _) = result.unwrap();
        assert_eq!(main.filter, Filter::default());
    }

    fn located(file: &Path, origin: Origin, cwd: &Path) -> Origins {
        Origins {
            file: Some(file.to_path_buf()),
            origin: Some(origin),
            cwd: cwd.to_path_buf(),
            start: None,
            present: Vec::new(),
            set_keys: Vec::new(),
        }
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_header_names_the_file_and_how_it_was_found() {
        let cwd = at(&["p", "a", "b"]);
        type Case<'a> = (&'a str, Origins, String);
        let user = at(&["u", "bear.yml"]);
        let cases: Vec<Case> = vec![
            ("none", origins(None, &[]), "# file: none (built-in defaults)".to_string()),
            (
                "named",
                located(Path::new("x/other.yml"), Origin::Named, &cwd),
                "# file: x/other.yml (named with --config)".to_string(),
            ),
            (
                "current",
                located(&cwd.join("bear.yml"), Origin::CurrentDir, &cwd),
                "# file: ./bear.yml (found in the current directory)".to_string(),
            ),
            (
                "parent",
                located(&at(&["p", "a", "bear.yml"]), Origin::Parent, &cwd),
                "# file: ../bear.yml (found walking up from the current directory)".to_string(),
            ),
            (
                "grandparent",
                located(&at(&["p", "bear.yml"]), Origin::Parent, &cwd),
                "# file: ../../bear.yml (found walking up from the current directory)".to_string(),
            ),
            (
                "user",
                located(&user, Origin::UserDir, &cwd),
                format!("# file: {} (found in the user configuration directory)", user.display()),
            ),
        ];

        for (case, sut, expected) in cases {
            let result = sut.header();

            assert_eq!(result, expected, "case: {case}");
        }
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_header_names_the_start_directory_of_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        let (_, sut) = assemble_file("schema: 5\n", &[], dir.path(), dir.path()).unwrap();

        let result = sut.header();

        let start = lexical_normalize(dir.path());
        assert!(result.ends_with(&format!("\n# relative paths start from: {}", start.display())), "{result}");
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_mark_tells_default_override_and_file_apart() {
        let dir = tempfile::tempdir().unwrap();
        let file = "schema: 5\nfilter:\n  missing_sources: keep\n  duplicates: [file]\n";
        let overrides = [pair("filter.duplicates", "[directory]"), pair("entry.output.include", "false")];
        let (_, sut) = assemble_file(file, &overrides, dir.path(), dir.path()).unwrap();
        let cases = [
            ("filter.missing_sources", Mark::File),
            ("filter.duplicates", Mark::Override),
            ("entry.output.include", Mark::Override),
            ("entry.arguments.write_as", Mark::Default),
            ("intercept.mode", Mark::Default),
        ];

        for (key, expected) in cases {
            let result = sut.mark(key);

            assert_eq!(result, expected, "case: {key}");
        }
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_mark_of_a_key_removed_by_an_override_is_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let file = "schema: 5\nfilter:\n  missing_sources: keep\n";

        let (_, sut) =
            assemble_file(file, &[pair("filter.missing_sources", "null")], dir.path(), dir.path()).unwrap();

        assert_eq!(sut.mark("filter.missing_sources"), Mark::Default);
    }
}

#[cfg(test)]
mod remap_tests {
    use super::*;

    fn at(parts: &[&str]) -> PathBuf {
        let root = PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" });
        parts.iter().fold(root, |path, part| path.join(part))
    }

    /// A path as a double-quoted YAML string, so backslashes survive.
    fn quoted(path: &Path) -> String {
        serde_json::to_string(path.to_str().unwrap()).unwrap()
    }

    fn remap_file(from: &Path, to: &str) -> String {
        format!("schema: 5\nentry:\n  paths:\n    remap:\n      - from: {}\n        to: {to}\n", quoted(from))
    }

    fn write_config(dir: &Path, name: &str, yaml: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, yaml).unwrap();
        path
    }

    fn rule(from: PathBuf, to: PathBuf) -> Remap {
        Remap { from, to }
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_rules_load_in_the_order_written() {
        let dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            "schema: 5\nentry:\n  paths:\n    remap:\n      - {{from: {}, to: {}}}\n      - {{from: {}, to: {}}}\n",
            quoted(&at(&["src"])),
            quoted(&at(&["host"])),
            quoted(&at(&["opt"])),
            quoted(&at(&["other"])),
        );
        let path = write_config(dir.path(), "bear.yml", &yaml);

        let result = Loader::read(&path, Origin::Named, dir.path(), true).unwrap();

        let expected = vec![rule(at(&["src"]), at(&["host"])), rule(at(&["opt"]), at(&["other"]))];
        assert_eq!(result.entry.paths.remap, expected);
    }

    // Requirements: output-path-format
    #[test]
    fn test_a_relative_replacement_starts_at_the_directory_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_path_buf();
        let cases = [
            (".", project.clone()),
            ("./out", project.join("out")),
            ("gen/x", project.join("gen").join("x")),
        ];

        for (to, expected) in cases {
            let path = write_config(&project, "bear.yml", &remap_file(&at(&["src"]), &quoted(Path::new(to))));

            let result = Loader::read(&path, Origin::Named, &project.join("build"), true).unwrap();

            assert_eq!(result.entry.paths.remap, vec![rule(at(&["src"]), expected)], "case: {to}");
        }
    }

    // Requirements: output-path-format, cli-configuration-file
    #[test]
    fn test_a_relative_replacement_starts_at_the_base_when_it_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let base = at(&["b"]);
        let yaml = format!("{}base: {}\n", remap_file(&at(&["src"]), "."), quoted(&base));
        let path = write_config(dir.path(), "bear.yml", &yaml);

        let result = Loader::read(&path, Origin::Named, dir.path(), true).unwrap();

        assert_eq!(result.entry.paths.remap, vec![rule(at(&["src"]), base)]);
    }

    // Requirements: output-path-format
    #[test]
    fn test_a_relative_replacement_from_an_override_starts_at_the_current_directory() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("build");
        let path = write_config(dir.path(), "bear.yml", "schema: 5\n");
        let value = format!("[{{from: {}, to: .}}]", quoted(&at(&["src"])));
        let overrides = [("entry.paths.remap".to_string(), value)];

        let (result, origins) =
            Loader::assemble(Some((path, Origin::Named)), &overrides, &cwd, true).unwrap();

        assert_eq!(result.entry.paths.remap, vec![rule(at(&["src"]), cwd)]);
        assert_eq!(origins.mark("entry.paths.remap"), Mark::Override);
    }

    // Requirements: output-path-format, cli-configuration-file
    #[test]
    fn test_a_relative_replacement_in_a_user_directory_file_needs_a_base() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(dir.path(), "bear.yml", &remap_file(&at(&["src"]), "."));

        let result = Loader::read(&path, Origin::UserDir, dir.path(), true);

        let message = result.unwrap_err().to_string();
        assert!(message.contains("entry.paths.remap") && message.contains("set base"), "{message}");
    }

    // Requirements: output-path-format
    #[test]
    fn test_a_relative_prefix_is_an_error_that_names_the_rule() {
        let dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            "schema: 5\nentry:\n  paths:\n    remap:\n      - {{from: {}, to: {}}}\n      - {{from: src, to: {}}}\n",
            quoted(&at(&["a"])),
            quoted(&at(&["b"])),
            quoted(&at(&["c"]))
        );
        let path = write_config(dir.path(), "bear.yml", &yaml);

        let result = Loader::read(&path, Origin::Named, dir.path(), true);

        let message = result.unwrap_err().to_string();
        assert!(message.contains("bear.yml"), "{message}");
        assert!(message.contains("entry.paths.remap[1]") && message.contains("src"), "{message}");
        assert!(!message.contains("remap[0]"), "{message}");
    }

    // Requirements: output-path-format
    #[test]
    fn test_a_rule_needs_both_sides() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            ("{from: /src}", "entry.paths.remap[0].to"),
            ("{to: /host}", "entry.paths.remap[0].from"),
            ("{from: /src, to: }", "entry.paths.remap[0].to"),
        ];

        for (rule, key) in cases {
            let yaml = format!("schema: 5\nentry:\n  paths:\n    remap: [{rule}]\n");
            let path = write_config(dir.path(), "bear.yml", &yaml);

            let result = Loader::read(&path, Origin::Named, dir.path(), true);

            let message = result.unwrap_err().to_string();
            assert!(message.contains(key), "case {rule}: {message}");
        }
    }

    // Requirements: output-path-format
    #[test]
    fn test_a_misspelled_rule_key_gets_a_suggestion() {
        let dir = tempfile::tempdir().unwrap();
        let yaml = "schema: 5\nentry:\n  paths:\n    remap:\n      - {form: /src, to: /host}\n";
        let path = write_config(dir.path(), "bear.yml", yaml);

        let result = Loader::read(&path, Origin::Named, dir.path(), true);

        let message = result.unwrap_err().to_string();
        assert!(message.contains("entry.paths.remap[0].form") && message.contains("from"), "{message}");
    }

    // Requirements: output-path-format, cli-input-from-another-machine
    #[test]
    fn test_remap_needs_no_local_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(dir.path(), "bear.yml", &remap_file(&at(&["src"]), "."));

        let result = Loader::read(&path, Origin::Named, dir.path(), false);

        assert!(result.is_ok(), "{result:?}");
    }

    // Requirements: output-path-format
    #[test]
    fn test_no_rules_by_default() {
        let result = Main::default();

        assert!(result.entry.paths.remap.is_empty());
    }
}
