//! Plugin host/guest errors.

use thiserror::Error;

/// Result alias for [`PluginError`].
pub type Result<T> = std::result::Result<T, PluginError>;

/// A guest error's structured detail object (`PluginError.details`).
pub type ErrorDetails = serde_json::Map<String, serde_json::Value>;

/// Failures from discovery, RPC, consent, or plugin adapters.
#[derive(Debug, Error)]
pub enum PluginError {
    /// Operator-facing error text with no structured code.
    #[error("{0}")]
    Message(String),
    /// Instance selection failed closed: missing, wrong plugin key, or ambiguous.
    ///
    /// Callers match this variant instead of the message text.
    #[error("{0}")]
    InstanceSelection(String),
    /// The request conflicts with library state (an alias owned by another
    /// plugin, a version installed with different content).
    #[error("{0}")]
    Conflict(String),
    /// A plugin, version, or row the request names does not exist.
    #[error("{0}")]
    NotFound(String),
    /// Backend or plugin transport is temporarily unreachable; retry the same
    /// idempotency key when the caller still holds consume-once material.
    #[error("unavailable: {message}")]
    Unavailable {
        /// Operator-facing explanation.
        message: String,
        /// The guest's structured detail object, when it sent one.
        details: Option<ErrorDetails>,
    },
    /// Filesystem or process I/O failure.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// JSON encode/decode failure on the RPC wire or grant file.
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    /// TOML decode failure (settings tables, legacy paths).
    #[error("toml: {0}")]
    Toml(#[from] toml::de::Error),
    /// Invalid or unsupported `plugin.toml` / package manifest.
    #[error(transparent)]
    Manifest(#[from] bookclerk_plugin_manifest::Error),
    /// Catch-all for otherwise unclassified failures.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
    /// The guest's backend asked it to slow down (ABI `rate_limited`);
    /// `retry_after` is how long it said, when it did.
    #[error("rate limited: {message}")]
    RateLimited {
        /// Operator-facing explanation (which backend, which call).
        message: String,
        /// How long the backend asked to be left alone, when it said.
        retry_after: Option<std::time::Duration>,
        /// The guest's structured detail object as it came
        /// (`retryAfterMs` included), when it sent one.
        details: Option<ErrorDetails>,
    },
    /// A single-keeper storefront refused an expired sign-in it was told
    /// another install keeps (ABI `unauthorized`, `details.reason =
    /// "refresh_kept_elsewhere"`): it did not refresh it at the store.
    #[error("unauthorized: {0}")]
    RefreshKeptElsewhere(String),
    /// Guest ABI error with a preserved wire `code` (including `unknown`).
    #[error("{code}: {message}")]
    Abi {
        /// Wire error code (`not_found`, `unknown`, …).
        code: String,
        /// Operator-facing explanation.
        message: String,
        /// The guest's structured detail object (`PluginError.details`), kept
        /// so a binding guest receives what the adapter produced; `None`
        /// when the error carried none.
        details: Option<ErrorDetails>,
    },
}

impl PluginError {
    /// Builds a [`PluginError::Message`] from any displayable string.
    ///
    /// # Arguments
    ///
    /// * `msg` - Operator-facing explanation; must not embed secrets.
    ///
    /// # Returns
    ///
    /// A message-only [`PluginError`].
    #[must_use]
    pub fn message(msg: impl Into<String>) -> Self {
        Self::Message(msg.into())
    }

    /// Builds a [`PluginError::Conflict`].
    #[must_use]
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::Conflict(msg.into())
    }

    /// Builds a structured unavailable error (lost RPC, timeout, incomplete reply).
    #[must_use]
    pub fn unavailable(msg: impl Into<String>) -> Self {
        Self::Unavailable {
            message: msg.into(),
            details: None,
        }
    }

    /// Instance id, plugin key, or alias cannot select exactly one instance.
    #[must_use]
    pub fn instance_selection(msg: impl Into<String>) -> Self {
        Self::InstanceSelection(msg.into())
    }

    /// True when spawn must stop instead of skipping this guest.
    #[must_use]
    pub fn is_instance_selection(&self) -> bool {
        matches!(self, Self::InstanceSelection(_))
    }

    /// Maps a guest ABI error, preserving [`unavailable`](Self::unavailable)
    /// so atomic retries can classify without string matching.
    #[must_use]
    pub fn from_abi(code: Option<&str>, message: impl Into<String>) -> Self {
        let message = message.into();
        match code {
            Some("unavailable") => Self::unavailable(message),
            Some(code) => Self::Abi {
                code: code.to_string(),
                message,
                details: None,
            },
            None => Self::message(message),
        }
    }

    /// Maps a guest ABI error like [`Self::from_abi`], keeping its `details`.
    ///
    /// # Arguments
    ///
    /// * `err` - The guest's error.
    ///
    /// # Returns
    ///
    /// [`Self::Unavailable`] for `unavailable`, otherwise [`Self::Abi`] with
    /// the wire code; both keep the message and details.
    #[must_use]
    pub fn from_abi_error(err: bookclerk_plugin_abi::PluginError) -> Self {
        if err.code == bookclerk_plugin_abi::PluginErrorCode::Unavailable {
            return Self::Unavailable {
                message: err.message,
                details: err.details,
            };
        }
        Self::Abi {
            code: err.wire_str().to_string(),
            message: err.message,
            details: err.details,
        }
    }

    /// True when an atomic-execute caller should retry the same operation id.
    ///
    /// Relies on the structured [`Self::Unavailable`] variant (guest ABI
    /// `unavailable`, RPC timeout, or a closed guest) rather than matching
    /// `D1 HTTP` strings: permanent 4xx from D1 is `internal` / `invalid_params`.
    #[must_use]
    pub fn is_ambiguous_transport(&self) -> bool {
        match self {
            Self::Unavailable { .. } => true,
            Self::Io(err) => matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::UnexpectedEof
            ),
            _ => false,
        }
    }
}

impl From<PluginError> for bookclerk_source::SourceError {
    fn from(err: PluginError) -> Self {
        bookclerk_source::SourceError::api(err.to_string())
    }
}

impl From<PluginError> for bookclerk_integrations::IntegrationError {
    fn from(err: PluginError) -> Self {
        match err {
            PluginError::RateLimited {
                message,
                retry_after,
                details: _,
            } => bookclerk_integrations::IntegrationError::RateLimited {
                message,
                retry_after,
            },
            PluginError::Unavailable {
                message,
                details: _,
            } => bookclerk_integrations::IntegrationError::Unavailable(message),
            other => bookclerk_integrations::IntegrationError::message(other.to_string()),
        }
    }
}
