// SPDX-License-Identifier: GPL-3.0-or-later

//! What the output pipeline would do with one execution on its own.
//!
//! Only the stages that judge one entry by itself take part: the tool
//! filter, the source rules and entry validation. Duplicate detection, the
//! missing-source check and header synthesis need other entries or the
//! file system, so they do not run here.

use super::WriterCreationError;
use super::clang::{Entry, EntryConverter};
use super::writers::{Dropped, SourceEntryFilter, ToolEntryFilter};
use crate::config;
use semantic::{ProgramMatcher, Recognized};
use std::path::PathBuf;

/// What happens to one entry.
#[derive(Debug, PartialEq)]
pub enum Fate {
    Kept,
    /// A filter drops it.
    Filtered(Dropped),
    /// The entry cannot be written; the text says why.
    Invalid(String),
}

/// One entry a call would produce, and what happens to it.
#[derive(Debug, PartialEq)]
pub struct Judgement {
    pub file: PathBuf,
    pub directory: PathBuf,
    pub output: Option<PathBuf>,
    pub fate: Fate,
}

/// Judges the entries of recognized calls.
pub struct EntryJudge {
    converter: EntryConverter,
    tools: ToolEntryFilter,
    sources: SourceEntryFilter,
}

impl EntryJudge {
    /// `tools` lists the tools whose entries are dropped.
    pub fn new(config: &config::Main, tools: ProgramMatcher) -> Result<Self, WriterCreationError> {
        let sources = SourceEntryFilter::from(config::MissingSources::Keep)
            .with_rules(&config.filter.sources)
            .map_err(WriterCreationError::Configuration)?;
        Ok(Self {
            converter: EntryConverter::new(config.entry.clone()),
            tools: ToolEntryFilter::new(tools),
            sources,
        })
    }

    /// One judgement per entry the call produces, in the order of the output.
    pub fn judge(&self, recognized: &Recognized) -> Vec<Judgement> {
        match self.converter.try_convert(recognized) {
            Ok(entries) => entries.iter().map(|entry| self.judge_entry(entry)).collect(),
            Err(unresolved) => unresolved
                .files
                .into_iter()
                .map(|file| Judgement {
                    file,
                    directory: unresolved.directory.clone(),
                    output: None,
                    fate: Fate::Invalid(format!(
                        "cannot resolve directory {}: {}",
                        unresolved.directory.display(),
                        unresolved.reason
                    )),
                })
                .collect(),
        }
    }

    /// What the entry-by-entry stages say about the entry.
    pub fn fate(&self, entry: &Entry) -> Fate {
        if let Some(dropped) = self.tools.dropped_by(entry) {
            Fate::Filtered(dropped)
        } else if let Some(dropped) = self.sources.dropped_by_rules(entry) {
            Fate::Filtered(dropped)
        } else if let Err(error) = entry.validate() {
            Fate::Invalid(error.to_string())
        } else {
            Fate::Kept
        }
    }

    fn judge_entry(&self, entry: &Entry) -> Judgement {
        let fate = self.fate(entry);
        Judgement {
            file: entry.file.clone(),
            directory: entry.directory.clone(),
            output: entry.output.clone(),
            fate,
        }
    }
}
