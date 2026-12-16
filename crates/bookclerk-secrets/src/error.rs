//! The error type of the key and sealing code.
//!
//! [`KeyError`] has exactly the variants of `bookclerk_library::LibraryError`
//! that this code produces, with the same messages, and the library converts
//! it variant for variant (`From<KeyError> for LibraryError`), so a failure
//! reads and classifies the same as before the code moved here. Inside this
//! crate it is also named [`LibraryError`] so the moved modules keep their
//! `crate::error::{LibraryError, Result}` imports.

use thiserror::Error;

/// Failures from the master key, sealing, hashing and the database credential.
///
/// Messages never carry key bytes, plaintext or passwords; they name the
/// file, format or step that failed.
#[derive(Debug, Error)]
pub enum KeyError {
    /// Configuration load or validation failure.
    #[error("config error: {0}")]
    Config(#[from] bookclerk_config::ConfigError),

    /// Filesystem or other I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The request or stored document failed validation.
    #[error("{0}")]
    Invalid(String),

    /// Catch-all for otherwise unclassified failures.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// The name the moved modules use for [`KeyError`].
pub use KeyError as LibraryError;

/// Result alias for [`KeyError`].
pub type Result<T> = std::result::Result<T, KeyError>;
