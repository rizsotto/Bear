// SPDX-License-Identifier: GPL-3.0-or-later

//! The tree of keys a schema 5 file may hold.
//!
//! The typed structs reject unknown keys too, but their errors do not say
//! where the key is. Walking this tree first gives the full key path, a
//! suggestion from the sibling keys, and the allowed values of an enum.
//! It must list exactly what the structs in `types.rs` accept.

use serde_json::Value;

pub(super) enum Node {
    /// A value the typed struct checks.
    Leaf,
    /// A string.
    Text,
    /// `true` or `false`.
    Bool,
    /// A list of strings.
    StringList,
    /// One of a fixed set of words.
    Enum(&'static [&'static str]),
    /// A list whose items are each one of a fixed set of words.
    EnumList(&'static [&'static str]),
    /// A mapping with known keys.
    Section(&'static [(&'static str, Node)]),
    /// A list of mappings with known keys, some of them required.
    Items(&'static [(&'static str, Node)], &'static [&'static str]),
}

#[derive(Debug, PartialEq)]
pub(super) enum KeyError {
    Unknown { key: String, suggestion: Option<String> },
    Value { key: String, allowed: &'static [&'static str] },
    Type { key: String, expected: &'static str },
    Missing { key: String },
}

const BOOLEAN: Node = Node::Bool;

pub(super) const ROOT: &[(&str, Node)] = &[
    ("schema", Node::Leaf),
    ("base", Node::Text),
    (
        "intercept",
        Node::Section(&[
            ("mode", Node::Enum(&["preload", "wrapper"])),
            ("socket", Node::Section(&[("dir", Node::Text), ("access", Node::Enum(&["owner", "all"]))])),
        ]),
    ),
    ("recognize", Node::Items(&[("match", Node::Text), ("as", Node::Text)], &["match"])),
    (
        "filter",
        Node::Section(&[
            ("tools", Node::Section(&[("exclude", Node::StringList)])),
            ("sources", Node::Section(&[("include", Node::StringList), ("exclude", Node::StringList)])),
            ("duplicates", Node::EnumList(&["directory", "file", "arguments", "command", "output"])),
            ("missing_sources", Node::Enum(&["drop", "keep"])),
        ]),
    ),
    (
        "entry",
        Node::Section(&[
            ("directory", Node::Section(&[("path", Node::Enum(&["as-is", "absolute", "canonical"]))])),
            ("file", Node::Section(&[("path", Node::Enum(&["as-is", "absolute", "canonical", "relative"]))])),
            (
                "arguments",
                Node::Section(&[
                    ("write_as", Node::Enum(&["arguments", "command"])),
                    ("from_response_files", BOOLEAN),
                    ("from_environment", BOOLEAN),
                ]),
            ),
            ("output", Node::Section(&[("include", BOOLEAN)])),
            (
                "paths",
                Node::Section(&[(
                    "remap",
                    Node::Items(&[("from", Node::Text), ("to", Node::Text)], &["from", "to"]),
                )]),
            ),
        ]),
    ),
    ("headers", Node::Section(&[("from", Node::Enum(&["siblings", "dependency-files"]))])),
];

/// Checks the keys and the enum values of a parsed file.
pub(super) fn check(root: &Value) -> Result<(), KeyError> {
    check_mapping(root, ROOT, "")
}

/// Checks the dotted key of a one-off override against the tree. The key
/// may stop at a section or at a setting. It never goes into a list or past
/// a setting, so a position in a list is an unknown key. The schema is not
/// a setting to override.
pub(super) fn check_path(path: &str) -> Result<(), KeyError> {
    if path == "schema" {
        return Err(KeyError::Unknown { key: path.to_string(), suggestion: None });
    }
    let mut children = ROOT;
    let mut prefix = String::new();
    let mut segments = path.split('.').peekable();
    while let Some(name) = segments.next() {
        if !prefix.is_empty() {
            prefix.push('.');
        }
        prefix.push_str(name);
        let Some((_, node)) = children.iter().find(|(known, _)| known == &name) else {
            return Err(KeyError::Unknown { key: prefix, suggestion: suggest(name, children) });
        };
        match node {
            Node::Section(next) => children = next,
            _ if segments.peek().is_some() => {
                let rest = segments.next().unwrap_or_default();
                return Err(KeyError::Unknown { key: format!("{prefix}.{rest}"), suggestion: None });
            }
            _ => {}
        }
    }
    Ok(())
}

/// Removes the sections with nothing under them, so they mean the same as
/// a section left out.
pub(super) fn drop_null_sections(root: &mut Value) {
    drop_nulls(root, ROOT);
}

fn drop_nulls(value: &mut Value, children: &[(&str, Node)]) {
    let Value::Object(map) = value else {
        return;
    };
    for (name, node) in children {
        if let Node::Section(next) = node {
            match map.get_mut(*name) {
                Some(Value::Null) => {
                    map.remove(*name);
                }
                Some(section) => drop_nulls(section, next),
                None => {}
            }
        }
    }
}

fn check_mapping(value: &Value, children: &[(&str, Node)], prefix: &str) -> Result<(), KeyError> {
    let Value::Object(map) = value else {
        return Ok(());
    };
    for (name, item) in map {
        let key = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
        let Some((_, node)) = children.iter().find(|(known, _)| known == name) else {
            return Err(KeyError::Unknown { key, suggestion: suggest(name, children) });
        };
        check_node(item, node, &key)?;
    }
    Ok(())
}

fn check_node(value: &Value, node: &Node, key: &str) -> Result<(), KeyError> {
    let wrong = |expected| Err(KeyError::Type { key: key.to_string(), expected });
    match node {
        Node::Leaf => Ok(()),
        // A null leaf is the same as leaving the key out.
        Node::Text => match value {
            Value::String(_) | Value::Null => Ok(()),
            _ => wrong("a string"),
        },
        Node::Bool => match value {
            Value::Bool(_) | Value::Null => Ok(()),
            _ => wrong("true or false"),
        },
        Node::StringList => match value {
            Value::Null => Ok(()),
            Value::Array(items) if items.iter().all(Value::is_string) => Ok(()),
            _ => wrong("a list of strings"),
        },
        Node::Enum(allowed) => check_word(value, allowed, key),
        Node::EnumList(allowed) => match value {
            Value::Array(items) => items
                .iter()
                .enumerate()
                .try_for_each(|(i, item)| check_word(item, allowed, &format!("{key}[{i}]"))),
            Value::Null => Ok(()),
            _ => wrong("a list"),
        },
        Node::Section(children) => match value {
            Value::Object(_) => check_mapping(value, children, key),
            Value::Null => Ok(()),
            _ => wrong("a section with keys under it"),
        },
        Node::Items(children, required) => match value {
            Value::Array(items) => items.iter().enumerate().try_for_each(|(i, item)| {
                let item_key = format!("{key}[{i}]");
                check_mapping(item, children, &item_key)?;
                match required.iter().find(|name| item.get(**name).is_none_or(Value::is_null)) {
                    Some(name) => Err(KeyError::Missing { key: format!("{item_key}.{name}") }),
                    None => Ok(()),
                }
            }),
            Value::Null => Ok(()),
            _ => wrong("a list"),
        },
    }
}

fn check_word(value: &Value, allowed: &'static [&'static str], key: &str) -> Result<(), KeyError> {
    match value {
        Value::String(word) if allowed.contains(&word.as_str()) => Ok(()),
        _ => Err(KeyError::Value { key: key.to_string(), allowed }),
    }
}

/// The sibling closest to the unknown key, when one is close enough to be a typo.
/// The same measure and cut-off clap uses for its suggestions.
fn suggest(unknown: &str, children: &[(&str, Node)]) -> Option<String> {
    children
        .iter()
        .map(|(name, _)| (strsim::jaro(unknown, name), *name))
        .filter(|(score, _)| *score > 0.7)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name)| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(yaml: &str) -> Value {
        serde_saphyr::from_str(yaml).unwrap()
    }

    // Requirements: cli-configuration-file
    #[test]
    fn unknown_key_gets_the_closest_sibling() {
        let cases = [
            ("filter:\n  source: {}\n", "filter.source", Some("sources")),
            ("recognize:\n  - mach: a\n", "recognize[0].mach", Some("match")),
            ("entry:\n  arguments:\n    write: x\n", "entry.arguments.write", Some("write_as")),
            ("zzzzqqq: 1\n", "zzzzqqq", None),
        ];

        for (yaml, key, suggestion) in cases {
            let result = check(&parse(yaml));

            let expected =
                KeyError::Unknown { key: key.to_string(), suggestion: suggestion.map(String::from) };
            assert_eq!(result, Err(expected), "case: {yaml}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn enum_value_error_carries_the_allowed_words() {
        let result = check(&parse("filter:\n  duplicates: [file, nope]\n"));

        let expected = KeyError::Value {
            key: "filter.duplicates[1]".to_string(),
            allowed: &["directory", "file", "arguments", "command", "output"],
        };
        assert_eq!(result, Err(expected));
    }

    // Requirements: cli-configuration-file
    #[test]
    fn wrong_types_name_the_key_and_the_expected_type() {
        let cases = [
            ("filter:\n  tools:\n    exclude: nvcc\n", "filter.tools.exclude", "a list of strings"),
            ("entry:\n  output:\n    include: yes please\n", "entry.output.include", "true or false"),
            ("base: [a]\n", "base", "a string"),
            ("filter: []\n", "filter", "a section with keys under it"),
            ("headers: [siblings]\n", "headers", "a section with keys under it"),
            ("entry:\n  file: relative\n", "entry.file", "a section with keys under it"),
            ("entry:\n  output: true\n", "entry.output", "a section with keys under it"),
        ];

        for (yaml, key, expected) in cases {
            let result = check(&parse(yaml));

            assert_eq!(result, Err(KeyError::Type { key: key.to_string(), expected }), "case: {yaml}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn null_enum_and_missing_match_are_errors() {
        let enum_result = check(&parse("intercept:\n  mode:\n"));
        let match_result = check(&parse("recognize:\n  - as: gcc\n"));

        assert!(matches!(enum_result, Err(KeyError::Value { ref key, .. }) if key == "intercept.mode"));
        assert_eq!(match_result, Err(KeyError::Missing { key: "recognize[0].match".to_string() }));
    }

    #[test]
    fn empty_and_null_sections_pass() {
        let cases = ["intercept:\n", "intercept:\n  socket:\n", "headers: {}\n", "recognize: []\n"];

        for yaml in cases {
            assert_eq!(check(&parse(yaml)), Ok(()), "case: {yaml}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn override_path_accepts_sections_and_settings() {
        let cases = [
            "base",
            "filter",
            "filter.sources",
            "filter.sources.exclude",
            "entry.arguments.write_as",
            "recognize",
            "headers.from",
        ];

        for path in cases {
            let result = check_path(path);

            assert_eq!(result, Ok(()), "case: {path}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn override_path_rejects_unknown_keys_and_names_the_first_bad_one() {
        let cases = [
            ("filter.sourcez.exclude", "filter.sourcez", Some("sources")),
            ("filtr", "filtr", Some("filter")),
            ("filter.sources.exclude.x", "filter.sources.exclude.x", None),
            ("base.x.y", "base.x", None),
            ("recognize[0].as", "recognize[0]", Some("recognize")),
            ("recognize.0.as", "recognize.0", None),
            ("filter..sources", "filter.", None),
            ("", "", None),
            ("zzzzqqq", "zzzzqqq", None),
            ("schema", "schema", None),
        ];

        for (path, key, suggestion) in cases {
            let result = check_path(path);

            let expected =
                KeyError::Unknown { key: key.to_string(), suggestion: suggestion.map(String::from) };
            assert_eq!(result, Err(expected), "case: {path}");
        }
    }

    fn names_in(children: &[(&str, Node)], out: &mut Vec<String>) {
        for (name, node) in children {
            out.push(name.to_string());
            match node {
                Node::Section(inner) | Node::Items(inner, _) => names_in(inner, out),
                _ => {}
            }
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn no_key_edits_the_flags_of_an_entry() {
        let mut names = Vec::new();
        names_in(ROOT, &mut names);

        for name in ["flags", "add", "remove", "extra_flags", "append_flags", "remove_flags", "replace"] {
            assert!(!names.iter().any(|known| known == name), "a key named {name} lets a user edit flags");
        }
    }
}
