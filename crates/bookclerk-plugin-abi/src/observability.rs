//! Checks on what an `observabilityDestination` handler answers.
//!
//! A plugin's reply is untrusted: [`outcome_after_reply`] turns it, or the
//! plugin's error, into the [`BatchDecision`] the host acts on, with every
//! message cut to [`MAX_OBSERVABILITY_MESSAGE_BYTES`] and every wait cut to
//! [`MAX_OBSERVABILITY_RETRY_AFTER_MS`]. The host never retries a partial
//! success, as the OTLP specification asks.

use std::time::Duration;

use crate::generated::ObservabilityOutcome;
use crate::limits::{MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_RETRY_AFTER_MS};
use crate::{PluginError, PluginErrorCode};

/// What the host does with a batch after one handler call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchDecision {
    /// Every record was taken; the batch is done.
    Delivered,
    /// The batch was taken but some records were refused for good; the
    /// batch is done.
    Partial {
        /// Records the platform refused, at most the batch's record count.
        rejected: u64,
        /// The platform's reason, cut to the message cap.
        message: String,
    },
    /// Send the batch again later.
    Retry {
        /// The wait the platform asked for, cut to the retry cap; `None`
        /// when it did not say and the host backs off on its own.
        after: Option<Duration>,
        /// Why, cut to the message cap.
        message: String,
    },
    /// The batch was refused for good; the batch is dropped.
    Failed {
        /// Why, cut to the message cap.
        message: String,
    },
}

/// Plugin error codes after which a batch is sent again.
const RETRIED_CODES: [PluginErrorCode; 4] = [
    PluginErrorCode::Unavailable,
    PluginErrorCode::RateLimited,
    PluginErrorCode::DeadlineExceeded,
    PluginErrorCode::Cancelled,
];

/// Decides what to do with a batch from one handler's reply.
///
/// # Arguments
///
/// * `reply` - What the handler answered, or the plugin's (or the call's)
///   error.
/// * `record_count` - Records in the batch, the most a partial success may
///   refuse.
///
/// # Returns
///
/// The decision, with messages and waits within the ABI's caps. A plugin
/// error is a retry when its code is `unavailable`, `rate_limited`
/// (honouring `details.retryAfterMs`), `deadline_exceeded` or `cancelled`,
/// and a failure otherwise.
#[must_use]
pub fn outcome_after_reply(
    reply: &Result<ObservabilityOutcome, PluginError>,
    record_count: u32,
) -> BatchDecision {
    match reply {
        Ok(ObservabilityOutcome::Ok) => BatchDecision::Delivered,
        Ok(ObservabilityOutcome::Partial(partial)) => BatchDecision::Partial {
            rejected: partial.rejected_records.min(u64::from(record_count)),
            message: cut(partial.message.as_deref().unwrap_or_default()),
        },
        Ok(ObservabilityOutcome::Retry(retry)) => BatchDecision::Retry {
            after: retry_after(retry.retry_after_ms.map(u64::from)),
            message: cut(retry.message.as_deref().unwrap_or_default()),
        },
        Ok(ObservabilityOutcome::Failed(message)) => BatchDecision::Failed {
            message: cut(message),
        },
        Err(err) if RETRIED_CODES.contains(&err.code) => BatchDecision::Retry {
            after: retry_after(
                err.retry_after()
                    .map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)),
            ),
            message: cut(&err.message),
        },
        Err(err) => BatchDecision::Failed {
            message: cut(&format!("{}: {}", err.code.as_str(), err.message)),
        },
    }
}

/// Decodes an `ObservabilityReply` from an unpacked Cap'n Proto message,
/// the form a destination's answer crosses the plugin boundary in.
///
/// # Arguments
///
/// * `bytes` - The message bytes.
///
/// # Returns
///
/// The handler's outcome, or its typed error.
///
/// # Errors
///
/// Returns the Cap'n Proto error the reader reports.
pub fn decode_observability_reply_bytes(
    bytes: &[u8],
) -> capnp::Result<Result<ObservabilityOutcome, PluginError>> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    crate::read_observability_reply(
        reader.get_root::<crate::plugin_capnp::observability_reply::Reader<'_>>()?,
    )
}

/// Encodes an `ObservabilityReply`, the inverse of
/// [`decode_observability_reply_bytes`].
///
/// # Arguments
///
/// * `reply` - The outcome or error to encode.
///
/// # Returns
///
/// The unpacked message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_observability_reply_bytes(
    reply: &Result<ObservabilityOutcome, PluginError>,
) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_observability_reply(
        message.init_root::<crate::plugin_capnp::observability_reply::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// A platform's requested wait, cut to the cap; `None` for none or zero.
fn retry_after(ms: Option<u64>) -> Option<Duration> {
    let ms = ms.filter(|ms| *ms > 0)?;
    Some(Duration::from_millis(
        ms.min(u64::from(MAX_OBSERVABILITY_RETRY_AFTER_MS)),
    ))
}

/// `text` cut to [`MAX_OBSERVABILITY_MESSAGE_BYTES`] on a character
/// boundary, with control characters other than spaces replaced, so a
/// plugin cannot forge log lines through its message.
fn cut(text: &str) -> String {
    let cap = usize::try_from(MAX_OBSERVABILITY_MESSAGE_BYTES).unwrap_or(usize::MAX);
    let mut out = String::with_capacity(text.len().min(cap));
    for ch in text.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if out.len() + ch.len_utf8() > cap {
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::{ObservabilityPartial, ObservabilityRetry};

    #[test]
    fn ok_and_failed_end_the_batch() {
        assert_eq!(
            outcome_after_reply(&Ok(ObservabilityOutcome::Ok), 3),
            BatchDecision::Delivered
        );
        assert_eq!(
            outcome_after_reply(&Ok(ObservabilityOutcome::Failed("bad\nkey".into())), 3),
            BatchDecision::Failed {
                message: "bad key".into()
            }
        );
    }

    #[test]
    fn a_partial_success_never_refuses_more_than_the_batch() {
        let reply = Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
            rejected_records: 99,
            message: Some("too old".into()),
        }));
        assert_eq!(
            outcome_after_reply(&reply, 4),
            BatchDecision::Partial {
                rejected: 4,
                message: "too old".into()
            }
        );
    }

    #[test]
    fn a_retry_wait_is_capped_and_zero_means_backoff() {
        let long = Ok(ObservabilityOutcome::Retry(ObservabilityRetry {
            retry_after_ms: Some(u32::MAX),
            message: None,
        }));
        assert_eq!(
            outcome_after_reply(&long, 1),
            BatchDecision::Retry {
                after: Some(Duration::from_millis(u64::from(
                    MAX_OBSERVABILITY_RETRY_AFTER_MS
                ))),
                message: String::new(),
            }
        );
        let unsaid = Ok(ObservabilityOutcome::Retry(ObservabilityRetry {
            retry_after_ms: Some(0),
            message: Some("busy".into()),
        }));
        assert_eq!(
            outcome_after_reply(&unsaid, 1),
            BatchDecision::Retry {
                after: None,
                message: "busy".into()
            }
        );
    }

    #[test]
    fn plugin_errors_retry_only_for_passing_trouble() {
        let busy = Err(PluginError::unavailable("down"));
        assert!(matches!(
            outcome_after_reply(&busy, 1),
            BatchDecision::Retry { .. }
        ));
        let refused = Err(PluginError::forbidden("no"));
        assert_eq!(
            outcome_after_reply(&refused, 1),
            BatchDecision::Failed {
                message: "forbidden: no".into()
            }
        );
        let missing = Err(PluginError::unsupported("traces"));
        assert!(matches!(
            outcome_after_reply(&missing, 1),
            BatchDecision::Failed { .. }
        ));
    }

    #[test]
    fn long_messages_are_cut_on_a_character_boundary() {
        let text = "é".repeat(2000);
        let BatchDecision::Failed { message } =
            outcome_after_reply(&Ok(ObservabilityOutcome::Failed(text)), 1)
        else {
            panic!("failed");
        };
        assert!(message.len() <= MAX_OBSERVABILITY_MESSAGE_BYTES as usize);
        assert!(message.chars().all(|c| c == 'é'));
    }
}
