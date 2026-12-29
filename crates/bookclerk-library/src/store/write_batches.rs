//! Splits a stream of host write statements into atomic batches that fit the
//! database plugin's advertised limits.
//!
//! Host writes go to the database plugin as atomic batches, never as an
//! interactive transaction (`docs/plugins/database-limits.md`). A write that
//! touches many rows (a Discover candidate refresh, a listening sync) is cut
//! into as few batches as the plugin's `maxStatements` and `maxRequestBytes`
//! allow, so it costs a handful of round trips instead of one per row.

use bookclerk_plugin_abi::{DbCapabilities, ExecuteRequest, TypedDbStatement};

use crate::error::{LibraryError, Result};

/// Share of the plugin's `maxRequestBytes` a batch of several statements
/// fills, in eighths. The batch size is summed from each statement's own
/// encoding, so the margin covers the framing that summing leaves out.
const BATCH_BYTES_EIGHTHS: usize = 7;

/// Bytes of the plugin's `maxRequestBytes` a request holding one statement
/// leaves free. That request is sized whole, so only the request hash and
/// deadline, which are empty while sizing, still need room.
pub(crate) const SINGLE_STATEMENT_HEADROOM: usize = 256;

/// Splits write statements into atomic batches the database plugin accepts.
///
/// A batch closes before it would pass the plugin's `maxStatements`, or
/// [`BATCH_BYTES_EIGHTHS`] of its `maxRequestBytes`. A statement too large to
/// share a batch still goes alone while it fits the plugin's limit less
/// [`SINGLE_STATEMENT_HEADROOM`].
#[doc(hidden)]
pub struct WriteBatches {
    /// Statements waiting for the next batch.
    pending: Vec<TypedDbStatement>,
    /// Summed encoded bytes of `pending` plus an empty request's framing.
    pending_bytes: usize,
    /// Encoded bytes of a request with no statements.
    empty_bytes: usize,
    /// Most statements one batch may hold.
    max_statements: usize,
    /// Most encoded bytes one batch of several statements may hold.
    max_bytes: usize,
    /// Most encoded bytes a request holding one statement may hold.
    max_single_bytes: usize,
    /// What the statements write, named in the error for an oversized one
    /// (for example `discover candidate`).
    what: &'static str,
    /// Statements every batch ends with, in order. The limits above reserve
    /// their slots and bytes.
    trailer: Vec<TypedDbStatement>,
    /// Most parameter sets one folded statement may carry; `0` when
    /// [`Self::folding_repeats`] is off or the plugin takes no execute-many
    /// statements.
    max_sets: usize,
    /// Type template of the last pending statement while it folds repeats
    /// ([`bookclerk_plugin_abi::merge_bind_template`]).
    fold_template: Vec<bookclerk_plugin_abi::DbValue>,
    /// The last pending statement is an execute-many statement this batch
    /// folded, so `fold_template` describes it.
    fold_open: bool,
}

impl WriteBatches {
    /// Starts an empty batch sized to the plugin's advertised limits.
    ///
    /// # Arguments
    ///
    /// * `caps` - The database plugin's advertised limits.
    /// * `what` - What the statements write, for the oversized-row error.
    #[doc(hidden)]
    pub fn new(caps: &DbCapabilities, what: &'static str) -> Self {
        let empty_bytes = encoded_len(&[]).unwrap_or(0);
        let request_cap = usize::try_from(caps.max_request_bytes).unwrap_or(usize::MAX);
        Self {
            pending: Vec::new(),
            pending_bytes: empty_bytes,
            empty_bytes,
            max_statements: usize::try_from(caps.max_statements)
                .unwrap_or(usize::MAX)
                .max(1),
            max_bytes: request_cap / 8 * BATCH_BYTES_EIGHTHS,
            max_single_bytes: request_cap.saturating_sub(SINGLE_STATEMENT_HEADROOM),
            what,
            trailer: Vec::new(),
            max_sets: 0,
            fold_template: Vec::new(),
            fold_open: false,
        }
    }

    /// Folds consecutive statements with the same SQL, kind, row cap and
    /// selection into one execute-many statement (`parameterSets`) when the
    /// database plugin takes them, so a long run of row writes costs one
    /// statement slot instead of one per row, and an `INSERT` can go to the
    /// engine as multi-row chunks.
    ///
    /// Only for callers that do not read per-statement results: a folded
    /// run answers with one result (summed `rowsAffected`).
    #[must_use]
    pub(crate) fn folding_repeats(mut self, caps: &DbCapabilities) -> Self {
        self.max_sets = usize::try_from(caps.max_parameter_sets).unwrap_or(usize::MAX);
        self
    }

    /// Folds `stmt` into the last pending statement when it repeats it.
    ///
    /// # Returns
    ///
    /// `stmt` back when it does not fold.
    fn try_fold(&mut self, stmt: TypedDbStatement) -> Result<Option<TypedDbStatement>> {
        if self.max_sets < 2 || stmt.is_execute_many() || stmt.parameters.is_empty() {
            return Ok(Some(stmt));
        }
        let Some(last) = self.pending.last_mut() else {
            return Ok(Some(stmt));
        };
        let repeats = last.sql == stmt.sql
            && last.kind == stmt.kind
            && last.max_rows == stmt.max_rows
            && last.result_selection == stmt.result_selection
            && !matches!(stmt.kind, bookclerk_plugin_abi::DbPlanStatementKind::Select)
            && last.run_count() < self.max_sets
            && (self.fold_open || !last.is_execute_many());
        if !repeats {
            return Ok(Some(stmt));
        }
        if !last.is_execute_many() {
            self.fold_template = last.parameters.clone();
        }
        let mut template = self.fold_template.clone();
        if !bookclerk_plugin_abi::merge_bind_template(&mut template, &stmt.parameters) {
            return Ok(Some(stmt));
        }
        let size = set_encoded_len(&stmt.parameters)?;
        if self.pending_bytes.saturating_add(size) > self.max_bytes {
            return Ok(Some(stmt));
        }
        self.fold_template = template;
        if !last.is_execute_many() {
            last.parameter_sets
                .push(std::mem::take(&mut last.parameters));
        }
        last.parameter_sets.push(stmt.parameters);
        self.fold_open = true;
        self.pending_bytes = self.pending_bytes.saturating_add(size);
        Ok(None)
    }

    /// Ends every batch with `trailer`, such as the live-topic counter bump
    /// that must commit with the rows it announces, and leaves room for it
    /// in each batch's statement count and bytes.
    ///
    /// # Errors
    ///
    /// Returns an error when the trailer cannot be encoded or leaves no slot for data.
    #[doc(hidden)]
    pub fn with_trailer(mut self, trailer: TypedDbStatement) -> Result<Self> {
        self.reserve_statement(&trailer)?;
        self.trailer.push(trailer);
        Ok(self)
    }

    /// Leaves a statement slot and its encoded bytes free in every batch.
    /// Callers can then add a leading lock only to batches that need it.
    ///
    /// # Errors
    ///
    /// Returns an error if the statement cannot be encoded or leaves no slot for data.
    #[doc(hidden)]
    pub fn reserve_statement(&mut self, statement: &TypedDbStatement) -> Result<()> {
        let size = encoded_len(std::slice::from_ref(statement))?.saturating_sub(self.empty_bytes);
        if self.max_statements < 2 {
            return Err(LibraryError::Invalid(format!(
                "no room for a {} write and its reserved statement",
                self.what
            )));
        }
        self.max_statements -= 1;
        self.max_bytes = self.max_bytes.saturating_sub(size);
        self.max_single_bytes = self.max_single_bytes.saturating_sub(size);
        Ok(())
    }

    /// Takes the pending statements as one batch, ending with the trailer.
    fn close(&mut self) -> Vec<TypedDbStatement> {
        self.pending_bytes = self.empty_bytes;
        let mut batch = std::mem::take(&mut self.pending);
        batch.extend(self.trailer.clone());
        batch
    }

    /// Adds one statement.
    ///
    /// # Returns
    ///
    /// The batch that had to close to make room, when one did.
    ///
    /// # Errors
    ///
    /// Returns an error when the statement alone is larger than one request
    /// may carry, or cannot be encoded.
    #[doc(hidden)]
    pub fn push(&mut self, stmt: TypedDbStatement) -> Result<Option<Vec<TypedDbStatement>>> {
        let Some(stmt) = self.try_fold(stmt)? else {
            return Ok(None);
        };
        let size = encoded_len(std::slice::from_ref(&stmt))?.saturating_sub(self.empty_bytes);
        if self.empty_bytes.saturating_add(size) > self.max_single_bytes {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "a {} write is {size} bytes, over the database plugin's request limit",
                self.what
            )));
        }
        let full = self.pending.len() >= self.max_statements
            || self.pending_bytes.saturating_add(size) > self.max_bytes;
        let closed = if full && !self.pending.is_empty() {
            Some(self.close())
        } else {
            None
        };
        self.pending_bytes = self.pending_bytes.saturating_add(size);
        self.pending.push(stmt);
        self.fold_open = false;
        Ok(closed)
    }

    /// Adds statements that must land in the same batch (one row's
    /// `UPDATE` and `INSERT OR IGNORE`), so a failed batch never leaves half
    /// of a row's write applied.
    ///
    /// # Returns
    ///
    /// The batch that had to close to make room, when one did.
    ///
    /// # Errors
    ///
    /// Returns an error when one statement alone is larger than one request
    /// may carry, when the group together cannot fit one batch, or when a
    /// statement cannot be encoded.
    #[doc(hidden)]
    pub fn push_group(
        &mut self,
        group: Vec<TypedDbStatement>,
    ) -> Result<Option<Vec<TypedDbStatement>>> {
        let mut sizes = Vec::with_capacity(group.len());
        for stmt in &group {
            let size = encoded_len(std::slice::from_ref(stmt))?.saturating_sub(self.empty_bytes);
            if self.empty_bytes.saturating_add(size) > self.max_single_bytes {
                return Err(LibraryError::Other(anyhow::anyhow!(
                    "a {} write is {size} bytes, over the database plugin's request limit",
                    self.what
                )));
            }
            sizes.push(size);
        }
        let total: usize = sizes.iter().sum();
        if group.len() > self.max_statements
            || (group.len() > 1 && self.empty_bytes.saturating_add(total) > self.max_bytes)
        {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "a {} write of {} statements and {total} bytes does not fit one batch",
                self.what,
                group.len()
            )));
        }
        let full = self.pending.len().saturating_add(group.len()) > self.max_statements
            || self.pending_bytes.saturating_add(total) > self.max_bytes;
        let closed = if full && !self.pending.is_empty() {
            Some(self.close())
        } else {
            None
        };
        self.pending_bytes = self.pending_bytes.saturating_add(total);
        self.pending.extend(group);
        self.fold_open = false;
        Ok(closed)
    }

    /// The last, partly filled batch, when anything is left.
    #[doc(hidden)]
    pub fn finish(mut self) -> Option<Vec<TypedDbStatement>> {
        (!self.pending.is_empty()).then(|| self.close())
    }
}

/// [`WriteBatches`] that also remembers, for each batch, the positions of
/// the statements whose affected-row counts the caller reads back (one row
/// write's `UPDATE` among its group), so many rows' writes can share
/// batches and still be counted one by one.
#[doc(hidden)]
pub struct CountedBatches {
    /// The batches being cut.
    inner: WriteBatches,
    /// Statements in the open batch, as `inner` holds them.
    open_len: usize,
    /// Positions in the open batch of the statements to count.
    open_counted: Vec<usize>,
    /// Closed batches, with the positions to count in each.
    done: Vec<(Vec<TypedDbStatement>, Vec<usize>)>,
}

impl CountedBatches {
    /// Wraps `inner`, which must not yet hold any data statements.
    #[doc(hidden)]
    pub fn new(inner: WriteBatches) -> Self {
        Self {
            inner,
            open_len: 0,
            open_counted: Vec::new(),
            done: Vec::new(),
        }
    }

    /// Records a batch `inner` closed, before the statements that closed it
    /// join the next one.
    fn closed(&mut self, batch: Option<Vec<TypedDbStatement>>) {
        if let Some(batch) = batch {
            self.done
                .push((batch, std::mem::take(&mut self.open_counted)));
            self.open_len = 0;
        }
    }

    /// Adds statements that must land in one batch, counting the one at
    /// `counted` (its position in `group`).
    ///
    /// # Errors
    ///
    /// As [`WriteBatches::push_group`].
    #[doc(hidden)]
    pub fn push_group(&mut self, group: Vec<TypedDbStatement>, counted: usize) -> Result<()> {
        let len = group.len();
        let closed = self.inner.push_group(group)?;
        self.closed(closed);
        self.open_counted.push(self.open_len + counted);
        self.open_len += len;
        Ok(())
    }

    /// Adds one statement that is not counted.
    ///
    /// # Errors
    ///
    /// As [`WriteBatches::push`].
    pub(crate) fn push(&mut self, stmt: TypedDbStatement) -> Result<()> {
        let closed = self.inner.push(stmt)?;
        self.closed(closed);
        self.open_len += 1;
        Ok(())
    }

    /// Every batch, in order, with the positions of its counted statements.
    #[doc(hidden)]
    pub fn finish(mut self) -> Vec<(Vec<TypedDbStatement>, Vec<usize>)> {
        let last = self.inner.finish();
        let counted = std::mem::take(&mut self.open_counted);
        let mut done = self.done;
        done.extend(last.map(|batch| (batch, counted)));
        done
    }
}

/// Operation-id prefix used while sizing. It is at least as long as every
/// real batch prefix (`discover-candidates-`, `listening-progress-`,
/// `scanned-books-`), so a sized request is never smaller than the one sent.
const SIZING_PREFIX: &str = "host-write-batch-sizing-";

/// Bytes one more parameter set adds to a request, at most: each value's
/// standalone encoding (which carries more framing than a list element)
/// plus the set's own pointer and list tag.
fn set_encoded_len(values: &[bookclerk_plugin_abi::DbValue]) -> Result<usize> {
    let mut len = 16usize;
    for value in values {
        len = len.saturating_add(
            bookclerk_plugin_abi::encoded_db_value_len(value)
                .map_err(|err| LibraryError::Other(anyhow::anyhow!(err.to_string())))?,
        );
    }
    Ok(len)
}

/// Encoded bytes of a request carrying `statements`.
///
/// # Errors
///
/// Returns an error when the statements cannot be encoded (a NUL in the SQL
/// or a text bind).
pub(crate) fn encoded_len(statements: &[TypedDbStatement]) -> Result<usize> {
    let req = ExecuteRequest {
        operation_id: format!("{SIZING_PREFIX}{}", uuid::Uuid::nil()),
        request_hash: String::new(),
        statements: statements.to_vec(),
        deadline_unix_ms: 0,
    };
    bookclerk_plugin_abi::encoded_execute_request_bytes(&req)
        .map(|bytes| bytes.len())
        .map_err(|err| LibraryError::Other(anyhow::anyhow!(err.to_string())))
}

/// Whether the database plugin takes `statements` as one request.
///
/// # Errors
///
/// Returns an error when the statements cannot be encoded.
pub(crate) fn fits_one_request(
    store: &crate::LibraryStore,
    statements: &[TypedDbStatement],
) -> Result<bool> {
    let cap = match usize::try_from(store.db_capabilities().max_request_bytes) {
        // Zero means the plugin sets no limit.
        Ok(0) | Err(_) => return Ok(true),
        Ok(cap) => cap,
    };
    Ok(encoded_len(statements)?.saturating_add(SINGLE_STATEMENT_HEADROOM) <= cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_support::batch;

    /// A small execute statement carrying `text`.
    fn stmt(text: &str) -> TypedDbStatement {
        batch::exec("UPDATE t SET v = ?", vec![batch::text(text)])
    }

    #[test]
    fn folding_repeats_turns_a_run_of_rows_into_one_execute_many_statement() {
        let caps = DbCapabilities::advertised_sqlite();
        let mut batches = WriteBatches::new(&caps, "test").folding_repeats(&caps);
        for text in ["a", "b", "c"] {
            assert!(batches.push(stmt(text)).unwrap().is_none());
        }
        let other = batch::exec("DELETE FROM t WHERE v = ?", vec![batch::text("x")]);
        assert!(batches.push(other.clone()).unwrap().is_none());
        assert!(batches.push(stmt("d")).unwrap().is_none());
        let batch = batches.finish().expect("one batch");
        assert_eq!(batch.len(), 3);
        assert_eq!(batch[0].parameter_sets.len(), 3);
        assert!(batch[0].parameters.is_empty());
        assert_eq!(batch[1], other);
        assert!(!batch[2].is_execute_many(), "a lone repeat stays ordinary");
        bookclerk_plugin_abi::validate_execute_many_shape(0, &batch[0]).unwrap();
    }

    #[test]
    fn folding_stops_at_the_set_cap_and_on_a_type_change() {
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.max_parameter_sets = 2;
        let mut batches = WriteBatches::new(&caps, "test").folding_repeats(&caps);
        for text in ["a", "b", "c"] {
            assert!(batches.push(stmt(text)).unwrap().is_none());
        }
        let typed = batch::exec("UPDATE t SET v = ?", vec![batch::int(1)]);
        assert!(batches.push(typed).unwrap().is_none());
        let batch = batches.finish().unwrap();
        let sets: Vec<usize> = batch.iter().map(TypedDbStatement::run_count).collect();
        assert_eq!(sets, vec![2, 1, 1]);
    }

    #[test]
    fn without_execute_many_nothing_folds() {
        let mut caps = DbCapabilities::host_minimum();
        caps.max_parameter_sets = 0;
        let mut batches = WriteBatches::new(&caps, "test").folding_repeats(&caps);
        for text in ["a", "b"] {
            assert!(batches.push(stmt(text)).unwrap().is_none());
        }
        assert_eq!(batches.finish().unwrap().len(), 2);
    }

    #[test]
    fn a_group_never_splits_across_batches() {
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.max_statements = 3;
        let mut batches = WriteBatches::new(&caps, "test");
        assert!(batches
            .push_group(vec![stmt("a"), stmt("b")])
            .unwrap()
            .is_none());
        // A second pair would pass three statements: the first pair closes.
        let closed = batches.push_group(vec![stmt("c"), stmt("d")]).unwrap();
        assert_eq!(closed.map(|b| b.len()), Some(2));
        assert_eq!(batches.finish().map(|b| b.len()), Some(2));
    }

    #[test]
    fn a_group_that_cannot_fit_one_batch_is_refused() {
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.max_statements = 2;
        let mut batches = WriteBatches::new(&caps, "test");
        let err = batches
            .push_group(vec![stmt("a"), stmt("b"), stmt("c")])
            .unwrap_err();
        assert!(err.to_string().contains("does not fit one batch"), "{err}");

        let caps = DbCapabilities::advertised_sqlite();
        let cap = usize::try_from(caps.max_request_bytes).unwrap();
        let mut batches = WriteBatches::new(&caps, "test");
        let half = "x".repeat(cap / 2);
        let err = batches
            .push_group(vec![stmt(&half), stmt(&half)])
            .unwrap_err();
        assert!(err.to_string().contains("does not fit one batch"), "{err}");
        let err = batches
            .push_group(vec![stmt(&"x".repeat(cap))])
            .unwrap_err();
        assert!(err.to_string().contains("request limit"), "{err}");
        assert!(batches.finish().is_none());
    }

    #[test]
    fn an_optional_leading_statement_reserves_its_slot_and_bytes() {
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.max_statements = 3;
        caps.max_request_bytes = 4096;
        let mut batches = WriteBatches::new(&caps, "test");
        batches.reserve_statement(&stmt(&"x".repeat(2200))).unwrap();
        let pair = vec![stmt("header"), stmt("revision")];
        assert!(batches.push_group(pair.clone()).unwrap().is_none());
        assert_eq!(batches.push(stmt("stamp")).unwrap(), Some(pair));
        assert!(batches.push(stmt(&"y".repeat(1800))).is_err());
        // The caller can omit the leading statement from a stamp-only batch.
        assert_eq!(batches.finish(), Some(vec![stmt("stamp")]));
    }

    #[test]
    fn a_trailer_ends_every_batch_inside_the_limits() {
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.max_statements = 3;
        let mut batches = WriteBatches::new(&caps, "test")
            .with_trailer(stmt("bump"))
            .unwrap();
        assert!(batches.push(stmt("a")).unwrap().is_none());
        assert!(batches.push(stmt("b")).unwrap().is_none());
        // Two rows and the trailer fill three statements: the third row
        // starts a new batch.
        let closed = batches.push(stmt("c")).unwrap().unwrap();
        assert_eq!(closed, vec![stmt("a"), stmt("b"), stmt("bump")]);
        assert_eq!(batches.finish(), Some(vec![stmt("c"), stmt("bump")]));

        let mut two = WriteBatches::new(&caps, "test")
            .with_trailer(stmt("bump"))
            .unwrap()
            .with_trailer(stmt("read"))
            .unwrap();
        assert!(two.push(stmt("a")).unwrap().is_none());
        assert_eq!(
            two.push(stmt("b")).unwrap(),
            Some(vec![stmt("a"), stmt("bump"), stmt("read")])
        );
        assert_eq!(
            two.finish(),
            Some(vec![stmt("b"), stmt("bump"), stmt("read")])
        );
        assert!(WriteBatches::new(&caps, "test")
            .with_trailer(stmt("one"))
            .unwrap()
            .with_trailer(stmt("two"))
            .unwrap()
            .with_trailer(stmt("three"))
            .is_err());

        let empty = WriteBatches::new(&caps, "test")
            .with_trailer(stmt("bump"))
            .unwrap();
        assert!(empty.finish().is_none());
    }
}
