// SPDX-License-Identifier: GPL-3.0-or-later

use super::formats::SerializationError;
use super::{WriterCreationError, WriterError};
use std::hash::{BuildHasher, Hasher};
use std::{fs, io, path};

/// An output file that is published all at once, or not at all.
///
/// Bear writes each output file of a run (the compilation database, the events file) as a
/// transaction. The content goes to a temporary file. Only the coordinator of the run knows
/// whether the run succeeded, so it alone decides: [`AtomicFile::commit`] publishes the file,
/// dropping the value rolls it back. Rollback is the default, so every early return on an
/// error leaves the previous output untouched and no temporary file behind.
///
/// The temporary file is created up front, so a destination that cannot be written fails
/// before the build runs.
///
/// Publishing is a rename, so the previous file survives any failure before it, including
/// signals that cannot be caught such as `SIGKILL`; the guarantee does not rely on signal
/// handling (only the cleanup does). `rename(2)` is atomic only when source and destination
/// share a filesystem, so the temporary file lives next to the output. Its name holds the
/// process id and a random part, so it never collides with the output, nor with the temporary
/// file of another Bear run, even one on another host or in a container that shares the
/// directory. A temporary file left behind by a killed run is not cleaned up. On Windows the
/// underlying `MoveFileEx`/`MOVEFILE_REPLACE_EXISTING` is not fully atomic under all
/// conditions, a platform limitation Bear accepts.
///
/// An output that exists and is not a regular file (`/dev/null`, a pipe) is written in place:
/// a rename would replace it with a regular file. Such an output, like a stream, has nothing
/// to commit.
///
/// The file handle goes to the writer of the content, which is consumed by its write. So the
/// handle is closed before the commit or the rollback, as Windows can not rename or remove an
/// open file.
pub struct AtomicFile {
    staged: Option<Staged>,
    warning: Option<String>,
}

struct Staged {
    temp_path: path::PathBuf,
    final_path: path::PathBuf,
}

impl AtomicFile {
    /// Creates the temporary file for `final_path` and returns it open for writing.
    pub(crate) fn create(final_path: &path::Path) -> Result<(Self, fs::File), WriterCreationError> {
        let error = |err| WriterCreationError::Io(final_path.to_path_buf(), err);

        // This is also where a directory as output fails: it can not be opened for writing.
        if fs::metadata(final_path).is_ok_and(|metadata| !metadata.is_file()) {
            let file = fs::OpenOptions::new().write(true).open(final_path).map_err(error)?;
            return Ok((Self::none(), file));
        }

        let directory = match final_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => path::Path::new("."),
        };

        // `create_new` neither reuses nor follows a file that is already at the name, so a taken
        // name gets a new random part. The permissions and the error are the ones `File::create`
        // gives.
        let mut attempts = 0;
        loop {
            let mut name = std::ffi::OsString::from(".");
            name.push(final_path.file_name().unwrap_or_default());
            name.push(format!(".{}.{:016x}.tmp", std::process::id(), random()));
            let temp_path = directory.join(name);

            let opened = intercept_supervisor::cleanup::track(&temp_path, || {
                fs::OpenOptions::new().write(true).create_new(true).open(&temp_path)
            });
            match opened {
                Ok(file) => {
                    let staged = Staged { temp_path, final_path: final_path.to_path_buf() };
                    return Ok((Self { staged: Some(staged), warning: None }, file));
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists && attempts < CREATE_RETRIES => {
                    attempts += 1;
                }
                Err(err) => return Err(error(err)),
            }
        }
    }

    /// An output with nothing to commit: a stream, or a file written in place.
    pub(crate) fn none() -> Self {
        Self { staged: None, warning: None }
    }

    /// Prints `warning` once the output is published. A run that rolls back
    /// has its own message, so the warning goes away with the file.
    pub(crate) fn warning(mut self, warning: Option<String>) -> Self {
        self.warning = warning;
        self
    }

    /// Publishes the content by renaming the temporary file to the final path.
    ///
    /// When the rename fails, the error references the final path (the likely cause), and the
    /// temporary file is kept for debugging.
    pub(crate) fn commit(mut self) -> Result<(), WriterError> {
        if let Some(Staged { temp_path, final_path }) = self.staged.take() {
            intercept_supervisor::cleanup::untrack(&temp_path, || fs::rename(&temp_path, &final_path))
                .map_err(|err| {
                    log::warn!("Kept the temporary file for debugging: {}", temp_path.display());
                    WriterError::Io(final_path, SerializationError::Io(err))
                })?;
        }
        if let Some(warning) = self.warning.take() {
            log::warn!("{warning}");
        }
        Ok(())
    }
}

const CREATE_RETRIES: u32 = 4;

/// 64 random bits from `std`: the keys of a `RandomState` are seeded by the OS, and differ for
/// each instance.
fn random() -> u64 {
    std::hash::RandomState::new().build_hasher().finish()
}

impl Drop for AtomicFile {
    fn drop(&mut self) {
        if let Some(staged) = self.staged.take() {
            intercept_supervisor::cleanup::untrack(&staged.temp_path, || {
                let _ = fs::remove_file(&staged.temp_path);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// The names in `dir`, to spot a leftover temporary file.
    fn entries(dir: &path::Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A path shaped like the temporary file of `final_path` in this process.
    fn other_temp_path(final_path: &path::Path) -> path::PathBuf {
        let name = final_path.file_name().unwrap().to_string_lossy();
        final_path.with_file_name(format!(".{name}.{}.{:016x}.tmp", std::process::id(), 0))
    }

    #[test]
    fn test_commit_publishes_the_content() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");

        let (sut, mut file) = AtomicFile::create(&final_path).unwrap();
        file.write_all(b"content").unwrap();
        drop(file);
        sut.commit().unwrap();

        assert_eq!(fs::read_to_string(&final_path).unwrap(), "content");
        assert_eq!(entries(dir.path()), vec!["output.json"]);
    }

    #[test]
    fn test_commit_replaces_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");
        fs::write(&final_path, "previous").unwrap();

        let (sut, mut file) = AtomicFile::create(&final_path).unwrap();
        file.write_all(b"content").unwrap();
        drop(file);
        sut.commit().unwrap();

        assert_eq!(fs::read_to_string(&final_path).unwrap(), "content");
    }

    #[cfg(unix)]
    #[test]
    fn test_commit_gives_the_permissions_of_a_created_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");
        let expected_path = dir.path().join("expected.json");
        fs::File::create(&expected_path).unwrap();

        let (sut, file) = AtomicFile::create(&final_path).unwrap();
        drop(file);
        sut.commit().unwrap();

        let mode = |path: &path::Path| fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode(&final_path), mode(&expected_path));
    }

    #[test]
    fn test_drop_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");
        fs::write(&final_path, "previous").unwrap();

        let (sut, mut file) = AtomicFile::create(&final_path).unwrap();
        file.write_all(b"content").unwrap();
        drop(file);
        drop(sut);

        assert_eq!(fs::read_to_string(&final_path).unwrap(), "previous");
        assert_eq!(entries(dir.path()), vec!["output.json"]);
    }

    #[test]
    fn test_temp_file_is_hidden_next_to_the_output() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");

        let (_sut, _file) = AtomicFile::create(&final_path).unwrap();

        let names = entries(dir.path());
        assert_eq!(names.len(), 1);
        let random = names[0]
            .strip_prefix(&format!(".output.json.{}.", std::process::id()))
            .and_then(|rest| rest.strip_suffix(".tmp"))
            .unwrap_or_else(|| panic!("unexpected name: {names:?}"));
        assert_eq!(random.len(), 16, "unexpected name: {names:?}");
        assert!(random.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn test_drop_removes_the_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");
        let (sut, file) = AtomicFile::create(&final_path).unwrap();
        drop(file);
        assert_eq!(entries(dir.path()).len(), 1);

        drop(sut);

        assert!(entries(dir.path()).is_empty());
    }

    #[test]
    fn test_existing_temp_file_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");
        let other_path = other_temp_path(&final_path);
        fs::write(&other_path, "another run").unwrap();

        let (sut, mut file) = AtomicFile::create(&final_path).unwrap();
        file.write_all(b"content").unwrap();
        drop(file);
        sut.commit().unwrap();

        assert_eq!(fs::read_to_string(&other_path).unwrap(), "another run");
        assert_eq!(fs::read_to_string(&final_path).unwrap(), "content");
        assert_eq!(entries(dir.path()).len(), 2);
    }

    #[test]
    fn test_two_staged_files_for_one_output_do_not_collide() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");

        let (first, _first_file) = AtomicFile::create(&final_path).unwrap();
        let (second, _second_file) = AtomicFile::create(&final_path).unwrap();

        assert_eq!(entries(dir.path()).len(), 2);
        drop((first, second));
        assert!(entries(dir.path()).is_empty());
    }

    #[test]
    fn test_output_named_like_a_temp_file_survives_a_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.tmp");
        fs::write(&final_path, "previous").unwrap();

        let (sut, file) = AtomicFile::create(&final_path).unwrap();
        drop(file);
        drop(sut);

        assert_eq!(fs::read_to_string(&final_path).unwrap(), "previous");
    }

    #[cfg(unix)]
    #[test]
    fn test_special_file_is_written_in_place() {
        // Only create and drop: a commit gone wrong would replace /dev/null when run as root.
        let final_path = path::Path::new("/dev/null");

        let (sut, mut file) = AtomicFile::create(final_path).unwrap();
        file.write_all(b"content").unwrap();
        let staged =
            entries(path::Path::new("/dev")).into_iter().filter(|name| name.starts_with(".null.")).count();
        drop(file);
        drop(sut);

        assert_eq!(staged, 0, "no temporary file may be staged next to /dev/null");
        assert!(std::os::unix::fs::FileTypeExt::is_char_device(
            &fs::metadata(final_path).unwrap().file_type()
        ));
    }

    #[test]
    fn test_create_fails_on_missing_directory() {
        let final_path = path::Path::new("/nonexistent/directory/output.json");

        let result = AtomicFile::create(final_path);

        match result {
            Err(WriterCreationError::Io(path, _)) => assert_eq!(path, final_path),
            _ => panic!("Expected WriterCreationError::Io"),
        }
    }

    #[test]
    fn test_failed_commit_keeps_the_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("output.json");
        let (output, file) = AtomicFile::create(&final_path).unwrap();
        let temp_path = dir.path().join(&entries(dir.path())[0]);
        drop(file);
        // Renaming a file over a non-empty directory fails even for root.
        fs::create_dir(&final_path).unwrap();
        fs::write(final_path.join("sentinel"), "untouched").unwrap();

        let result = output.commit();

        match result {
            Err(WriterError::Io(path, _)) => assert_eq!(path, final_path),
            Ok(()) => panic!("Expected the commit to fail"),
        }
        assert!(temp_path.exists());
        assert_eq!(fs::read_to_string(final_path.join("sentinel")).unwrap(), "untouched");
    }
}
