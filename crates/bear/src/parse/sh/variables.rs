// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell variables Bear knows while it reads the shell text, and the
//! expansion of words with them.
//!
//! The table holds only names whose value is fully known, and anything
//! doubtful makes a name unknown. The base environment is not part of it:
//! an unknown name never falls back to the environment Bear runs in.
//! Word splitting and globbing are not modeled, so an unquoted expansion
//! that could split or glob is refused (a skip, not a guess).

use super::tokenizer::{Part, SkipReason, Word};
use std::collections::HashMap;

/// The most names the table keeps. A name over the cap becomes unknown
/// instead.
const MAX_VARIABLES: usize = 1024;

#[derive(Debug, Default)]
pub struct ShellVariables {
    /// Names with a fully known value, set earlier in the input.
    known: HashMap<String, String>,
    /// Set by an assignment to `IFS`: from then on word splitting is
    /// unknown, and an unquoted expansion is refused.
    splitting_unknown: bool,
    /// Set after a function definition: a call can change any name, so
    /// nothing resolves for the rest of the input.
    resolving_stopped: bool,
}

impl ShellVariables {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores the value when every part of it is known, else forgets the
    /// name. Over the cap, a new name is forgotten too.
    pub fn assign(&mut self, name: String, value: &Word) {
        match self.value(value, &HashMap::new()) {
            Ok(text) if self.known.contains_key(&name) || self.known.len() < MAX_VARIABLES => {
                self.splitting_unknown |= name == "IFS";
                self.known.insert(name, text);
            }
            _ => self.forget(&name),
        }
    }

    pub fn forget(&mut self, name: &str) {
        self.splitting_unknown |= name == "IFS";
        self.known.remove(name);
    }

    /// Forgets every name. Splitting and the function-definition stop are
    /// kept: they never get back to known.
    pub fn clear(&mut self) {
        self.known.clear();
    }

    /// A line skip: the skipped text may have set any name, and a
    /// function definition may change any name at a later call.
    pub fn skip(&mut self, reason: SkipReason) {
        self.clear();
        self.resolving_stopped |= reason == SkipReason::FunctionDefinition;
    }

    fn lookup<'s>(&'s self, name: &str, overlay: &'s HashMap<String, String>) -> Option<&'s str> {
        if self.resolving_stopped {
            return None;
        }
        overlay.get(name).or_else(|| self.known.get(name)).map(String::as_str)
    }

    /// The text of an assignment value: no splitting happens, and a glob
    /// is plain text. `overlay` holds the names set earlier in the same
    /// command.
    pub fn value(&self, word: &Word, overlay: &HashMap<String, String>) -> Result<String, SkipReason> {
        let mut text = String::new();
        for part in &word.0 {
            match part {
                Part::Literal(literal) | Part::Glob(literal) => text.push_str(literal),
                Part::Parameter { name, .. } => {
                    text.push_str(self.lookup(name, overlay).ok_or(SkipReason::ParameterExpansion)?)
                }
                Part::Substitution => return Err(SkipReason::CommandSubstitution),
            }
        }
        Ok(text)
    }

    /// The words one command word becomes. An unquoted expansion that is
    /// the whole word splits on whitespace, so it can give several words,
    /// or none. Next to other text it must not have whitespace to split
    /// on. An unquoted value with a glob character is refused, and so is
    /// any unquoted expansion once `IFS` was assigned.
    pub fn expand(&self, word: &Word, executable: bool) -> Result<Vec<String>, SkipReason> {
        let no_overlay = HashMap::new();
        let whole = word.0.len() == 1;
        let mut text = String::new();
        for part in &word.0 {
            match part {
                Part::Literal(literal) => text.push_str(literal),
                Part::Glob(_) if executable => return Err(SkipReason::GlobInExecutable),
                Part::Glob(literal) => text.push_str(literal),
                Part::Substitution => return Err(SkipReason::CommandSubstitution),
                Part::Parameter { name, quoted } => {
                    let value = self.lookup(name, &no_overlay).ok_or(SkipReason::ParameterExpansion)?;
                    if *quoted {
                        text.push_str(value);
                        continue;
                    }
                    let refused = self.splitting_unknown
                        || value.contains(['*', '?', '['])
                        || (!whole && value.contains(char::is_whitespace));
                    if refused {
                        return Err(SkipReason::ParameterExpansion);
                    }
                    if whole {
                        return Ok(value.split_whitespace().map(str::to_string).collect());
                    }
                    text.push_str(value);
                }
            }
        }
        Ok(vec![text])
    }

    /// Acts on the builtins that change what Bear knows. The caller runs
    /// it before any skip rule, so a command that is skipped still counts.
    /// `words` is not empty.
    pub fn apply_builtin(&mut self, words: &[Word]) {
        let Some(first) = words[0].literal() else { return };
        let arguments = &words[1..];
        match first.as_str() {
            "." | "source" | "eval" | "getopts" | "let" | "mapfile" | "readarray" | "command" | "builtin" => {
                self.clear()
            }
            "printf" if arguments.first().and_then(Word::literal).as_deref() == Some("-v") => self.clear(),
            "unset" | "read" => {
                for argument in arguments {
                    match argument.literal() {
                        Some(name) => self.forget(&name),
                        None => self.clear(),
                    }
                }
            }
            "export" | "readonly" | "local" | "declare" | "typeset" => {
                for argument in arguments {
                    match argument.0.first() {
                        Some(Part::Literal(head)) if head.contains('=') => {
                            self.forget(head.split('=').next().unwrap_or_default());
                        }
                        _ if argument.literal().is_some() => {}
                        _ => self.clear(),
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn literal(text: &str) -> Word {
        Word(vec![Part::Literal(text.to_string())])
    }

    fn name(name: &str, quoted: bool) -> Word {
        Word(vec![Part::Parameter { name: name.to_string(), quoted }])
    }

    fn lit(text: &str) -> Part {
        Part::Literal(text.to_string())
    }

    fn var(name: &str) -> Part {
        Part::Parameter { name: name.to_string(), quoted: false }
    }

    fn with(pairs: &[(&str, &str)]) -> ShellVariables {
        let mut sut = ShellVariables::new();
        for (key, value) in pairs {
            sut.assign(key.to_string(), &literal(value));
        }
        sut
    }

    fn expanded(sut: &ShellVariables, word: Word) -> Result<Vec<String>, SkipReason> {
        sut.expand(&word, false)
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn is_known(sut: &ShellVariables, variable: &str) -> bool {
        sut.expand(&name(variable, true), false).is_ok()
    }

    // Requirements: input-shell-text
    #[test]
    fn a_known_name_expands_and_an_unknown_name_is_refused() {
        let sut = with(&[("CC", "gcc")]);

        let known = expanded(&sut, name("CC", false));
        let unknown = expanded(&sut, name("OUT", false));

        assert_eq!(known, Ok(strings(&["gcc"])));
        assert_eq!(unknown, Err(SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_name_next_to_text_is_joined_into_one_word() {
        let sut = with(&[("OUT", "/o")]);

        let result = expanded(&sut, Word(vec![var("OUT"), lit("/a.o")]));

        assert_eq!(result, Ok(strings(&["/o/a.o"])));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_whole_word_unquoted_name_splits_and_a_quoted_one_does_not() {
        let sut = with(&[("FLAGS", "-O2 -g"), ("EMPTY", "")]);
        let cases = [
            (name("FLAGS", false), strings(&["-O2", "-g"])),
            (name("FLAGS", true), strings(&["-O2 -g"])),
            (name("EMPTY", false), vec![]),
            (name("EMPTY", true), strings(&[""])),
        ];

        for (word, expected) in cases {
            let result = expanded(&sut, word.clone());

            assert_eq!(result, Ok(expected), "{word:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unquoted_name_next_to_text_is_refused_when_the_value_has_whitespace() {
        let sut = with(&[("D", "a b"), ("E", "ab")]);
        let next_to_text = |variable| Word(vec![lit("-I"), var(variable), lit("/inc")]);

        let spaced = expanded(&sut, next_to_text("D"));
        let plain = expanded(&sut, next_to_text("E"));

        assert_eq!(spaced, Err(SkipReason::ParameterExpansion));
        assert_eq!(plain, Ok(strings(&["-Iab/inc"])));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_unquoted_value_with_a_glob_character_is_refused_and_a_quoted_one_is_not() {
        let sut = with(&[("G", "*.c")]);

        let unquoted = expanded(&sut, name("G", false));
        let quoted = expanded(&sut, name("G", true));

        assert_eq!(unquoted, Err(SkipReason::ParameterExpansion));
        assert_eq!(quoted, Ok(strings(&["*.c"])));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_glob_part_is_text_in_an_argument_and_refused_in_the_executable() {
        let sut = ShellVariables::new();
        let word = Word(vec![Part::Glob("*.c".to_string())]);

        let argument = sut.expand(&word, false);
        let executable = sut.expand(&word, true);

        assert_eq!(argument, Ok(strings(&["*.c"])));
        assert_eq!(executable, Err(SkipReason::GlobInExecutable));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_substitution_is_refused() {
        let sut = ShellVariables::new();

        let result = expanded(&sut, Word(vec![lit("a"), Part::Substitution]));

        assert_eq!(result, Err(SkipReason::CommandSubstitution));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_glob_part_in_an_assignment_value_is_literal_text() {
        let mut sut = ShellVariables::new();

        sut.assign("G".to_string(), &Word(vec![Part::Glob("*.c".to_string())]));

        assert_eq!(expanded(&sut, name("G", true)), Ok(strings(&["*.c"])));
    }

    // Requirements: input-shell-text
    #[test]
    fn an_assignment_with_an_unknown_value_forgets_the_old_value() {
        let cases = [
            Word(vec![var("UNSET")]),
            Word(vec![Part::Substitution]),
            Word(vec![lit("a"), Part::Substitution]),
        ];

        for value in cases {
            let mut sut = with(&[("B", "old")]);

            sut.assign("B".to_string(), &value);

            assert!(!is_known(&sut, "B"), "{value:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_value_built_from_an_unknown_name_is_unknown_too() {
        let mut sut = ShellVariables::new();

        sut.assign("A".to_string(), &name("UNSET", false));
        sut.assign("B".to_string(), &name("A", false));

        assert!(!is_known(&sut, "B"));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_value_may_use_a_name_set_before() {
        let mut sut = with(&[("A", "x")]);

        sut.assign("B".to_string(), &Word(vec![var("A"), lit("y")]));

        assert_eq!(expanded(&sut, name("B", true)), Ok(strings(&["xy"])));
    }

    // Requirements: input-shell-text
    #[test]
    fn the_overlay_wins_over_the_table_in_a_value() {
        let sut = with(&[("A", "table")]);
        let overlay = HashMap::from([("A".to_string(), "overlay".to_string())]);

        let result = sut.value(&name("A", false), &overlay);

        assert_eq!(result, Ok("overlay".to_string()));
    }

    // Requirements: input-shell-text
    #[test]
    fn forget_makes_the_name_unknown() {
        let mut sut = with(&[("CC", "gcc")]);

        sut.forget("CC");

        assert!(!is_known(&sut, "CC"));
    }

    // Requirements: input-shell-text
    #[test]
    fn clear_forgets_every_name() {
        let mut sut = with(&[("A", "1"), ("B", "2")]);

        sut.clear();

        assert!(!is_known(&sut, "A"));
        assert!(!is_known(&sut, "B"));
    }

    // Requirements: input-shell-text
    #[test]
    fn after_an_ifs_assignment_an_unquoted_name_is_refused_and_a_quoted_one_is_not() {
        let sut = with(&[("IFS", ":"), ("FLAGS", "-O2")]);

        let unquoted = expanded(&sut, name("FLAGS", false));
        let quoted = expanded(&sut, name("FLAGS", true));

        assert_eq!(unquoted, Err(SkipReason::ParameterExpansion));
        assert_eq!(quoted, Ok(strings(&["-O2"])));
    }

    // Requirements: input-shell-text
    #[test]
    fn forgetting_ifs_also_makes_splitting_unknown() {
        let mut sut = with(&[("FLAGS", "-O2")]);

        sut.forget("IFS");

        assert_eq!(expanded(&sut, name("FLAGS", false)), Err(SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn clear_keeps_splitting_unknown() {
        let mut sut = with(&[("IFS", ":")]);

        sut.clear();
        sut.assign("FLAGS".to_string(), &literal("-O2"));

        assert_eq!(expanded(&sut, name("FLAGS", false)), Err(SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_line_skip_clears_the_table() {
        let mut sut = with(&[("CC", "gcc")]);

        sut.skip(SkipReason::Keyword);

        assert!(!is_known(&sut, "CC"));
    }

    // Requirements: input-shell-text
    #[test]
    fn after_a_function_definition_no_name_resolves() {
        let mut sut = ShellVariables::new();

        sut.skip(SkipReason::FunctionDefinition);
        sut.assign("CC".to_string(), &literal("gcc"));

        assert!(!is_known(&sut, "CC"));
        assert_eq!(sut.value(&name("CC", false), &HashMap::new()), Err(SkipReason::ParameterExpansion));
    }

    // Requirements: input-shell-text
    #[test]
    fn the_table_keeps_at_most_1024_names() {
        let mut sut = ShellVariables::new();
        for i in 0..=1024 {
            sut.assign(format!("V{i}"), &literal("x"));
        }

        sut.assign("V0".to_string(), &literal("y"));

        assert!(!is_known(&sut, "V1024"));
        assert_eq!(expanded(&sut, name("V0", true)), Ok(strings(&["y"])));
    }

    fn builtin(words: &[&str]) -> Vec<Word> {
        words.iter().map(|w| literal(w)).collect()
    }

    // Requirements: input-shell-text
    #[test]
    fn a_builtin_that_may_change_a_name_makes_only_that_name_unknown() {
        let builtins: Vec<Vec<Word>> = vec![
            builtin(&["unset", "CC"]),
            builtin(&["read", "CC"]),
            builtin(&["read", "-r", "CC"]),
            builtin(&["export", "CC=cc"]),
            builtin(&["readonly", "CC=cc"]),
            builtin(&["local", "CC=cc"]),
            builtin(&["declare", "CC=clang"]),
            builtin(&["typeset", "CC=clang"]),
            vec![literal("export"), Word(vec![lit("CC="), Part::Substitution])],
        ];

        for words in builtins {
            let mut sut = with(&[("CC", "gcc"), ("OTHER", "x")]);

            sut.apply_builtin(&words);

            assert!(!is_known(&sut, "CC"), "{words:?}");
            assert!(is_known(&sut, "OTHER"), "{words:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn export_of_a_name_alone_changes_nothing() {
        let mut sut = with(&[("CC", "gcc")]);

        sut.apply_builtin(&builtin(&["export", "CC"]));

        assert!(is_known(&sut, "CC"));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_builtin_that_may_change_anything_clears_the_table() {
        let builtins: Vec<Vec<Word>> = vec![
            builtin(&[".", "./env.sh"]),
            builtin(&["source", "env.sh"]),
            builtin(&["eval", "CC=cc"]),
            vec![literal("unset"), name("X", false)],
            vec![literal("export"), name("X", false)],
            builtin(&["printf", "-v", "CC", "x"]),
            builtin(&["getopts", "o", "CC"]),
            builtin(&["let", "CC=1"]),
            builtin(&["mapfile", "CC"]),
            builtin(&["readarray", "CC"]),
            builtin(&["command", "export", "CC=x"]),
            builtin(&["builtin", "unset", "CC"]),
        ];

        for words in builtins {
            let mut sut = with(&[("CC", "gcc"), ("OTHER", "x")]);

            sut.apply_builtin(&words);

            assert!(!is_known(&sut, "CC"), "{words:?}");
            assert!(!is_known(&sut, "OTHER"), "{words:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn other_commands_and_a_printf_without_v_change_nothing() {
        let commands = [builtin(&["gcc", "-c", "a.c"]), builtin(&["printf", "%s", "x"]), builtin(&["echo"])];

        for words in commands {
            let mut sut = with(&[("CC", "gcc")]);

            sut.apply_builtin(&words);

            assert!(is_known(&sut, "CC"), "{words:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn a_command_whose_name_is_not_a_literal_changes_nothing() {
        let mut sut = with(&[("CC", "gcc")]);

        sut.apply_builtin(&[name("X", false), literal("CC")]);

        assert!(is_known(&sut, "CC"));
    }
}
