//! Checks on what an `observabilityDestination` handler answers.
//!
//! A plugin's reply is untrusted: [`outcome_after_reply`] turns it, or the
//! plugin's error, into the [`BatchDecision`] the host acts on, with every
//! message cut to [`MAX_OBSERVABILITY_MESSAGE_BYTES`] and every wait cut to
//! [`MAX_OBSERVABILITY_RETRY_AFTER_MS`]. The host never retries a partial
//! success, as the OTLP specification asks.

use std::time::Duration;

use crate::generated::{
    ObservabilityHotReply, ObservabilityHotTable, ObservabilityOutcome, ObservabilityRows,
};
use crate::limits::{
    MAX_OBSERVABILITY_HOT_ROWS_BYTES, MAX_OBSERVABILITY_HOT_SKIP_KEYS,
    MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_QUERY_COLUMNS,
    MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS, MAX_OBSERVABILITY_QUERY_REPLY_BYTES,
    MAX_OBSERVABILITY_QUERY_ROWS, MAX_OBSERVABILITY_RETRY_AFTER_MS,
};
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

/// Longest column name a query answer may carry, in UTF-8 bytes.
pub const MAX_OBSERVABILITY_QUERY_COLUMN_BYTES: usize = 256;

/// One scalar cell of a checked query answer.
#[derive(Debug, Clone, PartialEq)]
pub enum QueryCell {
    /// SQL `NULL`.
    Null,
    /// A boolean.
    Bool(bool),
    /// A finite number.
    Number(serde_json::Number),
    /// Text, with control characters other than tab and newline replaced.
    Text(String),
}

/// A query answer after the host's checks: every row has one scalar cell
/// per column.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedQueryRows {
    /// Column names in result order, each 1 to
    /// [`MAX_OBSERVABILITY_QUERY_COLUMN_BYTES`] bytes without control
    /// characters.
    pub columns: Vec<String>,
    /// The rows, at most the requested `max_rows`.
    pub rows: Vec<Vec<QueryCell>>,
    /// Whether the store left rows out, or the host cut the answer to
    /// `max_rows`.
    pub truncated: bool,
    /// The entries of the query's `pagedOutKeys` whose files the store left
    /// out, spelled like a skip key. The plugin says so: an entry the
    /// query did not send means nothing.
    pub omitted_keys: Vec<String>,
}

/// Why a store's query answer was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueryReplyError {
    /// More columns than the ABI allows, or none.
    #[error("the answer has {0} columns; 1 to {MAX_OBSERVABILITY_QUERY_COLUMNS} are allowed")]
    Columns(usize),
    /// A column name is empty, too long or holds a control character.
    #[error("column {0} has an unusable name")]
    ColumnName(usize),
    /// The rows body is larger than the ABI allows.
    #[error("the rows are {0} bytes; at most {MAX_OBSERVABILITY_QUERY_REPLY_BYTES} are allowed")]
    TooLarge(usize),
    /// The rows body is not a JSON array of arrays of scalars.
    #[error("the rows are not a JSON array of arrays of scalars")]
    Shape,
    /// A row has a different number of cells than there are columns.
    #[error("row {0} does not have one cell per column")]
    Width(usize),
    /// More omitted keys than a query may carry, or one no query carries.
    #[error("the answer's omitted keys are unusable")]
    OmittedKeys,
}

/// Checks what a store answered to a query before the host shows it.
///
/// # Arguments
///
/// * `rows` - The plugin's answer.
/// * `max_rows` - The `maxRows` the host asked for; rows past it are
///   dropped and the answer marked truncated.
///
/// # Returns
///
/// The columns and rows as scalars, with text cleaned of control
/// characters so a stored log line cannot forge terminal output.
///
/// # Errors
///
/// Returns [`QueryReplyError`] when the answer breaks the ABI's shape or
/// size limits.
pub fn checked_query_rows(
    rows: &ObservabilityRows,
    max_rows: u32,
) -> Result<CheckedQueryRows, QueryReplyError> {
    let column_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_COLUMNS).unwrap_or(usize::MAX);
    if rows.columns.is_empty() || rows.columns.len() > column_cap {
        return Err(QueryReplyError::Columns(rows.columns.len()));
    }
    for (i, name) in rows.columns.iter().enumerate() {
        if name.is_empty()
            || name.len() > MAX_OBSERVABILITY_QUERY_COLUMN_BYTES
            || name.chars().any(char::is_control)
        {
            return Err(QueryReplyError::ColumnName(i));
        }
    }
    let byte_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_REPLY_BYTES).unwrap_or(usize::MAX);
    if rows.rows.len() > byte_cap {
        return Err(QueryReplyError::TooLarge(rows.rows.len()));
    }
    let parsed: Vec<Vec<serde_json::Value>> =
        serde_json::from_slice(&rows.rows).map_err(|_| QueryReplyError::Shape)?;
    let omitted_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS).unwrap_or(0);
    if rows.omitted_keys.len() > omitted_cap || !rows.omitted_keys.iter().all(|k| key_is_usable(k))
    {
        return Err(QueryReplyError::OmittedKeys);
    }
    let row_cap = usize::try_from(max_rows.min(MAX_OBSERVABILITY_QUERY_ROWS)).unwrap_or(0);
    let truncated = rows.truncated || parsed.len() > row_cap;
    let mut out = Vec::with_capacity(parsed.len().min(row_cap));
    for (i, row) in parsed.into_iter().take(row_cap).enumerate() {
        if row.len() != rows.columns.len() {
            return Err(QueryReplyError::Width(i));
        }
        let cells = row
            .into_iter()
            .map(|value| match value {
                serde_json::Value::Null => Ok(QueryCell::Null),
                serde_json::Value::Bool(b) => Ok(QueryCell::Bool(b)),
                serde_json::Value::Number(n) => Ok(QueryCell::Number(n)),
                serde_json::Value::String(text) => Ok(QueryCell::Text(clean_cell(&text))),
                serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
                    Err(QueryReplyError::Shape)
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        out.push(cells);
    }
    Ok(CheckedQueryRows {
        columns: rows.columns.clone(),
        rows: out,
        truncated,
        omitted_keys: rows.omitted_keys.clone(),
    })
}

/// The tables a local store keeps, as `hotRows` names them.
pub const OBSERVABILITY_STORE_TABLES: [&str; 4] = ["logs", "spans", "metrics", "data_points"];

/// The event name of every log record in a `dataPoints` batch: one record
/// is one custom data point, its time the point's, its attributes
/// `bookclerk.plugin`, `bookclerk.dataset`, `index1`, `blob1` onwards,
/// `double1` onwards and `_sample_interval`.
pub const DATA_POINT_EVENT: &str = crate::plugin_capnp::OBSERVABILITY_DATA_POINT_EVENT;

/// How a store's `invalid_params` message starts when it cannot read the
/// `extraRows` another replica handed over. The host then asks again
/// without them and names the replicas that sent them partial.
pub const EXTRA_ROWS_REFUSED: &str = crate::plugin_capnp::OBSERVABILITY_EXTRA_ROWS_REFUSED;

/// The skip-key prefix that names files a replica writes after it
/// answered `hotRows`: `after:<writer as 16 hex digits>-<sequence>` asks
/// the reader to skip that writer's unmerged files with this sequence or
/// a later one, which hold rows the answer already carries. Among the keys
/// of a `pagedOutFiles` answer it names those files as the ones the
/// replica wrote its rows to.
pub const HOT_ROWS_AFTER_PREFIX: &str = crate::plugin_capnp::OBSERVABILITY_HOT_ROWS_AFTER;

/// Longest key one `hotRows` answer may name, in bytes.
pub const MAX_OBSERVABILITY_HOT_SKIP_KEY_BYTES: usize = 1024;

/// A `hotRows` answer after the host's checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckedHotRows {
    /// The store's rows in memory, at most one entry per kept table.
    Rows {
        /// One Parquet file per table, each beginning and ending with the
        /// Parquet magic `PAR1`.
        tables: Vec<ObservabilityHotTable>,
        /// File keys the asking store skips: visible ASCII (no space,
        /// quote or backslash), 1 to [`MAX_OBSERVABILITY_HOT_SKIP_KEY_BYTES`]
        /// bytes each.
        skip_keys: Vec<String>,
    },
    /// The store wrote its rows to its files instead.
    PagedOut {
        /// The files it wrote them to, spelled like `skip_keys`; empty when
        /// the store did not name them.
        keys: Vec<String>,
    },
}

/// Why a `hotRows` answer was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotRowsError {
    /// The store answered with an error.
    #[error("the store could not answer: {0}")]
    Store(String),
    /// A table the store does not keep, or one named twice.
    #[error("the answer names table `{0}` that is not one of logs, spans and metrics, or twice")]
    Table(String),
    /// A table's bytes are not a Parquet file.
    #[error("the rows of `{0}` are not a Parquet file")]
    NotParquet(String),
    /// More bytes, Parquet and keys together, than were asked for.
    #[error("the answer holds {0} bytes, more than were asked for")]
    TooLarge(usize),
    /// Too many keys, to skip or of files written.
    #[error("the answer names {0} keys; at most {MAX_OBSERVABILITY_HOT_SKIP_KEYS} are allowed")]
    SkipKeys(usize),
    /// A key, to skip or of a file written, that is empty, too long, not visible ASCII (a space
    /// counts as not), or holds a quote or backslash.
    #[error("key {0} is unusable")]
    SkipKey(usize),
}

/// Checks what a store answered to `hotRows`, both as its host reads the
/// plugin's reply and as the asking node reads it off the link.
///
/// # Arguments
///
/// * `reply` - The answer.
/// * `max_bytes` - The `maxBytes` that was asked for; capped at
///   [`MAX_OBSERVABILITY_HOT_ROWS_BYTES`].
///
/// # Errors
///
/// Returns [`HotRowsError`] when the answer is an error or breaks the
/// ABI's shape or size limits.
pub fn checked_hot_rows(
    reply: ObservabilityHotReply,
    max_bytes: u32,
) -> Result<CheckedHotRows, HotRowsError> {
    let cap = usize::try_from(max_bytes.min(MAX_OBSERVABILITY_HOT_ROWS_BYTES)).unwrap_or(0);
    let rows = match reply {
        ObservabilityHotReply::PagedOut => {
            return Ok(CheckedHotRows::PagedOut { keys: Vec::new() });
        }
        ObservabilityHotReply::PagedOutFiles(files) => {
            // The query that names them carries them for every replica, so
            // they fit the share each was given.
            let total = checked_keys(&files.keys)?;
            if total > cap {
                return Err(HotRowsError::TooLarge(total));
            }
            return Ok(CheckedHotRows::PagedOut { keys: files.keys });
        }
        ObservabilityHotReply::Err(err) => {
            return Err(HotRowsError::Store(cut_message(&err.message)));
        }
        ObservabilityHotReply::Rows(rows) => rows,
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut total = 0usize;
    for table in &rows.tables {
        if !OBSERVABILITY_STORE_TABLES.contains(&table.table.as_str())
            || seen.contains(&table.table.as_str())
        {
            return Err(HotRowsError::Table(cut_message(&table.table)));
        }
        seen.push(table.table.as_str());
        let magic = b"PAR1";
        if table.parquet.len() < 8
            || !table.parquet.starts_with(magic)
            || !table.parquet.ends_with(magic)
        {
            return Err(HotRowsError::NotParquet(table.table.clone()));
        }
        total = total.saturating_add(table.parquet.len());
    }
    total = total.saturating_add(checked_keys(&rows.skip_keys)?);
    // The keys travel with the rows, so they count against the same cap.
    if total > cap {
        return Err(HotRowsError::TooLarge(total));
    }
    Ok(CheckedHotRows::Rows {
        tables: rows.tables,
        skip_keys: rows.skip_keys,
    })
}

/// Checks the keys one `hotRows` answer names.
///
/// # Returns
///
/// Their bytes together.
///
/// # Errors
///
/// [`HotRowsError::SkipKeys`] for more than [`MAX_OBSERVABILITY_HOT_SKIP_KEYS`],
/// [`HotRowsError::SkipKey`] for an unusable one.
fn checked_keys(keys: &[String]) -> Result<usize, HotRowsError> {
    let key_cap = usize::try_from(MAX_OBSERVABILITY_HOT_SKIP_KEYS).unwrap_or(0);
    if keys.len() > key_cap {
        return Err(HotRowsError::SkipKeys(keys.len()));
    }
    if let Some(bad) = keys.iter().position(|key| !key_is_usable(key)) {
        return Err(HotRowsError::SkipKey(bad));
    }
    Ok(keys.iter().map(String::len).fold(0, usize::saturating_add))
}

/// Whether `key` is 1 to [`MAX_OBSERVABILITY_HOT_SKIP_KEY_BYTES`] visible
/// ASCII bytes with no quote or backslash, so it takes its own length in
/// the JSON message that carries it between nodes.
fn key_is_usable(key: &str) -> bool {
    (1..=MAX_OBSERVABILITY_HOT_SKIP_KEY_BYTES).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

/// Reads a `hotRows` answer as one node sends it to another (its JSON
/// form) and checks it: the `observability_hot_rows` fuzz target.
///
/// # Errors
///
/// Returns [`HotRowsError::Store`] for bytes that are not an answer, and
/// what [`checked_hot_rows`] refuses.
pub fn parse_hot_rows_json(bytes: &[u8], max_bytes: u32) -> Result<CheckedHotRows, HotRowsError> {
    let reply: ObservabilityHotReply = serde_json::from_slice(bytes)
        .map_err(|_| HotRowsError::Store("the answer is not a hotRows reply".into()))?;
    checked_hot_rows(reply, max_bytes)
}

/// `text` cut to [`MAX_OBSERVABILITY_MESSAGE_BYTES`] on a character
/// boundary, with control characters replaced.
fn cut_message(text: &str) -> String {
    let cap = usize::try_from(MAX_OBSERVABILITY_MESSAGE_BYTES).unwrap_or(0);
    let mut out = String::new();
    for ch in clean_cell(text).chars() {
        if out.len() + ch.len_utf8() > cap {
            break;
        }
        out.push(if ch == '\n' || ch == '\t' { ' ' } else { ch });
    }
    out
}

/// `text` with control characters other than tab and newline replaced by
/// U+FFFD.
fn clean_cell(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_control() && ch != '\t' && ch != '\n' {
                '\u{fffd}'
            } else {
                ch
            }
        })
        .collect()
}

/// Decodes an `ObservabilityQueryReply` message, as the host reads what a
/// store answered: the decoding half of the `observability_query_reply`
/// fuzz target.
///
/// # Arguments
///
/// * `bytes` - The message bytes.
///
/// # Returns
///
/// The store's rows, or its typed error.
///
/// # Errors
///
/// Returns the Cap'n Proto error the reader reports.
pub fn decode_observability_query_reply_bytes(
    bytes: &[u8],
) -> capnp::Result<Result<ObservabilityRows, PluginError>> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    crate::read_observability_query_reply(
        reader.get_root::<crate::plugin_capnp::observability_query_reply::Reader<'_>>()?,
    )
}

/// Encodes an `ObservabilityQueryReply`, the inverse of
/// [`decode_observability_query_reply_bytes`].
///
/// # Arguments
///
/// * `reply` - The rows or error to encode.
///
/// # Returns
///
/// The unpacked message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_observability_query_reply_bytes(
    reply: &Result<ObservabilityRows, PluginError>,
) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_observability_query_reply(
        message.init_root::<crate::plugin_capnp::observability_query_reply::Builder<'_>>(),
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

    /// Rows with `columns` and the JSON `body`.
    fn rows(columns: &[&str], body: &str) -> ObservabilityRows {
        ObservabilityRows {
            columns: columns.iter().map(|c| (*c).to_string()).collect(),
            rows: body.as_bytes().to_vec(),
            truncated: false,
            omitted_keys: Vec::new(),
        }
    }

    #[test]
    fn query_rows_are_checked_and_cleaned() {
        let checked = checked_query_rows(
            &rows(
                &["level", "n", "ok", "body"],
                r#"[["INFO",1,true,"a\u001b[31mb"],[null,2.5,false,"x\ty"]]"#,
            ),
            10,
        )
        .expect("valid");
        assert_eq!(checked.rows.len(), 2);
        assert!(!checked.truncated);
        assert_eq!(checked.rows[0][3], QueryCell::Text("a\u{fffd}[31mb".into()));
        assert_eq!(checked.rows[1][3], QueryCell::Text("x\ty".into()));
        assert_eq!(checked.rows[1][0], QueryCell::Null);

        let cut = checked_query_rows(&rows(&["n"], "[[1],[2],[3]]"), 2).expect("valid");
        assert_eq!(cut.rows.len(), 2);
        assert!(cut.truncated);
    }

    #[test]
    fn malformed_query_rows_are_refused() {
        for (columns, body, want) in [
            (&[][..], "[]", QueryReplyError::Columns(0)),
            (&[""][..], "[]", QueryReplyError::ColumnName(0)),
            (&["a\u{7}"][..], "[]", QueryReplyError::ColumnName(0)),
            (&["a"][..], "{}", QueryReplyError::Shape),
            (&["a"][..], "[[[1]]]", QueryReplyError::Shape),
            (&["a"][..], r#"[[{"k":1}]]"#, QueryReplyError::Shape),
            (&["a", "b"][..], "[[1]]", QueryReplyError::Width(0)),
        ] {
            assert_eq!(
                checked_query_rows(&rows(columns, body), 10),
                Err(want),
                "{body}"
            );
        }
        let wide: Vec<String> = (0..=MAX_OBSERVABILITY_QUERY_COLUMNS)
            .map(|i| format!("c{i}"))
            .collect();
        let wide: Vec<&str> = wide.iter().map(String::as_str).collect();
        assert!(matches!(
            checked_query_rows(&rows(&wide, "[]"), 1),
            Err(QueryReplyError::Columns(_))
        ));
        let mut big = rows(&["a"], "[]");
        big.rows = vec![b' '; MAX_OBSERVABILITY_QUERY_REPLY_BYTES as usize + 1];
        assert!(matches!(
            checked_query_rows(&big, 1),
            Err(QueryReplyError::TooLarge(_))
        ));
    }

    #[test]
    fn omitted_keys_are_bounded_and_kept() {
        let with = |keys: Vec<String>| ObservabilityRows {
            omitted_keys: keys,
            ..rows(&["n"], "[[1]]")
        };
        let checked = checked_query_rows(&with(vec!["after:0a-1".into()]), 1).expect("valid");
        assert_eq!(checked.omitted_keys, ["after:0a-1"]);
        for keys in [vec!["k".to_string(); 513], vec!["a b".to_string()]] {
            assert_eq!(
                checked_query_rows(&with(keys), 1),
                Err(QueryReplyError::OmittedKeys)
            );
        }
    }

    #[test]
    fn query_replies_round_trip_through_bytes() {
        let ok: Result<ObservabilityRows, PluginError> = Ok(ObservabilityRows {
            omitted_keys: vec!["k".into()],
            ..rows(&["a"], "[[1]]")
        });
        let bytes = encode_observability_query_reply_bytes(&ok).expect("encode");
        assert_eq!(
            decode_observability_query_reply_bytes(&bytes).expect("decode"),
            ok
        );
        let err: Result<ObservabilityRows, PluginError> =
            Err(PluginError::invalid_params("bad sql"));
        let bytes = encode_observability_query_reply_bytes(&err).expect("encode");
        assert_eq!(
            decode_observability_query_reply_bytes(&bytes).expect("decode"),
            err
        );
    }

    #[test]
    fn hot_rows_answers_are_checked() {
        use crate::generated::{ObservabilityHotRows, ObservabilityPagedOutFiles};
        let parquet = b"PAR1....PAR1".to_vec();
        let table = |name: &str| ObservabilityHotTable {
            table: name.into(),
            parquet: parquet.clone(),
        };
        let rows = |tables: Vec<ObservabilityHotTable>, skip_keys: Vec<String>| {
            ObservabilityHotReply::Rows(ObservabilityHotRows { tables, skip_keys })
        };
        let ok = checked_hot_rows(
            rows(vec![table("logs"), table("spans")], vec!["k".into()]),
            100,
        )
        .expect("ok");
        assert!(matches!(ok, CheckedHotRows::Rows { ref tables, .. } if tables.len() == 2));
        assert_eq!(
            checked_hot_rows(ObservabilityHotReply::PagedOut, 0),
            Ok(CheckedHotRows::PagedOut { keys: vec![] })
        );
        let paged = |keys: Vec<String>| {
            ObservabilityHotReply::PagedOutFiles(ObservabilityPagedOutFiles { keys })
        };
        assert_eq!(
            checked_hot_rows(paged(vec!["after:0a-1".into()]), 10),
            Ok(CheckedHotRows::PagedOut {
                keys: vec!["after:0a-1".into()]
            })
        );
        assert_eq!(
            checked_hot_rows(paged(vec!["after:0a-1".into()]), 9),
            Err(HotRowsError::TooLarge(10))
        );
        assert_eq!(
            checked_hot_rows(paged(vec!["k".into(); 17]), 100),
            Err(HotRowsError::SkipKeys(17))
        );
        assert_eq!(
            checked_hot_rows(paged(vec!["k".into(), "a b".into()]), 100),
            Err(HotRowsError::SkipKey(1))
        );
        let cases = [
            (rows(vec![table("users")], vec![]), "users"),
            (rows(vec![table("logs"), table("logs")], vec![]), "logs"),
        ];
        for (reply, name) in cases {
            assert_eq!(
                checked_hot_rows(reply, 100),
                Err(HotRowsError::Table(name.into()))
            );
        }
        let mut bad = table("metrics");
        bad.parquet = b"nope".to_vec();
        assert!(matches!(
            checked_hot_rows(rows(vec![bad], vec![]), 100),
            Err(HotRowsError::NotParquet(_))
        ));
        assert_eq!(
            checked_hot_rows(rows(vec![table("logs")], vec![]), 4),
            Err(HotRowsError::TooLarge(12))
        );
        // The keys count against the cap too.
        assert!(checked_hot_rows(rows(vec![table("logs")], vec![]), 12).is_ok());
        assert_eq!(
            checked_hot_rows(rows(vec![table("logs")], vec!["k".into()]), 12),
            Err(HotRowsError::TooLarge(13))
        );
        assert_eq!(
            checked_hot_rows(rows(vec![], vec!["k".into(); 17]), 100),
            Err(HotRowsError::SkipKeys(17))
        );
        for key in ["", "a b", "\u{7}", "a\"b", "a\\b"] {
            assert_eq!(
                checked_hot_rows(rows(vec![], vec![key.into()]), 100),
                Err(HotRowsError::SkipKey(0))
            );
        }
        let err = checked_hot_rows(
            ObservabilityHotReply::Err(PluginError::unavailable("bucket\ndown")),
            100,
        );
        assert_eq!(err, Err(HotRowsError::Store("bucket down".into())));
        let json = serde_json::to_vec(&rows(vec![table("logs")], vec![])).expect("json");
        assert!(parse_hot_rows_json(&json, 100).is_ok());
        assert!(parse_hot_rows_json(b"[]", 100).is_err());
    }
}
