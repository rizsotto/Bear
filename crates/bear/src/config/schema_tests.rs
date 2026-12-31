// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeps the published JSON Schema of `bear.yml` in step with the key tree,
//! the loader and the examples in the documentation. Bear does not read the
//! schema at run time.

use super::keys::{Node, ROOT};
use super::{Loader, Main};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

fn repository(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn schema() -> Value {
    serde_json::from_str(&read(&repository("site/src/reference/bear-schema-5.json"))).unwrap()
}

/// Validates the keywords the schema uses, and panics on any other one.
fn validate(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
    for (keyword, rule) in schema.as_object().expect("a schema is an object") {
        let ok = match keyword.as_str() {
            "$schema" | "$id" | "title" | "description" | "default" => true,
            "type" => match rule {
                Value::Array(names) => names.iter().any(|name| is_type(value, name)),
                name => is_type(value, name),
            },
            "enum" => rule.as_array().unwrap().contains(value),
            "required" => value.as_object().is_none_or(|map| {
                rule.as_array().unwrap().iter().all(|key| map.contains_key(key.as_str().unwrap()))
            }),
            "properties" => {
                for (key, item) in value.as_object().into_iter().flatten() {
                    if let Some(inner) = rule.get(key) {
                        validate(inner, item, &format!("{at}.{key}"))?;
                    }
                }
                true
            }
            "additionalProperties" => {
                assert_eq!(rule, &Value::Bool(false), "only `false` is supported");
                value
                    .as_object()
                    .is_none_or(|map| map.keys().all(|key| schema["properties"].get(key).is_some()))
            }
            "items" => {
                for (index, item) in value.as_array().into_iter().flatten().enumerate() {
                    validate(rule, item, &format!("{at}[{index}]"))?;
                }
                true
            }
            "minItems" => value.as_array().is_none_or(|items| items.len() as u64 >= rule.as_u64().unwrap()),
            "uniqueItems" => {
                assert_eq!(rule, &Value::Bool(true), "only `true` is supported");
                value
                    .as_array()
                    .is_none_or(|items| items.iter().enumerate().all(|(i, item)| !items[..i].contains(item)))
            }
            other => panic!("the test validator does not know the keyword `{other}`"),
        };
        if !ok {
            return Err(format!("{at}: `{keyword}` rejects {value}"));
        }
    }
    Ok(())
}

fn is_type(value: &Value, name: &Value) -> bool {
    match name.as_str().unwrap() {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        other => panic!("the test validator does not know the type `{other}`"),
    }
}

/// The type of a schema node, leaving `null` aside.
fn kind(schema: &Value) -> &str {
    match &schema["type"] {
        Value::Array(names) => names.iter().filter_map(Value::as_str).find(|name| *name != "null").unwrap(),
        name => name.as_str().unwrap_or("none"),
    }
}

fn parse(yaml: &str) -> Value {
    serde_saphyr::from_str(yaml).unwrap_or_else(|error| panic!("{yaml}: {error}"))
}

fn loads(yaml: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bear.yml");
    std::fs::write(&file, yaml).unwrap();
    Loader::from_file(&file, true).map(drop).map_err(|error| error.to_string())
}

fn check_section(schema: &Value, keys: &[(&str, Node)], path: &str) {
    assert_eq!(kind(schema), "object", "{path}: type");
    assert_eq!(schema["additionalProperties"], json!(false), "{path}: additionalProperties");
    let properties = schema["properties"].as_object().unwrap_or_else(|| panic!("{path}: no properties"));
    let mut found: Vec<&str> = properties.keys().map(String::as_str).collect();
    let mut expected: Vec<&str> = keys.iter().map(|(name, _)| *name).collect();
    found.sort_unstable();
    expected.sort_unstable();
    assert_eq!(found, expected, "{path}: keys");
    for (name, node) in keys {
        let path = if path.is_empty() { name.to_string() } else { format!("{path}.{name}") };
        check_node(&properties[*name], node, &path);
    }
}

fn check_node(schema: &Value, node: &Node, path: &str) {
    match node {
        Node::Leaf => assert_eq!(path, "schema", "a new unchecked key needs a rule here"),
        Node::Text => assert_eq!(kind(schema), "string", "{path}: type"),
        Node::Bool => assert_eq!(kind(schema), "boolean", "{path}: type"),
        Node::StringList => {
            assert_eq!(kind(schema), "array", "{path}: type");
            assert_eq!(kind(&schema["items"]), "string", "{path}: item type");
        }
        Node::Enum(words) => assert_eq!(schema["enum"], json!(words), "{path}: enum"),
        Node::EnumList(words) => {
            assert_eq!(kind(schema), "array", "{path}: type");
            assert_eq!(schema["items"]["enum"], json!(words), "{path}: enum");
        }
        Node::Section(keys) => {
            // The key tree names required keys of list items only.
            let required = if path == "headers" { json!(["from"]) } else { Value::Null };
            assert_eq!(schema["required"], required, "{path}: required");
            check_section(schema, keys, path);
        }
        Node::Items(keys, required) => {
            assert_eq!(kind(schema), "array", "{path}: type");
            let mut required = required.to_vec();
            // The validation, not the key tree, asks for `as`.
            if path == "recognize" {
                required.push("as");
            }
            assert_eq!(schema["items"]["required"], json!(required), "{path}: required");
            check_section(&schema["items"], keys, path);
        }
    }
}

#[test]
fn schema_has_the_keys_of_the_key_tree() {
    let sut = schema();

    assert_eq!(sut["required"], json!(["schema"]));
    assert_eq!(sut["properties"]["schema"]["enum"], json!([5, "5"]));
    check_section(&sut, ROOT, "");
}

fn check_defaults(schema: &Value, default: &Value, path: &str) {
    if let Some(properties) = schema["properties"].as_object() {
        for (name, inner) in properties {
            check_defaults(inner, &default[name], &format!("{path}.{name}"));
        }
        return;
    }
    // Depends on the platform, or is not a default at all.
    let varies = [".intercept.mode", ".schema"].contains(&path);
    let expected = if varies { &Value::Null } else { default };
    assert_eq!(&schema["default"], expected, "{path}: default");
}

#[test]
fn schema_defaults_are_the_defaults_of_bear() {
    let default = serde_json::to_value(Main::default()).unwrap();

    check_defaults(&schema(), &default, "");
}

/// A document that sets `path` to `value`, with what the key needs around it.
fn document(path: &[(&str, &Node)], value: Value) -> Value {
    let mut result = value;
    for (depth, (name, _)) in path.iter().enumerate().rev() {
        let mut map = Map::new();
        // A list item needs its required keys besides the one under test.
        let list =
            depth.checked_sub(1).map(|up| path[up]).filter(|(_, node)| matches!(node, Node::Items(..)));
        match list {
            Some(("recognize", _)) => {
                map.extend([("match".into(), json!("cc")), ("as".into(), json!("gcc"))])
            }
            Some(_) => map.extend([("from".into(), json!("/a")), ("to".into(), json!("/b"))]),
            None => {}
        }
        map.insert(name.to_string(), result);
        result = if list.is_some() { json!([map]) } else { Value::Object(map) };
    }
    result["schema"] = json!(5);
    result
}

fn check_empty_values<'a>(keys: &'a [(&'a str, Node)], path: &mut Vec<(&'a str, &'a Node)>) {
    for (name, node) in keys {
        if *name == "schema" {
            continue;
        }
        path.push((name, node));
        let empty = match node {
            Node::Section(_) => Some(json!({})),
            Node::StringList | Node::EnumList(_) | Node::Items(..) => Some(json!([])),
            _ => None,
        };
        for value in std::iter::once(Value::Null).chain(empty) {
            let input = document(path, value);
            let text = serde_json::to_string(&input).unwrap();

            let result = validate(&schema(), &input, "");

            assert_eq!(result.is_ok(), loads(&text).is_ok(), "case: {text}: {result:?}");
        }
        if let Node::Section(inner) | Node::Items(inner, _) = node {
            check_empty_values(inner, path);
        }
        path.pop();
    }
}

#[test]
fn schema_and_loader_agree_on_null_and_empty_values() {
    check_empty_values(ROOT, &mut Vec::new());
}

#[test]
fn schema_and_loader_verdicts() {
    #[derive(Debug, Clone, Copy)]
    enum Verdict {
        Accepted,
        Rejected,
        /// A rule the schema leaves to Bear.
        OnlyBearRejects,
    }
    use Verdict::*;

    let root = if cfg!(windows) { "C:/work" } else { "/work" };
    let absolute =
        format!("schema: 5\nbase: {root}\nentry:\n  paths:\n    remap:\n      - {{from: {root}, to: .}}\n");
    let starter = super::starter();
    let cases = [
        ("schema: 5\n", Accepted),
        ("schema: \"5\"\n", Accepted),
        (starter.as_str(), Accepted),
        (absolute.as_str(), Accepted),
        ("schema: 5\nrecognize:\n  - {match: my-gcc.sh, as: gcc}\n", Accepted),
        ("schema: 5\nfilter:\n  sources:\n    include: []\n    exclude: ['*.c']\n", Accepted),
        ("schema: 5\nentry:\n  output:\n    include: false\n", Accepted),
        ("", Rejected),
        ("base: x\n", Rejected),
        ("schema: 4\n", Rejected),
        ("schema: \"4.2\"\n", Rejected),
        ("schema: 6\n", Rejected),
        ("schema: 5\nfliter: {}\n", Rejected),
        ("schema: 5\nfilter:\n  source: {}\n", Rejected),
        ("schema: 5\nintercept:\n  mode: fast\n", Rejected),
        ("schema: 5\nrecognize:\n  - {match: cc}\n", Rejected),
        ("schema: 5\nrecognize:\n  - {as: gcc}\n", Rejected),
        ("schema: 5\nrecognize:\n  - {match: 12, as: gcc}\n", Rejected),
        ("schema: 5\nentry:\n  paths:\n    remap:\n      - {to: .}\n", Rejected),
        ("schema: 5\nentry:\n  output:\n    include: 'true'\n", Rejected),
        ("schema: 5\nfilter:\n  duplicates: []\n", Rejected),
        ("schema: 5\nfilter:\n  duplicates: [file, file]\n", Rejected),
        ("schema: 5\nheaders: {}\n", Rejected),
        ("schema: 5\nfilter: []\n", Rejected),
        ("schema: 5\nheaders: [siblings]\n", Rejected),
        ("schema: 5\nentry:\n  file: relative\n", Rejected),
        ("schema: 5\nbase: relative\n", OnlyBearRejects),
        ("schema: 5\nfilter:\n  duplicates: [command, arguments]\n", OnlyBearRejects),
        ("schema: 5\nfilter:\n  sources:\n    include: ['*.c']\n", OnlyBearRejects),
        ("schema: 5\nentry:\n  file:\n    path: canonical\n", OnlyBearRejects),
    ];

    for (yaml, verdict) in cases {
        let input = parse(yaml);

        let result = (validate(&schema(), &input, "").is_ok(), loads(yaml).is_ok());

        let expected = match verdict {
            Accepted => (true, true),
            Rejected => (false, false),
            OnlyBearRejects => (true, false),
        };
        assert_eq!(result, expected, "case: {yaml:?} {verdict:?}");
    }
}

/// The `yaml` code blocks of a Markdown text, each with the line of its fence.
fn yaml_blocks(text: &str) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((number, line)) = lines.next() {
        let Some(tag) = line.trim_start().strip_prefix("```") else {
            continue;
        };
        let indent = line.len() - line.trim_start().len();
        let body: String = lines
            .by_ref()
            .take_while(|(_, line)| line.trim() != "```")
            .map(|(_, line)| format!("{}\n", line.get(indent..).unwrap_or_default()))
            .collect();
        if ["yaml", "yml"].contains(&tag.trim()) {
            blocks.push((number + 1, body));
        }
    }
    blocks
}

/// The documentation also shows CI steps and clangd settings. Everything else
/// counts as a Bear configuration, so that a misspelled key is not skipped.
fn is_foreign(block: &Value) -> bool {
    match block {
        Value::Array(steps) => steps.iter().all(|step| step.get("run").or(step.get("uses")).is_some()),
        Value::Object(map) => {
            map.keys().all(|key| ["CompileFlags", "Diagnostics", "If"].contains(&key.as_str()))
        }
        _ => false,
    }
}

fn markdown_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            markdown_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "md") {
            found.push(path);
        }
    }
}

#[test]
fn documented_configurations_match_the_schema() {
    let sut = schema();
    let mut files = vec![repository("man/bear.1.md")];
    markdown_files(&repository("site/src"), &mut files);
    let mut checked = 0;
    let mut failures = Vec::new();

    for file in files {
        for (line, text) in yaml_blocks(&read(&file)) {
            let location = format!("{}:{line}", file.display());
            let mut block: Value =
                serde_saphyr::from_str(&text).unwrap_or_else(|error| panic!("{location}: {error}"));
            if is_foreign(&block) {
                continue;
            }
            let from_bear_4 = block["schema"].as_str().is_some_and(|schema| schema.starts_with("4."));
            if let Some(map) = block.as_object_mut() {
                map.entry("schema").or_insert(json!(5));
            }

            let result = validate(&sut, &block, "");

            checked += 1;
            match (from_bear_4, result) {
                (false, Err(error)) => failures.push(format!("{location}: {error}")),
                (true, Ok(())) => failures.push(format!("{location}: a Bear 4 file is accepted")),
                _ => {}
            }
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(checked >= 20, "only {checked} configuration blocks found");
}

#[test]
#[should_panic(expected = "does not know the keyword")]
fn an_unknown_keyword_is_not_skipped() {
    let _ = validate(&json!({"pattern": "x"}), &json!("x"), "");
}
