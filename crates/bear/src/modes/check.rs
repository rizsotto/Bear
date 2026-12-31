// SPDX-License-Identifier: GPL-3.0-or-later

//! `bear check`: what would a rewrite change in these databases?
//!
//! Findings are warnings on standard error. The summary is a plain line, not
//! a warning, so it is written directly: the user view shows no other level.

use super::Candidate;
use super::execution::{Consumer, DynError};
use crate::output::{AtomicFile, DatabaseCheck, finding};
use semantic::{Interpreter, RecognizeResult};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;

pub(super) struct Checker {
    interpreter: Box<dyn Interpreter>,
    check: DatabaseCheck,
    inputs: Vec<String>,
    fix: String,
    findings: Arc<AtomicUsize>,
}

impl Checker {
    /// `inputs` names the databases in messages. `findings` is shared with
    /// the caller, which turns it into the exit code.
    pub(super) fn new(
        interpreter: Box<dyn Interpreter>,
        check: DatabaseCheck,
        inputs: Vec<String>,
        fix: String,
        findings: Arc<AtomicUsize>,
    ) -> Self {
        Self { interpreter, check, inputs, fix, findings }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("an events file is not a compilation database; check reads compilation databases")]
pub(super) struct NotADatabase;

#[derive(Debug, thiserror::Error)]
#[error("nothing to check: {} {} no entries", .0.join(", "), if .0.len() == 1 { "has" } else { "have" })]
struct NothingToCheck(Vec<String>);

impl Consumer<Candidate> for Checker {
    fn consume(self: Box<Self>, candidates: Receiver<Candidate>) -> Result<AtomicFile, DynError> {
        let Self { interpreter, mut check, inputs, fix, findings } = *self;
        let (mut entries, mut unrecognized, mut problems) = (0usize, 0usize, 0usize);
        let mut report = |lines: Vec<String>| {
            problems += lines.len();
            for line in lines {
                log::warn!("{line}");
            }
        };

        for candidate in candidates {
            match candidate {
                Candidate::DbEntry { execution, entry } => {
                    entries += 1;
                    match interpreter.recognize(execution) {
                        RecognizeResult::Recognized(recognized) => report(check.check(&entry, &recognized)),
                        RecognizeResult::Ignored { reason, .. } => report(vec![finding(
                            &entry.file.display().to_string(),
                            &format!("dropped ({reason})"),
                        )]),
                        RecognizeResult::NotRecognized(_) => unrecognized += 1,
                    }
                }
                Candidate::Invalid { input, position, reason } => {
                    entries += 1;
                    let label = format!("{input}: entry {position}");
                    report(vec![finding(&label, &format!("invalid ({reason})"))]);
                }
                Candidate::Event(_) => return Err(Box::new(NotADatabase)),
            }
        }
        report(check.finish());

        if entries == 0 {
            return Err(Box::new(NothingToCheck(inputs)));
        }
        // A rewrite would delete these entries, so it is not their fix.
        let fix = if problems == 0 { "a recognize item for the compiler" } else { &fix };
        if unrecognized > 0 {
            log::warn!("{}", unrecognized_message(unrecognized));
        }
        let problems = problems + unrecognized;
        if problems > 0 {
            eprintln!("bear: {}", summary(problems, entries, fix));
        }
        findings.store(problems, Ordering::Relaxed);
        Ok(AtomicFile::none())
    }
}

fn unrecognized_message(count: usize) -> String {
    let (entries, compilers) = if count == 1 {
        ("entry", "an unrecognized compiler")
    } else {
        ("entries", "unrecognized compilers")
    };
    format!("{count} {entries} of {compilers} would be dropped; name one in recognize to keep it")
}

fn summary(problems: usize, entries: usize, fix: &str) -> String {
    let problem = if problems == 1 { "problem" } else { "problems" };
    let entry = if entries == 1 { "entry" } else { "entries" };
    format!("{problems} {problem} in {entries} {entry}; fix with: {fix}")
}

/// The rewrite command that fixes what the check found: the same inputs, the
/// same configuration, and for one database that is not the default output,
/// that database as the output, so it is rewritten in place.
pub(super) fn fix_command(
    inputs: &[std::path::PathBuf],
    config: Option<&str>,
    overrides: &[(String, String)],
    local_lookups: bool,
    default_output: &str,
) -> String {
    let mut words = vec!["bear".to_string(), "rewrite".to_string()];
    for input in inputs {
        words.push("-i".into());
        words.push(shell_word(&input.display().to_string()));
    }
    if let [only] = inputs {
        let only = only.display().to_string();
        if only != default_output && only != "-" {
            words.push("-o".into());
            words.push(shell_word(&only));
        }
    }
    if let Some(config) = config {
        words.push("-c".into());
        words.push(shell_word(config));
    }
    for (key, value) in overrides {
        words.push("--set".into());
        words.push(shell_word(&format!("{key}={value}")));
    }
    if !local_lookups {
        words.push("--no-local-lookups".into());
    }
    words.join(" ")
}

fn shell_word(text: &str) -> String {
    let plain =
        !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:=@%+,\\".contains(c));
    if plain { text.to_string() } else { format!("'{}'", text.replace('\'', "'\\''")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    // Requirements: cli-check-database
    #[test]
    fn the_fix_rewrites_the_inputs_in_place_or_echoes_them() {
        let cases = [
            (paths(&["compile_commands.json"]), "bear rewrite -i compile_commands.json"),
            (paths(&["build.json"]), "bear rewrite -i build.json -o build.json"),
            (paths(&["a.json", "b.json"]), "bear rewrite -i a.json -i b.json"),
            (paths(&["my db.json"]), "bear rewrite -i 'my db.json' -o 'my db.json'"),
        ];

        for (inputs, expected) in cases {
            let result = fix_command(&inputs, None, &[], true, "compile_commands.json");

            assert_eq!(result, expected, "inputs: {inputs:?}");
        }
    }

    // Requirements: cli-check-database, cli-input-from-another-machine
    #[test]
    fn the_fix_carries_the_configuration_and_the_option_for_another_machine() {
        let overrides = vec![("filter.missing_sources".to_string(), "keep".to_string())];

        let result = fix_command(
            &paths(&["compile_commands.json"]),
            Some("bear.yml"),
            &overrides,
            false,
            "compile_commands.json",
        );

        assert_eq!(
            result,
            "bear rewrite -i compile_commands.json -c bear.yml --set filter.missing_sources=keep --no-local-lookups"
        );
    }

    // Requirements: cli-check-database
    #[test]
    fn the_summary_counts_problems_and_entries() {
        let cases = [
            (1, 1, "1 problem in 1 entry; fix with: f"),
            (4, 1288, "4 problems in 1288 entries; fix with: f"),
        ];

        for (problems, entries, expected) in cases {
            assert_eq!(summary(problems, entries, "f"), expected);
        }
    }
}
