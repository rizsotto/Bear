// SPDX-License-Identifier: GPL-3.0-or-later

//! Splits and joins the `command` string of a compilation database entry.
//!
//! One quoting rule per host, as Clang's own reader uses: POSIX shell words
//! on POSIX hosts, the Windows command-line rules on Windows. Both rules are
//! compiled everywhere so that each is tested on every platform.

/// Splits a `command` into arguments with the rule of the host.
pub(crate) fn split(command: &str) -> Result<Vec<String>, shell_words::ParseError> {
    if cfg!(windows) { Ok(split_windows(command)) } else { shell_words::split(command) }
}

/// Joins arguments into a `command` with the rule of the host.
pub(crate) fn join(arguments: &[String]) -> String {
    if cfg!(windows) { join_windows(arguments) } else { shell_words::join(arguments) }
}

/// Splits a command line the way the MSVC runtime builds `argv`:
/// whitespace separates words, double quotes group, and backslashes are
/// literal unless they precede a double quote. `2n` backslashes and a
/// quote give `n` backslashes and toggle quoting; `2n+1` give `n`
/// backslashes and a literal quote. Inside quotes, `""` is a literal quote.
fn split_windows(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut backslashes = 1;
                while chars.next_if_eq(&'\\').is_some() {
                    backslashes += 1;
                }
                started = true;
                if chars.peek() == Some(&'"') {
                    word.extend(std::iter::repeat_n('\\', backslashes / 2));
                    if backslashes % 2 == 1 {
                        chars.next();
                        word.push('"');
                    }
                } else {
                    word.extend(std::iter::repeat_n('\\', backslashes));
                }
            }
            '"' => {
                started = true;
                if quoted && chars.next_if_eq(&'"').is_some() {
                    word.push('"');
                } else {
                    quoted = !quoted;
                }
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// The inverse of [`split_windows`]: an argument is quoted when it is empty
/// or holds whitespace or a double quote. Backslashes before a quote, and
/// at the end of a quoted argument, are doubled.
fn join_windows(arguments: &[String]) -> String {
    let mut line = String::new();
    for argument in arguments {
        if !line.is_empty() {
            line.push(' ');
        }
        if !argument.is_empty() && !argument.chars().any(|c| c.is_whitespace() || c == '"') {
            line.push_str(argument);
            continue;
        }
        line.push('"');
        let mut backslashes = 0;
        for c in argument.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                    line.push('"');
                    backslashes = 0;
                }
                c => {
                    line.extend(std::iter::repeat_n('\\', backslashes));
                    line.push(c);
                    backslashes = 0;
                }
            }
        }
        line.extend(std::iter::repeat_n('\\', backslashes * 2));
        line.push('"');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_rules_split_a_command_line() {
        let cases = [
            ("plain words", "cl /c a.c", vec!["cl", "/c", "a.c"]),
            ("extra spaces and tabs", "  cl \t /c   a.c  ", vec!["cl", "/c", "a.c"]),
            ("quoted space", r#"cl /DNAME="a b" /c a.c"#, vec!["cl", "/DNAME=a b", "/c", "a.c"]),
            ("whole word quoted", r#"cl "a b.c""#, vec!["cl", "a b.c"]),
            ("backslash path kept", r"cl C:\src\a.c", vec!["cl", r"C:\src\a.c"]),
            ("quoted path kept", r#"cl "C:\my dir\a.c""#, vec!["cl", r"C:\my dir\a.c"]),
            ("backslash before quote is literal", r#"a \"b c\""#, vec!["a", r#""b"#, r#"c""#]),
            ("two backslashes then quote", r#"a "b\\" c"#, vec!["a", r"b\", "c"]),
            ("three backslashes then quote", r#"a b\\\"c"#, vec!["a", r#"b\"c"#]),
            ("trailing backslash", r"a b\", vec!["a", r"b\"]),
            ("trailing backslashes", r"a b\\", vec!["a", r"b\\"]),
            ("empty quotes", r#"a "" b"#, vec!["a", "", "b"]),
            ("empty quotes in a word", r#"a x""y"#, vec!["a", "xy"]),
            ("doubled quote inside quotes", r#"a "b ""c"" d""#, vec!["a", r#"b "c" d"#]),
            ("unterminated quote", r#"a "b c"#, vec!["a", "b c"]),
            ("empty", "", vec![]),
            ("blank", "   ", vec![]),
        ];

        for (name, input, expected) in cases {
            let result = split_windows(input);
            assert_eq!(result, expected, "case: {name}: {input}");
        }
    }

    fn arguments(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    fn round_trip_cases() -> Vec<(&'static str, Vec<String>)> {
        vec![
            ("plain", arguments(&["cc", "-c", "a.c"])),
            ("space", arguments(&["cc", "-DNAME=a b", "a.c"])),
            ("quotes", arguments(&["cc", r#"-DNAME="x""#, r#"a"b"#])),
            ("backslash path", arguments(&["cc", r"C:\src\a.c"])),
            ("backslash before quote", arguments(&["cc", r#"a\"b c\""#])),
            ("trailing backslash", arguments(&["cc", r"a b\", r"c\\"])),
            ("empty", arguments(&["cc", "", "a.c"])),
            ("tab and newline", arguments(&["cc", "a\tb", "c\nd"])),
        ]
    }

    #[test]
    fn windows_rules_round_trip() {
        for (name, input) in round_trip_cases() {
            let result = split_windows(&join_windows(&input));
            assert_eq!(result, input, "case: {name}");
        }
    }

    #[test]
    fn posix_rules_round_trip() {
        for (name, input) in round_trip_cases() {
            let result = shell_words::split(&shell_words::join(&input)).unwrap();
            assert_eq!(result, input, "case: {name}");
        }
    }

    #[test]
    fn windows_rules_join_a_command_line() {
        let cases = [
            ("no quoting needed", vec!["cl", r"C:\a.c"], r"cl C:\a.c"),
            ("space", vec!["cl", "/DN=a b"], r#"cl "/DN=a b""#),
            ("empty", vec!["cl", ""], r#"cl """#),
            ("quote", vec!["a", r#"b"c"#], r#"a "b\"c""#),
            ("trailing backslash", vec!["a", r"b c\"], r#"a "b c\\""#),
        ];

        for (name, input, expected) in cases {
            let result = join_windows(&arguments(&input));
            assert_eq!(result, expected, "case: {name}");
        }
    }

    #[test]
    fn the_host_rule_round_trips() {
        for (name, input) in round_trip_cases() {
            let result = split(&join(&input)).unwrap();
            assert_eq!(result, input, "case: {name}");
        }
    }
}
