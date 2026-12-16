// SPDX-License-Identifier: GPL-3.0-or-later

//! JSON compilation database serialization format.
//!
//! The format is a JSON array format, which is a sequence of JSON objects
//! enclosed in square brackets. Each object represents a compilation command.
//!
//! The format itself is defined in the LLVM project documentation.
//! <https://clang.llvm.org/docs/JSONCompilationDatabase.html>

use super::json;
use super::{Entry, EntryError};
use crate::output::statistics::OutputStatistics;
use crate::output::{SerializationError, SerializationFormat};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The type represents a JSON compilation database format.
pub struct JsonCompilationDatabase;

impl SerializationFormat<Entry> for JsonCompilationDatabase {
    /// Serialize entries as a JSON compilation database.
    ///
    /// Entries are expected to already be validated (see
    /// `ValidatingOutputWriter` in the output pipeline). This function
    /// performs no further semantic validation; it reports only I/O and
    /// JSON-encoding errors.
    fn write(
        mut writer: impl std::io::Write,
        entries: impl Iterator<Item = Entry>,
    ) -> Result<(), SerializationError> {
        json::serialize_seq(&mut writer, entries).map_err(SerializationError::Syntax)?;
        // Without this, a buffering writer (stdout, BufWriter) flushes on
        // drop and discards the error: a tail write failure (EPIPE,
        // disk-full) would exit zero with a truncated database.
        writer.flush().map_err(SerializationError::Io)?;
        Ok(())
    }

    /// A broken JSON stream is a `Syntax` error and ends the sequence. A
    /// complete JSON value that is not a valid entry is a `Semantic` error,
    /// and reading goes on with the next value.
    fn read(reader: impl std::io::Read) -> impl Iterator<Item = Result<Entry, SerializationError>> {
        json::deserialize_seq(reader).map(|res: Result<serde_json::Value, _>| {
            let value = res.map_err(SerializationError::Syntax)?;
            let entry: Entry = serde_json::from_value(value)
                .map_err(|err| SerializationError::Semantic(EntryError::Malformed(err.to_string())))?;
            entry.validate().map_err(SerializationError::Semantic)?;
            Ok(entry)
        })
    }
}

/// The valid entries of a database, with the policy for the rest: an invalid
/// entry is skipped, logged at the info level and counted, and a break in
/// the JSON is logged as a warning and ends the stream. This is the one
/// reader of every database Bear reads, an input and the existing output
/// when appending.
///
/// The counts are available once the entries are drawn.
pub(crate) struct EntryReader<I> {
    entries: I,
    label: PathBuf,
    what: &'static str,
    stats: Arc<OutputStatistics>,
    read: usize,
    invalid: usize,
    broke_before_first: bool,
    rejected: Vec<(usize, String)>,
}

/// Reads the entries of the database in `reader`. `label` names it in the
/// logs, and `what` names its entries in the warning for a break.
///
/// Valid entries count in `entries_read_from_existing` and invalid ones in
/// `entries_dropped_invalid_existing`, which the end-of-run warning reports.
pub(crate) fn read_entries(
    label: PathBuf,
    what: &'static str,
    reader: impl std::io::Read,
    stats: Arc<OutputStatistics>,
) -> EntryReader<impl Iterator<Item = Result<Entry, SerializationError>>> {
    EntryReader {
        entries: JsonCompilationDatabase::read(reader),
        label,
        what,
        stats,
        read: 0,
        invalid: 0,
        broke_before_first: false,
        rejected: Vec::new(),
    }
}

impl<I> EntryReader<I> {
    /// The number of invalid entries skipped.
    pub(crate) fn invalid(&self) -> usize {
        self.invalid
    }

    /// The position, counting from 1, of the entry read last.
    pub(crate) fn position(&self) -> usize {
        self.read + self.invalid
    }

    /// The invalid entries skipped since the last call: their position in the
    /// input, counting from 1, and why each is invalid.
    pub(crate) fn take_rejected(&mut self) -> Vec<(usize, String)> {
        std::mem::take(&mut self.rejected)
    }

    /// Whether the JSON broke before any entry, valid or not, was seen.
    pub(crate) fn broke_before_first(&self) -> bool {
        self.broke_before_first
    }
}

impl<I: Iterator<Item = Result<Entry, SerializationError>>> Iterator for EntryReader<I> {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        loop {
            match self.entries.next()? {
                Ok(entry) => {
                    self.read += 1;
                    self.stats.entries_read_from_existing.fetch_add(1, Ordering::Relaxed);
                    return Some(entry);
                }
                Err(SerializationError::Semantic(error)) => {
                    self.invalid += 1;
                    self.stats.entries_dropped_invalid_existing.fetch_add(1, Ordering::Relaxed);
                    self.rejected.push((self.read + self.invalid, error.to_string()));
                    log::info!("Dropping invalid entry from {}: {error}", self.label.display());
                }
                Err(error) => {
                    self.broke_before_first |= self.read + self.invalid == 0;
                    log::warn!("cannot read {} from {}: {error}", self.what, self.label.display());
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::JsonCompilationDatabase as Sut;
    use super::{Arc, Ordering, OutputStatistics, read_entries};
    use super::{Entry, SerializationError, SerializationFormat};
    use serde_json::error::Category;
    use serde_json::json;
    use std::io::{Cursor, Seek, SeekFrom};
    use std::path::PathBuf;

    macro_rules! assert_json_error {
        ($x:expr) => {
            match $x {
                Some(Err(SerializationError::Syntax(error))) => {
                    assert_eq!(error.classify(), Category::Data)
                }
                _ => assert!(false, "shout be JSON error"),
            }
        };
    }

    macro_rules! assert_format_error {
        ($x:expr) => {
            assert!(matches!($x, Some(Err(SerializationError::Semantic(_)))), "should be format error");
        };
    }

    #[test]
    fn load_non_json_content() {
        let content = r#"this is not json"#;
        let mut result = Sut::read(content.as_bytes());

        assert_json_error!(result.next());
        assert!(result.next().is_none());
    }

    #[test]
    fn load_not_expected_json_content() {
        let content = json!({ "file": "string" }).to_string();
        let mut result = Sut::read(content.as_bytes());

        assert_json_error!(result.next());
        assert!(result.next().is_none());
    }

    // Windows command-line rules split any string, so there is no bad value there.
    #[cfg(not(windows))]
    #[test]
    fn load_on_bad_value() {
        let content = json!([
            {
                "directory": " ",
                "file": "./file_a.c",
                "command": "cc -Dvalue=\"this"
            }
        ])
        .to_string();
        let mut result = Sut::read(content.as_bytes());

        assert_format_error!(result.next());
        assert!(result.next().is_none());
    }

    #[test]
    fn load_on_multiple_commands() {
        let content = json!([
            {
                "directory": " ",
                "file": "./file_a.c",
                "command": "cc source.c",
                "arguments": ["cc", "source.c"],
            }
        ])
        .to_string();
        let mut result = Sut::read(content.as_bytes());

        assert_format_error!(result.next());
        assert!(result.next().is_none());
    }

    #[test]
    fn load_goes_on_after_a_malformed_entry() {
        let content = json!([
            { "file": "./file_a.c" },
            { "directory": "/home/user", "file": 42, "command": "cc -c b.c" },
            { "directory": "/home/user", "file": "./file_c.c", "command": "cc -c file_c.c" }
        ])
        .to_string();

        let mut result = Sut::read(content.as_bytes());

        assert_format_error!(result.next());
        assert_format_error!(result.next());
        assert!(matches!(result.next(), Some(Ok(entry)) if entry.file == std::path::Path::new("./file_c.c")));
        assert!(result.next().is_none());
    }

    #[test]
    fn load_empty_array() {
        let content = json!([]).to_string();

        let mut result = Sut::read(content.as_bytes());

        assert!(result.next().is_none());
    }

    // Serializer trusts its input; the upstream `ValidatingOutputWriter`
    // filters invalid entries before they reach `write`. See
    // `bear/src/output/writers/validating.rs` for the validation tests.

    fn expected_values_with_arguments() -> Vec<Entry> {
        vec![
            Entry::from_arguments_str(
                "./file_a.c",
                vec!["cc", "-c", "./file_a.c", "-o", "./file_a.o"],
                "/home/user",
                None,
            ),
            Entry::from_arguments_str(
                "./file_b.c",
                vec!["cc", "-c", "./file_b.c", "-o", "./file_b.o"],
                "/home/user",
                Some("./file_b.o"),
            ),
        ]
    }

    fn expected_values_with_command() -> Vec<Entry> {
        vec![
            Entry::from_command_str("./file_a.c", "cc -c ./file_a.c -o ./file_a.o", "/home/user", None),
            Entry::from_command_str(
                "./file_b.c",
                "cc -c ./file_b.c -o ./file_b.o",
                "/home/user",
                Some("./file_b.o"),
            ),
        ]
    }

    fn expected_with_array_syntax() -> serde_json::Value {
        json!([
            {
                "directory": "/home/user",
                "file": "./file_a.c",
                "arguments": ["cc", "-c", "./file_a.c", "-o", "./file_a.o"]
            },
            {
                "directory": "/home/user",
                "file": "./file_b.c",
                "output": "./file_b.o",
                "arguments": ["cc", "-c", "./file_b.c", "-o", "./file_b.o"]
            }
        ])
    }

    fn expected_with_string_syntax() -> serde_json::Value {
        json!([
            {
                "directory": "/home/user",
                "file": "./file_a.c",
                "command": "cc -c ./file_a.c -o ./file_a.o"
            },
            {
                "directory": "/home/user",
                "file": "./file_b.c",
                "output": "./file_b.o",
                "command": "cc -c ./file_b.c -o ./file_b.o"
            }
        ])
    }

    #[test]
    fn load_content_with_string_command_syntax() {
        let content = expected_with_string_syntax().to_string();

        let result = Sut::read(content.as_bytes());
        let entries: Vec<Entry> = result.map(|e| e.unwrap()).collect();

        assert_eq!(expected_values_with_command(), entries);
    }

    #[test]
    fn load_content_with_array_command_syntax() {
        let content = expected_with_array_syntax().to_string();

        let result = Sut::read(content.as_bytes());
        let entries: Vec<Entry> = result.map(|e| e.unwrap()).collect();

        assert_eq!(expected_values_with_arguments(), entries);
    }

    #[test]
    fn save_with_array_command_syntax() -> Result<(), SerializationError> {
        let input = expected_values_with_arguments();

        // Create fake "file"
        let mut buffer = Cursor::new(Vec::new());
        let result = Sut::write(&mut buffer, input.into_iter());
        assert!(result.is_ok());

        // Use the fake "file" as input
        buffer.seek(SeekFrom::Start(0))?;
        let content: serde_json::Value = serde_json::from_reader(&mut buffer)?;

        assert_eq!(expected_with_array_syntax(), content);

        Ok(())
    }

    /// A writer that accepts every write but fails the final flush, the
    /// shape of a pipe closed after the last write or a disk that fills
    /// at flush time.
    struct FlushFails;

    impl std::io::Write for FlushFails {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("flush failed"))
        }
    }

    #[test]
    fn write_surfaces_a_tail_flush_error() {
        let input = expected_values_with_arguments();

        let result = Sut::write(FlushFails, input.into_iter());

        assert!(matches!(result, Err(SerializationError::Io(_))), "flush errors must not be swallowed");
    }

    fn expected_quoted_values_with_argument() -> Vec<Entry> {
        vec![
            Entry::from_arguments_str(
                "./file_a.c",
                vec!["cc", "-c", "-D", r#"name=\"me\""#, "./file_a.c", "-o", "./file_a.o"],
                "/home/user",
                None,
            ),
            Entry::from_arguments_str(
                "./file_b.c",
                vec!["cc", "-c", "-D", r#"name="me""#, "./file_b.c", "-o", "./file_b.o"],
                "/home/user",
                None,
            ),
        ]
    }

    fn expected_quoted_values_with_command() -> Vec<Entry> {
        vec![
            Entry::from_command_str(
                "./file_a.c",
                r#"cc -c -D 'name=\"me\"' ./file_a.c -o ./file_a.o"#,
                "/home/user",
                None,
            ),
            Entry::from_command_str(
                "./file_b.c",
                r#"cc -c -D 'name="me"' ./file_b.c -o ./file_b.o"#,
                "/home/user",
                None,
            ),
        ]
    }

    fn expected_quoted_with_array_syntax() -> serde_json::Value {
        json!([
            {
                "directory": "/home/user",
                "file": "./file_a.c",
                "arguments": ["cc", "-c", "-D", r#"name=\"me\""#, "./file_a.c", "-o", "./file_a.o"]
            },
            {
                "directory": "/home/user",
                "file": "./file_b.c",
                "arguments": ["cc", "-c", "-D", r#"name="me""#, "./file_b.c", "-o", "./file_b.o"]
            }
        ])
    }

    fn expected_quoted_with_string_syntax() -> serde_json::Value {
        json!([
            {
                "directory": "/home/user",
                "file": "./file_a.c",
                "command": r#"cc -c -D 'name=\"me\"' ./file_a.c -o ./file_a.o"#
            },
            {
                "directory": "/home/user",
                "file": "./file_b.c",
                "command": r#"cc -c -D 'name="me"' ./file_b.c -o ./file_b.o"#
            }
        ])
    }

    #[test]
    fn load_quoted_content_with_array_command_syntax() {
        let content = expected_quoted_with_array_syntax().to_string();

        let result = Sut::read(content.as_bytes());
        let entries: Vec<Entry> = result.map(|e| e.unwrap()).collect();

        assert_eq!(expected_quoted_values_with_argument(), entries);
    }

    #[test]
    fn load_quoted_content_with_string_command_syntax() {
        let content = expected_quoted_with_string_syntax().to_string();

        let result = Sut::read(content.as_bytes());
        let entries: Vec<Entry> = result.map(|e| e.unwrap()).collect();

        assert_eq!(expected_quoted_values_with_command(), entries);
    }

    #[test]
    fn save_quoted_with_array_command_syntax() -> Result<(), SerializationError> {
        let input = expected_quoted_values_with_argument();

        // Create fake "file"
        let mut buffer = Cursor::new(Vec::new());
        let result = Sut::write(&mut buffer, input.into_iter());
        assert!(result.is_ok());

        // Use the fake "file" as input
        buffer.seek(SeekFrom::Start(0))?;
        let content: serde_json::Value = serde_json::from_reader(&mut buffer)?;

        assert_eq!(expected_quoted_with_array_syntax(), content);

        Ok(())
    }

    fn database_text(parts: &[&str]) -> String {
        format!("[{}", parts.join(","))
    }

    const VALID: &str = r#"{"directory": "/p", "file": "a.c", "arguments": ["gcc", "-c", "a.c"]}"#;
    const INVALID: &str = r#"{"file": "b.c", "arguments": ["gcc", "-c", "b.c"]}"#;

    // Requirements: input-compilation-database
    #[test]
    fn reader_counts_valid_and_invalid_entries() {
        // (case, text, read, invalid, broke before first)
        let cases = [
            ("mixed", database_text(&[VALID, INVALID, VALID]) + "]", 2, 1, false),
            ("empty array", "[]".to_string(), 0, 0, false),
            ("not json", "this is not json".to_string(), 0, 0, true),
            ("break inside the first entry", database_text(&[r#"{"directory": "/p", "fi"#]), 0, 0, true),
            ("break after a valid entry", database_text(&[VALID, r#"{"directory": "/p", "fi"#]), 1, 0, false),
            (
                "break after an invalid entry",
                database_text(&[INVALID, r#"{"directory": "/p", "fi"#]),
                0,
                1,
                false,
            ),
        ];

        for (case, text, read, invalid, broke) in cases {
            let stats = OutputStatistics::new();
            let mut sut =
                read_entries(PathBuf::from("db.json"), "entries", text.as_bytes(), Arc::clone(&stats));

            let result: Vec<Entry> = sut.by_ref().collect();

            assert_eq!(result.len(), read, "case: {case}");
            assert_eq!(sut.invalid(), invalid, "case: {case}");
            assert_eq!(sut.broke_before_first(), broke, "case: {case}");
            assert_eq!(stats.entries_read_from_existing.load(Ordering::Relaxed), read, "case: {case}");
            assert_eq!(
                stats.entries_dropped_invalid_existing.load(Ordering::Relaxed),
                invalid,
                "case: {case}"
            );
        }
    }
}
