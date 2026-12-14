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
        if item.contains(['*', '?', '[']) {
            Ok(SourceRule::Pattern { glob: glob::Pattern::new(item)?, with_separator })
        } else if with_separator || item == "." || item == ".." {
            Ok(SourceRule::Path(lexical_normalize(Path::new(item))))
        } else {
            Ok(SourceRule::Name(item.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
