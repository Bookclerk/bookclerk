//! Encoded size of an execute reply, counted while its parts arrive.
//!
//! The byte caps of a reply are caps on its encoding
//! ([`crate::encoded_statement_result_bytes`],
//! [`crate::encoded_execute_reply_bytes`]). A reader that passes rows on
//! without keeping them cannot encode the whole, so [`ReplySizeMeter`] works
//! the same sizes out from the parts. The layout is fixed: a one-segment
//! message is its segment table, the root pointer and the structs, lists and
//! blobs below it, each in whole words, so every size is a sum over the
//! parts.

use capnp::traits::HasStructSize;

use crate::db_execute::{DbColumn, DbRow, DbTiming};
use crate::db_value::DbValue;
use crate::plugin_capnp::{
    db_column, db_row, db_timing, db_value, execute_reply, statement_result,
};

/// Bytes per Cap'n Proto word.
const WORD: u64 = 8;

/// Words before the root struct of a standalone message: the segment table
/// and the root pointer.
const MESSAGE_WORDS: u64 = 2;

/// Words of the tag in front of a list of structs.
const LIST_TAG_WORDS: u64 = 1;

/// Words of one struct: its data and pointer sections.
fn struct_words<T: HasStructSize>() -> u64 {
    let size = T::STRUCT_SIZE;
    u64::from(size.data).saturating_add(u64::from(size.pointers))
}

/// Words `bytes` bytes of blob take.
fn blob_words(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX).div_ceil(WORD)
}

/// Words a text of `text` takes, its NUL terminator included.
fn text_words(text: &str) -> u64 {
    blob_words(text.len().saturating_add(1))
}

/// Words one row adds to its statement.
fn row_words(row: &DbRow) -> u64 {
    let base = struct_words::<db_row::Builder<'_>>().saturating_add(LIST_TAG_WORDS);
    row.values.iter().fold(base, |sum, cell| {
        let blob = match cell {
            DbValue::Text(text) => text_words(text),
            DbValue::Bytes(bytes) => blob_words(bytes.len()),
            DbValue::Null(_) | DbValue::Boolean(_) | DbValue::Int64(_) | DbValue::Float64(_) => 0,
        };
        sum.saturating_add(struct_words::<db_value::Builder<'_>>())
            .saturating_add(blob)
    })
}

/// Words of a statement result with `columns` and no rows.
fn statement_words(columns: &[DbColumn]) -> u64 {
    let base = struct_words::<statement_result::Builder<'_>>()
        .saturating_add(LIST_TAG_WORDS)
        .saturating_add(LIST_TAG_WORDS);
    columns.iter().fold(base, |sum, column| {
        sum.saturating_add(struct_words::<db_column::Builder<'_>>())
            .saturating_add(text_words(&column.name))
    })
}

/// Counts the encoded size of an execute reply fed to it part by part: the
/// operation id, each statement's columns and rows, then the timing.
///
/// After every part the sizes are those of the reply made of the parts so
/// far (with an empty timing until [`Self::end`]), exactly as the encoders
/// would measure it. A size never shrinks as parts are added, so a size
/// past a cap means the whole reply is past it too.
#[derive(Debug, Clone)]
pub struct ReplySizeMeter {
    /// Words of the whole reply message so far.
    reply_words: u64,
    /// Words of the open statement as a message of its own.
    statement_words: u64,
}

impl ReplySizeMeter {
    /// Starts a reply that echoes `operation_id`.
    #[must_use]
    pub fn new(operation_id: &str) -> Self {
        Self {
            reply_words: MESSAGE_WORDS
                .saturating_add(struct_words::<execute_reply::Builder<'_>>())
                .saturating_add(text_words(operation_id))
                .saturating_add(struct_words::<db_timing::Builder<'_>>())
                .saturating_add(text_words(""))
                .saturating_add(LIST_TAG_WORDS),
            statement_words: 0,
        }
    }

    /// Opens the next statement result, with `columns` and no rows yet.
    pub fn statement(&mut self, columns: &[DbColumn]) {
        let words = statement_words(columns);
        self.reply_words = self.reply_words.saturating_add(words);
        self.statement_words = MESSAGE_WORDS.saturating_add(words);
    }

    /// Adds `rows` to the open statement.
    pub fn rows(&mut self, rows: &[DbRow]) {
        let words = rows
            .iter()
            .fold(0u64, |sum, row| sum.saturating_add(row_words(row)));
        self.reply_words = self.reply_words.saturating_add(words);
        self.statement_words = self.statement_words.saturating_add(words);
    }

    /// Ends the reply with `timing`.
    pub fn end(&mut self, timing: &DbTiming) {
        self.reply_words = self
            .reply_words
            .saturating_add(text_words(&timing.db_timing_source))
            .saturating_sub(text_words(""));
    }

    /// Bytes of the open statement's encoding
    /// ([`crate::encoded_statement_result_bytes`]).
    #[must_use]
    pub fn statement_bytes(&self) -> u64 {
        self.statement_words.saturating_mul(WORD)
    }

    /// Bytes of the reply's encoding ([`crate::encoded_execute_reply_bytes`]).
    #[must_use]
    pub fn reply_bytes(&self) -> u64 {
        self.reply_words.saturating_mul(WORD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_execute::{ExecuteReply, StatementResult};
    use crate::db_value::DbType;
    use crate::{encoded_execute_reply_bytes, encoded_statement_result_bytes};

    /// Encoded length of `bytes`, as the meter counts it.
    ///
    /// # Panics
    ///
    /// When `bytes` is an error.
    fn len(bytes: crate::Result<Vec<u8>>) -> u64 {
        u64::try_from(bytes.expect("encode").len()).expect("length")
    }

    /// Statements of every shape the layout distinguishes: no columns, no
    /// rows, every value type, and texts and blobs around word boundaries.
    fn statements() -> Vec<StatementResult> {
        let column = |name: &str| DbColumn {
            name: name.into(),
            db_type: DbType::Text,
        };
        let mut wide = StatementResult {
            columns: vec![column("text"), column("bytes_column")],
            rows: Vec::new(),
            rows_affected: 0,
        };
        for size in 0..40usize {
            wide.rows.push(DbRow {
                values: vec![
                    DbValue::Text("é".repeat(size)),
                    DbValue::Bytes(vec![7; size]),
                ],
            });
        }
        vec![
            StatementResult {
                columns: Vec::new(),
                rows: Vec::new(),
                rows_affected: 3,
            },
            StatementResult {
                columns: vec![column(""), column("1234567"), column("12345678")],
                rows: Vec::new(),
                rows_affected: 0,
            },
            StatementResult {
                columns: vec![column("a"), column("b"), column("c"), column("d")],
                rows: vec![DbRow {
                    values: vec![
                        DbValue::Null(DbType::Text),
                        DbValue::Boolean(true),
                        DbValue::Int64(-1),
                        DbValue::Float64(0.5),
                    ],
                }],
                rows_affected: 0,
            },
            wide,
            StatementResult {
                // Past the encoder's first segment, which is rebuilt as one.
                columns: vec![column("big")],
                rows: vec![DbRow {
                    values: vec![DbValue::Text("x".repeat(100_001))],
                }],
                rows_affected: 0,
            },
        ]
    }

    /// # Panics
    ///
    /// When the meter and an encoder disagree.
    #[test]
    fn the_meter_measures_what_the_encoders_write() {
        for operation_id in ["", "1234567", "12345678", "op-é"] {
            for source in ["", "engine", "a longer timing source"] {
                let mut reply = ExecuteReply {
                    operation_id: operation_id.into(),
                    statements: Vec::new(),
                    timing: DbTiming::default(),
                };
                let mut meter = ReplySizeMeter::new(operation_id);
                assert_eq!(
                    meter.reply_bytes(),
                    len(encoded_execute_reply_bytes(&reply))
                );
                for statement in statements() {
                    meter.statement(&statement.columns);
                    for rows in statement.rows.chunks(3) {
                        meter.rows(rows);
                    }
                    assert_eq!(
                        meter.statement_bytes(),
                        len(encoded_statement_result_bytes(&statement)),
                        "{:?}",
                        statement.columns
                    );
                    reply.statements.push(statement);
                    assert_eq!(
                        meter.reply_bytes(),
                        len(encoded_execute_reply_bytes(&reply))
                    );
                }
                reply.timing.db_timing_source = source.into();
                meter.end(&reply.timing);
                assert_eq!(
                    meter.reply_bytes(),
                    len(encoded_execute_reply_bytes(&reply))
                );
            }
        }
    }
}
