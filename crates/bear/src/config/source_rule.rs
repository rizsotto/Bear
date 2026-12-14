// SPDX-License-Identifier: GPL-3.0-or-later

use crate::lexical::lexical_normalize;
use std::path::{Path, PathBuf};

/// One item of `filter.sources.include` or `filter.sources.exclude`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SourceRule {
    /// A file or a directory, folded lexically.
    Path(PathBuf),
    /// A file or directory name, matched at any depth.
    Name(String),
    /// A glob. With a separator it is matched against the full path and its
    /// parent directories, without one against the base name.
    Pattern { glob: glob::Pattern, with_separator: bool },
}

impl SourceRule {
    /// Tells the kind of an item by its text: a glob character makes a pattern,
    /// a path separator makes a path, anything else is a bare name.
    pub(crate) fn parse(item: &str) -> Result<Self, glob::PatternError> {
        let with_separator = item.contains(std::path::is_separator);
        if let Some(literal) = unescape_literal(item).filter(|_| with_separator) {
            // Anchoring escapes the glob characters of a literal path, so it stays a path.
            Ok(SourceRule::Path(lexical_normalize(Path::new(&literal))))
        } else if item.contains(['*', '?', '[']) {
            Ok(SourceRule::Pattern { glob: glob::Pattern::new(item)?, with_separator })
        } else if with_separator || item == "." || item == ".." {
            Ok(SourceRule::Path(lexical_normalize(Path::new(item))))
        } else {
            Ok(SourceRule::Name(item.to_string()))
        }
    }
}

/// The text of an item whose glob characters are all escaped (`[[]`, `[]]`,
/// `[*]`, `[?]`), unescaped. `None` when the item holds a real glob character
/// or none at all.
fn unescape_literal(item: &str) -> Option<String> {
    let chars: Vec<char> = item.chars().collect();
    let mut out = String::new();
    let mut escaped = false;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '[' if i + 2 < chars.len() && chars[i + 2] == ']' && "[]*?".contains(chars[i + 1]) => {
                out.push(chars[i + 1]);
                escaped = true;
                i += 3;
            }
            '*' | '?' | '[' => return None,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    escaped.then_some(out)
}

/// Whether the item starts from somewhere: a path, or a pattern with a
/// separator, that is not absolute and does not start with `**`. A bare name
/// and a pattern without a separator match anywhere, so they need no start.
pub(crate) fn needs_start(item: &str) -> bool {
    if item.is_empty() || item.starts_with("**") || Path::new(item).is_absolute() {
        return false;
    }
    item == "." || item == ".." || item.contains(std::path::is_separator)
}

/// Joins a relative path or pattern to `start` and folds `.` and `..` by text.
/// Other items come back as written.
pub(crate) fn anchor(item: &str, start: &Path) -> String {
    if !needs_start(item) {
        return item.to_string();
    }
    if !item.contains(['*', '?', '[']) {
        let joined = lexical_normalize(&start.join(item));
        return glob::Pattern::escape(&joined.to_string_lossy());
    }
    // Only the leading literal components are folded, and the start is
    // escaped so a `[` in it is not read as a pattern character.
    let components: Vec<_> = Path::new(item).components().collect();
    let literal = components
        .iter()
        .take_while(|component| !component.as_os_str().to_string_lossy().contains(['*', '?', '[']))
        .count();
    let prefix: PathBuf = components[..literal].iter().collect();
    let rest: PathBuf = components[literal..].iter().collect();
    let folded = lexical_normalize(&start.join(prefix));
    PathBuf::from(glob::Pattern::escape(&folded.to_string_lossy())).join(rest).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" })
    }

    fn at(parts: &[&str]) -> PathBuf {
        parts.iter().fold(root(), |path, part| path.join(part))
    }

    fn text(path: PathBuf) -> String {
        path.to_string_lossy().into_owned()
    }

    // Requirements: output-source-filter, cli-configuration-file
    #[test]
    fn test_anchor_joins_relative_paths_and_patterns() {
        let start = at(&["p"]);
        let sep = std::path::MAIN_SEPARATOR;
        let cases = [
            ("./src", text(at(&["p", "src"]))),
            ("src/test", text(at(&["p", "src", "test"]))),
            ("../lib", text(at(&["lib"]))),
            (".", text(at(&["p"]))),
            ("..", text(root())),
            ("./gen/*.c", format!("{}{sep}*.c", text(at(&["p", "gen"])))),
            ("src/**/x.c", format!("{}{sep}**{sep}x.c", text(at(&["p", "src"])))),
            ("*/x.c", format!("{}{sep}*{sep}x.c", text(at(&["p"])))),
        ];

        for (item, expected) in cases {
            let result = anchor(item, &start);

            assert_eq!(result, expected, "case: {item}");
        }
    }

    // Requirements: output-source-filter, cli-configuration-file
    #[test]
    fn test_anchor_escapes_glob_characters_in_the_start() {
        let start = at(&["p[1]"]);

        let result = anchor("gen/*.c", &start);

        let pattern = glob::Pattern::new(&result).unwrap();
        assert!(pattern.matches_path(&at(&["p[1]", "gen", "x.c"])), "{result}");
        assert!(!pattern.matches_path(&at(&["p1", "gen", "x.c"])), "{result}");
    }

    // Requirements: output-source-filter, cli-configuration-file
    #[test]
    fn test_anchored_literal_item_stays_a_path_under_a_start_with_glob_characters() {
        let start = at(&["p[1]*?"]);

        for item in ["./src", "src/test"] {
            let result = SourceRule::parse(&anchor(item, &start)).unwrap();

            let expected = lexical_normalize(&start.join(item));
            assert_eq!(result, SourceRule::Path(expected), "case: {item}");
        }
    }

    // Requirements: output-source-filter, cli-configuration-file
    #[test]
    fn test_anchor_leaves_other_items_alone() {
        let start = at(&["p"]);
        let absolute = text(at(&["abs", "src"]));
        let absolute_pattern = text(at(&["abs", "gen", "*.c"]));
        let cases = [
            absolute.as_str(),
            absolute_pattern.as_str(),
            "**/x",
            "**/gen/*.c",
            "moc_*.cpp",
            "third_party",
            "",
        ];

        for item in cases {
            let result = anchor(item, &start);

            assert_eq!(result, item, "case: {item}");
            assert!(!needs_start(item), "case: {item}");
        }
    }

    // Requirements: cli-configuration-file
    #[test]
    fn test_needs_start_tells_relative_items() {
        let cases = [
            ("./src", true),
            ("src/test", true),
            ("..", true),
            (".", true),
            ("gen/*.c", true),
            ("moc_*.cpp", false),
            ("third_party", false),
            ("**/x", false),
        ];

        for (item, expected) in cases {
            let result = needs_start(item);

            assert_eq!(result, expected, "case: {item}");
        }
    }

    // Requirements: output-source-filter
    #[test]
    fn test_parse_tells_the_kind_of_a_rule() {
        let cases = [
            ("/p/src", "path"),
            ("/p/src/", "path"),
            ("/p/./src/../src", "path"),
            ("third_party", "name"),
            (".", "path"),
            ("..", "path"),
            ("moc_*.cpp", "pattern"),
            ("/p/gen/*.cpp", "pattern"),
            ("file?.c", "pattern"),
            ("file[12].c", "pattern"),
        ];

        for (item, kind) in cases {
            let result = SourceRule::parse(item).unwrap();

            let actual = match result {
                SourceRule::Path(_) => "path",
                SourceRule::Name(_) => "name",
                SourceRule::Pattern { .. } => "pattern",
            };
            assert_eq!(actual, kind, "case: {item}");
        }
    }

    // Requirements: output-source-filter
    #[test]
    fn test_parse_folds_a_path_and_rejects_a_malformed_pattern() {
        assert_eq!(SourceRule::parse("/p/./src/../src/").unwrap(), SourceRule::Path(PathBuf::from("/p/src")));
        assert!(SourceRule::parse("src/[abc").is_err());
    }
}
