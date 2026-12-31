// SPDX-License-Identifier: GPL-3.0-or-later

//! This module defines the configuration of the application.
//!
//! The configuration is either loaded from a file or used with default
//! values, which are defined in the code. The configuration exposes the main
//! logical steps that the application will follow.
//!
//! The configuration file syntax is based on the YAML format.
//! The default configuration file name is `bear.yml`.
//!
//! The configuration file location is searched in the following order:
//! 1. The current working directory, then each directory above it up to
//!    the file system root
//! 2. The local configuration directory of the user
//! 3. The configuration directory of the user
//! 4. The local configuration directory of the application
//! 5. The configuration directory of the application
//!
//! Relative paths in the file start from the directory that holds it, or
//! from `base` when that is set. A file in a user configuration directory
//! has no such directory and needs `base` for relative paths.
//!
//! ```yaml
//! schema: 5
//!
//! intercept:
//!   mode: wrapper
//!
//! recognize:
//!   - match: /usr/local/bin/cc
//!     as: gcc
//!
//! filter:
//!   tools:
//!     exclude: [nvcc]
//!   duplicates: [file, directory]
//!   missing_sources: drop
//!
//! entry:
//!   directory:
//!     path: canonical
//!   file:
//!     path: canonical
//!   arguments:
//!     write_as: arguments
//!   output:
//!     include: true
//! ```
//!
//! ```yaml
//! schema: 5
//!
//! intercept:
//!   mode: preload
//!   socket:
//!     dir: /run/build
//!     access: all
//! ```

// Re-Export the types and the loader module content.
pub use loader::{ConfigError, Loader, Mark, Origins};
pub use render::{effective, starter};
pub(crate) use source_rule::SourceRule;
pub use types::*;
mod keys;
mod loader;
mod render;
#[cfg(test)]
mod schema_tests;
mod source_rule;
mod types;
mod validation;
