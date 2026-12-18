// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared parts of the log parsers.

use std::io;

pub mod sh;
pub mod strace;

/// The physical lines of a log, as `(1-based line number, text)`.
///
/// Bytes that are not valid UTF-8 become U+FFFD, and the trailing line
/// ends (`\n`, `\r`) are dropped. A read error is the last item.
pub(crate) struct Lines<R> {
    input: R,
    line: usize,
    finished: bool,
}

impl<R: io::BufRead> Lines<R> {
    pub(crate) fn new(input: R) -> Self {
        Self { input, line: 0, finished: false }
    }
}

impl<R: io::BufRead> Iterator for Lines<R> {
    type Item = io::Result<(usize, String)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let mut buffer = Vec::new();
        match self.input.read_until(b'\n', &mut buffer) {
            Err(error) => {
                self.finished = true;
                Some(Err(error))
            }
            Ok(0) => {
                self.finished = true;
                None
            }
            Ok(_) => {
                self.line += 1;
                let mut text = String::from_utf8(buffer)
                    .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
                text.truncate(text.trim_end_matches(['\n', '\r']).len());
                Some(Ok((self.line, text)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Numbered = (usize, String);

    fn lines(input: &[u8]) -> Vec<Numbered> {
        Lines::new(input).map(|item| item.expect("an in-memory reader cannot fail")).collect()
    }

    fn line(number: usize, text: &str) -> Numbered {
        (number, text.to_string())
    }

    // Requirements: input-log-parsing
    #[test]
    fn lines_are_numbered_from_one_and_line_ends_are_dropped() {
        let cases: Vec<(&[u8], Vec<Numbered>)> = vec![
            (b"", vec![]),
            (b"a\nb\n", vec![line(1, "a"), line(2, "b")]),
            (b"a\r\nb\r\n", vec![line(1, "a"), line(2, "b")]),
            (b"a\n\nb", vec![line(1, "a"), line(2, ""), line(3, "b")]),
            (b"a\r\nb", vec![line(1, "a"), line(2, "b")]),
            (b"a\r\r\n", vec![line(1, "a")]),
            (b"a \\", vec![line(1, "a \\")]),
        ];

        for (input, expected) in cases {
            let result = lines(input);

            assert_eq!(result, expected, "case: {input:?}");
        }
    }

    // Requirements: input-log-parsing
    #[test]
    fn a_bad_byte_becomes_the_replacement_character() {
        let result = lines(b"a\xffb\nok\n");

        assert_eq!(result, vec![line(1, "a\u{fffd}b"), line(2, "ok")]);
    }

    // Requirements: input-log-parsing
    #[test]
    fn a_read_error_is_the_last_item() {
        struct Failing<'a>(&'a [u8]);

        impl io::Read for Failing<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() {
                    return Err(io::Error::other("read failure"));
                }
                let n = self.0.len().min(buf.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }

        let mut sut = Lines::new(io::BufReader::new(Failing(b"a\n")));

        assert_eq!(sut.next().unwrap().unwrap(), line(1, "a"));
        assert!(sut.next().unwrap().is_err());
        assert!(sut.next().is_none(), "nothing follows a read error");
    }
}
