// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::{Path, PathBuf};

/// Lexically normalizes a path by folding `.` and `..` components without
/// touching the filesystem. A `..` sequence cannot textually escape
/// the working directory (e.g. a prerequisite of `../../shared/foo.h`
/// resolving outside it must not pass the dependency-files scope check).
/// Symlinks are deliberately not resolved: that needs disk access and
/// would fail on directories the build has not created.
pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}
