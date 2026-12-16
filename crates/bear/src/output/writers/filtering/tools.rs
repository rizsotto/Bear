// SPDX-License-Identifier: GPL-3.0-or-later

//! Tool filtering for the output pipeline.
//!
//! When `filter.tools.exclude` lists tools, an entry whose tool is listed is
//! dropped. The tool is the first word of the entry's command: the compiler
//! as recorded, or the word after a launcher (`ccache nvcc -c k.cu`). Entries
//! are never changed. Matching is owned by `semantic::ProgramMatcher`.

use crate::output::clang::Entry;
use semantic::ProgramMatcher;
use std::path::Path;

/// Drops the entries whose tool is listed.
pub(crate) struct ToolEntryFilter {
    matcher: ProgramMatcher,
}

impl ToolEntryFilter {
    pub(crate) fn new(matcher: ProgramMatcher) -> Self {
        Self { matcher }
    }
}

/// The program the entry runs: its first word, or the word after a launcher.
/// An entry with no readable word has no tool; the validation stage owns it.
fn tool_of(entry: &Entry) -> Option<String> {
    let mut words = if entry.arguments.is_empty() {
        crate::output::clang::command_line::split(&entry.command).ok()?
    } else {
        entry.arguments.clone()
    }
    .into_iter();
    let first = words.next()?;
    let name = Path::new(&first).file_name().and_then(|name| name.to_str()).unwrap_or(&first);
    if semantic::is_launcher_name(name) { words.next() } else { Some(first) }
}

impl ToolEntryFilter {
    /// The listed item that drops the entry, or `None` to keep it.
    pub(crate) fn dropped_by(&self, entry: &Entry) -> Option<super::Dropped> {
        let tool = tool_of(entry)?;
        let item = self.matcher.matching(Path::new(&tool), &entry.directory)?;
        Some(super::Dropped::by_rule("filter.tools.exclude", item))
    }
}

impl super::EntryFilter for ToolEntryFilter {
    fn accept(&mut self, entry: &Entry) -> bool {
        let Some(tool) = tool_of(entry) else {
            return true;
        };
        let excluded = self.matcher.matches(Path::new(&tool), &entry.directory);
        if excluded {
            log::info!("Dropping entry of an excluded tool: {} ({})", tool, entry.file.display());
        }
        !excluded
    }
}

#[cfg(test)]
mod tests {
    use super::super::EntryFilter;
    use super::*;

    fn matcher(items: &[&str]) -> ProgramMatcher {
        let mut matcher = ProgramMatcher::without_local_lookups();
        for item in items {
            if item.contains('/') {
                matcher.add_path(Path::new(item));
            } else if item.contains('*') {
                matcher.add_name_pattern(item).unwrap();
            } else {
                matcher.add_name(item);
            }
        }
        matcher
    }

    fn entry(arguments: Vec<&str>) -> Entry {
        Entry::from_arguments_str("k.cu", arguments, "/work", None)
    }

    fn accepts(items: &[&str], entry: &Entry) -> bool {
        ToolEntryFilter::new(matcher(items)).accept(entry)
    }

    // Requirements: output-tool-filter
    #[test]
    fn no_list_keeps_every_entry() {
        let result = accepts(&[], &entry(vec!["/usr/local/cuda/bin/nvcc", "-c", "k.cu"]));

        assert!(result);
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_name_drops_the_tool_in_any_directory_and_keeps_the_others() {
        let cases = [
            (vec!["/usr/local/cuda/bin/nvcc", "-c", "k.cu"], false),
            (vec!["nvcc", "-c", "k.cu"], false),
            (vec!["gcc", "-c", "a.c"], true),
        ];
        for (arguments, expected) in cases {
            let result = accepts(&["nvcc"], &entry(arguments.clone()));

            assert_eq!(result, expected, "{arguments:?}");
        }
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_command_form_entry_is_read_by_its_first_word() {
        let sut = Entry::from_command_str("k.cu", "/usr/local/cuda/bin/nvcc -c 'k k.cu'", "/work", None);

        assert!(!accepts(&["nvcc"], &sut));
    }

    // Requirements: output-tool-filter
    // Windows command-line rules split any string, so there is no bad value there.
    #[cfg(not(windows))]
    #[test]
    fn a_command_that_cannot_be_split_is_accepted() {
        let sut = Entry::from_command_str("k.cu", "nvcc -c 'k.cu", "/work", None);

        assert!(accepts(&["nvcc"], &sut));
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_name_pattern_matches_the_file_name() {
        assert!(!accepts(&["nv*"], &entry(vec!["/opt/bin/nvcc", "-c", "k.cu"])));
        assert!(accepts(&["nv*"], &entry(vec!["/usr/bin/gcc", "-c", "a.c"])));
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_path_matches_the_path_as_written() {
        assert!(!accepts(&["/opt/cuda/bin/nvcc"], &entry(vec!["/opt/cuda/bin/nvcc", "-c", "k.cu"])));
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_path_does_not_match_another_directory_or_the_bare_name() {
        for program in ["/usr/bin/nvcc", "nvcc"] {
            let result = accepts(&["/opt/cuda/bin/nvcc"], &entry(vec![program, "-c", "k.cu"]));

            assert!(result, "{program}");
        }
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_path_that_does_not_exist_loads_and_matches_as_written() {
        let mut matcher = ProgramMatcher::new();
        matcher.add_path(Path::new("/nonexistent/bin/icc"));
        let mut sut = ToolEntryFilter::new(matcher);

        assert!(!sut.accept(&entry(vec!["/nonexistent/bin/icc", "-c", "k.c"])));
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_masquerade_path_drops_only_entries_recorded_with_that_path() {
        let cases = [
            ("/usr/lib/ccache/gcc", false),
            ("/usr/lib/ccache/g++", true),
            ("gcc", true),
            ("/usr/bin/gcc", true),
        ];
        for (program, expected) in cases {
            let result = accepts(&["/usr/lib/ccache/gcc"], &entry(vec![program, "-c", "a.c"]));

            assert_eq!(result, expected, "{program}");
        }
    }

    // Requirements: output-tool-filter
    #[test]
    fn the_word_after_a_launcher_is_the_tool() {
        let cases = [
            (vec!["ccache", "nvcc", "-c", "k.cu"], false),
            (vec!["/usr/bin/ccache", "/opt/cuda/bin/nvcc", "-c", "k.cu"], false),
            (vec!["ccache", "gcc", "-c", "a.c"], true),
        ];
        for (arguments, expected) in cases {
            let result = accepts(&["nvcc"], &entry(arguments.clone()));

            assert_eq!(result, expected, "{arguments:?}");
        }
    }

    // Requirements: output-tool-filter
    #[test]
    fn the_word_after_a_launcher_is_read_in_the_command_form_too() {
        let sut = Entry::from_command_str("k.cu", "ccache nvcc -c k.cu", "/work", None);

        assert!(!accepts(&["nvcc"], &sut));
    }

    // Requirements: output-tool-filter
    #[test]
    fn a_relative_tool_is_resolved_against_the_entry_directory() {
        let sut = Entry::from_arguments_str("k.cu", vec!["./nvcc", "-c", "k.cu"], "/opt/cuda/bin", None);

        assert!(!accepts(&["/opt/cuda/bin/nvcc"], &sut));
        assert!(accepts(&["/other/nvcc"], &sut));
    }

    // Requirements: output-tool-filter
    #[cfg(windows)]
    #[test]
    fn a_name_ignores_case_and_exe_on_windows() {
        assert!(!accepts(&["nvcc"], &entry(vec!["C:\\cuda\\bin\\NVCC.EXE", "-c", "k.cu"])));
    }
}
