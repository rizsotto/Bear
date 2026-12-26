// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// Which schema a YAML file follows. Closed: `compiler` is a compiler
/// family (`FlagTable`); `assembler` is an assembler family, the same
/// schema with a different kind (`FlagTable`); `launcher` is a compiler
/// launcher (`LauncherTable`). All kinds are discovered by scanning the directory and peeking this
/// field; neither needs a hand-maintained file list.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Compiler,
    Assembler,
    Launcher,
}

impl Kind {
    /// The Rust expression for this kind of a family, as the semantic crate
    /// names it. A launcher is no family, so it has none.
    pub fn family_to_rust(self) -> &'static str {
        match self {
            Kind::Compiler => "crate::ToolKind::Compiler",
            Kind::Assembler => "crate::ToolKind::Assembler",
            Kind::Launcher => unreachable!("a launcher file defines no family"),
        }
    }
}

/// The family identity of a compiler table: a unique `id` (the `extends:`
/// target, emitted into `RECOGNITION_PATTERNS`, and mirrors the config
/// `as:` value) and an optional `extends:` reference to another table's id.
///
/// `extends` also fixes recognition order: a table that extends another is a
/// specialization of it, so it is recognized first (see `load_and_index`).
/// A new vendor variant of clang/gcc therefore gets correct ordering for
/// free from the `extends` it needs for flag inheritance anyway -- there is
/// no separate priority to set.
#[derive(Deserialize)]
pub struct CompilerIdentity {
    pub id: String,
    #[serde(default)]
    pub extends: Option<String>,
}

#[derive(Deserialize)]
pub struct FlagTable {
    #[serde(rename = "type")]
    pub type_: Kind,
    pub compiler: CompilerIdentity,
    pub recognize: Option<Vec<RecognizeEntry>>,
    pub ignore_when: Option<IgnoreWhen>,
    /// When true, arguments starting with '/' are treated as flags (MSVC-style).
    #[serde(default)]
    pub slash_prefix: Option<bool>,
    pub flags: Vec<FlagEntry>,
    #[serde(default)]
    pub environment: Option<Vec<EnvEntry>>,
    /// How this family's invocations map to database entries (post-parse).
    /// Not inherited through `extends`; each family states its own.
    #[serde(default)]
    pub source_mode: SourceMode,
    /// Response-file (`@file`) tokenization convention for this family.
    /// Not inherited through `extends`; each family states its own.
    #[serde(default)]
    pub response_file_syntax: Syntax,
}

/// How a family's sources map to compilation-database entries. Closed enum;
/// the parse-side twin of the `bear` crate's runtime `SourceMode`, which
/// [`SourceMode::to_rust`] emits. Default `per-source-stripped` covers
/// GCC/Clang and most families.
#[derive(Deserialize, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum SourceMode {
    #[default]
    PerSourceStripped,
    PerSourceFull,
    Combined,
}

impl SourceMode {
    /// The generated `SourceMode` expression for this value.
    pub fn to_rust(self) -> &'static str {
        match self {
            SourceMode::PerSourceStripped => "SourceMode::PerSourceStripped",
            SourceMode::PerSourceFull => "SourceMode::PerSourceFull",
            SourceMode::Combined => "SourceMode::Combined",
        }
    }
}

/// Response-file tokenization convention. Closed enum; the parse-side twin
/// of the `bear` crate's runtime `Syntax`, which [`Syntax::to_rust`] emits.
/// Default `gnu` covers every family except the MSVC-style ones (`msvc`,
/// `clang-cl`).
#[derive(Deserialize, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Syntax {
    #[default]
    Gnu,
    Msvc,
}

impl Syntax {
    /// The generated `Syntax` expression for this value.
    pub fn to_rust(self) -> &'static str {
        match self {
            Syntax::Gnu => "Syntax::Gnu",
            Syntax::Msvc => "Syntax::Msvc",
        }
    }
}

/// A compiler-launcher YAML file (`ccache.yaml`, `distcc.yaml`, ...):
/// no identity block, no flags -- just what it is recognized as and,
/// optionally, its own argv options to skip before the real compiler.
#[derive(Deserialize)]
pub struct LauncherTable {
    #[serde(rename = "type")]
    pub type_: Kind,
    pub recognize: Vec<RecognizeEntry>,
    #[serde(default)]
    pub options: Vec<LauncherOption>,
}

impl LauncherTable {
    /// Validate a launcher table: every `recognize` entry passes the usual
    /// description/references check and has `versioned`/`cross_compilation`
    /// both false (a launcher basename is matched exactly, never version-
    /// suffixed or treated as a cross-compilation prefix); every `options`
    /// entry's pattern is an exact token, not a glued/prefix/eq/colon form
    /// (the skip loop only compares argv tokens for equality).
    pub fn validate(&self, yaml_file: &str) -> Result<()> {
        for entry in &self.recognize {
            entry.validate().with_context(|| format!("recognize entry in {}", yaml_file))?;
            if entry.versioned {
                bail!(
                    "{}: recognize entry {:?} must not set versioned: true for a launcher",
                    yaml_file,
                    entry.executables
                );
            }
            if entry.cross_compilation {
                bail!(
                    "{}: recognize entry {:?} must not set cross_compilation: true for a launcher",
                    yaml_file,
                    entry.executables
                );
            }
        }
        for option in &self.options {
            let pattern = &option.match_.pattern;
            if pattern.contains('*') || pattern.contains('{') {
                bail!(
                    "{}: launcher option pattern '{}' must be an exact token (no '*' or '{{ }}' forms)",
                    yaml_file,
                    pattern
                );
            }
            if option.match_.count == Some(Count::Rest) {
                bail!("{}: launcher option '{}' must not use 'count: rest'", yaml_file, pattern);
            }
        }
        Ok(())
    }
}

#[derive(Deserialize, Debug)]
pub struct LauncherOption {
    #[serde(rename = "match")]
    pub match_: FlagMatch,
}

#[derive(Deserialize)]
pub struct RecognizeEntry {
    pub description: String,
    pub references: Vec<String>,
    pub executables: Vec<String>,
    #[serde(default)]
    pub versioned: bool,
    #[serde(default)]
    pub cross_compilation: bool,
}

impl RecognizeEntry {
    /// Validate the enrichment fields: a non-empty description and at
    /// least one http(s) reference URL. Enforced at codegen time so a
    /// compiler cannot be added without describing and citing it.
    pub fn validate(&self) -> Result<()> {
        if self.description.trim().is_empty() {
            bail!("recognize entry {:?}: description must not be empty", self.executables);
        }
        if self.references.is_empty() {
            bail!("recognize entry {:?}: references must list at least one URL", self.executables);
        }
        for url in &self.references {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                bail!("recognize entry {:?}: reference '{}' must be an http(s) URL", self.executables, url);
            }
        }
        Ok(())
    }
}

#[derive(Deserialize, Clone, Default)]
pub struct IgnoreWhen {
    #[serde(default)]
    pub executables: Vec<String>,
    #[serde(default)]
    pub flags: Vec<String>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct FlagEntry {
    #[serde(rename = "match")]
    pub match_: FlagMatch,
    pub result: String,
    /// The pass that writes the file of an `output` rule.
    #[serde(default)]
    pub pass: Option<String>,
    /// The language an `input` rule forces, or the one a
    /// `sets_language_of_call` rule sets.
    #[serde(default)]
    pub language: Option<String>,
}

/// How many argv tokens follow a matched flag: a number, or `rest` for all
/// the tokens left in the current list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Count {
    Fixed(u32),
    Rest,
}

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(u32),
            Word(String),
        }

        match Raw::deserialize(deserializer)? {
            Raw::Number(n) => Ok(Count::Fixed(n)),
            Raw::Word(word) if word == "rest" => Ok(Count::Rest),
            Raw::Word(word) => {
                Err(serde::de::Error::custom(format!("count must be a number or 'rest', got '{word}'")))
            }
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct FlagMatch {
    pub pattern: String,
    pub count: Option<Count>,
}

impl FlagEntry {
    /// `count: rest` consumes tokens a rule cannot turn into an output or input file.
    /// `pass` and `language` go only with the results that read them.
    pub fn validate(&self) -> Result<()> {
        self.match_.validate()?;
        if self.match_.count == Some(Count::Rest) && (self.result == "output" || self.result == "input") {
            bail!(
                "pattern '{}': 'count: rest' cannot go with 'result: {}'",
                self.match_.pattern,
                self.result
            );
        }
        if self.result == "sets_language" {
            let pattern = &self.match_.pattern;
            let glued_or_separate =
                (pattern.ends_with("{ }*") || pattern.ends_with("{=}*")) && self.match_.count.is_none();
            let separate = self.match_.count == Some(Count::Fixed(1)) && !pattern.contains(['*', '{']);
            if !glued_or_separate && !separate {
                bail!(
                    "pattern '{}': 'sets_language' needs 'count: 1' on an exact flag, or a '{{ }}*' or '{{=}}*' pattern without count",
                    pattern
                );
            }
        }
        if let Some(pass) = self.pass.as_deref() {
            if self.result != "output" {
                bail!("'pass' goes only with 'result: output'");
            }
            if !matches!(pass, "compiling" | "linking") {
                bail!("unknown pass value '{}'", pass);
            }
        }
        match (self.result.as_str(), self.language.as_deref()) {
            ("input", Some(language)) | ("sets_language_of_call", Some(language)) => {
                let plain = !language.is_empty()
                    && language.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-'));
                if !plain || language == "none" {
                    bail!(
                        "language '{}' must be a word of letters, digits, '+' and '-', and not 'none'",
                        language
                    );
                }
            }
            ("sets_language_of_call", None) => bail!("'sets_language_of_call' needs a 'language'"),
            (_, None) => {}
            (_, Some(_)) => bail!("'language' goes only with 'result: input' or 'sets_language_of_call'"),
        }
        Ok(())
    }
}

impl FlagMatch {
    /// `count: rest` takes the rest of the token list, so the pattern must
    /// be one exact token.
    pub fn validate(&self) -> Result<()> {
        if self.count == Some(Count::Rest) && (self.pattern.contains('*') || self.pattern.contains('{')) {
            bail!("pattern '{}': 'count: rest' needs an exact token (no '*' or '{{ }}' forms)", self.pattern);
        }
        Ok(())
    }

    /// Compute the flag name length as `FlagPattern::flag()` would return it.
    pub fn name_len(&self) -> usize {
        let pattern = &self.pattern;
        if let Some(flag) = pattern.strip_suffix("{ }*") {
            flag.len()
        } else if let Some(flag) = pattern.strip_suffix("{=}*") {
            flag.len()
        } else if let Some(flag) = pattern.strip_suffix("{:}*") {
            flag.len()
        } else if let Some(flag) = pattern.strip_suffix(":*") {
            flag.len()
        } else if let Some(flag) = pattern.strip_suffix("=*") {
            if self.count.is_some() { flag.len() + 1 } else { flag.len() }
        } else if let Some(flag) = pattern.strip_suffix('*') {
            flag.len()
        } else {
            pattern.len()
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct EnvEntry {
    pub variable: String,
    pub mapping: EnvMapping,
    #[serde(default)]
    pub note: Option<String>,
}

/// Validate that `s` is a C-style identifier:
/// non-empty, first char is ASCII letter or `_`, remaining chars
/// are ASCII alphanumeric or `_`.
fn is_valid_var_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl EnvEntry {
    /// Validate this environment entry against the schema.
    pub fn validate(&self) -> Result<()> {
        if !is_valid_var_name(&self.variable) {
            bail!("invalid environment variable name '{}'", self.variable);
        }

        let mapping = &self.mapping;
        if mapping.flag.is_some() && mapping.expand.is_some() {
            bail!("variable '{}': has both 'flag' and 'expand'", self.variable);
        }
        match mapping.separator.as_str() {
            "path" | "space" | ";" => {}
            other => bail!("variable '{}': unknown separator '{}'", self.variable, other),
        }

        if let Some(ref expand) = mapping.expand {
            match expand.as_str() {
                "prepend" | "append" => {}
                other => bail!("variable '{}': unknown expand position '{}'", self.variable, other),
            }
        }

        Ok(())
    }
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct EnvMapping {
    #[serde(default)]
    pub flag: Option<String>,
    #[serde(default)]
    pub expand: Option<String>,
    pub separator: String,
}

impl EnvMapping {
    /// A mapping with neither `flag` nor `expand` only documents a variable.
    pub fn is_documentary(&self) -> bool {
        self.flag.is_none() && self.expand.is_none()
    }

    /// Convert this mapping to a Rust `EnvMapping` expression string.
    pub fn to_rust(&self) -> Result<String> {
        if let Some(ref flag) = self.flag {
            let sep = match self.separator.as_str() {
                "path" => "EnvSeparator::Path".to_string(),
                ";" => "EnvSeparator::Fixed(\";\")".to_string(),
                other => format!("EnvSeparator::Fixed(\"{}\")", other),
            };
            Ok(format!("EnvMapping::Flag {{ flag: \"{}\", separator: {} }}", flag, sep))
        } else if let Some(ref expand) = self.expand {
            let pos = match expand.as_str() {
                "prepend" => "EnvPosition::Prepend",
                "append" => "EnvPosition::Append",
                other => bail!("unknown expand position '{}'", other),
            };
            Ok(format!("EnvMapping::Expand {{ position: {} }}", pos))
        } else {
            bail!("mapping has neither 'flag' nor 'expand'")
        }
    }
}
