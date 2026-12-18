// SPDX-License-Identifier: GPL-3.0-or-later

use std::io;
use std::path::{Component, Path, PathBuf, absolute};

/// Lexically normalizes a path by folding `.` and `..` components without
/// touching the filesystem. A `..` sequence cannot textually escape
/// the working directory (e.g. a prerequisite of `../../shared/foo.h`
/// resolving outside it must not pass the dependency-files scope check).
/// Symlinks are deliberately not resolved: that needs disk access and
/// would fail on directories the build has not created.
pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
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

/// Makes a path absolute, taking a relative path as relative to `root`.
/// Does not require the path to exist.
pub(crate) fn absolute_to(root: &Path, path: &Path) -> io::Result<PathBuf> {
    absolute(root.join(path))
}

/// Computes `path` relative to `root`, both taken relative to the current
/// working directory when not absolute. Fails when the two share no common
/// root (e.g. different Windows drive letters).
pub(crate) fn relative_to(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let root = absolute(root)?;
    let path = absolute(path)?;

    let common = root.components().zip(path.components()).take_while(|(a, b)| a == b).count();

    let mut result: PathBuf = root.components().skip(common).map(|_| Component::ParentDir).collect();
    for component in path.components().skip(common) {
        match component {
            Component::Normal(_) | Component::ParentDir => result.push(component),
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} can't be relative to {}", path.display(), root.display()),
                ));
            }
        }
    }

    // An empty path is not a valid JSON compilation database value
    // (issue #692), so equal paths give the "same directory" form.
    if result.as_os_str().is_empty() {
        result.push(Component::CurDir);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env::current_dir;

    fn cwd() -> PathBuf {
        current_dir().unwrap()
    }

    #[test]
    fn test_lexical_normalize() {
        let cases = [
            ("a/./b", "a/b"),
            ("a/b/..", "a"),
            ("a/b/../../c", "c"),
            ("../a", "../a"),
            ("a/../..", ".."),
            ("./a/", "a"),
            ("", ""),
        ];

        for (input, expected) in cases {
            let result = lexical_normalize(Path::new(input));

            assert_eq!(result, PathBuf::from(expected), "input: {input:?}");
        }
    }

    #[test]
    fn test_lexical_normalize_keeps_an_absolute_root() {
        let root = cwd();

        let result = lexical_normalize(&root.join("a/./b/../c"));

        assert_eq!(result, root.join("a").join("c"));
    }

    #[test]
    fn test_absolute_to() {
        let root = cwd().join("root");
        let cases = [
            (root.clone(), PathBuf::from("file.c"), root.join("file.c")),
            (root.clone(), cwd().join("other/file.c"), cwd().join("other/file.c")),
            (PathBuf::new(), PathBuf::from("file.c"), cwd().join("file.c")),
            (PathBuf::from("rel"), PathBuf::from("file.c"), cwd().join("rel/file.c")),
        ];

        for (root, path, expected) in cases {
            let result = absolute_to(&root, &path).unwrap();

            assert_eq!(result, expected, "root: {root:?}, path: {path:?}");
        }
    }

    #[test]
    fn test_relative_to() {
        let base = cwd();
        let cases = [
            ("root", "root/file.c", "file.c"),
            ("root", "root/sub/file.c", "sub/file.c"),
            ("root", "other/file.c", "../other/file.c"),
            ("root/sub", "root/file.c", "../file.c"),
            ("root/a/b", "root/c/d/file.c", "../../c/d/file.c"),
            ("root/sub", "root", ".."),
            ("root", "root", "."),
        ];

        for (root, path, expected) in cases {
            let result = relative_to(&base.join(root), &base.join(path)).unwrap();

            assert_eq!(result, PathBuf::from(expected), "root: {root:?}, path: {path:?}");
        }
    }

    #[test]
    fn test_relative_to_with_relative_paths() {
        let result = relative_to(Path::new("./some/root"), Path::new("./some/path/file.txt")).unwrap();

        assert_eq!(result, PathBuf::from("../path/file.txt"));
    }

    #[test]
    fn test_relative_to_same_path_returns_curdir() {
        // Regression test for GitHub issue #692.
        let root = cwd();

        let result = relative_to(&root, &root).unwrap();

        assert_eq!(result, PathBuf::from("."));
    }

    #[cfg(windows)]
    #[test]
    fn test_relative_to_fails_across_drives() {
        let result = relative_to(Path::new(r"C:\a"), Path::new(r"D:\b"));

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn test_relative_to_keeps_dot_dot_after_a_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("root");
        let target = temp.path().canonicalize().unwrap().join("elsewhere/deep");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.parent().unwrap().join("x.c"), "").unwrap();
        std::fs::write(root.join("x.c"), "").unwrap();
        std::os::unix::fs::symlink(&target, root.join("link")).unwrap();
        let path = root.join("link/../x.c");

        let result = relative_to(&root, &path).unwrap();

        assert_eq!(
            root.join(&result).canonicalize().unwrap(),
            path.canonicalize().unwrap(),
            "result: {result:?}"
        );
    }
}
