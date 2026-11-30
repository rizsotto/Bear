// SPDX-License-Identifier: GPL-3.0-or-later

use super::interpretation::Provenance;
use super::{Argument, FileRef, FileType, Interpretation, PassEffect, Recognized, Role, SourceMode, Tool};
use intercept::Execution;
use std::collections::HashMap;
use std::path::PathBuf;

/// What a test item stands for. A test lists `(Item, tokens)` pairs instead of
/// building an [`Interpretation`] by hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Compiler,
    /// A file named on the command line, with the type the call gives it.
    Input(FileType),
    /// A library named, not found by path (`-lfoo`).
    Library,
    /// An output flag and its path as two tokens: `["-o", "a.o"]`.
    Output,
    /// An `@file` token that was not read.
    ArgumentsFile,
    Flag(PassEffect),
}

impl Interpretation {
    /// The call as `(item, tokens)` pairs in output order, without the
    /// launcher. The inverse of the list `Recognized::from_strings` takes.
    #[cfg(test)]
    pub(crate) fn items(&self) -> Vec<(Item, Vec<String>)> {
        self.arguments()
            .filter_map(|argument| {
                let item = match &argument.role {
                    Role::Launcher => return None,
                    Role::Compiler { .. } => Item::Compiler,
                    Role::Input(FileRef::Resolved { file_type, .. }) => Item::Input(*file_type),
                    Role::Input(FileRef::UnresolvedLibrary { .. }) => Item::Library,
                    Role::ArgumentsFile { .. } => Item::ArgumentsFile,
                    Role::Output { .. } => Item::Output,
                    Role::Flag(effect) => Item::Flag(*effect),
                };
                Some((item, argument.tokens.clone()))
            })
            .collect()
    }

    /// Build an Interpretation from a list of test items.
    fn from_strings(executable: &str, arguments: &[(Item, Vec<&str>)]) -> Self {
        let items = arguments
            .iter()
            .map(|(kind, args)| {
                let tokens: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
                let role = match kind {
                    Item::Compiler => Role::Compiler { path: PathBuf::from(executable) },
                    Item::Input(file_type) => {
                        assert_eq!(args.len(), 1, "an input is one token: {args:?}");
                        Role::Input(FileRef::Resolved { path: PathBuf::from(args[0]), file_type: *file_type })
                    }
                    Item::Library => {
                        assert_eq!(args.len(), 1, "a library is one token: {args:?}");
                        let name = args[0].strip_prefix("-l").unwrap_or(args[0]);
                        Role::Input(FileRef::UnresolvedLibrary { name: name.to_string() })
                    }
                    Item::Output => {
                        assert_eq!(args.len(), 2, "an output is a flag and its path: {args:?}");
                        return Argument::output(
                            tokens,
                            PathBuf::from(args[1]),
                            None,
                            Provenance::CommandLine,
                        );
                    }
                    Item::ArgumentsFile => Role::ArgumentsFile {
                        path: PathBuf::from(args[0].strip_prefix('@').unwrap_or(args[0])),
                    },
                    Item::Flag(effect) => Role::Flag(*effect),
                };
                Argument { tokens, role, provenance: Provenance::CommandLine }
            })
            .collect();
        Interpretation::new(items)
    }
}

impl Recognized {
    /// Create a Recognized from string arguments for testing.
    ///
    /// The execution's argv is every argument token in order. Call
    /// [`with_source_mode`](Self::with_source_mode) to change the mode.
    pub fn from_strings(working_dir: &str, executable: &str, arguments: Vec<(Item, Vec<&str>)>) -> Self {
        let argv: Vec<&str> = arguments.iter().flat_map(|(_, tokens)| tokens.iter().copied()).collect();
        let execution = Execution::from_strings(executable, argv, working_dir, HashMap::new());
        let interpretation = Interpretation::from_strings(executable, &arguments);
        Self {
            execution,
            interpretation,
            tool: Tool { id: "test", source_mode: SourceMode::PerSourceStripped },
        }
    }

    /// Set the source mode on the tool.
    pub fn with_source_mode(mut self, source_mode: SourceMode) -> Self {
        self.tool.source_mode = source_mode;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "an input is one token")]
    fn an_input_of_two_tokens_is_rejected() {
        Recognized::from_strings("/w", "gcc", vec![(Item::Input(FileType::Source), vec!["a.c", "b.c"])]);
    }

    #[test]
    #[should_panic(expected = "an output is a flag and its path")]
    fn an_output_of_one_token_is_rejected() {
        Recognized::from_strings("/w", "gcc", vec![(Item::Output, vec!["-omain.o"])]);
    }
}
