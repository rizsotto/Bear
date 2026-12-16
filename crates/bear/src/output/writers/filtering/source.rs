// SPDX-License-Identifier: GPL-3.0-or-later

//! Source filtering for the output pipeline.
//!
//! This module provides the source file filter and the pipeline writer that
//! uses it.
//!
//! ## Missing-source check
//!
//! When `filter.missing_sources` is `drop`, an entry whose source file is
//! missing from the file system is dropped. A relative `file` is resolved
//! against the entry's `directory`. A file that cannot be checked (for
//! example, access denied on a parent directory) counts as missing.
//!
//! ## Source rules
//!
//! The include and exclude lists (`filter.sources`) decide first, by path:
//! of the path rules that contain the file, the deepest one decides. With no
//! such rule the file is kept only when the include list is empty. Patterns
//! and bare names in the exclude list then drop a kept file. Paths are folded
//! lexically; nothing touches the file system, and matching is case-sensitive.

use super::Dropped;
use crate::config::{MissingSources, SourceFilter, SourceRule};
use crate::lexical::lexical_normalize;
use crate::output::clang::Entry;
use crate::output::statistics::OutputStatistics;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

const MATCH_OPTIONS: glob::MatchOptions = glob::MatchOptions {
    case_sensitive: true,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

// --- Source entry filter ---

/// A filter that applies the source rules and the missing-source check.
#[derive(Debug)]
pub(crate) struct SourceEntryFilter {
    missing_sources: MissingSources,
    rules: Rules,
    /// Where drops by the missing-source check are counted, when wired to a pipeline.
    stats: Option<Arc<OutputStatistics>>,
}

impl From<MissingSources> for SourceEntryFilter {
    fn from(missing_sources: MissingSources) -> Self {
        SourceEntryFilter { missing_sources, rules: Rules::default(), stats: None }
    }
}

/// The parsed include and exclude lists. Each path rule keeps the item as
/// written, to name it when it drops a file.
#[derive(Debug, Default)]
struct Rules {
    include: Vec<(PathBuf, String)>,
    exclude: Vec<(PathBuf, String)>,
    names: Vec<String>,
    patterns: Vec<(glob::Pattern, bool, String)>,
}

impl Rules {
    fn parse(sources: &SourceFilter) -> Result<Self, String> {
        let mut rules = Rules::default();
        let written = |item: &String| sources.as_written.get(item).unwrap_or(item).clone();
        for item in &sources.include {
            match SourceRule::parse(item) {
                Ok(SourceRule::Path(path)) => rules.include.push((path, written(item))),
                Ok(_) => return Err(format!("filter.sources.include: '{item}' is not a path")),
                Err(error) => return Err(format!("filter.sources.include: '{item}': {error}")),
            }
        }
        for item in &sources.exclude {
            match SourceRule::parse(item) {
                Ok(SourceRule::Path(path)) => rules.exclude.push((path, written(item))),
                Ok(SourceRule::Name(name)) => rules.names.push(name),
                Ok(SourceRule::Pattern { glob, with_separator }) => {
                    rules.patterns.push((glob, with_separator, written(item)))
                }
                Err(error) => return Err(format!("filter.sources.exclude: '{item}': {error}")),
            }
        }
        Ok(rules)
    }

    /// Paths decide first, the deepest rule that contains the file wins.
    /// Names and patterns then drop a file the paths kept. `None` keeps the
    /// file; otherwise the answer says what dropped it.
    fn verdict(&self, path: &Path) -> Option<Dropped> {
        let excluded_by = |(_, text): (usize, &String)| Dropped::by_rule(EXCLUDE_KEY, text);
        match (deepest(path, &self.include), deepest(path, &self.exclude)) {
            (None, None) if !self.include.is_empty() => {
                return Some(Dropped::by_setting(INCLUDE_KEY, "no include rule contains the file"));
            }
            (None, Some(excluded)) => return Some(excluded_by(excluded)),
            (Some(included), Some(excluded)) if included.0 <= excluded.0 => {
                return Some(excluded_by(excluded));
            }
            _ => {}
        }
        self.dropped_by_name_or_pattern(path)
    }

    fn dropped_by_name_or_pattern(&self, path: &Path) -> Option<Dropped> {
        let named =
            self.names.iter().find(|name| path.components().any(|part| part.as_os_str() == name.as_str()));
        if let Some(name) = named {
            return Some(Dropped::by_rule(EXCLUDE_KEY, name));
        }
        self.patterns
            .iter()
            .find(|(glob, with_separator, _)| {
                if *with_separator {
                    path.ancestors().any(|ancestor| glob.matches_path_with(ancestor, MATCH_OPTIONS))
                } else {
                    path.file_name()
                        .is_some_and(|base| glob.matches_path_with(Path::new(base), MATCH_OPTIONS))
                }
            })
            .map(|(_, _, text)| Dropped::by_rule(EXCLUDE_KEY, text))
    }
}

/// The deepest rule that contains `path`: its depth and its text.
fn deepest<'a>(path: &Path, rules: &'a [(PathBuf, String)]) -> Option<(usize, &'a String)> {
    rules
        .iter()
        .filter(|(rule, _)| path.starts_with(rule))
        .map(|(rule, text)| (rule.components().count(), text))
        .max_by_key(|(depth, _)| *depth)
}

const INCLUDE_KEY: &str = "filter.sources.include";
const EXCLUDE_KEY: &str = "filter.sources.exclude";

impl SourceEntryFilter {
    /// Reads the include and exclude lists. The configuration loader has
    /// checked them, so an error here is a configuration that skipped it.
    pub(crate) fn with_rules(mut self, sources: &SourceFilter) -> Result<Self, String> {
        self.rules = Rules::parse(sources)?;
        Ok(self)
    }

    /// What the source rules say about the entry's file: `None` keeps it.
    /// The missing-source check is not part of the answer.
    pub(crate) fn dropped_by_rules(&self, entry: &Entry) -> Option<Dropped> {
        self.rules.verdict(&lexical_normalize(&entry.directory.join(&entry.file)))
    }

    /// What the missing-source check says about the entry: `None` keeps it.
    /// Nothing is counted or logged.
    pub(crate) fn dropped_if_missing(&self, entry: &Entry) -> Option<Dropped> {
        if self.missing_sources == MissingSources::Keep {
            return None;
        }
        let present = entry.directory.join(&entry.file).try_exists().unwrap_or(false);
        (!present).then(|| Dropped::by_setting("filter.missing_sources", "source gone"))
    }

    /// Counts the entries dropped by the missing-source check in `stats`.
    pub(crate) fn with_statistics(mut self, stats: Arc<OutputStatistics>) -> Self {
        self.stats = Some(stats);
        self
    }

    /// Checks that the source file exists.
    ///
    /// An error from the file system counts as missing: a file that cannot be
    /// checked cannot be read by the compiler or by clangd either.
    fn source_not_missing(&self, entry: &Entry) -> bool {
        if self.missing_sources == MissingSources::Keep {
            return true;
        }
        let path = entry.directory.join(&entry.file);
        let present = path.try_exists().unwrap_or(false);
        if !present {
            log::info!("Dropping entry whose source file is missing: {}", path.display());
            if let Some(stats) = &self.stats {
                stats.entries_dropped_missing_source.fetch_add(1, Ordering::Relaxed);
            }
        }
        present
    }
}

impl super::EntryFilter for SourceEntryFilter {
    fn accept(&mut self, entry: &Entry) -> bool {
        let path = lexical_normalize(&entry.directory.join(&entry.file));
        self.rules.verdict(&path).is_none() && self.source_not_missing(entry)
    }
}

// Requirements: output-missing-source-filter, output-source-filter
#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::writers::filtering::EntryFilter;
    use std::path::Path;
    use tempfile::TempDir;

    fn filter_with(missing_sources: MissingSources) -> SourceEntryFilter {
        SourceEntryFilter::from(missing_sources)
    }

    fn entry(file: &str, directory: &Path) -> Entry {
        Entry::from_arguments_str(file, vec!["gcc", "-c"], directory.to_str().unwrap(), None)
    }

    fn project() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/existing.c"), "").unwrap();
        dir
    }

    // Requirements: output-missing-source-filter
    #[test]
    fn test_missing_source_check() {
        struct Case {
            name: &'static str,
            missing_sources: MissingSources,
            file: &'static str,
            absolute: bool,
            expected: bool,
        }

        let cases = vec![
            Case {
                name: "existing absolute file is kept",
                missing_sources: MissingSources::Drop,
                file: "src/existing.c",
                absolute: true,
                expected: true,
            },
            Case {
                name: "missing absolute file is dropped",
                missing_sources: MissingSources::Drop,
                file: "src/missing.c",
                absolute: true,
                expected: false,
            },
            Case {
                name: "existing relative file is resolved against the directory",
                missing_sources: MissingSources::Drop,
                file: "src/existing.c",
                absolute: false,
                expected: true,
            },
            Case {
                name: "missing relative file is dropped",
                missing_sources: MissingSources::Drop,
                file: "src/missing.c",
                absolute: false,
                expected: false,
            },
            Case {
                name: "path through a regular file is dropped",
                missing_sources: MissingSources::Drop,
                file: "src/existing.c/missing.c",
                absolute: true,
                expected: false,
            },
            Case {
                name: "option off keeps a missing file",
                missing_sources: MissingSources::Keep,
                file: "src/missing.c",
                absolute: true,
                expected: true,
            },
        ];

        for case in cases {
            let dir = project();
            let mut sut = filter_with(case.missing_sources);
            let file = if case.absolute {
                dir.path().join(case.file).to_str().unwrap().to_string()
            } else {
                case.file.to_string()
            };

            let result = sut.accept(&entry(&file, dir.path()));

            assert_eq!(result, case.expected, "case: {}", case.name);
        }
    }

    fn abs(path: &str) -> String {
        if cfg!(windows) { format!("C:{path}") } else { path.to_string() }
    }

    fn sources(include: &[&str], exclude: &[&str]) -> SourceFilter {
        SourceFilter {
            include: include.iter().map(|item| abs_rule(item)).collect(),
            exclude: exclude.iter().map(|item| abs_rule(item)).collect(),
            ..Default::default()
        }
    }

    /// Rules that start with `/` are paths or full-path patterns: make them absolute.
    fn abs_rule(item: &str) -> String {
        if item.starts_with('/') { abs(item) } else { item.to_string() }
    }

    fn rules_filter(include: &[&str], exclude: &[&str]) -> SourceEntryFilter {
        filter_with(MissingSources::Keep).with_rules(&sources(include, exclude)).unwrap()
    }

    fn kept(sut: &mut SourceEntryFilter, directory: &str, file: &str) -> bool {
        sut.accept(&entry(&abs(file), Path::new(&abs(directory))))
    }

    // Requirements: cli-explain-executions, output-source-filter
    #[test]
    fn test_dropped_by_rules_names_the_deciding_rule() {
        let cases = [
            (
                "exclude path",
                vec![],
                vec!["/work/vendor"],
                "/work/vendor/v.c",
                Some(Dropped::by_rule("filter.sources.exclude", "/work/vendor")),
            ),
            (
                "exclude name",
                vec![],
                vec!["gen"],
                "/work/gen/g.c",
                Some(Dropped::by_rule("filter.sources.exclude", "gen")),
            ),
            (
                "exclude pattern",
                vec![],
                vec!["*.gen.c"],
                "/work/a.gen.c",
                Some(Dropped::by_rule("filter.sources.exclude", "*.gen.c")),
            ),
            (
                "deeper exclude wins",
                vec!["/work"],
                vec!["/work/vendor"],
                "/work/vendor/v.c",
                Some(Dropped::by_rule("filter.sources.exclude", "/work/vendor")),
            ),
            (
                "outside the includes",
                vec!["/work/src"],
                vec![],
                "/work/other/o.c",
                Some(Dropped::by_setting("filter.sources.include", "no include rule contains the file")),
            ),
            ("kept", vec!["/work"], vec!["/work/vendor"], "/work/src/a.c", None),
        ];

        for (name, include, exclude, file, expected) in cases {
            let sut = rules_filter(&include, &exclude);

            let expected =
                expected.map(|dropped| Dropped { rule: dropped.rule.map(|rule| abs_rule(&rule)), ..dropped });

            let result = sut.dropped_by_rules(&entry(&abs(file), Path::new(&abs("/work"))));

            assert_eq!(result, expected, "case: {name}");
        }
    }

    // Requirements: output-source-filter
    #[test]
    fn test_source_rules() {
        struct Case {
            name: &'static str,
            include: Vec<&'static str>,
            exclude: Vec<&'static str>,
            files: Vec<(&'static str, bool)>,
        }

        let tests_rules = |include: Vec<&'static str>, exclude: Vec<&'static str>| Case {
            name: "",
            include,
            exclude,
            files: vec![
                ("/p/src/main.c", true),
                ("/p/src/test/unit.c", false),
                ("/p/src/test/integration/api.c", true),
            ],
        };

        let mut cases = vec![
            Case {
                name: "no rules keeps everything",
                include: vec![],
                exclude: vec![],
                files: vec![("/p/src/main.c", true), ("/usr/include/stdio.h", true), ("/p/x.c", true)],
            },
            Case {
                name: "exclude without include keeps the uncontained",
                include: vec![],
                exclude: vec!["/usr/include"],
                files: vec![("/p/src/main.c", true), ("/usr/include/stdio.h", false)],
            },
            Case {
                name: "include only drops the uncontained",
                include: vec!["/p/src"],
                exclude: vec![],
                files: vec![("/p/src/main.c", true), ("/p/lib/external.c", false)],
            },
            Case {
                name: "exclude and a deeper include drop the unrelated",
                include: vec!["/p/tests/integration"],
                exclude: vec!["/p/tests"],
                files: vec![
                    ("/p/src/main.c", false),
                    ("/p/tests/unit.c", false),
                    ("/p/tests/integration/a.c", true),
                ],
            },
            Case {
                name: "a rule matches whole components",
                include: vec![],
                exclude: vec!["/p/src"],
                files: vec![("/p/src/main.c", false), ("/p/srcx/main.c", true), ("/p/src", false)],
            },
            Case {
                name: "a file rule drops that file only",
                include: vec![],
                exclude: vec!["/p/src/main.c"],
                files: vec![("/p/src/main.c", false), ("/p/src/main.cpp", true)],
            },
            Case {
                name: "matching is case-sensitive",
                include: vec![],
                exclude: vec!["/p/src"],
                files: vec![("/p/src/main.c", false), ("/p/Src/main.c", true), ("/p/SRC/main.c", true)],
            },
            Case {
                name: "a base-name pattern",
                include: vec![],
                exclude: vec!["moc_*.cpp"],
                files: vec![
                    ("/p/main.cpp", true),
                    ("/p/moc_window.cpp", false),
                    ("/p/deep/moc_a.cpp", false),
                ],
            },
            Case {
                name: "a full-path pattern",
                include: vec![],
                exclude: vec!["/p/generated/*.cpp"],
                files: vec![("/p/src/main.cpp", true), ("/p/generated/main.cpp", false)],
            },
            Case {
                name: "a full-path pattern matches a parent directory",
                include: vec![],
                exclude: vec!["/p/gen*"],
                files: vec![("/p/src/main.cpp", true), ("/p/generated/deep/main.cpp", false)],
            },
            Case {
                name: "a star does not cross a separator",
                include: vec![],
                exclude: vec!["/p/*.c"],
                files: vec![("/p/a.c", false), ("/p/src/a.c", true)],
            },
            Case {
                name: "a double star crosses separators",
                include: vec![],
                exclude: vec!["**/gen/*.c"],
                files: vec![("/p/gen/a.c", false), ("/p/x/gen/a.c", false), ("/p/src/a.c", true)],
            },
            Case {
                name: "a bare name matches a directory at any depth",
                include: vec![],
                exclude: vec!["third_party"],
                files: vec![
                    ("/p/third_party/zlib/inflate.c", false),
                    ("/p/src/main.c", true),
                    ("/p/x/third_party", false),
                ],
            },
            Case {
                name: "a bare name matches a file",
                include: vec![],
                exclude: vec!["main.c"],
                files: vec![("/p/src/main.c", false), ("/p/src/main.cpp", true)],
            },
            Case {
                name: "a pattern beats a deeper include",
                include: vec!["/p/src", "/p/src/gen"],
                exclude: vec!["gen_*.c"],
                files: vec![("/p/src/main.c", true), ("/p/src/gen/gen_a.c", false), ("/p/src/gen/b.c", true)],
            },
            Case {
                name: "a pattern does not bring back an uncontained file",
                include: vec!["/p/src"],
                exclude: vec!["moc_*.cpp"],
                files: vec![
                    ("/p/src/main.cpp", true),
                    ("/p/src/moc_window.cpp", false),
                    ("/p/lib/main.cpp", false),
                ],
            },
            Case {
                name: "a trailing slash and dots in a rule are folded",
                include: vec![],
                exclude: vec!["/p/x/../src/"],
                files: vec![("/p/src/main.c", false), ("/p/lib/main.c", true)],
            },
        ];
        cases.push(Case {
            name: "include, exclude, deeper include",
            ..tests_rules(vec!["/p/src", "/p/src/test/integration"], vec!["/p/src/test"])
        });
        cases.push(Case {
            name: "the same rules in another order",
            ..tests_rules(vec!["/p/src/test/integration", "/p/src"], vec!["/p/src/test"])
        });

        for case in cases {
            let mut sut = rules_filter(&case.include, &case.exclude);

            for (file, expected) in &case.files {
                let result = kept(&mut sut, "/p/build", file);

                assert_eq!(result, *expected, "case: {}, file: {file}", case.name);
            }
        }
    }

    // Requirements: output-source-filter
    #[test]
    fn test_a_rule_matches_a_relative_and_an_absolute_file_alike() {
        let cases = [("../src/a.c", true), ("/p/src/a.c", true), ("../lib/a.c", false), ("a.c", false)];

        for (file, expected) in cases {
            let mut sut = rules_filter(&["/p/src"], &[]);
            let file = if file.starts_with('/') { abs(file) } else { file.to_string() };

            let result = sut.accept(&entry(&file, Path::new(&abs("/p/build"))));

            assert_eq!(result, expected, "file: {file}");
        }
    }

    // Requirements: output-source-filter
    #[test]
    fn test_a_one_unit_entry_is_judged_by_its_file_field() {
        let cases = [("/p/src/a.c", true), ("/p/lib/a.c", false)];

        for (file, expected) in cases {
            let mut sut = rules_filter(&["/p/src"], &[]);
            let unit = Entry::from_arguments_str(
                &abs(file),
                vec!["swiftc", "-c", &abs("/p/lib/b.swift"), &abs("/p/src/c.swift")],
                &abs("/p/build"),
                None,
            );

            let result = sut.accept(&unit);

            assert_eq!(result, expected, "file: {file}");
        }
    }

    // Requirements: output-source-filter
    #[test]
    fn test_a_dropped_entry_costs_no_stat() {
        let dir = project();
        let stats = OutputStatistics::new();
        let excluded = dir.path().join("src");
        let rules = SourceFilter {
            include: vec![],
            exclude: vec![excluded.to_str().unwrap().to_string()],
            ..Default::default()
        };
        let mut sut =
            filter_with(MissingSources::Drop).with_statistics(Arc::clone(&stats)).with_rules(&rules).unwrap();

        let result = sut.accept(&entry("src/missing.c", dir.path()));

        assert!(!result);
        assert_eq!(stats.entries_dropped_missing_source.load(Ordering::Relaxed), 0);
    }

    // Requirements: output-source-filter
    #[test]
    fn test_with_rules_rejects_what_the_loader_rejects() {
        let cases = [
            (sources(&["moc_*.c"], &[]), "include"),
            (sources(&["third_party"], &[]), "include"),
            (sources(&[], &["src/[abc"]), "exclude"),
        ];

        for (rules, key) in cases {
            let result = filter_with(MissingSources::Keep).with_rules(&rules);

            let message = result.expect_err(key);
            assert!(message.contains(key), "{message}");
        }
    }

    // Requirements: output-missing-source-filter
    #[cfg(unix)]
    #[test]
    fn test_unreadable_parent_drops_the_entry() {
        use std::os::unix::fs::PermissionsExt;
        let dir = project();
        let locked = dir.path().join("src");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let denied = locked.join("existing.c").try_exists().is_err();
        let mut sut = filter_with(MissingSources::Drop);

        let result = sut.accept(&entry("src/existing.c", dir.path()));

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Root bypasses permissions: the file is found, so the check proves nothing.
        if denied {
            assert!(!result);
        }
    }
}
