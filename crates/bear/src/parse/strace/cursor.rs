// SPDX-License-Identifier: GPL-3.0-or-later

//! A cursor over the argument text of an `strace` call: quoted strings
//! (with the escapes strace prints) and arrays of them.

pub(super) struct Cursor<'a> {
    text: &'a str,
    at: usize,
}

/// How an array ended.
pub(super) struct ListEnd {
    pub cut: bool,
}

/// A string and whether strace cut it short.
type Quote = (String, bool);

pub(super) type Quoted = Option<Result<(String, bool), String>>;

impl<'a> Cursor<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn blanks(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }

    pub(super) fn comma(&mut self) -> bool {
        self.blanks();
        if self.rest().starts_with(',') {
            self.at += 1;
            self.blanks();
            true
        } else {
            false
        }
    }

    pub(super) fn until_comma(&mut self) -> &'a str {
        self.blanks();
        let end = self.rest().find(',').unwrap_or(self.rest().len());
        let word = &self.rest()[..end];
        self.at += end;
        self.comma();
        word.trim()
    }

    /// A quoted string. `None` when the cursor is not at one. The flag is
    /// true when strace cut the string short (`"..."...`).
    pub(super) fn string(&mut self) -> Quoted {
        self.blanks();
        if !self.rest().starts_with('"') {
            return None;
        }
        let bytes = self.rest().as_bytes();
        let mut decoded = Vec::new();
        let mut index = 1;
        loop {
            let Some(&byte) = bytes.get(index) else {
                return Some(Err("a string is not closed".to_string()));
            };
            match byte {
                b'"' => {
                    index += 1;
                    break;
                }
                b'\\' => {
                    index += 1;
                    let Some(&escape) = bytes.get(index) else {
                        return Some(Err("a string is not closed".to_string()));
                    };
                    index += 1;
                    match escape {
                        b'n' => decoded.push(b'\n'),
                        b't' => decoded.push(b'\t'),
                        b'r' => decoded.push(b'\r'),
                        b'a' => decoded.push(7),
                        b'b' => decoded.push(8),
                        b'f' => decoded.push(12),
                        b'v' => decoded.push(11),
                        b'0'..=b'7' => {
                            let mut value = u32::from(escape - b'0');
                            for _ in 0..2 {
                                match bytes.get(index) {
                                    Some(digit @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(digit - b'0');
                                        index += 1;
                                    }
                                    _ => break,
                                }
                            }
                            decoded.push(value as u8);
                        }
                        b'x' => {
                            let mut value = 0u32;
                            let mut count = 0;
                            while count < 2
                                && let Some(digit) =
                                    bytes.get(index).and_then(|byte| (*byte as char).to_digit(16))
                            {
                                value = value * 16 + digit;
                                index += 1;
                                count += 1;
                            }
                            decoded.push(value as u8);
                        }
                        other => decoded.push(other),
                    }
                }
                other => {
                    decoded.push(other);
                    index += 1;
                }
            }
        }
        self.at += index;
        let cut = self.rest().starts_with("...");
        if cut {
            self.at += 3;
        }
        Some(Ok((String::from_utf8_lossy(&decoded).into_owned(), cut)))
    }

    /// An array of strings, each with its cut flag. `None` when the cursor is
    /// not at `[`. The second part tells that the list itself is cut short.
    pub(super) fn array(&mut self) -> Option<Result<(Vec<Quote>, ListEnd), String>> {
        self.blanks();
        if !self.rest().starts_with('[') {
            return None;
        }
        self.at += 1;
        let mut words = Vec::new();
        let mut cut = false;
        loop {
            self.blanks();
            if self.rest().starts_with(']') {
                self.at += 1;
                return Some(Ok((words, ListEnd { cut })));
            }
            if self.rest().starts_with("...") {
                self.at += 3;
                cut = true;
            } else {
                match self.string() {
                    Some(Ok(word)) => words.push(word),
                    Some(Err(why)) => return Some(Err(why)),
                    None => return Some(Err("a list holds something that is not a string".to_string())),
                }
            }
            self.blanks();
            if self.rest().starts_with(',') {
                self.at += 1;
            } else if !self.rest().starts_with(']') {
                return Some(Err("a list is not closed".to_string()));
            }
        }
    }
}
