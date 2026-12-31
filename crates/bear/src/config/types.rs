// SPDX-License-Identifier: GPL-3.0-or-later

use std::fmt;
use std::path::PathBuf;

/// Represents the application configuration (schema 5).
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Main {
    pub schema: u32,
    /// The directory relative paths in the file start from. Absolute only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<PathBuf>,
    #[serde(default)]
    pub intercept: Intercept,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recognize: Vec<Hint>,
    #[serde(default)]
    pub filter: Filter,
    #[serde(default)]
    pub entry: Entry,
    /// Present means header entries are on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<Headers>,
}

impl Default for Main {
    fn default() -> Self {
        Self {
            schema: SUPPORTED_SCHEMA_VERSION,
            base: None,
            intercept: Intercept::default(),
            recognize: vec![],
            filter: Filter::default(),
            entry: Entry::default(),
            headers: None,
        }
    }
}

impl fmt::Display for Main {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Configuration:")?;
        match serde_saphyr::to_string(self) {
            Ok(yaml_string) => {
                for line in yaml_string.lines() {
                    writeln!(f, "{}", line)?;
                }
                Ok(())
            }
            Err(_) => Err(fmt::Error),
        }
    }
}

/// The interception configuration: the mechanism and the report socket.
#[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Intercept {
    #[serde(default)]
    pub mode: InterceptMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<Socket>,
}

impl Intercept {
    /// The `socket` section, or `None` when it is absent or has no key.
    ///
    /// An empty section counts as absent. Only `dir` turns off the fallback
    /// to the loopback interface; the caller decides that.
    pub fn effective_socket(&self) -> Option<&Socket> {
        self.socket.as_ref().filter(|socket| socket.dir.is_some() || socket.access.is_some())
    }
}

/// How the interception is injected into the build.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum InterceptMode {
    #[serde(rename = "wrapper")]
    Wrapper,
    #[serde(rename = "preload")]
    Preload,
}

/// The default intercept mode is varying based on the target operating system.
impl Default for InterceptMode {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows"))]
    fn default() -> Self {
        InterceptMode::Wrapper
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
    fn default() -> Self {
        InterceptMode::Preload
    }
}

/// The `intercept.socket` section: where the report socket lives and who may use it.
#[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Socket {
    /// An existing absolute directory. Bear makes its own directory inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<SocketAccess>,
}

/// Who may connect to the report socket.
#[derive(Copy, Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SocketAccess {
    /// The user who runs Bear.
    Owner,
    /// Every user.
    All,
}

/// A `recognize` item: a program that matches `match_` is a tool of family `as_`.
///
/// `as_` holds the spelling the user wrote, verbatim. Resolving it onto a
/// compiler family is semantic analysis, not schema validation, so it happens
/// in the wiring layer (`modes`) against the semantic hint builder. It is
/// optional here only so the validation can name the item that lacks it.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hint {
    #[serde(rename = "match")]
    pub match_: String,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub as_: Option<String>,
}

impl Hint {
    /// A match with a path separator is a path; any other is a name.
    pub fn is_path(&self) -> bool {
        is_path(&self.match_)
    }
}

/// A `recognize.match` or `filter.tools.exclude` item with a path separator is a path.
pub fn is_path(item: &str) -> bool {
    item.contains('/') || item.contains(std::path::MAIN_SEPARATOR)
}

/// A name with a glob character (`*`, `?`, `[`) is a name pattern.
pub fn is_pattern(item: &str) -> bool {
    item.contains(['*', '?', '['])
}

/// Every way an entry can be dropped.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    #[serde(default)]
    pub tools: ToolFilter,
    #[serde(default)]
    pub sources: SourceFilter,
    /// The fields that make two entries the same entry.
    #[serde(default = "default_duplicates")]
    pub duplicates: Vec<OutputFields>,
    #[serde(default)]
    pub missing_sources: MissingSources,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            tools: ToolFilter::default(),
            sources: SourceFilter::default(),
            duplicates: default_duplicates(),
            missing_sources: MissingSources::default(),
        }
    }
}

fn default_duplicates() -> Vec<OutputFields> {
    vec![OutputFields::Directory, OutputFields::File]
}

/// Drops the entries of the listed tools.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolFilter {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

/// Keeps or drops entries by their source path. The include list holds paths;
/// the exclude list holds paths, patterns and bare names (`SourceRule`).
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceFilter {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// For a relative rule that the loader anchored: the text as the user wrote it,
    /// by the anchored text. Used to name the rule in messages, never to match.
    #[serde(skip)]
    pub as_written: std::collections::HashMap<String, String>,
}

/// The wording of a rule is not part of the configuration's meaning.
impl PartialEq for SourceFilter {
    fn eq(&self, other: &Self) -> bool {
        self.include == other.include && self.exclude == other.exclude
    }
}

/// What to do with an entry whose source file is known to be missing.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MissingSources {
    #[default]
    Drop,
    Keep,
}

/// Represent the fields of the JSON compilation database record.
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum OutputFields {
    #[serde(rename = "directory")]
    Directory,
    #[serde(rename = "file")]
    File,
    #[serde(rename = "arguments")]
    Arguments,
    #[serde(rename = "command")]
    Command,
    #[serde(rename = "output")]
    Output,
}

/// The shape of each entry.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    #[serde(default)]
    pub directory: PathField,
    #[serde(default)]
    pub file: PathField,
    #[serde(default)]
    pub arguments: ArgumentsFields,
    #[serde(default)]
    pub output: OutputField,
    #[serde(default)]
    pub paths: Paths,
}

/// An entry field that holds a path.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PathField {
    /// How the path is formatted.
    #[serde(default)]
    pub path: PathResolver,
}

/// Settings that apply to every path of an entry.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Paths {
    /// Prefix rules that move the paths of an entry. No rule, no change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remap: Vec<Remap>,
}

/// A `remap` rule: the path prefix `from` is replaced by `to`.
///
/// Both are required. A relative `to` starts from the directory relative
/// paths in the file start from; the loader makes it absolute.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Remap {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Path resolver options matching the YAML format.
#[derive(Copy, Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum PathResolver {
    /// Leave the path as is without any transformation. (Default)
    #[default]
    #[serde(rename = "as-is")]
    AsIs,
    /// The path will be resolved to the canonical path.
    #[serde(rename = "canonical")]
    Canonical,
    /// The path will be resolved to the relative path to the directory attribute.
    #[serde(rename = "relative")]
    Relative,
    /// The path will be resolved to an absolute path.
    #[serde(rename = "absolute")]
    Absolute,
}

/// The `output` field of an entry.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct OutputField {
    /// Write the field. Enabled by default.
    #[serde(default = "default_enabled")]
    pub include: bool,
}

impl Default for OutputField {
    fn default() -> Self {
        Self { include: true }
    }
}

/// The JSON field that carries the arguments.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WriteAs {
    /// An `arguments` array. (Default)
    #[default]
    Arguments,
    /// A `command` string.
    Command,
}

/// Controls how the arguments of each entry are assembled and written.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArgumentsFields {
    #[serde(default)]
    pub write_as: WriteAs,
    /// Replace `@file` response-file references with their tokenized contents.
    /// Unset means on, except off when the input comes from another machine.
    /// Off records an `@file` argument verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_response_files: Option<bool>,
    /// Fold compiler environment variables (e.g. `CPATH`) into each entry's
    /// arguments as explicit flags. Enabled by default.
    #[serde(default = "default_enabled")]
    pub from_environment: bool,
}

impl Default for ArgumentsFields {
    fn default() -> Self {
        Self { write_as: WriteAs::default(), from_response_files: None, from_environment: true }
    }
}

/// Configuration for synthesizing compilation database entries for header files.
///
/// The section is a rule: leave it out and there are no header entries.
/// Which file extensions count as headers is fixed (a built-in C-family
/// header set), not configurable here. `from` is required once the section
/// is written, which validation checks so it can list the choices.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Headers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<HeaderStrategy>,
}

/// Strategy for discovering header files and their donor translation unit.
#[derive(Copy, Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeaderStrategy {
    /// Clone from a compiled source in the same directory as the header.
    Siblings,
    /// Read the dependency files the build already emitted.
    DependencyFiles,
}

pub(crate) const SUPPORTED_SCHEMA_VERSION: u32 = 5;

fn default_enabled() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_headers_default_is_no_strategy() {
        let result = Headers::default();

        assert_eq!(result.from, None);
    }

    #[test]
    fn test_header_strategy_deserializes_kebab_case_variants() {
        let cases =
            [("siblings", HeaderStrategy::Siblings), ("dependency-files", HeaderStrategy::DependencyFiles)];

        for (input, expected) in cases {
            let yaml = format!("from: {input}");

            let result: Headers = serde_saphyr::from_str(&yaml).unwrap();

            assert_eq!(result.from, Some(expected), "case: from: {input}");
        }
    }

    #[test]
    fn test_header_strategy_rejects_unknown_variant() {
        let yaml = "from: unknown";

        let result: Result<Headers, _> = serde_saphyr::from_str(yaml);

        assert!(result.is_err(), "expected deserialization to fail for: {yaml}");
    }

    #[test]
    fn hint_as_spelling_is_kept_verbatim() {
        // The schema layer validates nothing about `as:`: it round-trips the
        // spelling the user wrote, whatever it is.
        let cases = ["gcc", "ccache", "not-a-compiler"];

        for spelling in cases {
            let yaml = format!("match: /usr/bin/cc\nas: {spelling}");

            let result: Hint = serde_saphyr::from_str(&yaml).unwrap();

            assert_eq!(result.as_.as_deref(), Some(spelling), "case: as: {spelling}");
        }
    }

    fn parse_intercept(yaml: &str) -> Intercept {
        serde_saphyr::from_str(yaml).unwrap()
    }

    // Requirements: interception-report-channel
    #[test]
    fn test_intercept_without_socket_parses() {
        let cases = [("mode: wrapper", InterceptMode::Wrapper), ("mode: preload", InterceptMode::Preload)];

        for (yaml, mode) in cases {
            let result = parse_intercept(yaml);

            assert_eq!(result, Intercept { mode, socket: None }, "case: {yaml}");
        }
    }

    // Requirements: interception-report-channel
    #[test]
    fn test_intercept_socket_keys_parse() {
        let cases = [
            ("dir: /run/build", Some(PathBuf::from("/run/build")), None),
            ("access: owner", None, Some(SocketAccess::Owner)),
            ("access: all", None, Some(SocketAccess::All)),
            ("dir: /run/build\n    access: all", Some(PathBuf::from("/run/build")), Some(SocketAccess::All)),
        ];

        for (keys, dir, access) in cases {
            let yaml = format!("mode: preload\nsocket:\n    {keys}");

            let result = parse_intercept(&yaml);

            assert_eq!(result.socket, Some(Socket { dir, access }), "case: {keys}");
            assert!(result.effective_socket().is_some(), "case: {keys}");
        }
    }

    // Requirements: interception-report-channel
    #[test]
    fn test_intercept_rejects_a_bad_access_value() {
        let yaml = "mode: preload\nsocket:\n    access: group";

        let result: Result<Intercept, _> = serde_saphyr::from_str(yaml);

        assert!(result.is_err());
    }

    // Requirements: interception-report-channel
    #[test]
    fn test_empty_socket_section_counts_as_absent() {
        let cases = ["mode: preload\nsocket:", "mode: preload\nsocket: {}", "mode: preload"];

        for yaml in cases {
            let result = parse_intercept(yaml);

            assert!(result.effective_socket().is_none(), "case: {yaml}");
        }
    }
}
