// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared parts of the log parsers.

use std::io;

pub mod sh;
pub mod strace;

/// A reader that turns a log into clean UTF-8.
///
/// Bytes that are not valid UTF-8 become U+FFFD. CRs right before an LF
/// and CRs at the end of the input are dropped; a CR anywhere else stays.
pub(crate) struct LossyRead<R> {
    input: R,
    /// The start of a UTF-8 sequence cut by the end of a read (up to 3 bytes).
    cut: Vec<u8>,
    /// CRs seen since the last other byte; kept until we know what follows.
    carriage_returns: usize,
    /// Output that did not fit the caller's buffer yet.
    carry: Vec<u8>,
    carry_start: usize,
    finished: bool,
}

impl<R: io::Read> LossyRead<R> {
    pub(crate) fn new(input: R) -> Self {
        Self {
            input,
            cut: Vec::new(),
            carriage_returns: 0,
            carry: Vec::new(),
            carry_start: 0,
            finished: false,
        }
    }

    fn push_text(&mut self, text: &str) {
        for &byte in text.as_bytes() {
            match byte {
                b'\r' => self.carriage_returns += 1,
                b'\n' => {
                    self.carriage_returns = 0;
                    self.carry.push(byte);
                }
                _ => self.push_other(byte),
            }
        }
    }

    fn push_other(&mut self, byte: u8) {
        let held = std::mem::take(&mut self.carriage_returns);
        self.carry.resize(self.carry.len() + held, b'\r');
        self.carry.push(byte);
    }

    fn push_replacement(&mut self) {
        for byte in "\u{fffd}".bytes() {
            self.push_other(byte);
        }
    }

    fn convert(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            match std::str::from_utf8(bytes) {
                Ok(text) => {
                    self.push_text(text);
                    return;
                }
                Err(error) => {
                    let (valid, rest) = bytes.split_at(error.valid_up_to());
                    self.push_text(std::str::from_utf8(valid).expect("validated by the error"));
                    match error.error_len() {
                        Some(length) => {
                            self.push_replacement();
                            bytes = &rest[length..];
                        }
                        None => {
                            self.cut = rest.to_vec();
                            return;
                        }
                    }
                }
            }
        }
    }
}

impl<R: io::Read> io::Read for LossyRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let available = &self.carry[self.carry_start..];
            if !available.is_empty() {
                let count = available.len().min(buf.len());
                buf[..count].copy_from_slice(&available[..count]);
                self.carry_start += count;
                if self.carry_start == self.carry.len() {
                    self.carry.clear();
                    self.carry_start = 0;
                }
                return Ok(count);
            }
            if self.finished {
                return Ok(0);
            }
            let mut chunk = [0u8; 4096];
            match self.input.read(&mut chunk) {
                Ok(0) => {
                    self.finished = true;
                    if !self.cut.is_empty() {
                        self.cut.clear();
                        self.push_replacement();
                    }
                    self.carriage_returns = 0;
                }
                Ok(count) => {
                    let mut bytes = std::mem::take(&mut self.cut);
                    bytes.extend_from_slice(&chunk[..count]);
                    self.convert(&bytes);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

/// The physical lines of a log, as `(1-based line number, text)`.
///
/// The text is read through [`LossyRead`] and the LF is dropped. A read
/// error is the last item.
pub(crate) struct NumberedLines<R: io::Read> {
    input: io::BufReader<LossyRead<R>>,
    line: usize,
    finished: bool,
}

impl<R: io::Read> NumberedLines<R> {
    pub(crate) fn new(input: R) -> Self {
        Self { input: io::BufReader::new(LossyRead::new(input)), line: 0, finished: false }
    }
}

impl<R: io::Read> Iterator for NumberedLines<R> {
    type Item = io::Result<(usize, String)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let mut text = String::new();
        match io::BufRead::read_line(&mut self.input, &mut text) {
            Ok(0) => {
                self.finished = true;
                None
            }
            Ok(_) => {
                self.line += 1;
                text.truncate(text.trim_end_matches('\n').len());
                Some(Ok((self.line, text)))
            }
            Err(error) => {
                self.finished = true;
                Some(Err(error))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct OneByte<'a>(&'a [u8]);

    impl io::Read for OneByte<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.split_first() {
                Some((first, rest)) if !buf.is_empty() => {
                    buf[0] = *first;
                    self.0 = rest;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }

    fn lossy(input: &[u8]) -> Vec<u8> {
        let mut result = Vec::new();
        io::Read::read_to_end(&mut LossyRead::new(input), &mut result).unwrap();
        result
    }

    fn lossy_one_byte(input: &[u8]) -> Vec<u8> {
        let mut result = Vec::new();
        io::Read::read_to_end(&mut LossyRead::new(OneByte(input)), &mut result).unwrap();
        result
    }

    // Requirements: input-log-parsing
    #[test]
    fn lossy_read_cleans_the_input_however_it_is_cut() {
        let cases: Vec<(&[u8], &[u8])> = vec![
            (b"", b""),
            (b"abc\n", b"abc\n"),
            (b"a\xffb", "a\u{fffd}b".as_bytes()),
            ("na\u{ef}ve \u{1f600}\n".as_bytes(), "na\u{ef}ve \u{1f600}\n".as_bytes()),
            (b"a\xe2\x82", "a\u{fffd}".as_bytes()),
            (b"a\xe2\x82b", "a\u{fffd}b".as_bytes()),
            (b"a\r\nb\r\n", b"a\nb\n"),
            (b"a\r\r\r\nb", b"a\nb"),
            (b"a\r", b"a"),
            (b"a\r\r", b"a"),
            (b"a\rb\n", b"a\rb\n"),
            (b"a\r\rb", b"a\r\rb"),
            (b"a\r\xffb", "a\r\u{fffd}b".as_bytes()),
        ];

        for (input, expected) in cases {
            assert_eq!(lossy(input), expected, "case: {input:?}");
            assert_eq!(lossy_one_byte(input), expected, "one byte at a time, case: {input:?}");
        }
    }

    // Requirements: input-log-parsing
    #[test]
    fn lossy_read_fits_a_caller_buffer_smaller_than_one_replacement() {
        let mut sut = LossyRead::new(&b"\xff\xffz"[..]);
        let mut result = Vec::new();

        loop {
            let mut buf = [0u8; 1];
            match io::Read::read(&mut sut, &mut buf).unwrap() {
                0 => break,
                _ => result.push(buf[0]),
            }
        }

        assert_eq!(result, "\u{fffd}\u{fffd}z".as_bytes());
    }

    // Requirements: input-log-parsing
    #[test]
    fn lossy_read_returns_zero_only_at_the_end() {
        let mut sut = LossyRead::new(OneByte(b"\r\r"));
        let mut buf = [0u8; 8];

        let result = io::Read::read(&mut sut, &mut buf).unwrap();

        assert_eq!(result, 0, "pending CRs make no output, and the end is reported");
    }

    // Requirements: input-log-parsing
    #[test]
    fn lossy_read_passes_a_read_error_up() {
        struct Failing;

        impl io::Read for Failing {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("read failure"))
            }
        }
        let mut sut = LossyRead::new(Failing);

        let result = io::Read::read(&mut sut, &mut [0u8; 4]);

        assert!(result.is_err());
    }

    type Numbered = (usize, String);

    fn lines(input: &[u8]) -> Vec<Numbered> {
        NumberedLines::new(input).map(|item| item.expect("an in-memory reader cannot fail")).collect()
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

        let mut sut = NumberedLines::new(Failing(b"a\n"));

        assert_eq!(sut.next().unwrap().unwrap(), line(1, "a"));
        assert!(sut.next().unwrap().is_err());
        assert!(sut.next().is_none(), "nothing follows a read error");
    }
}
