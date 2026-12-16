// SPDX-License-Identifier: GPL-3.0-or-later

//! The text Bear prints for the `config` verbs.

use super::keys::{Node, ROOT};
use super::{InterceptMode, Main, Mark, Origins};
use serde_json::Value;

/// The starter file: only the schema version is live.
///
/// Every key the schema knows is named in a comment. The settings block
/// holds the defaults, so uncommenting it changes nothing.
pub fn starter() -> String {
    let mode = match InterceptMode::default() {
        InterceptMode::Preload => "preload",
        InterceptMode::Wrapper => "wrapper",
    };
    format!(
        "\
schema: 5
# Reference: man bear, section CONFIGURATION.
# Settings, at their defaults:
# filter:
#   duplicates: [directory, file]
#   missing_sources: drop          # drop | keep
# intercept:
#   mode: {mode}                  # default on Linux/BSD; wrapper on macOS/Windows
# entry:
#   paths: {{directory: as-is, file: as-is}}
#   fields:
#     arguments: {{write_as: arguments, from_environment: true}}
#     output: true
#
# Teach Bear a tool (built-in recognition only, until written):
# recognize:
#   - {{match: my-gcc.sh, as: gcc}}
#
# Off unless written (no default value):
# base: /home/me/project           # absolute; default: the directory of this file
# filter:
#   tools: {{exclude: [nvcc]}}
#   sources: {{include: [./src], exclude: [\"moc_*.cpp\", \"**/third_party\"]}}
# intercept:
#   socket: {{dir: /run/build, access: owner}}  # default: a private directory (see the man page)
# entry:
#   paths:
#     remap: [{{from: /src, to: .}}]
#   fields:
#     arguments: {{from_response_files: true}}  # unset: on, except for input from another machine
# headers:
#   from: siblings                 # siblings | dependency-files
"
    )
}

/// The column the trailing comments start at.
const COMMENT_COLUMN: usize = 35;

/// The configuration Bear would use for a run, as YAML that Bear reads back
/// as the same configuration. Comments say where each value came from.
///
/// Every key of the tree prints in tree order. A list of rules that is off
/// prints as one comment line, so the reader sees it.
pub fn effective(main: &Main, origins: &Origins) -> String {
    let tree = serde_json::to_value(main).expect("the configuration is made of plain data");
    let mut lines = origins.header().lines().map(String::from).collect::<Vec<_>>();
    children(ROOT, &tree, "", 0, origins, &mut lines);
    lines.push(String::new());
    lines.join("\n")
}

fn children(
    nodes: &[(&str, Node)],
    value: &Value,
    path: &str,
    depth: usize,
    origins: &Origins,
    out: &mut Vec<String>,
) {
    for (name, node) in nodes {
        let path = if path.is_empty() { name.to_string() } else { format!("{path}.{name}") };
        item(name, node, value.get(*name), &path, depth, origins, out);
    }
}

fn item(
    name: &str,
    node: &Node,
    value: Option<&Value>,
    path: &str,
    depth: usize,
    origins: &Origins,
    out: &mut Vec<String>,
) {
    let indent = "  ".repeat(depth);
    let value = value.filter(|value| !value.is_null());
    match (node, value) {
        (Node::Section(nodes), _) => {
            let mut inner = Vec::new();
            children(nodes, value.unwrap_or(&Value::Null), path, depth + 1, origins, &mut inner);
            if inner.iter().all(|line| line.trim_start().starts_with('#')) {
                out.push(format!("{indent}# {name}: {}", when_empty(path)));
            } else {
                out.push(format!("{indent}{name}:"));
                out.extend(inner);
            }
        }
        (Node::Items(keys, _), Some(Value::Array(items))) if !items.is_empty() => {
            out.push(comment(format!("{indent}{name}:"), origins.mark(path), false));
            for hint in items {
                out.push(format!("{indent}  - {}", flow_mapping(hint, keys)));
            }
        }
        (_, Some(Value::Array(items))) if items.is_empty() => off_line(name, path, &indent, out),
        (Node::Leaf, Some(value)) => out.push(format!("{indent}{name}: {}", scalar_of(value))),
        (_, Some(value)) => {
            let text = format!("{indent}{name}: {}", scalar_of(value));
            out.push(comment(text, origins.mark(path), true));
        }
        (_, None) => off_line(name, path, &indent, out),
    }
}

/// What the line of a key says when the key has no value.
fn off_line(name: &str, path: &str, indent: &str, out: &mut Vec<String>) {
    match path {
        "recognize" | "entry.paths.remap" => out.push(format!("{indent}# {name}: none")),
        "entry.fields.arguments.from_response_files" => {
            out.push(format!("{indent}# {name}: default (on, except for input from another machine)"))
        }
        // The section line says it; `base` has nothing to say.
        _ => {}
    }
}

fn when_empty(path: &str) -> &'static str {
    match path {
        "headers" => "off",
        "intercept.socket" => "default",
        _ => "none",
    }
}

/// Adds the trailing comment for `mark`. A file value has none, and a
/// default is marked only on the lines that can have one (`defaulted`).
fn comment(text: String, mark: Mark, defaulted: bool) -> String {
    let note = match mark {
        Mark::File => return text,
        Mark::Override => "# --set",
        Mark::Default if defaulted => "# default",
        Mark::Default => return text,
    };
    format!("{text:<COMMENT_COLUMN$}{note}")
}

fn scalar_of(value: &Value) -> String {
    match value {
        Value::String(text) => scalar(text),
        Value::Array(items) => format!("[{}]", items.iter().map(scalar_of).collect::<Vec<_>>().join(", ")),
        other => other.to_string(),
    }
}

/// A mapping on one line, its keys in the order of the key tree.
fn flow_mapping(value: &Value, keys: &[(&str, Node)]) -> String {
    let pairs: Vec<_> = keys
        .iter()
        .filter_map(|(key, _)| value.get(*key).map(|value| format!("{key}: {}", scalar_of(value))))
        .collect();
    format!("{{{}}}", pairs.join(", "))
}

/// A string as YAML text: plain when YAML reads it back as the same string,
/// else double-quoted. A JSON string is a valid YAML double-quoted one.
fn scalar(text: &str) -> String {
    let safe_chars = text.chars().all(|c| c.is_ascii_alphanumeric() || "_./+@-".contains(c));
    let first = text.chars().next();
    let numberish = first.is_some_and(|c| c.is_ascii_digit() || c == '-' || c == '+')
        || text.strip_prefix('.').and_then(|rest| rest.chars().next()).is_some_and(|c| c.is_ascii_digit());
    let word = matches!(
        text.to_ascii_lowercase().as_str(),
        "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n"
    );
    if safe_chars && !numberish && !word && first.is_some() {
        text.to_string()
    } else {
        serde_json::to_string(text).expect("a string is plain data")
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::{Node, ROOT};
    use super::super::{Loader, Main, Origins};
    use super::*;
    use serde_json::Value;

    /// The comment lines of the block that starts at the line holding `marker`,
    /// up to the next bare `#` line, with the comment mark removed.
    fn block(text: &str, marker: &str) -> String {
        text.lines()
            .skip_while(|line| !line.contains(marker))
            .skip(1)
            .take_while(|line| *line != "#")
            .map(|line| line.strip_prefix("# ").unwrap_or(line.trim_start_matches('#')))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn merge(into: &mut Value, from: Value) {
        match (into, from) {
            (Value::Object(into), Value::Object(from)) => {
                for (key, value) in from {
                    merge(into.entry(key).or_insert(Value::Null), value);
                }
            }
            (into, from) => *into = from,
        }
    }

    fn leaves(children: &[(&str, Node)], prefix: &str, found: &mut Vec<String>) {
        for (name, node) in children {
            let path = if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") };
            match node {
                Node::Section(next) => leaves(next, &path, found),
                Node::Items(next, _) => leaves(next, &path, found),
                _ => found.push(path),
            }
        }
    }

    fn has_path(tree: &Value, path: &str) -> bool {
        let mut node = tree;
        for name in path.split('.') {
            let item = match node {
                // A list of mappings: look at its first item.
                Value::Array(items) => items.first(),
                other => Some(other),
            };
            match item.and_then(|item| item.get(name)) {
                Some(next) => node = next,
                None => return false,
            }
        }
        true
    }

    fn load(text: &str) -> Main {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bear.yml");
        std::fs::write(&path, text).unwrap();
        let context = intercept_supervisor::context::Context::capture().unwrap();

        let (main, _) = Loader::load(&context, &Some(path.display().to_string()), &[], true).unwrap();
        main
    }

    // Requirements: cli-starter-configuration
    #[test]
    fn test_starter_loads_as_the_defaults() {
        let sut = starter();

        let result = load(&sut);

        assert_eq!(result, Main::default());
    }

    // Requirements: cli-starter-configuration
    #[test]
    fn test_starter_has_only_the_schema_live() {
        let sut = starter();

        let result: Vec<_> = sut.lines().filter(|line| !line.starts_with('#') && !line.is_empty()).collect();

        assert_eq!(result, vec!["schema: 5"]);
    }

    // Requirements: cli-starter-configuration
    #[test]
    fn test_starter_settings_block_uncommented_loads_as_the_defaults() {
        let sut = starter();
        let settings = block(&sut, "Settings, at their defaults");

        let result = load(&format!("schema: 5\n{settings}\n"));

        assert_eq!(result, Main::default());
    }

    // Requirements: cli-starter-configuration
    #[test]
    fn test_starter_names_every_key() {
        let sut = starter();
        let mut tree = Value::Null;
        for marker in ["Settings, at their defaults", "Off unless written", "Teach Bear a tool"] {
            merge(&mut tree, serde_saphyr::from_str(&block(&sut, marker)).unwrap());
        }
        let mut paths = Vec::new();
        leaves(ROOT, "", &mut paths);

        let missing: Vec<_> =
            paths.iter().filter(|path| path.as_str() != "schema" && !has_path(&tree, path)).collect();

        assert!(missing.is_empty(), "keys not in the starter: {missing:?}");
    }

    // Requirements: cli-starter-configuration
    #[test]
    fn test_starter_names_the_default_mechanism() {
        let sut = starter();
        let default = serde_json::to_value(InterceptMode::default()).unwrap();

        let result = block(&sut, "Settings, at their defaults");

        assert!(result.contains(&format!("mode: {}", default.as_str().unwrap())), "{result}");
    }

    fn load_with(text: &str, overrides: &[(&str, &str)]) -> (Main, Origins, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bear.yml");
        std::fs::write(&path, text).unwrap();
        let context = intercept_supervisor::context::Context::capture().unwrap();
        let overrides: Vec<_> = overrides.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();

        let (main, origins) =
            Loader::load(&context, &Some(path.display().to_string()), &overrides, true).unwrap();
        (main, origins, dir)
    }

    fn mode_word() -> &'static str {
        match InterceptMode::default() {
            InterceptMode::Preload => "preload",
            InterceptMode::Wrapper => "wrapper",
        }
    }

    fn body(text: &str) -> String {
        text.lines()
            .filter(|line| !line.starts_with("# file:") && !line.starts_with("# relative paths"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_effective_marks_every_default_and_shows_the_off_lists() {
        let (main, origins, _dir) = load_with("schema: 5\n", &[]);
        let expected = format!(
            "schema: 5\nintercept:\n  mode: {mode}                    # default\n  # socket: default\n# recognize: none\nfilter:\n  # tools: none\n  # sources: none\n  duplicates: [directory, file]    # default\n  missing_sources: drop            # default\nentry:\n  paths:\n    directory: as-is               # default\n    file: as-is                    # default\n    # remap: none\n  fields:\n    arguments:\n      write_as: arguments          # default\n      # from_response_files: default (on, except for input from another machine)\n      from_environment: true       # default\n    output: true                   # default\n# headers: off",
            mode = mode_word()
        );

        let result = effective(&main, &origins);

        assert_eq!(body(&result), expected);
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_effective_starts_with_the_header() {
        let (main, origins, _dir) = load_with("schema: 5\n", &[]);

        let result = effective(&main, &origins);

        assert!(result.starts_with("# file: "), "{result}");
        assert!(result.lines().nth(1).unwrap().starts_with("# relative paths start from: "), "{result}");
        assert!(result.ends_with('\n'));
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_effective_marks_an_override_and_leaves_file_values_unmarked() {
        let file = "schema: 5\nfilter:\n  missing_sources: keep\n  sources:\n    exclude: [\"moc_*.cpp\"]\n";
        let (main, origins, _dir) = load_with(file, &[("filter.duplicates", "[file]")]);

        let result = effective(&main, &origins);

        let lines: Vec<_> = result.lines().collect();
        assert!(lines.contains(&"  missing_sources: keep"), "{result}");
        assert!(lines.contains(&"    exclude: [\"moc_*.cpp\"]"), "{result}");
        assert!(lines.contains(&format!("{:<35}# --set", "  duplicates: [file]").as_str()), "{result}");
        assert!(!result.contains("# sources: none"), "{result}");
        assert!(lines.contains(&"  # tools: none"), "{result}");
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_effective_marks_a_key_removed_by_an_override_as_default() {
        let file = "schema: 5\nfilter:\n  missing_sources: keep\n";
        let (main, origins, _dir) = load_with(file, &[("filter.missing_sources", "null")]);

        let result = effective(&main, &origins);

        assert!(result.contains(&format!("{:<35}# default", "  missing_sources: drop")), "{result}");
    }

    // Requirements: cli-effective-configuration
    #[test]
    #[cfg(unix)]
    fn test_effective_shows_rules_as_bear_uses_them() {
        let file = "schema: 5\nfilter:\n  sources:\n    include: [./src]\n";
        let (main, origins, dir) = load_with(file, &[]);

        let result = effective(&main, &origins);

        let start = crate::lexical::lexical_normalize(dir.path());
        assert!(result.contains(&format!("    include: [{}]", start.join("src").display())), "{result}");
        assert!(result.contains(&format!("# relative paths start from: {}\n", start.display())), "{result}");
    }

    /// An absolute path of this platform as a double-quoted YAML string.
    fn native_path(name: &str) -> String {
        let root =
            if cfg!(windows) { std::path::PathBuf::from(r"C:\") } else { std::path::PathBuf::from("/") };
        serde_json::to_string(root.join(name).to_str().unwrap()).unwrap()
    }

    // Requirements: cli-effective-configuration, output-path-format
    #[test]
    fn test_effective_shows_the_remap_rules_and_reads_back() {
        let (from, to) = (native_path("src"), native_path("srcx"));
        let file = format!("schema: 5\nentry:\n  paths:\n    remap:\n      - {{from: {from}, to: {to}}}\n");
        let (main, origins, _dir) = load_with(&file, &[]);

        let result = effective(&main, &origins);

        assert!(result.contains("    remap:\n      - {from: "), "{result}");
        assert!(!result.contains("# remap: none"), "{result}");
        let (reread, _, _dir) = load_with(&result, &[]);
        assert_eq!(reread, main);
    }

    // Requirements: cli-effective-configuration, output-path-format
    #[test]
    fn test_effective_marks_remap_rules_from_an_override() {
        let (from, to) = (native_path("src"), native_path("host"));
        let value = format!("[{{from: {from}, to: {to}}}]");
        let (main, origins, _dir) = load_with("schema: 5\n", &[("entry.paths.remap", &value)]);

        let result = effective(&main, &origins);

        assert!(result.contains(&format!("{:<35}# --set\n", "    remap:")), "{result}");
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_effective_reads_back_as_the_same_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let base = serde_json::to_string(&dir.path().display().to_string()).unwrap();
        // Windows has no report socket, so a socket section is an error there.
        let socket =
            if cfg!(windows) { String::new() } else { format!("  socket: {{dir: {base}, access: all}}\n") };
        let file = format!(
            "schema: 5\nbase: {base}\nintercept:\n  mode: wrapper\n{socket}\
             recognize:\n  - {{match: my-gcc.sh, as: gcc}}\n  - {{match: \"xtensa-*-elf-gcc\", as: gcc}}\n\
             filter:\n  tools: {{exclude: [nvcc]}}\n  sources:\n    include: [./src]\n    exclude: [\"moc_*.cpp\", third_party]\n\
             \x20 duplicates: [file, arguments]\n  missing_sources: keep\n\
             entry:\n  paths: {{directory: canonical, file: relative}}\n  fields:\n    arguments: {{write_as: command, from_response_files: false, from_environment: false}}\n    output: false\n\
             headers:\n  from: dependency-files\n"
        );
        let (main, origins, _dir) = load_with(&file, &[("filter.missing_sources", "drop")]);
        let sut = effective(&main, &origins);

        let (result, _, _dir) = load_with(&sut, &[]);

        assert_eq!(result, main, "{sut}");
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_effective_shows_an_unset_response_file_setting_as_a_comment() {
        let (main, origins, _dir) = load_with("schema: 5\n", &[]);
        assert_eq!(main.entry.fields.arguments.from_response_files, None);

        let result = effective(&main, &origins);

        assert!(
            result.contains(
                "      # from_response_files: default (on, except for input from another machine)\n"
            ),
            "{result}"
        );
        let (reread, _, _dir) = load_with(&result, &[]);
        assert_eq!(reread, main);
    }

    // Requirements: cli-effective-configuration
    #[test]
    fn test_scalar_quotes_what_yaml_would_misread() {
        let cases = [
            ("preload", "preload"),
            ("as-is", "as-is"),
            ("./src", "./src"),
            ("/usr/bin/cc", "/usr/bin/cc"),
            ("moc_*.cpp", "\"moc_*.cpp\""),
            ("true", "\"true\""),
            ("null", "\"null\""),
            ("12", "\"12\""),
            ("1.5", "\"1.5\""),
            ("-x", "\"-x\""),
            ("a b", "\"a b\""),
            ("a,b", "\"a,b\""),
            ("a#b", "\"a#b\""),
            ("C:\\x", "\"C:\\\\x\""),
            ("", "\"\""),
        ];

        for (input, expected) in cases {
            let result = scalar(input);

            assert_eq!(result, expected, "case: {input:?}");
        }
    }
}
