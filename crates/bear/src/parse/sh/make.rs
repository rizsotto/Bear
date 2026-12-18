// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns the directory lines that `make` prints into shell commands, so the
//! layers above see one language. `Entering directory 'X'` becomes
//! `pushd 'X'` and `Leaving directory` becomes `popd`. Other lines pass
//! through unchanged. The filter works on physical lines, before the
//! tokenizer joins continuations, and keeps nothing between lines.

use std::io;

/// An iterator adapter over numbered lines (see [`crate::parse::NumberedLines`])
/// that rewrites make directory lines. Line numbers are kept and an `Err`
/// from the lines below is passed up unchanged.
pub struct MakePrintDirectoryFilter<I> {
    lines: I,
}

impl<I: Iterator<Item = io::Result<(usize, String)>>> MakePrintDirectoryFilter<I> {
    pub fn new(lines: I) -> Self {
        Self { lines }
    }
}

impl<I: Iterator<Item = io::Result<(usize, String)>>> Iterator for MakePrintDirectoryFilter<I> {
    type Item = io::Result<(usize, String)>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.lines.next()?;
        Some(item.map(|(number, line)| match parse_make_marker(&line) {
            Some(Marker::Entering(path)) => (number, format!("pushd {}", single_quote(&path))),
            Some(Marker::Leaving) => (number, "popd".to_string()),
            None => (number, line),
        }))
    }
}

enum Marker {
    Entering(String),
    /// The printed path is not carried: `popd` returns to whatever
    /// directory was in effect on entry.
    Leaving,
}

fn single_quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// Recognizes a make recursive-directory marker on a physical line.
/// Requires a `: ` immediately before `Entering directory ` /
/// `Leaving directory `, with the optional `[<n>]` job-number suffix
/// (`make[1]: ...`) allowed but not required. Real `make` prints these
/// markers on their own line and never on a command line, so dry-run input
/// is not misread; a hand-crafted line that embeds the exact
/// `<prefix>: Entering directory '<path>'` shape (e.g. an `echo` of it)
/// would be, but that is outside the supported dry-run contract.
fn parse_make_marker(line: &str) -> Option<Marker> {
    let trimmed = line.trim();

    const ENTERING: &str = ": Entering directory ";
    const LEAVING: &str = ": Leaving directory ";

    if let Some(rest) = find_after_marker(trimmed, ENTERING) {
        return extract_quoted_path(rest).map(Marker::Entering);
    }
    if let Some(rest) = find_after_marker(trimmed, LEAVING) {
        return extract_quoted_path(rest).map(|_| Marker::Leaving);
    }
    None
}

/// Returns the text after `marker` when `line` starts with a program-name
/// prefix (optionally followed by `[<n>]`) immediately followed by
/// `marker`. The prefix itself is not validated beyond "non-empty,
/// contains no ':'": `make`, `gmake`, `make[1]` all qualify.
fn find_after_marker<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let idx = line.find(marker)?;
    let prefix = &line[..idx];
    if prefix.is_empty() || prefix.contains(':') {
        return None;
    }
    Some(&line[idx + marker.len()..])
}

/// Strips one layer of quoting from the start of `rest`: `'...'`,
/// `` `...' `` (older GNU make's backtick-open/single-close form), or
/// `"..."`, and returns the inner path. Trailing text after the closing
/// quote (there should be none) is ignored.
fn extract_quoted_path(rest: &str) -> Option<String> {
    let mut chars = rest.chars();
    let open = chars.next()?;
    let close = match open {
        '\'' => '\'',
        '`' => '\'',
        '"' => '"',
        _ => return None,
    };
    let body = chars.as_str();
    let end = body.find(close)?;
    Some(body[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filtered(lines: &[&str]) -> Vec<(usize, String)> {
        let input = lines.iter().enumerate().map(|(index, line)| Ok((index + 1, line.to_string())));
        MakePrintDirectoryFilter::new(input).map(|item| item.expect("the input has no error")).collect()
    }

    // Requirements: input-shell-text
    #[test]
    fn entering_becomes_a_quoted_pushd() {
        let result = filtered(&["make[1]: Entering directory '/a b'"]);

        assert_eq!(result, vec![(1, "pushd '/a b'".to_string())]);
    }

    // Requirements: input-shell-text
    #[test]
    fn entering_without_a_job_number_and_with_old_quotes_is_recognized() {
        let result = filtered(&["make: Entering directory `/a'", "gmake[2]: Entering directory \"/b\""]);

        assert_eq!(result, vec![(1, "pushd '/a'".to_string()), (2, "pushd '/b'".to_string())]);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_single_quote_in_the_path_is_escaped() {
        let result = filtered(&["make[1]: Entering directory \"/it's\""]);

        assert_eq!(result, vec![(1, "pushd '/it'\\''s'".to_string())]);
    }

    // Requirements: input-shell-text
    #[test]
    fn leaving_becomes_popd() {
        let result = filtered(&["make[1]: Leaving directory '/a b'"]);

        assert_eq!(result, vec![(1, "popd".to_string())]);
    }

    // Requirements: input-shell-text
    #[test]
    fn other_lines_pass_unchanged_and_line_numbers_are_kept() {
        let result = filtered(&[
            "gcc -c a.c",
            "make[1]: Entering directory '/a'",
            "echo make: Entering directory",
            "  indented text ",
            "make[1]: Leaving directory '/a'",
        ]);

        assert_eq!(
            result,
            vec![
                (1, "gcc -c a.c".to_string()),
                (2, "pushd '/a'".to_string()),
                (3, "echo make: Entering directory".to_string()),
                (4, "  indented text ".to_string()),
                (5, "popd".to_string()),
            ]
        );
    }

    // Requirements: input-shell-text
    #[test]
    fn a_read_error_is_passed_up_unchanged() {
        let input = vec![Ok((1, "gcc a.c".to_string())), Err(io::Error::other("read failure"))];
        let mut sut = MakePrintDirectoryFilter::new(input.into_iter());

        assert_eq!(sut.next().unwrap().unwrap(), (1, "gcc a.c".to_string()));
        assert_eq!(sut.next().unwrap().unwrap_err().to_string(), "read failure");
        assert!(sut.next().is_none());
    }
}
