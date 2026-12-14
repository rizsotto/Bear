// SPDX-License-Identifier: GPL-3.0-or-later

//! The text Bear prints for the `config` verbs.

use super::InterceptMode;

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
#   wrap: [arm-none-eabi-gcc]      # extend only: wrap these too
# entry:
#   fields:
#     arguments: {{from_response_files: true}}  # unset: on, except for input from another machine
# headers:
#   from: siblings                 # siblings | dependency-files
"
    )
}

#[cfg(test)]
mod tests {
    use super::super::keys::{Node, ROOT};
    use super::super::{Loader, Main};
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
}
