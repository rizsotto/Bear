// SPDX-License-Identifier: GPL-3.0-or-later

//! What a rewrite would change in a database, entry by entry.
//!
//! Every decision comes from the stages the rewrite runs: the converter, the
//! tool and source rules, the missing-source check, header entries, duplicate
//! detection and validation. The checker runs them and reports instead of
//! writing. The stages that need other entries (headers, duplicates) answer
//! once every entry has been seen, in [`DatabaseCheck::finish`].

use super::clang::{Entry, EntryConverter};
use super::judge::{EntryJudge, Fate};
use super::writers::{
    DuplicateEntryFilter, HeaderEntrySynthesizer, IteratorWriter, PathRemapper, SourceEntryFilter,
};
use super::{OutputStatistics, SerializationError, WriterCreationError};
use crate::config;
use crate::lexical::lexical_normalize;
use semantic::{ProgramMatcher, Recognized, Role};
use std::sync::{Arc, Mutex};

/// An entry that passed the entry-by-entry stages, with the changes the
/// rewrite would still make to it.
struct Survivor {
    label: String,
    entry: Entry,
    changes: Vec<String>,
}

/// Checks the entries of databases against the configuration.
///
/// Validation runs with the entry-by-entry stages, before duplicate detection,
/// while the writer stack validates last. The order differs only for an entry
/// that fails validation and shares its duplicate key with a later valid one:
/// the writer would count the invalid one as seen. The converter builds every
/// entry from a call that was read from a valid database entry, with a
/// non-empty file, directory and arguments, so no such entry occurs.
pub struct DatabaseCheck {
    converter: EntryConverter,
    judge: EntryJudge,
    missing: SourceEntryFilter,
    duplicates: DuplicateEntryFilter,
    headers: Option<config::HeaderStrategy>,
    remapper: PathRemapper,
    /// The file format also decides the source and output paths in the arguments.
    formats_argument_paths: bool,
    survivors: Vec<Survivor>,
}

impl DatabaseCheck {
    pub fn new(config: &config::Main, tools: ProgramMatcher) -> Result<Self, WriterCreationError> {
        let duplicates = DuplicateEntryFilter::try_from(config.filter.duplicates.clone())
            .map_err(|error| WriterCreationError::Configuration(error.to_string()))?;
        Ok(Self {
            converter: EntryConverter::new(config.entry.clone()),
            judge: EntryJudge::new(config, tools)?,
            missing: SourceEntryFilter::from(config.filter.missing_sources),
            duplicates,
            headers: config.headers.as_ref().and_then(|headers| headers.from),
            remapper: PathRemapper::new(&config.entry.paths.remap),
            formats_argument_paths: config.entry.paths.file != config::PathResolver::AsIs,
            survivors: Vec::new(),
        })
    }

    /// Checks the database entry that was read as `recognized`. The lines
    /// returned are findings that are known now; the others come from
    /// [`DatabaseCheck::finish`].
    pub fn check(&mut self, entry: &Entry, recognized: &Recognized) -> Vec<String> {
        let converted = match self.converter.try_convert(recognized) {
            Ok(converted) => converted,
            Err(unresolved) => {
                let text = format!(
                    "dropped as invalid (cannot resolve directory {}: {})",
                    unresolved.directory.display(),
                    unresolved.reason
                );
                return vec![finding(&entry.file.display().to_string(), &text)];
            }
        };
        if converted.is_empty() {
            return vec![finding(&entry.file.display().to_string(), "dropped (the call compiles nothing)")];
        }
        let single = converted.len() == 1;
        let launcher = launcher_of(recognized);
        let mut findings = Vec::new();
        for formatted in converted {
            let label = if single { entry.file.clone() } else { formatted.file.clone() };
            let label = label.display().to_string();
            let dropped = match self.judge.fate(&formatted) {
                Fate::Filtered(dropped) => Some(dropped.to_string()),
                Fate::Invalid(reason) => Some(format!("dropped as invalid ({reason})")),
                Fate::Kept => self.missing.dropped_if_missing(&formatted).map(|dropped| dropped.to_string()),
            };
            if let Some(text) = dropped {
                findings.push(finding(&label, &text));
                continue;
            }
            let mut changes = Vec::new();
            if let Some(launcher) = &launcher {
                changes.push(format!("launcher '{launcher}' would be dropped"));
            }
            if same_source(entry, &formatted) {
                if formatted.directory != entry.directory {
                    changes.push(format!("directory would be written as {}", formatted.directory.display()));
                }
                if formatted.file != entry.file {
                    changes.push(format!("file would be written as {}", formatted.file.display()));
                }
                // The paths in the arguments follow the file format. A length that
                // differs means response files or the environment, which are shape.
                if changes.len() == usize::from(launcher.is_some())
                    && self.formats_argument_paths
                    && argument_paths_change(recognized, &formatted)
                {
                    changes.push("paths in the arguments would be written in the configured format".into());
                }
            }
            self.survivors.push(Survivor { label, entry: formatted, changes });
        }
        findings
    }

    /// The findings that need every entry: duplicates, header entries, and
    /// the changes to the entries the rewrite keeps.
    pub fn finish(mut self) -> Vec<String> {
        let survivors = std::mem::take(&mut self.survivors);
        let kept = survivors.len();
        let (entries, labels): (Vec<Entry>, Vec<(String, Vec<String>)>) =
            survivors.into_iter().map(|s| (s.entry, (s.label, s.changes))).unzip();
        let (all, moves): (Vec<Entry>, Vec<Vec<String>>) = self
            .with_headers(entries)
            .into_iter()
            .map(|entry| {
                let (directory, file) = (entry.directory.clone(), entry.file.clone());
                let entry = self.remapper.apply(entry);
                let mut moves = Vec::new();
                if entry.directory != directory {
                    moves.push(format!("directory would be written as {}", entry.directory.display()));
                }
                if entry.file != file {
                    moves.push(format!("file would be written as {}", entry.file.display()));
                }
                (entry, moves)
            })
            .unzip();
        let mut moves = moves.into_iter();

        let mut findings = Vec::new();
        let mut labels = labels.into_iter();
        for (position, entry) in all.iter().enumerate() {
            let dropped = self.duplicates.dropped_if_duplicate(entry);
            let moves = moves.next().expect("one list of moves per entry");
            if position < kept {
                let (label, mut changes) = labels.next().expect("one label per kept entry");
                changes.extend(moves);
                match dropped {
                    Some(dropped) => findings.push(finding(&label, &dropped.to_string())),
                    None => findings.extend(changes.iter().map(|change| finding(&label, change))),
                }
            } else if dropped.is_none() {
                findings.push(finding(&entry.file.display().to_string(), "header entry would be added"));
            }
        }
        findings
    }

    /// The entries followed by the header entries the rewrite would synthesize.
    fn with_headers(&self, entries: Vec<Entry>) -> Vec<Entry> {
        if self.headers.is_none() {
            return entries;
        }
        let collected = Arc::new(Mutex::new(Vec::new()));
        let synthesizer = HeaderEntrySynthesizer::new(
            Collector(Arc::clone(&collected)),
            self.headers,
            OutputStatistics::new(),
        );
        if synthesizer.write(entries.into_iter()).is_err() {
            return Vec::new();
        }
        let mut collected = collected.lock().expect("no panic while the lock is held");
        std::mem::take(&mut *collected)
    }
}

struct Collector(Arc<Mutex<Vec<Entry>>>);

impl IteratorWriter<Entry> for Collector {
    fn write(self, entries: impl Iterator<Item = Entry>) -> Result<(), SerializationError> {
        self.0.lock().expect("no panic while the lock is held").extend(entries);
        Ok(())
    }
}

/// One finding line, without the `bear: warning:` prefix.
pub fn finding(label: &str, text: &str) -> String {
    format!("{label}: {text}")
}

fn launcher_of(recognized: &Recognized) -> Option<String> {
    recognized.arguments().find_map(|argument| match argument.role {
        Role::Launcher => Some(argument.tokens.join(" ")),
        _ => None,
    })
}

/// Whether the arguments of the rewritten entry hold other paths than the call did.
fn argument_paths_change(recognized: &Recognized, formatted: &Entry) -> bool {
    let launcher = recognized
        .arguments()
        .find_map(|argument| match argument.role {
            Role::Launcher => Some(argument.tokens.len()),
            _ => None,
        })
        .unwrap_or(0);
    // The compiler comes first, and the converter writes it as its path.
    let before = recognized.execution.arguments.iter().skip(launcher + 1);
    let after = if formatted.arguments.is_empty() {
        super::clang::command_line::split(&formatted.command).unwrap_or_default()
    } else {
        formatted.arguments.clone()
    };
    let after = after.iter().skip(1);
    before.len() == after.len() && before.zip(after).any(|(before, after)| before != after)
}

/// Whether the rewritten entry is for the source the input entry names.
fn same_source(input: &Entry, formatted: &Entry) -> bool {
    lexical_normalize(&input.directory.join(&input.file))
        == lexical_normalize(&formatted.directory.join(&formatted.file))
}
