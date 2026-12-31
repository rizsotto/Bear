// SPDX-License-Identifier: GPL-3.0-or-later

//! This module is responsible for formatting paths in the compiler calls.
//! The reason for this is to ensure that the paths are in a consistent format
//! when it comes to the output.
//!
//! The JSON compilation database
//! [format specification](https://clang.llvm.org/docs/JSONCompilationDatabase.html#format)
//! allows the `directory` attribute to be absolute or relative to the current working
//! directory. The `file`, `output` and `arguments` attributes are either absolute or
//! relative to the `directory` attribute.
//!
//! Four resolution strategies are available, selected per field via the
//! `entry.directory.path` and `entry.file.path` configuration (documented in `man/bear.1.md`):
//!
//! - `as-is`: return the path unchanged (no-op; the default).
//! - `absolute`: join with the base directory when relative, then normalize
//!   via `std::path::absolute()`. Does not require the path to exist on disk.
//! - `relative`: compute the path relative to the base directory. Returns
//!   `PathsCannotBeRelative` when the two paths share no common root (e.g.
//!   files on different Windows drive letters).
//! - `canonical`: join with the base directory when relative, then resolve
//!   symlinks and `.`/`..` via `Path::canonicalize()`,
//!   which requires every path component to exist on disk, then strip the
//!   Windows extended-length prefix (`\\?\`) that clangd rejects (issue #683).
//!
//! The `directory` field is formatted using itself as the base; the `file` and
//! `output` fields are resolved against the already-formatted directory. A
//! `directory` that fails to format drops the whole entry; a `file` or `output`
//! that fails falls back to its original path (see `EntryConverter` in
//! `converter.rs`).
//!
//! The source and output paths that reappear in the `arguments` attribute go
//! through the `file` resolver too, so an entry cannot disagree with itself
//! about a path. Paths embedded inside other flags (`-I../include` and its
//! kind) are left untransformed: rewriting them would require a flag-aware
//! path rewriter for every compiler, which is fragile and out of scope.

use crate::config::PathResolver;
use crate::path::{absolute_to, relative_to};
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FormatError {
    #[error("Path resolution failed: {0}")]
    Io(#[from] io::Error),
}

/// Function pointer for resolving a path. Parameters are `(base, path)`.
pub type ResolveFn = fn(&Path, &Path) -> Result<PathBuf, FormatError>;

/// Returns the resolver function for the given strategy.
pub fn resolver_for(strategy: PathResolver) -> ResolveFn {
    match strategy {
        PathResolver::AsIs => resolve_as_is,
        PathResolver::Canonical => resolve_canonical,
        PathResolver::Relative => resolve_relative,
        PathResolver::Absolute => resolve_absolute,
    }
}

fn resolve_as_is(_base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
    Ok(path.to_path_buf())
}

fn resolve_absolute(base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
    Ok(absolute_to(base_for(base, path), path)?)
}

fn resolve_canonical(base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
    Ok(strip_windows_extended_length_prefix(base_for(base, path).join(path).canonicalize()?))
}

fn resolve_relative(base: &Path, path: &Path) -> Result<PathBuf, FormatError> {
    Ok(relative_to(base, &base_for(base, path).join(path))?)
}

/// Strip the Windows extended-length path prefix (`\\?\`) if present.
///
/// On Windows, `Path::canonicalize()` returns paths with this prefix,
/// which tools like clangd do not understand. See GitHub issue #683.
fn strip_windows_extended_length_prefix(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") { PathBuf::from(stripped) } else { path }
}

/// The base a path joins to. The `directory` field is resolved with itself
/// as the base; a relative working directory is relative to the directory
/// Bear runs in, so joining it to itself would double it.
fn base_for<'a>(base: &'a Path, path: &Path) -> &'a Path {
    if path == base { Path::new("") } else { base }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PathResolver;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn test_path_resolver_as_is() {
        let resolve = resolver_for(PathResolver::AsIs);
        let base = PathBuf::from("/base");
        let path = PathBuf::from("some/path");

        let result = resolve(&base, &path).unwrap();
        assert_eq!(result, path);
    }

    #[test]
    fn test_path_resolver_absolute_with_temp_files() {
        let temp_dir = tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();

        // Create a test file
        let file_path = temp_path.join("test.txt");
        fs::write(&file_path, "test content").unwrap();

        let resolve = resolver_for(PathResolver::Absolute);
        let base = temp_path.clone();
        let relative_file = PathBuf::from("test.txt");

        let result = resolve(&base, &relative_file).unwrap();
        assert_eq!(result, file_path);
        assert!(result.is_absolute());
    }

    #[test]
    fn test_path_resolver_relative_with_temp_files() {
        let temp_dir = tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();

        // Create a test file
        let file_path = temp_path.join("test.txt");
        fs::write(&file_path, "test content").unwrap();

        let resolve = resolver_for(PathResolver::Relative);
        let result = resolve(&temp_path, &file_path).unwrap();
        assert_eq!(result, PathBuf::from("test.txt"));
    }

    #[test]
    fn test_relative_to_same_path_returns_curdir() {
        // Regression test for GitHub issue #692: the component walk over two
        // equal paths produces no remaining components and must yield "."
        // rather than an empty path (an empty field fails Entry::validate).
        let temp_dir = tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();

        let resolve = resolver_for(PathResolver::Relative);
        let via_resolver = resolve(&temp_path, &temp_path).unwrap();
        assert_eq!(via_resolver, PathBuf::from("."));
    }

    #[test]
    fn test_path_resolver_canonical_with_temp_files() {
        let temp_dir = tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();

        // Create a test file
        let file_path = temp_path.join("test.txt");
        fs::write(&file_path, "test content").unwrap();

        let resolve = resolver_for(PathResolver::Canonical);

        // Test with the full file path since canonicalize requires the file to exist
        let result = resolve(&temp_path, &file_path).unwrap();
        // On Windows, canonicalize() adds \\?\ prefix to temp_path (and thus file_path),
        // but the resolver strips it. Compare against the stripped expected path.
        let expected = strip_windows_extended_length_prefix(file_path);
        assert_eq!(result, expected);
        assert!(result.is_absolute());
    }

    // Requirements: output-path-format
    #[test]
    fn test_canonical_resolves_a_relative_path_against_the_base() {
        let temp_dir = tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();
        let file_path = temp_path.join("test.txt");
        fs::write(&file_path, "test content").unwrap();

        let result = resolver_for(PathResolver::Canonical)(&temp_path, Path::new("test.txt")).unwrap();

        assert_eq!(result, strip_windows_extended_length_prefix(file_path));
    }

    // Requirements: output-path-format
    #[test]
    fn test_a_relative_directory_resolved_against_itself_is_not_doubled() {
        // The `directory` field is resolved with itself as the base. A
        // relative working directory is relative to the directory Bear runs
        // in, which for unit tests is the crate root, where `src` exists.
        let directory = Path::new("src");
        let cases = [
            (PathResolver::Absolute, std::path::absolute(directory).unwrap()),
            (
                PathResolver::Canonical,
                strip_windows_extended_length_prefix(directory.canonicalize().unwrap()),
            ),
        ];

        for (resolver, expected) in cases {
            let result = resolver_for(resolver)(directory, directory).unwrap();

            assert_eq!(result, expected, "resolver: {resolver:?}");
        }
    }

    #[test]
    fn test_path_resolver_canonical_no_extended_length_prefix() {
        // Regression test for GitHub issue #683:
        // On Windows, Path::canonicalize() returns extended-length paths
        // with "\\?\" prefix that clangd does not understand.
        let temp_dir = tempdir().unwrap();
        let temp_path = temp_dir.path().canonicalize().unwrap();

        let file_path = temp_path.join("source.c");
        fs::write(&file_path, "int main() {}").unwrap();

        let resolve = resolver_for(PathResolver::Canonical);

        let result = resolve(&temp_path, &file_path).unwrap();
        let result_str = result.to_string_lossy();
        assert!(
            !result_str.starts_with(r"\\?\"),
            "Canonical path should not have extended-length prefix '\\\\?\\': {}",
            result_str
        );

        let dir_result = resolve(&temp_path, &temp_path).unwrap();
        let dir_str = dir_result.to_string_lossy();
        assert!(
            !dir_str.starts_with(r"\\?\"),
            "Canonical directory should not have extended-length prefix '\\\\?\\': {}",
            dir_str
        );
    }

    #[test]
    fn test_strip_windows_extended_length_prefix() {
        // Unit test for the strip function directly
        let normal = PathBuf::from("/tmp/foo/bar");
        assert_eq!(strip_windows_extended_length_prefix(normal.clone()), normal);

        let with_prefix = PathBuf::from(r"\\?\C:\Users\foo\bar");
        let stripped = strip_windows_extended_length_prefix(with_prefix);
        assert_eq!(stripped, PathBuf::from(r"C:\Users\foo\bar"));

        let unc_path = PathBuf::from(r"\\server\share\file");
        assert_eq!(strip_windows_extended_length_prefix(unc_path.clone()), unc_path);
    }
}
