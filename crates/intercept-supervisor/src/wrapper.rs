// SPDX-License-Identifier: GPL-3.0-or-later

//! Wrapper configuration management for Bear interception.
//!
//! This module provides structures and utilities for managing wrapper executable
//! configurations, including serialization and deserialization of executable mappings.

/// The filename used for wrapper configuration files.
pub const CONFIG_FILENAME: &str = "wrappers.cfg";

/// The directory name used for wrapper executables in the current working directory.
pub(crate) const WRAPPER_DIR_NAME: &str = ".bear";

use crate::cleanup;
use intercept::wire::Address;
use std::collections::HashMap;
use std::fmt::Display;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// A managed directory that is created in the current working directory
/// and cleaned up when dropped.
///
/// Unlike `TempDir`, this uses a deterministic path (`.bear/` in cwd) which
/// is essential for autotools-style builds where `configure` caches compiler
/// paths that must remain valid across multiple Bear invocations.
struct ManagedDirectory {
    path: PathBuf,
}

impl ManagedDirectory {
    /// Creates a new managed directory at `.bear/` in the specified working directory.
    ///
    /// If the directory already exists, it is deleted first to ensure a clean state.
    /// This is important because we need fresh wrapper executables for each Bear run.
    ///
    /// # Arguments
    ///
    /// * `working_dir` - The directory where `.bear/` will be created (typically from context)
    pub fn create(working_dir: &Path) -> Result<Self, std::io::Error> {
        let path = working_dir.join(WRAPPER_DIR_NAME);

        // Remove existing directory if present (clean slate for each run)
        if path.exists() {
            std::fs::remove_dir_all(&path)?;
        }

        // Create fresh directory
        cleanup::track(&path, || std::fs::create_dir_all(&path))?;

        Ok(Self { path })
    }

    /// Returns the path to the managed directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ManagedDirectory {
    fn drop(&mut self) {
        // A failed removal in drop has no caller to report to.
        cleanup::untrack(&self.path, || {
            let _ = std::fs::remove_dir_all(&self.path);
        });
    }
}

/// Configuration structure for wrapper executables.
///
/// This structure contains the mapping from wrapper executable names to their
/// corresponding real executable paths, as well as the address of the collector
/// where intercepted events should be reported.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WrapperConfig {
    /// Map from wrapper executable name to the real executable path
    pub executables: HashMap<String, PathBuf>,
    /// The address of the collector to report intercepted events to
    pub collector_address: Address,
}

impl WrapperConfig {
    /// Creates a new wrapper configuration with the specified collector address.
    pub fn new(collector_address: Address) -> Self {
        Self { executables: HashMap::new(), collector_address }
    }

    /// Adds an executable mapping to the configuration.
    ///
    /// On Windows, the key is normalized to lowercase with `.exe` stripped,
    /// so that lookup is case-insensitive and extension-agnostic.
    pub(crate) fn add_executable(&mut self, name: String, path: PathBuf) {
        self.executables.insert(normalize_executable_key(&name), path);
    }

    /// Gets the real executable path for a given wrapper name.
    ///
    /// The lookup key is normalized the same way as in `add_executable`,
    /// so on Windows "cl", "cl.exe", and "CL.EXE" all match.
    pub fn get_executable(&self, name: &str) -> Option<&PathBuf> {
        self.executables.get(&normalize_executable_key(name))
    }
}

/// Normalizes an executable name for use as a HashMap key.
///
/// On Windows, executable lookup is case-insensitive and the `.exe` extension
/// is optional. This function lowercases the name and strips `.exe` so that
/// "cl", "cl.exe", and "CL.EXE" all produce the same key.
///
/// On non-Windows platforms, the name is returned unchanged.
fn normalize_executable_key(name: &str) -> String {
    #[cfg(windows)]
    {
        let lower = name.to_ascii_lowercase();
        lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
    }
    #[cfg(not(windows))]
    {
        name.to_string()
    }
}

/// Reader for wrapper configurations.
///
/// Handles deserialization of wrapper configurations from various input sources.
pub struct WrapperConfigReader;

impl WrapperConfigReader {
    /// Reads wrapper configuration from any source implementing `Read`.
    pub fn read<R: Read>(reader: R) -> Result<WrapperConfig, ConfigError> {
        let buf_reader = BufReader::new(reader);
        serde_json::from_reader(buf_reader).map_err(ConfigError::Json)
    }

    /// Reads wrapper configuration from a file path.
    pub fn read_from_file<P: AsRef<Path>>(path: P) -> Result<WrapperConfig, ConfigError> {
        let file = std::fs::File::open(path.as_ref()).map_err(ConfigError::Io)?;
        Self::read(file)
    }
}

/// Writer for wrapper configurations.
///
/// Handles serialization of wrapper configurations to various output destinations.
struct WrapperConfigWriter;

impl WrapperConfigWriter {
    /// Writes wrapper configuration to any destination implementing `Write`.
    pub fn write<W: Write>(config: &WrapperConfig, writer: W) -> Result<(), ConfigError> {
        let buf_writer = BufWriter::new(writer);
        serde_json::to_writer_pretty(buf_writer, config).map_err(ConfigError::Json)
    }

    /// Writes wrapper configuration to a file path.
    pub fn write_to_file<P: AsRef<Path>>(config: &WrapperConfig, path: P) -> Result<(), ConfigError> {
        let file = std::fs::File::create(path.as_ref()).map_err(ConfigError::Io)?;
        Self::write(config, file)
    }
}

/// Builder for creating wrapper directories with executable links and configuration.
///
/// This type acts as a builder that collects executable mappings and creates
/// the necessary directory structure, hard links (or file copies on Windows), and configuration file.
/// It owns and manages the wrapper directory (`.bear/` in the current working directory).
///
/// The use of a deterministic directory path is essential for autotools-style builds
/// where `./configure` caches compiler paths. Using a random temporary directory
/// would break subsequent `make` invocations because the cached paths would no longer exist.
pub struct WrapperDirectoryBuilder {
    wrapper_executable_path: PathBuf,
    wrapper_dir: ManagedDirectory,
    config: WrapperConfig,
}

impl WrapperDirectoryBuilder {
    /// Creates a wrapper directory at `.bear/` in the specified working directory.
    ///
    /// This creates a deterministic directory path that persists across Bear invocations,
    /// which is essential for autotools-style builds. The directory is cleaned up when
    /// Bear exits, but the path remains consistent so cached compiler paths remain valid.
    ///
    /// # Arguments
    ///
    /// * `wrapper_executable_path` - Path to the wrapper executable to link/copy
    /// * `working_dir` - The directory where `.bear/` will be created (typically `context.current_directory`)
    /// * `collector_address` - The address of the collector to report intercepted events to
    pub fn create(
        wrapper_executable_path: &Path,
        working_dir: &Path,
        collector_address: Address,
    ) -> Result<Self, WrapperDirectoryError> {
        let wrapper_dir =
            ManagedDirectory::create(working_dir).map_err(WrapperDirectoryError::DirCreation)?;

        Ok(Self {
            wrapper_executable_path: wrapper_executable_path.to_path_buf(),
            wrapper_dir,
            config: WrapperConfig::new(collector_address),
        })
    }

    /// The real executable already registered under this file name, if any.
    pub fn registered(&self, name: &str) -> Option<&PathBuf> {
        self.config.get_executable(name)
    }

    /// Registers an executable to be wrapped.
    ///
    /// This method checks for filename uniqueness and creates the hard link (or file copy on Windows) immediately.
    /// Returns the path to the wrapper executable on success, or an error if link creation fails.
    pub fn register_executable(
        &mut self,
        executable_path: PathBuf,
    ) -> Result<PathBuf, WrapperDirectoryError> {
        let executable_name = executable_path
            .file_name()
            .ok_or_else(|| WrapperDirectoryError::InvalidExecutablePath(executable_path.clone()))?
            .to_string_lossy()
            .to_string();

        // Check for filename uniqueness (uses normalized key on Windows)
        if self.config.get_executable(&executable_name).is_some() {
            // Same executable is already registered, return existing wrapper path.
            // Use the original executable_name (not normalized) to match the file on disk.
            return Ok(self.wrapper_dir.path().join(&executable_name));
        }

        // Create hard link immediately (or copy on Windows/when hard link fails)
        let wrapper_path = self.wrapper_dir.path().join(&executable_name);
        #[cfg(windows)]
        std::fs::copy(&self.wrapper_executable_path, &wrapper_path)
            .map(|_| ())
            .map_err(WrapperDirectoryError::LinkCreation)?;
        #[cfg(not(windows))]
        // Try hard link first, fall back to copy if it fails (e.g., in containers with overlay fs)
        if let Err(hard_link_error) = std::fs::hard_link(&self.wrapper_executable_path, &wrapper_path) {
            log::debug!("Hard link failed ({}), falling back to copy", hard_link_error);
            std::fs::copy(&self.wrapper_executable_path, &wrapper_path)
                .map(|_| ())
                .map_err(WrapperDirectoryError::LinkCreation)?;
        }

        // Register the mapping
        self.config.add_executable(executable_name.clone(), executable_path);

        Ok(wrapper_path)
    }

    /// Finalizes the wrapper directory by writing the configuration file and returns an immutable WrapperDirectory.
    pub fn build(self) -> Result<WrapperDirectory, WrapperDirectoryError> {
        let config_path = self.wrapper_dir.path().join(CONFIG_FILENAME);
        WrapperConfigWriter::write_to_file(&self.config, &config_path)
            .map_err(WrapperDirectoryError::ConfigWrite)?;

        let wrapper_directory = WrapperDirectory { wrapper_dir: self.wrapper_dir, _config: self.config };

        log::info!("{}", wrapper_directory);

        Ok(wrapper_directory)
    }
}

/// Immutable wrapper directory after build.
pub struct WrapperDirectory {
    wrapper_dir: ManagedDirectory,
    _config: WrapperConfig,
}

impl WrapperDirectory {
    /// Gets the path to the wrapper directory.
    pub fn path(&self) -> &Path {
        self.wrapper_dir.path()
    }

    /// Gets the wrapper config.
    ///
    /// Used by tests in this crate and in `bear`. Not `#[cfg(test)]`-gated
    /// because the gate would only apply when `intercept` itself is compiled
    /// for test, leaving it unavailable to `bear`'s tests across the crate
    /// boundary.
    pub fn config(&self) -> &WrapperConfig {
        &self._config
    }
}

impl Display for WrapperDirectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Set up wrapper directory: {}", self.wrapper_dir.path().display())?;
        if self._config.executables.is_empty() {
            write!(f, "   No wrappers configured")
        } else {
            writeln!(f, "   Set up wrappers as:")?;
            for (name, path) in self._config.executables.iter() {
                writeln!(f, "     {} -> {}", name, path.display())?;
            }
            Ok(())
        }
    }
}

/// Errors that can occur during wrapper directory operations.
#[derive(Error, Debug)]
pub enum WrapperDirectoryError {
    #[error("Invalid executable path: {0}")]
    InvalidExecutablePath(PathBuf),
    #[error("Failed to create wrapper executable: {0}")]
    LinkCreation(#[from] std::io::Error),
    #[error("Failed to write configuration file: {0}")]
    ConfigWrite(#[from] ConfigError),
    #[error("Failed to create wrapper directory: {0}")]
    DirCreation(std::io::Error),
}

/// Errors that can occur during wrapper configuration operations.
#[derive(Error, Debug)]
pub enum ConfigError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Cursor;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use tempfile::TempDir;

    fn address() -> Address {
        Address::Tcp(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 8080))
    }

    #[test]
    fn test_managed_directory_is_tracked_until_dropped() {
        let temp = tempfile::tempdir().unwrap();

        let sut = ManagedDirectory::create(temp.path()).unwrap();
        let path = sut.path().to_path_buf();
        let tracked_while_alive = cleanup::is_tracked(&path);
        drop(sut);

        assert!(tracked_while_alive);
        assert!(!cleanup::is_tracked(&path));
        assert!(!path.exists());
    }
    #[test]
    fn test_wrapper_config_new() {
        let config = WrapperConfig::new(address());

        assert!(config.executables.is_empty());
        assert_eq!(config.collector_address, address());
    }

    #[test]
    fn test_wrapper_config_add_executable() {
        let config = {
            let mut builder = WrapperConfig::new(address());
            builder.add_executable("gcc".to_string(), PathBuf::from("/usr/bin/gcc"));
            builder
        };

        assert_eq!(config.executables.len(), 1);
        assert_eq!(config.get_executable("gcc"), Some(&PathBuf::from("/usr/bin/gcc")));
    }

    #[test]
    fn test_wrapper_config_get_executable() {
        let config = {
            let mut builder = WrapperConfig::new(address());
            builder.add_executable("gcc".to_string(), PathBuf::from("/usr/bin/gcc"));
            builder.add_executable("g++".to_string(), PathBuf::from("/usr/bin/g++"));
            builder
        };

        assert_eq!(config.get_executable("gcc"), Some(&PathBuf::from("/usr/bin/gcc")));
        assert_eq!(config.get_executable("g++"), Some(&PathBuf::from("/usr/bin/g++")));
        assert_eq!(config.get_executable("clang"), None);
    }

    // U5: normalize_key lowercases and strips .exe on Windows
    // Requirements: interception-wrapper-mechanism
    #[cfg(windows)]
    #[test]
    fn test_wrapper_config_get_executable_windows_case_insensitive() {
        let config = {
            let mut builder = WrapperConfig::new(address());
            builder.add_executable("cl.exe".to_string(), PathBuf::from(r"C:\VS\cl.exe"));
            builder
        };

        // All casing/extension variants should resolve to the same entry
        assert_eq!(config.get_executable("cl"), Some(&PathBuf::from(r"C:\VS\cl.exe")));
        assert_eq!(config.get_executable("cl.exe"), Some(&PathBuf::from(r"C:\VS\cl.exe")));
        assert_eq!(config.get_executable("cl.EXE"), Some(&PathBuf::from(r"C:\VS\cl.exe")));
        assert_eq!(config.get_executable("CL.EXE"), Some(&PathBuf::from(r"C:\VS\cl.exe")));
    }

    // U6: normalize_key is identity on non-Windows (exact match only)
    #[cfg(not(windows))]
    #[test]
    fn test_wrapper_config_get_executable_unix_exact_match_only() {
        let config = {
            let mut builder = WrapperConfig::new(address());
            builder.add_executable("gcc".to_string(), PathBuf::from("/usr/bin/gcc"));
            builder
        };

        assert_eq!(config.get_executable("gcc"), Some(&PathBuf::from("/usr/bin/gcc")));
        assert_eq!(config.get_executable("GCC"), None);
        assert_eq!(config.get_executable("gcc.exe"), None);
    }

    // U10: Duplicate detection works across normalized keys on Windows
    #[cfg(windows)]
    #[test]
    fn test_wrapper_config_duplicate_detection_across_normalized_keys() {
        let temp_dir = TempDir::new().unwrap();
        let wrapper_path = {
            let file = temp_dir.path().join("wrapper.exe");
            std::fs::write(&file, "wrapper").unwrap();
            file
        };

        let mut builder = WrapperDirectoryBuilder::create(&wrapper_path, temp_dir.path(), address()).unwrap();

        // Register "cl.exe"
        builder.register_executable(PathBuf::from(r"C:\VS\cl.exe")).unwrap();
        // Register "cl.EXE" - should be treated as duplicate after normalization
        builder.register_executable(PathBuf::from(r"C:\Other\cl.EXE")).unwrap();

        // Only one entry should exist in the config (de-duped via normalized key)
        let config = builder.build().unwrap();
        assert_eq!(config.config().executables.len(), 1, "cl.EXE should be de-duped against cl.exe");
        // The stored path should be from the first registration
        assert_eq!(config.config().get_executable("cl"), Some(&PathBuf::from(r"C:\VS\cl.exe")));
    }

    #[test]
    fn test_wrapper_config_reader_write_roundtrip() {
        let original_config = {
            let mut builder = WrapperConfig::new(address());
            builder.add_executable("gcc".to_string(), PathBuf::from("/usr/bin/gcc"));
            builder.add_executable("g++".to_string(), PathBuf::from("/usr/bin/g++"));
            builder
        };

        // Write to memory buffer
        let buffer = {
            let mut writer = Vec::new();
            WrapperConfigWriter::write(&original_config, &mut writer).unwrap();
            writer
        };

        // Read back from memory buffer
        let read_config = {
            let cursor = Cursor::new(buffer);
            WrapperConfigReader::read(cursor).unwrap()
        };

        assert_eq!(original_config, read_config);
    }

    #[cfg(unix)]
    #[test]
    fn test_wrapper_config_roundtrip_with_unix_address() {
        let original_config =
            WrapperConfig::new(Address::Unix(PathBuf::from("/run/user/1000/bear-1a2b3c4d/sock")));
        let mut buffer = Vec::new();
        WrapperConfigWriter::write(&original_config, &mut buffer).unwrap();

        let result = WrapperConfigReader::read(Cursor::new(buffer)).unwrap();

        assert_eq!(result, original_config);
    }

    #[test]
    fn test_wrapper_config_file_operations() {
        let original_config = {
            let mut builder = WrapperConfig::new(address());
            builder.add_executable("gcc".to_string(), PathBuf::from("/usr/bin/gcc"));
            builder.add_executable("clang".to_string(), PathBuf::from("/usr/bin/clang"));
            builder
        };

        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join(CONFIG_FILENAME);

        // Write to file
        WrapperConfigWriter::write_to_file(&original_config, &config_path).unwrap();
        assert!(config_path.exists());

        // Read from file
        let read_config = WrapperConfigReader::read_from_file(&config_path).unwrap();
        assert_eq!(original_config, read_config);
    }

    #[test]
    fn test_wrapper_config_reader_invalid_json() {
        let invalid_json = b"{ invalid json }";
        let cursor = Cursor::new(invalid_json);
        let result = WrapperConfigReader::read(cursor);
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), ConfigError::Json(_)));
    }

    #[test]
    fn test_wrapper_config_reader_missing_file() {
        let temp_dir = TempDir::new().unwrap();
        let nonexistent_path = temp_dir.path().join("nonexistent.json");

        let result = WrapperConfigReader::read_from_file(&nonexistent_path);
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), ConfigError::Io(_)));
    }

    #[test]
    fn test_managed_directory_creation() {
        let temp_dir = TempDir::new().unwrap();

        let managed_dir = ManagedDirectory::create(temp_dir.path()).unwrap();

        // Verify directory exists
        assert!(managed_dir.path().exists());
        assert!(managed_dir.path().ends_with(WRAPPER_DIR_NAME));
    }

    #[test]
    fn test_managed_directory_cleanup_on_drop() {
        let temp_dir = TempDir::new().unwrap();

        let path;
        {
            let managed_dir = ManagedDirectory::create(temp_dir.path()).unwrap();
            path = managed_dir.path().to_path_buf();
            assert!(path.exists());
        }
        // After drop, directory should be cleaned up
        assert!(!path.exists());
    }

    #[test]
    fn test_managed_directory_replaces_existing() {
        let temp_dir = TempDir::new().unwrap();

        // Create first managed directory and add a file
        let managed_dir1 = ManagedDirectory::create(temp_dir.path()).unwrap();
        let test_file = managed_dir1.path().join("test_file.txt");
        std::fs::write(&test_file, "test content").unwrap();
        assert!(test_file.exists());

        // Drop the first directory (but pretend we didn't clean up)
        let path = managed_dir1.path().to_path_buf();
        std::mem::forget(managed_dir1); // Simulate crash - don't run drop

        // Verify the directory and file still exist (since we skipped drop)
        assert!(path.exists());
        assert!(test_file.exists());

        // Create second managed directory in the SAME working directory - should replace existing
        let managed_dir2 = ManagedDirectory::create(temp_dir.path()).unwrap();
        assert_eq!(managed_dir2.path(), path);

        // Old file should be gone (directory was replaced with a fresh one)
        assert!(!test_file.exists());
        // But the directory itself should exist (freshly created)
        assert!(managed_dir2.path().exists());
    }

    #[test]
    fn test_wrapper_directory_builder() {
        let temp_dir = TempDir::new().unwrap();

        let wrapper_dir = {
            let wrapper_path = {
                let file = temp_dir.path().join("wrapper");
                std::fs::write(&file, "#!/bin/sh\necho wrapper").unwrap();
                file
            };
            let mut builder =
                WrapperDirectoryBuilder::create(&wrapper_path, temp_dir.path(), address()).unwrap();
            builder.register_executable(PathBuf::from("/usr/bin/gcc")).unwrap();
            builder.register_executable(PathBuf::from("/usr/bin/g++")).unwrap();
            builder.build().unwrap()
        };

        // Verify links were created
        assert!(wrapper_dir.path().join("gcc").exists());
        assert!(wrapper_dir.path().join("g++").exists());

        // Verify wrapper directory is in .bear
        assert!(wrapper_dir.path().ends_with(WRAPPER_DIR_NAME));

        // Finalize and check config file
        let config_path = wrapper_dir.path().join(CONFIG_FILENAME);
        assert!(config_path.exists(), "Config file should exist at {:?}", config_path);

        assert_eq!(wrapper_dir.config().executables.len(), 2);
        assert!(wrapper_dir.config().get_executable("gcc").is_some());
        assert!(wrapper_dir.config().get_executable("g++").is_some());

        // Reading back the config file content, is matching with the config attribute
        let wrapper_config = WrapperConfigReader::read_from_file(&config_path).unwrap();
        assert_eq!(wrapper_config, wrapper_dir.config().clone());
    }

    #[test]
    fn test_wrapper_directory_duplicate_names() {
        let temp_dir = TempDir::new().unwrap();
        let wrapper_path = {
            let file = temp_dir.path().join("wrapper");
            std::fs::write(&file, "#!/bin/sh\necho wrapper").unwrap();
            file
        };

        let mut builder = WrapperDirectoryBuilder::create(&wrapper_path, temp_dir.path(), address()).unwrap();

        // Register first executable
        let gcc_wrapper = builder.register_executable(PathBuf::from("/usr/bin/gcc")).unwrap();

        // Try to register different executable with same name - should fail
        let result = builder.register_executable(PathBuf::from("/usr/local/bin/gcc"));
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), gcc_wrapper);
    }

    #[test]
    fn test_wrapper_directory_same_executable_twice() {
        let temp_dir = TempDir::new().unwrap();
        let wrapper_path = {
            let file = temp_dir.path().join("wrapper");
            std::fs::write(&file, "#!/bin/sh\necho wrapper").unwrap();
            file
        };

        let mut builder = WrapperDirectoryBuilder::create(&wrapper_path, temp_dir.path(), address()).unwrap();

        // Register same executable twice - should be OK
        let gcc_path = PathBuf::from("/usr/bin/gcc");
        let wrapper_path1 = builder.register_executable(gcc_path.clone()).unwrap();
        let wrapper_path2 = builder.register_executable(gcc_path).unwrap(); // Should not error
        assert_eq!(wrapper_path1, wrapper_path2); // Should return same wrapper path

        let wrapper_dir = builder.build().unwrap();
        assert_eq!(wrapper_dir.config().executables.len(), 1); // Should only have one entry
    }
}
