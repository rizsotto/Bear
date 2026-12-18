// SPDX-License-Identifier: GPL-3.0-or-later

//! The working directory the shell text runs in, as `cd`, `pushd` and
//! `popd` move it. A directory Bear cannot follow is `Unknown`, and it
//! stays unknown until a `cd`, `pushd` or `popd` can make it known again.
//!
//! The type knows nothing about words or variables: the caller expands a
//! target first and passes in the text, or the reason it could not be
//! read. It answers with the reason to report, when the form itself is
//! the problem.

use super::tokenizer::SkipReason;
use std::path::{Path, PathBuf};

/// A working directory, or the fact that Bear cannot tell which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Directory {
    Known(PathBuf),
    Unknown,
}

impl Directory {
    /// Where `target` leads from here. A relative target from an unknown
    /// directory leads nowhere known.
    fn go(&self, target: &str) -> Directory {
        match self {
            Directory::Known(base) => Directory::Known(resolve_path(base, target)),
            Directory::Unknown if Path::new(target).has_root() => {
                Directory::Known(resolve_path(Path::new("/"), target))
            }
            Directory::Unknown => Directory::Unknown,
        }
    }
}

/// A `cd` or `pushd` target, already expanded: the one fully known text,
/// or the reason it cannot be followed.
pub type Target = Result<String, SkipReason>;

/// The current directory, the directories below it from `pushd`, and the
/// directory before the last `cd`. The current directory is the top of the
/// stack, so the stack is never empty.
#[derive(Debug)]
pub struct WorkingDirectory {
    top: Directory,
    /// Directories pushed by `pushd` (make's `Entering directory` lines
    /// arrive as `pushd`), popped by `popd`; the best-effort
    /// recursive-make model.
    below: Vec<Directory>,
    /// The directory before the last `cd`, so `cd -` can restore it; the
    /// parse-time model of the shell's OLDPWD. Unknown until a `cd`.
    previous: Directory,
    /// Fallback for a `popd` with nothing below.
    start: PathBuf,
}

impl WorkingDirectory {
    pub fn new(start: PathBuf) -> Self {
        WorkingDirectory {
            top: Directory::Known(start.clone()),
            below: Vec::new(),
            previous: Directory::Unknown,
            start,
        }
    }

    pub fn current(&self) -> &Directory {
        &self.top
    }

    /// `cd <dir>` goes to a directory that is fully known. A bare `cd`
    /// (the real target is `$HOME`, pass `Err(UnsupportedCd)`) and a target
    /// with an expansion or a glob leave the directory unknown. `cd -`
    /// swaps with the previous directory, unknown included. The `-` is an
    /// OLDPWD reference, never a directory name to join. Returns the
    /// reason to report, when the form itself is the problem.
    pub fn cd(&mut self, target: Target) -> Option<SkipReason> {
        match target {
            Ok(text) if text == "-" => {
                std::mem::swap(&mut self.top, &mut self.previous);
                (self.top == Directory::Unknown).then_some(SkipReason::UnsupportedCd)
            }
            Ok(text) if text.starts_with(['-', '~']) => {
                self.previous = std::mem::replace(&mut self.top, Directory::Unknown);
                Some(SkipReason::UnsupportedCd)
            }
            Ok(text) => {
                let next = self.top.go(&text);
                self.previous = std::mem::replace(&mut self.top, next);
                None
            }
            Err(reason) => {
                self.previous = std::mem::replace(&mut self.top, Directory::Unknown);
                Some(reason)
            }
        }
    }

    /// `pushd <dir>` saves the current directory and goes to `dir`. It
    /// leaves the previous directory (`cd -`) alone. Other forms (`+N`,
    /// `-n`, `~`) leave the directory unknown. A target that cannot be
    /// followed is still pushed, so the matching `popd` comes back.
    pub fn pushd(&mut self, target: Target) -> Option<SkipReason> {
        match target {
            Ok(text) if text.starts_with(['-', '+', '~']) => {
                self.top = Directory::Unknown;
                Some(SkipReason::UnsupportedCd)
            }
            Ok(text) => {
                let next = self.top.go(&text);
                self.below.push(std::mem::replace(&mut self.top, next));
                None
            }
            Err(reason) => {
                self.below.push(std::mem::replace(&mut self.top, Directory::Unknown));
                Some(reason)
            }
        }
    }

    /// A bare `popd` restores the saved directory, unknown included, or
    /// the start directory with nothing below. It leaves the previous
    /// directory alone.
    pub fn popd(&mut self) {
        self.top = self.below.pop().unwrap_or_else(|| Directory::Known(self.start.clone()));
    }

    /// A form of `pushd` or `popd` Bear does not follow (bare `pushd`,
    /// `popd +1`, several words): the current directory becomes unknown
    /// and nothing is pushed or popped.
    pub fn lose(&mut self) {
        self.top = Directory::Unknown;
    }
}

/// Lexically resolves `target` against `base`: an absolute target replaces
/// `base` outright, a relative one is joined onto it; `.` components are
/// dropped and `..` pops the previous normal component. The work is purely
/// textual. It does no filesystem access, so symlinks are not resolved.
///
/// The result is only ever built from a stack of "normal" (real) path
/// segments; root-ness is tracked separately as a flag rather than as a
/// poppable stack entry. That is what pins `..` at the filesystem root:
/// popping an empty stack is a no-op, so an absolute base can never be
/// popped past its root (real `cd /..` stays at `/`, it does not become a
/// relative or empty path) while `cd /abs/x` still replaces the base
/// outright.
fn resolve_path(base: &Path, target: &str) -> PathBuf {
    let target_path = Path::new(target);
    let target_is_absolute = target_path.has_root();
    let result_is_absolute = target_is_absolute || base.has_root();

    let mut stack: Vec<std::ffi::OsString> = Vec::new();
    if !target_is_absolute {
        push_components(base, &mut stack);
    }
    push_components(target_path, &mut stack);

    let mut resolved = if result_is_absolute {
        PathBuf::from(std::path::MAIN_SEPARATOR.to_string())
    } else {
        PathBuf::new()
    };
    for part in &stack {
        resolved.push(part);
    }
    resolved
}

/// Folds `path`'s components onto `stack`: `.` is dropped, `..` pops the
/// previous normal segment (a no-op on an empty stack), and root/prefix
/// markers contribute nothing (root-ness is tracked separately by the
/// caller).
fn push_components(path: &Path, stack: &mut Vec<std::ffi::OsString>) {
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                stack.pop();
            }
            std::path::Component::Normal(part) => stack.push(part.to_os_string()),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(path: &str) -> Directory {
        Directory::Known(PathBuf::from(path))
    }

    fn target(text: &str) -> Target {
        Ok(text.to_string())
    }

    fn at(start: &str) -> WorkingDirectory {
        WorkingDirectory::new(PathBuf::from(start))
    }

    // Requirements: input-shell-text
    #[test]
    fn a_new_directory_is_the_start_directory() {
        let sut = at("/build");

        assert_eq!(sut.current(), &known("/build"));
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_to_a_path_resolves_it() {
        let cases =
            [("src", "/build/src"), ("/abs", "/abs"), ("..", "/"), ("../x/./y", "/x/y"), ("/..", "/")];
        for (text, expected) in cases {
            let mut sut = at("/build");

            let result = sut.cd(target(text));

            assert_eq!(result, None, "cd {text}");
            assert_eq!(sut.current(), &known(expected), "cd {text}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_in_a_relative_start_stays_relative() {
        let mut sut = at("work");

        sut.cd(target("src"));

        assert_eq!(sut.current(), &known("work/src"));
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_with_an_unsupported_form_makes_the_directory_unknown() {
        let cases = [
            (Err(SkipReason::UnsupportedCd), SkipReason::UnsupportedCd),
            (Err(SkipReason::ParameterExpansion), SkipReason::ParameterExpansion),
            (target("-L"), SkipReason::UnsupportedCd),
            (target("~"), SkipReason::UnsupportedCd),
            (target("~user/x"), SkipReason::UnsupportedCd),
        ];
        for (input, expected) in cases {
            let mut sut = at("/build");

            let result = sut.cd(input.clone());

            assert_eq!(result, Some(expected), "cd {input:?}");
            assert_eq!(sut.current(), &Directory::Unknown, "cd {input:?}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_dash_swaps_with_the_previous_directory() {
        let mut sut = at("/build");
        sut.cd(target("a"));
        sut.cd(target("/b"));

        let first = sut.cd(target("-"));
        let after_first = sut.current().clone();
        let second = sut.cd(target("-"));

        assert_eq!((first, second), (None, None));
        assert_eq!(after_first, known("/build/a"));
        assert_eq!(sut.current(), &known("/b"));
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_dash_before_any_cd_is_unsupported() {
        let mut sut = at("/build");

        let result = sut.cd(target("-"));

        assert_eq!(result, Some(SkipReason::UnsupportedCd));
        assert_eq!(sut.current(), &Directory::Unknown);
    }

    // Requirements: input-shell-text
    #[test]
    fn cd_dash_restores_an_unknown_previous_directory() {
        let mut sut = at("/build");
        sut.cd(Err(SkipReason::ParameterExpansion));
        sut.cd(target("/abs"));

        let result = sut.cd(target("-"));

        assert_eq!(result, Some(SkipReason::UnsupportedCd));
        assert_eq!(sut.current(), &Directory::Unknown);
    }

    // Requirements: input-shell-text
    #[test]
    fn a_relative_cd_from_an_unknown_directory_stays_unknown_and_an_absolute_one_recovers() {
        let mut sut = at("/build");
        sut.cd(Err(SkipReason::ParameterExpansion));

        let relative = sut.cd(target("sub"));
        let after_relative = sut.current().clone();
        let absolute = sut.cd(target("/abs"));

        assert_eq!(relative, None);
        assert_eq!(after_relative, Directory::Unknown);
        assert_eq!(absolute, None);
        assert_eq!(sut.current(), &known("/abs"));
    }

    // Requirements: input-shell-text
    #[test]
    fn pushd_and_popd_nest() {
        let mut sut = at("/build");

        sut.pushd(target("a"));
        sut.pushd(target("/b"));
        let innermost = sut.current().clone();
        sut.popd();
        let middle = sut.current().clone();
        sut.popd();

        assert_eq!(innermost, known("/b"));
        assert_eq!(middle, known("/build/a"));
        assert_eq!(sut.current(), &known("/build"));
    }

    // Requirements: input-shell-text
    #[test]
    fn popd_with_nothing_below_goes_to_the_start_directory() {
        let mut sut = at("/build");
        sut.cd(target("/elsewhere"));

        sut.popd();

        assert_eq!(sut.current(), &known("/build"));
    }

    // Requirements: input-shell-text
    #[test]
    fn popd_with_nothing_below_makes_an_unknown_directory_known() {
        let mut sut = at("/build");
        sut.cd(Err(SkipReason::ParameterExpansion));

        sut.popd();

        assert_eq!(sut.current(), &known("/build"));
    }

    // Requirements: input-shell-text
    #[test]
    fn pushd_with_an_unsupported_form_makes_the_directory_unknown_without_pushing() {
        for input in ["-n", "+1", "~"] {
            let mut sut = at("/build");

            let result = sut.pushd(target(input));

            assert_eq!(result, Some(SkipReason::UnsupportedCd), "pushd {input}");
            assert_eq!(sut.current(), &Directory::Unknown, "pushd {input}");
            sut.popd();
            assert_eq!(sut.current(), &known("/build"), "popd after pushd {input}");
        }
    }

    // Requirements: input-shell-text
    #[test]
    fn pushd_with_an_unreadable_target_is_still_pushed() {
        let mut sut = at("/build");
        sut.cd(target("/work"));

        let result = sut.pushd(Err(SkipReason::ParameterExpansion));
        let inside = sut.current().clone();
        sut.popd();

        assert_eq!(result, Some(SkipReason::ParameterExpansion));
        assert_eq!(inside, Directory::Unknown);
        assert_eq!(sut.current(), &known("/work"));
    }

    // Requirements: input-shell-text
    #[test]
    fn a_relative_pushd_from_an_unknown_directory_is_unknown_and_popd_restores() {
        let mut sut = at("/build");
        sut.cd(Err(SkipReason::ParameterExpansion));

        sut.pushd(target("sub"));
        let inside = sut.current().clone();
        sut.popd();

        assert_eq!(inside, Directory::Unknown);
        assert_eq!(sut.current(), &Directory::Unknown);
    }

    // Requirements: input-shell-text
    #[test]
    fn lose_makes_the_directory_unknown_and_leaves_the_stack() {
        let mut sut = at("/build");
        sut.pushd(target("a"));

        sut.lose();
        let lost = sut.current().clone();
        sut.popd();

        assert_eq!(lost, Directory::Unknown);
        assert_eq!(sut.current(), &known("/build"));
    }

    // Requirements: input-shell-text
    #[test]
    fn pushd_and_popd_leave_the_previous_directory_alone() {
        let mut sut = at("/build");
        sut.cd(target("/a"));
        sut.pushd(target("/b"));
        sut.popd();

        sut.cd(target("-"));

        assert_eq!(sut.current(), &known("/build"));
    }
}
