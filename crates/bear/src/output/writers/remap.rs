// SPDX-License-Identifier: GPL-3.0-or-later

//! Path remapping for the output pipeline.
//!
//! Rewrites path prefixes of the entry's `directory`, `file` and `output`,
//! and the source and output paths inside the arguments, so a database
//! recorded in one place resolves in another. It runs after every stage that
//! reads the file system and before duplicate detection. See
//! `specs/requirements/output-path-format.md`.

use super::IteratorWriter;
use crate::config::Remap;
use crate::output::SerializationError;
use crate::output::clang::{Entry, command_line};
use std::path::{Path, PathBuf};

/// The rules of `entry.paths.remap`, ready to apply.
pub(crate) struct PathRemapper {
    /// Longest prefix first, so the first match is the best one.
    rules: Vec<Remap>,
}

impl PathRemapper {
    pub(crate) fn new(rules: &[Remap]) -> Self {
        let mut rules = rules.to_vec();
        rules.sort_by_key(|rule| std::cmp::Reverse(rule.from.components().count()));
        Self { rules }
    }

    /// The path with its prefix replaced, or `None` when no rule matches.
    /// A prefix matches whole path components only.
    fn path(&self, path: &Path) -> Option<PathBuf> {
        self.rules.iter().find_map(|rule| {
            let rest = strip_prefix(path, &rule.from)?;
            Some(if rest.as_os_str().is_empty() { rule.to.clone() } else { rule.to.join(rest) })
        })
    }

    pub(crate) fn apply(&self, mut entry: Entry) -> Entry {
        if self.rules.is_empty() {
            return entry;
        }
        let moves: Vec<(String, String)> = std::iter::once(&entry.file)
            .chain(entry.output.as_ref())
            .filter_map(|old| Some((text(old)?, text(&self.path(old)?)?)))
            .collect();

        if !moves.is_empty() {
            if !entry.arguments.is_empty() {
                entry.arguments = entry.arguments.iter().map(|token| moved(token, &moves)).collect();
            } else if let Ok(tokens) = command_line::split(&entry.command) {
                let tokens: Vec<String> = tokens.iter().map(|token| moved(token, &moves)).collect();
                entry.command = command_line::join(&tokens);
            }
        }
        for path in
            [Some(&mut entry.directory), Some(&mut entry.file), entry.output.as_mut()].into_iter().flatten()
        {
            if let Some(moved) = self.path(path) {
                *path = moved;
            }
        }
        entry
    }
}

fn text(path: &Path) -> Option<String> {
    path.to_str().map(String::from)
}

/// The rest of `path` below `prefix`, matching whole components. Paths are
/// case-insensitive on Windows.
fn strip_prefix(path: &Path, prefix: &Path) -> Option<PathBuf> {
    if !cfg!(windows) {
        return path.strip_prefix(prefix).ok().map(Path::to_path_buf);
    }
    let same = |a: &std::ffi::OsStr, b: &std::ffi::OsStr| {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    };
    let mut rest = path.components();
    for want in prefix.components() {
        if !same(rest.next()?.as_os_str(), want.as_os_str()) {
            return None;
        }
    }
    Some(rest.as_path().to_path_buf())
}

/// `\` and `/` are the same separator on Windows.
fn unified(text: &str) -> String {
    if cfg!(windows) { text.replace('\\', "/") } else { text.to_string() }
}

/// The token with the first old path it names replaced by the new one. A
/// token is the path, or a flag with the path glued to its end (`-o/a/b.o`,
/// `-MF/a/b.d`, and `/Fo` on Windows, where `/` starts a flag). The glued
/// flag holds no separator and no `=`, so `-I/other/src/a.c` and
/// `-Wl,-Map=/src/a.map` stay as they are.
fn moved(token: &str, moves: &[(String, String)]) -> String {
    let unified_token = unified(token);
    for (old, new) in moves {
        let old = unified(old);
        if unified_token == old {
            return new.clone();
        }
        let Some(flag) = unified_token.strip_suffix(old.as_str()) else {
            continue;
        };
        let starts = flag.starts_with('-') || (cfg!(windows) && flag.starts_with('/'));
        if starts && !flag[1..].contains(['/', '=']) {
            // The unification keeps the byte length, so the flag is the same in the token.
            return format!("{}{new}", &token[..flag.len()]);
        }
    }
    token.to_string()
}

/// Applies the remap rules to every entry that passes through.
pub(crate) struct RemapOutputWriter<T: IteratorWriter<Entry>> {
    writer: T,
    remapper: PathRemapper,
}

impl<T: IteratorWriter<Entry>> RemapOutputWriter<T> {
    pub(crate) fn new(writer: T, rules: &[Remap]) -> Self {
        Self { writer, remapper: PathRemapper::new(rules) }
    }
}

impl<T: IteratorWriter<Entry>> IteratorWriter<Entry> for RemapOutputWriter<T> {
    fn write(self, entries: impl Iterator<Item = Entry>) -> Result<(), SerializationError> {
        let remapper = self.remapper;
        self.writer.write(entries.map(move |entry| remapper.apply(entry)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::writers::fixtures::CollectingWriter;
    use std::path::{Path, PathBuf};

    /// An absolute path made of `parts`, with the root of the platform.
    fn at(parts: &[&str]) -> PathBuf {
        let root = if cfg!(windows) { PathBuf::from(r"C:\") } else { PathBuf::from("/") };
        parts.iter().fold(root, |path, part| path.join(part))
    }

    fn text(path: &Path) -> String {
        path.to_str().unwrap().to_string()
    }

    fn rule(from: &[&str], to: &[&str]) -> Remap {
        Remap { from: at(from), to: at(to) }
    }

    fn compile(directory: &[&str], file: &[&str], output: &[&str]) -> Entry {
        let (file, output) = (text(&at(file)), text(&at(output)));
        Entry::from_arguments_str(
            &file,
            vec!["gcc", "-I/src/include", "-c", &file, "-o", &output],
            &text(&at(directory)),
            Some(&output),
        )
    }

    fn remapped(rules: &[Remap], entry: Entry) -> Entry {
        let (writer, collected) = CollectingWriter::new();
        RemapOutputWriter::new(writer, rules).write(std::iter::once(entry)).unwrap();
        let mut result = collected.lock().unwrap();
        result.pop().expect("one entry")
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_moves_directory_file_and_output() {
        let rules = [rule(&["src"], &["home", "me", "p"])];
        let entry = compile(&["src", "build"], &["src", "a.c"], &["src", "build", "a.o"]);

        let result = remapped(&rules, entry);

        assert_eq!(result.directory, at(&["home", "me", "p", "build"]));
        assert_eq!(result.file, at(&["home", "me", "p", "a.c"]));
        assert_eq!(result.output, Some(at(&["home", "me", "p", "build", "a.o"])));
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_moves_the_source_and_output_inside_the_arguments_only() {
        let rules = [rule(&["src"], &["home", "me", "p"])];
        let entry = compile(&["src", "build"], &["src", "a.c"], &["src", "build", "a.o"]);

        let result = remapped(&rules, entry);

        let expected = vec![
            "gcc".to_string(),
            "-I/src/include".to_string(),
            "-c".to_string(),
            text(&at(&["home", "me", "p", "a.c"])),
            "-o".to_string(),
            text(&at(&["home", "me", "p", "build", "a.o"])),
        ];
        assert_eq!(result.arguments, expected);
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_moves_the_paths_inside_a_command() {
        let rules = [rule(&["src"], &["home", "me", "p"])];
        let file = text(&at(&["src", "a.c"]));
        let entry = Entry::from_command_str(&file, &format!("gcc -c {file}"), &text(&at(&["src"])), None);

        let result = remapped(&rules, entry);

        assert_eq!(result.command, format!("gcc -c {}", text(&at(&["home", "me", "p", "a.c"]))));
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_leaves_other_paths_alone() {
        let rules = [rule(&["src"], &["home", "me", "p"])];
        let entry = compile(&["opt", "other"], &["opt", "other", "a.c"], &["opt", "other", "a.o"]);

        let result =
            remapped(&rules, compile(&["opt", "other"], &["opt", "other", "a.c"], &["opt", "other", "a.o"]));

        assert_eq!(result, entry);
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_matches_whole_path_components() {
        let rules = [rule(&["src"], &["home", "me", "p"])];
        let cases = [
            (at(&["srcx", "a.c"]), at(&["srcx", "a.c"])),
            (at(&["srcfoo", "a.c"]), at(&["srcfoo", "a.c"])),
            (at(&["src"]), at(&["home", "me", "p"])),
            (at(&["src", "a.c"]), at(&["home", "me", "p", "a.c"])),
        ];

        for (file, expected) in cases {
            let entry = Entry::from_arguments_str(&text(&file), vec!["gcc"], &text(&at(&["x"])), None);

            let result = remapped(&rules, entry);

            assert_eq!(result.file, expected, "case: {}", file.display());
        }
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_longest_prefix_wins_whatever_the_order() {
        let short = rule(&["src"], &["a"]);
        let long = rule(&["src", "gen"], &["b"]);
        let orders = [vec![short.clone(), long.clone()], vec![long, short]];

        for rules in orders {
            let entry = compile(&["src"], &["src", "gen", "x.c"], &["src", "gen", "x.o"]);

            let result = remapped(&rules, entry);

            assert_eq!(result.file, at(&["b", "x.c"]));
            assert_eq!(result.directory, at(&["a"]));
        }
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_leaves_relative_paths_alone() {
        let rules = [rule(&["src"], &["home", "me", "p"])];
        let entry =
            Entry::from_arguments_str("src/a.c", vec!["gcc", "-c", "src/a.c"], &text(&at(&["src"])), None);

        let result = remapped(&rules, entry);

        assert_eq!(result.file, PathBuf::from("src/a.c"));
        assert_eq!(result.directory, at(&["home", "me", "p"]));
        assert_eq!(result.arguments, vec!["gcc", "-c", "src/a.c"]);
    }

    // Requirements: output-path-format
    #[test]
    fn test_remap_moves_a_glued_output_but_not_other_flags() {
        let rules = [rule(&["src"], &["home", "me", "p"])];
        let file = text(&at(&["src", "a.c"]));
        let other = text(&at(&["other", "src", "a.c"]));
        let map = format!("-Wl,-Map={file}");
        let glued = format!("-MF{file}");
        let entry = Entry::from_arguments_str(
            &file,
            vec!["gcc", &format!("-I{other}"), &map, &glued, "-c", &file],
            &text(&at(&["src"])),
            None,
        );

        let result = remapped(&rules, entry);

        let moved = text(&at(&["home", "me", "p", "a.c"]));
        let expected = vec![
            "gcc".to_string(),
            format!("-I{other}"),
            map,
            format!("-MF{moved}"),
            "-c".to_string(),
            moved,
        ];
        assert_eq!(result.arguments, expected);
    }

    #[cfg(windows)]
    // Requirements: output-path-format
    #[test]
    fn test_remap_on_windows_ignores_case_and_separator_kind() {
        let rules = [Remap { from: PathBuf::from(r"C:\Src"), to: PathBuf::from(r"D:\p") }];
        let entry =
            Entry::from_arguments_str(r"c:\src\a.c", vec!["cl", "/c", "c:/src/a.c"], r"C:\SRC\build", None);

        let result = remapped(&rules, entry);

        assert_eq!(result.file, PathBuf::from(r"D:\p\a.c"));
        assert_eq!(result.directory, PathBuf::from(r"D:\p\build"));
        assert_eq!(result.arguments[2], r"D:\p\a.c");
    }

    // Requirements: output-path-format
    #[test]
    fn test_no_rules_change_nothing() {
        let entry = compile(&["src"], &["src", "a.c"], &["src", "a.o"]);

        let result = remapped(&[], compile(&["src"], &["src", "a.c"], &["src", "a.o"]));

        assert_eq!(result, entry);
    }
}
