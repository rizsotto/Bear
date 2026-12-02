// SPDX-License-Identifier: GPL-3.0-or-later

//! The `Reporter` trait that agents use to send an execution to the
//! collector, the error type of a failed report, and the factory that builds
//! the socket-based reporter.

use crate::Execution;
use crate::wire::{Address, SocketReporter};
use thiserror::Error;

/// Trait for reporting intercepted executions to a remote collector.
pub trait Reporter {
    /// Sends an execution to the remote collector.
    ///
    /// The execution is serialized and sent to the remote collector.
    fn report(&self, execution: Execution) -> Result<(), ReporterError>;
}

/// Errors that can occur while reporting events.
#[derive(Error, Debug)]
pub enum ReporterError {
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Network error: {0}")]
    Network(#[from] std::io::Error),
}

/// Factory for creating reporter instances.
pub struct ReporterFactory;

impl ReporterFactory {
    /// Creates a new socket-based reporter for the given collector address.
    ///
    /// The created reporter is not connected yet; it only stores the destination address.
    pub fn create(address: Address) -> SocketReporter {
        SocketReporter::new(address)
    }
}
