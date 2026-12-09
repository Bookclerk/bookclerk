//! The statement trace: one debug event per request the host sends to the
//! database plugin, for finding which statements a job spends its time on.
//!
//! The trace only observes requests the host already sends. It runs no
//! statement of its own, so turning it on adds no read and no write. It is
//! built for a production install:
//!
//! - It never prints a bound parameter or a returned cell. Only counts and
//!   sizes of them are recorded.
//! - The SQL is reduced to its shape ([`statement_shape`]): a literal in
//!   the text is replaced with `?`, so a value written into a statement is
//!   not printed either.
//! - The operation id is not recorded. Its words are free text: an id
//!   built from an account or a person's id would print it.
//! - An error is recorded as `outcome = "failed"` with its message in
//!   `error`, redacted whole and then cut to [`ERROR_CHARS`], so a
//!   registered secret that crosses the cut leaves no prefix behind; every
//!   sink redacts it again, as any other event; a message can still quote a
//!   value the statement was about, which is the point of keeping it.
//!
//! The events carry the target [`TARGET`]. The diagnostics ring keeps
//! them at DEBUG (see [`bookclerk_config::ring_filter`]), so a report
//! shows the database requests that led up to a fault.
//!
//! The daemon logs it on stderr and the OS facility whatever filter is
//! set ([`bookclerk_config::StatementTraceMode::AlwaysOn`]);
//! `BOOKCLERK_LOG=…,sql_trace=off` turns it off. With no sink asking for
//! the target at DEBUG (the CLI without `-vv`), [`StatementTrace::start`]
//! returns `None` and a request costs one cached check.

use std::time::Instant;

use bookclerk_plugin_abi::{DbValue, ExecuteReply, ExecuteRequest};

/// The tracing target of the statement trace.
pub(crate) const TARGET: &str = bookclerk_config::STATEMENT_TRACE_TARGET;

/// Most characters of a failed request's error message one event carries.
const ERROR_CHARS: usize = 400;

/// Most characters of a request's statement shapes one event carries.
const SHAPE_CHARS: usize = 400;

/// What the trace holds of a request while it is with the database plugin.
#[derive(Debug)]
pub(crate) struct StatementTrace {
    /// When the request was handed to the trace.
    started: Instant,
    /// How many statements the request carries.
    statements: usize,
    /// How many parameters the statements bind, together.
    parameters: usize,
    /// The statements' shapes, joined with `; ` and cut to
    /// [`SHAPE_CHARS`].
    shape: String,
    /// Whether the request runs inside an open adapter transaction.
    in_transaction: bool,
    /// Whether the trace's event was written. One that is dropped unwritten
    /// (its caller gave up on the request: a deadline, a cancelled job)
    /// writes the event then, as [`Outcome::Abandoned`].
    written: Written,
}

/// Whether a trace's event was written yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// Not yet: the request is still with the database plugin.
    No,
    /// Yes: dropping the trace writes nothing more.
    Yes,
}

/// How a traced request ended, as the event's `outcome` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// A reply came back.
    Ok,
    /// The request failed.
    Failed,
    /// The caller stopped waiting before an answer came.
    Abandoned,
}

impl Outcome {
    /// The word the event carries.
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Abandoned => "abandoned",
        }
    }
}

impl StatementTrace {
    /// Starts the trace of `request`, or returns `None` when no sink asks
    /// for [`TARGET`] at DEBUG.
    ///
    /// # Arguments
    ///
    /// * `request` - The request about to be sent.
    /// * `in_transaction` - Whether an adapter transaction is open.
    pub(crate) fn start(request: &ExecuteRequest, in_transaction: bool) -> Option<Self> {
        if !tracing::enabled!(target: TARGET, tracing::Level::DEBUG) {
            return None;
        }
        Some(Self::of(request, in_transaction))
    }

    /// The trace of `request`, whoever listens.
    fn of(request: &ExecuteRequest, in_transaction: bool) -> Self {
        let shapes: Vec<String> = request
            .statements
            .iter()
            .map(|statement| statement_shape(&statement.sql))
            .collect();
        Self {
            started: Instant::now(),
            statements: request.statements.len(),
            parameters: request
                .statements
                .iter()
                .map(|statement| statement.parameters.len())
                .sum(),
            shape: cut(&shapes.join("; "), SHAPE_CHARS),
            in_transaction,
            written: Written::No,
        }
    }

    /// Ends a trace that [`Self::start`] may have begun and hands the
    /// request's answer back unchanged, so a caller's path is the same
    /// whether the trace is on or off.
    ///
    /// # Arguments
    ///
    /// * `trace` - What [`Self::start`] returned for the request.
    /// * `reply` - The request's answer.
    pub(crate) fn end<E: std::fmt::Display>(
        trace: Option<Self>,
        reply: Result<ExecuteReply, E>,
    ) -> Result<ExecuteReply, E> {
        if let Some(trace) = trace {
            match &reply {
                Ok(answer) => trace.finish(Ok(answer)),
                Err(error) => trace.finish(Err(&error_text(error))),
            }
        }
        reply
    }

    /// Records the request's answer.
    ///
    /// # Arguments
    ///
    /// * `reply` - The plugin's reply, or the failed request's error
    ///   message.
    fn finish(mut self, reply: Result<&ExecuteReply, &str>) {
        match reply {
            Ok(answer) => self.write(Outcome::Ok, Some(answer), ""),
            Err(error) => self.write(Outcome::Failed, None, error),
        }
    }

    /// Writes the trace's one event.
    ///
    /// # Arguments
    ///
    /// * `outcome` - How the request ended.
    /// * `reply` - The plugin's reply, when one came.
    /// * `error` - The error message of a failed request, else empty.
    fn write(&mut self, outcome: Outcome, reply: Option<&ExecuteReply>, error: &str) {
        self.written = Written::Yes;
        let (rows, rows_affected, bytes) = reply.map_or((0, 0, 0), reply_size);
        tracing::debug!(
            target: TARGET,
            statements = self.statements,
            parameters = self.parameters,
            rows,
            rows_affected,
            bytes,
            elapsed_us = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX),
            in_transaction = self.in_transaction,
            outcome = outcome.as_str(),
            sql = %self.shape,
            error,
            "database request"
        );
    }
}

impl Drop for StatementTrace {
    /// Writes the event of a request nobody waited for: a caller that
    /// drops the request (a deadline, a cancelled job) drops its trace,
    /// and a slow statement that timed out is the one worth seeing.
    fn drop(&mut self) {
        if self.written == Written::No {
            self.write(Outcome::Abandoned, None, "");
        }
    }
}

/// The rows a reply returns, the rows it reports affected, and the bytes
/// its cells hold.
fn reply_size(reply: &ExecuteReply) -> (usize, u64, usize) {
    let mut rows = 0_usize;
    let mut affected = 0_u64;
    let mut bytes = 0_usize;
    for statement in &reply.statements {
        rows = rows.saturating_add(statement.rows.len());
        affected = affected.saturating_add(statement.rows_affected);
        for row in &statement.rows {
            for value in &row.values {
                bytes = bytes.saturating_add(value_bytes(value));
            }
        }
    }
    (rows, affected, bytes)
}

/// The bytes one cell holds.
fn value_bytes(value: &DbValue) -> usize {
    match value {
        DbValue::Null(_) => 0,
        DbValue::Boolean(_) => 1,
        DbValue::Int64(_) | DbValue::Float64(_) => 8,
        DbValue::Text(text) => text.len(),
        DbValue::Bytes(bytes) => bytes.len(),
    }
}

/// The shape of a SQL statement: its text with every literal replaced
/// with `?`, white space collapsed, and a list of placeholders written as
/// its length (`?*12`).
///
/// Whatever can hold a value becomes `?`: a single-quoted literal (with
/// `''` inside it), a numeric literal, a numbered or named placeholder, a
/// dollar-quoted string, and anything in double quotes, backticks or
/// square brackets (a quoted identifier, which can hold a quote character
/// of its own, and some engines read a double-quoted word that names
/// nothing as a string). Comments are dropped. Only unquoted words
/// and punctuation are kept: they name the schema, not what is stored.
///
/// Where the text cannot be read one way, the rest of it is dropped: a
/// quote left open takes what follows it, and so does a literal with a
/// backslash in it, which ends at different places in different dialects.
///
/// # Arguments
///
/// * `sql` - The statement as it is sent.
///
/// # Returns
///
/// The shape, which holds no character of any literal.
pub(crate) fn statement_shape(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len().min(SHAPE_CHARS * 2));
    let mut chars = sql.chars().peekable();
    // Whether the last character written continues an identifier, so a
    // digit after it is part of a name (`idx_works_2`).
    let mut in_word = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                // To the closing quote; `''` is a quote inside the literal.
                let mut ambiguous = false;
                while let Some(inner) = chars.next() {
                    if inner == '\\' {
                        ambiguous = true;
                    }
                    if inner == '\'' {
                        if chars.peek() == Some(&'\'') {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
                out.push('?');
                in_word = false;
                if ambiguous {
                    // Where the literal ends depends on the dialect.
                    break;
                }
            }
            '"' | '`' | '[' => {
                // To the closing quote, or the end.
                let close = if c == '[' { ']' } else { c };
                for inner in chars.by_ref() {
                    if inner == close {
                        break;
                    }
                }
                out.push('?');
                in_word = false;
            }
            '-' if chars.peek() == Some(&'-') => {
                // A comment to the end of the line.
                for inner in chars.by_ref() {
                    if inner == '\n' {
                        break;
                    }
                }
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
                in_word = false;
            }
            '/' if chars.peek() == Some(&'*') => {
                // A comment to its `*/`, or the end.
                chars.next();
                let mut star = false;
                for inner in chars.by_ref() {
                    if star && inner == '/' {
                        break;
                    }
                    star = inner == '*';
                }
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
                in_word = false;
            }
            '$' => {
                // `$1`, `$name`, or a dollar-quoted string (`$$…$$`,
                // `$tag$…$tag$`), which runs to the same tag again.
                let mut tag = String::new();
                while let Some(next) = chars.peek().copied().filter(|next| is_word(*next)) {
                    tag.push(next);
                    chars.next();
                }
                if chars.peek() == Some(&'$') {
                    chars.next();
                    let close = format!("${tag}$");
                    let mut seen = String::new();
                    for inner in chars.by_ref() {
                        seen.push(inner);
                        if seen.ends_with(&close) {
                            break;
                        }
                    }
                }
                out.push('?');
                in_word = false;
            }
            '?' | ':' | '@'
                if chars
                    .peek()
                    .is_some_and(|next| next.is_ascii_digit() || (c != '?' && is_word(*next))) =>
            {
                // A numbered or named placeholder.
                while chars.peek().is_some_and(|next| is_word(*next)) {
                    chars.next();
                }
                out.push('?');
                in_word = false;
            }
            c if c.is_ascii_digit() && !in_word => {
                // A numeric literal, with its fraction and exponent.
                while chars
                    .peek()
                    .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '.')
                {
                    chars.next();
                }
                out.push('?');
                in_word = false;
            }
            c if c.is_whitespace() => {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
                in_word = false;
            }
            c => {
                out.push(c);
                in_word = is_word(c);
            }
        }
    }
    fold_placeholder_lists(out.trim_end())
}

/// Whether `c` can be part of an unquoted identifier.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `shape` with each run of two or more placeholders separated by commas
/// (`?, ?, ?`) written as its length (`?*3`), so a statement over a
/// thousand ids reads as one.
fn fold_placeholder_lists(shape: &str) -> String {
    let mut out = String::with_capacity(shape.len());
    let mut rest = shape;
    while let Some(at) = rest.find('?') {
        out.push_str(&rest[..at]);
        let mut tail = &rest[at + 1..];
        let mut count = 1_usize;
        loop {
            let next = tail.trim_start_matches(' ');
            let Some(after_comma) = next.strip_prefix(',') else {
                break;
            };
            let Some(after_mark) = after_comma.trim_start_matches(' ').strip_prefix('?') else {
                break;
            };
            count += 1;
            tail = after_mark;
        }
        if count > 1 {
            out.push_str(&format!("?*{count}"));
        } else {
            out.push('?');
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// A failed request's error as the trace prints it: redacted whole, then
/// cut to [`ERROR_CHARS`].
///
/// Redaction runs before the cut so a registered secret that crosses the
/// cut cannot leave a prefix the sinks' own redaction no longer matches.
fn error_text(error: &impl std::fmt::Display) -> String {
    cut(
        &bookclerk_config::redact_str(&error.to_string()),
        ERROR_CHARS,
    )
}

/// `text` cut to at most `chars` characters, with `…` when it was cut.
fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_plugin_abi::{
        DbPlanStatementKind, DbResultSelection, DbRow, DbTiming, StatementResult, TypedDbStatement,
    };

    use super::*;

    /// A statement of `sql` binding `parameters`.
    fn statement(sql: &str, parameters: Vec<DbValue>) -> TypedDbStatement {
        TypedDbStatement {
            sql: sql.into(),
            parameters,
            kind: DbPlanStatementKind::Select,
            max_rows: 10,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }
    }

    #[test]
    fn a_shape_holds_no_literal() {
        for (sql, shape) in [
            (
                "SELECT id FROM works WHERE title = 'A Secret Title' AND id > ?",
                "SELECT id FROM works WHERE title = ? AND id > ?",
            ),
            (
                "UPDATE users SET email = 'o''brien@example.com' WHERE id = 42",
                "UPDATE users SET email = ? WHERE id = ?",
            ),
            (
                "SELECT 1.5e3, x'DEADBEEF', -7 FROM t LIMIT 100",
                "SELECT ?, x?, -? FROM t LIMIT ?",
            ),
            (
                "SELECT a FROM t WHERE k = ?1 AND j = $2 AND h = :name",
                "SELECT a FROM t WHERE k = ? AND j = ? AND h = ?",
            ),
            (
                "SELECT \"col 1\", idx_works_2 FROM t2 WHERE a IN (?, ?,?, ?)",
                "SELECT ?, idx_works_2 FROM t2 WHERE a IN (?*4)",
            ),
            // Double quotes and backticks can hold a value on some engines.
            (
                "SELECT a FROM t WHERE name = \"a secret\" OR `k` = `hidden`",
                "SELECT a FROM t WHERE name = ? OR ? = ?",
            ),
            // A bracketed name can hold a quote, which must not open a
            // literal.
            (
                "SELECT [a'] FROM t WHERE email = 'reader@example.com'",
                "SELECT ? FROM t WHERE email = ?",
            ),
            // Dollar-quoted strings, with and without a tag.
            (
                "SELECT $$a secret$$, $q$it's $$ hidden$q$, $3 FROM t",
                "SELECT ?*3 FROM t",
            ),
            ("SELECT $q$never closed secret", "SELECT ?"),
            // Comments are dropped.
            (
                "SELECT a -- for alice@example.com\nFROM t /* secret\n note */ WHERE b = ?",
                "SELECT a FROM t WHERE b = ?",
            ),
            ("SELECT a /* never closed secret", "SELECT a"),
            // A backslash makes the literal's end depend on the dialect,
            // so nothing after it is kept.
            (
                "SELECT a FROM t WHERE b = 'x\\' AND c = 'secret' AND d = 1",
                "SELECT a FROM t WHERE b = ?",
            ),
            (
                "INSERT INTO t (a, b)\n   VALUES (?, 'x'),\t(?, 'y')",
                "INSERT INTO t (a, b) VALUES (?*2), (?*2)",
            ),
            // A quote left open takes the rest with it.
            ("SELECT 'never closed AND secret = 1", "SELECT ?"),
            ("", ""),
        ] {
            assert_eq!(statement_shape(sql), shape, "{sql}");
        }
    }

    /// Every way a statement can hold a value, in every order of three,
    /// leaves no trace of the value in the shape. (A quote left open is
    /// not in the mix: the next quote closes it, and what was a literal
    /// after it is then a bare word of the statement.)
    #[test]
    fn no_mix_of_literals_prints_one() {
        const HOLDERS: [&str; 12] = [
            "'MARK'",
            "'it''s MARK'",
            "'MARK\\'",
            "\"MARK\"",
            "`MARK`",
            "[MARK]",
            "[a'] = 'MARK'",
            "$$MARK$$",
            "$t$MARK$t$",
            "x'MARK'",
            "/* MARK */",
            "-- MARK\n",
        ];
        for a in HOLDERS {
            for b in HOLDERS {
                for c in HOLDERS {
                    let sql = format!("SELECT k FROM t WHERE a = {a} AND b = {b} OR c = {c} + 1");
                    let shape = statement_shape(&sql);
                    assert!(!shape.contains("MARK"), "{sql} -> {shape}");
                    assert!(shape.starts_with("SELECT k FROM t WHERE a ="), "{shape}");
                }
            }
        }
    }

    #[test]
    fn a_trace_counts_a_request_and_its_reply_without_their_values() {
        let request = ExecuteRequest {
            operation_id: "taste-rows-0d9c5f0e-7c1b-4a6e-9d53-0a1b2c3d4e5f".into(),
            request_hash: String::new(),
            statements: vec![
                statement(
                    "SELECT body FROM taste_work_rows WHERE work_id IN (?, ?)",
                    vec![
                        DbValue::Text("work-secret-1".into()),
                        DbValue::Text("work-secret-2".into()),
                    ],
                ),
                statement("SELECT 'literal-secret'", Vec::new()),
            ],
            deadline_unix_ms: 0,
        };
        let trace = StatementTrace::of(&request, true);
        assert_eq!((trace.statements, trace.parameters), (2, 2));
        assert_eq!(
            trace.shape,
            "SELECT body FROM taste_work_rows WHERE work_id IN (?*2); SELECT ?"
        );
        assert!(trace.in_transaction);
        let printed = format!("{trace:?}");
        assert!(!printed.contains("secret"), "{printed}");

        let reply = ExecuteReply {
            operation_id: request.operation_id.clone(),
            statements: vec![StatementResult {
                rows: vec![
                    DbRow {
                        values: vec![DbValue::Text("12345".into()), DbValue::Int64(7)],
                    },
                    DbRow {
                        values: vec![
                            DbValue::Bytes(vec![0; 3]),
                            DbValue::Null(bookclerk_plugin_abi::DbType::Text),
                            DbValue::Boolean(true),
                            DbValue::Float64(0.5),
                        ],
                    },
                ],
                columns: Vec::new(),
                rows_affected: 4,
            }],
            timing: DbTiming::default(),
        };
        assert_eq!(reply_size(&reply), (2, 4, 5 + 8 + 3 + 1 + 8));
        // Finishing is safe with no sink and with a failed request.
        trace.finish(Ok(&reply));
        StatementTrace::of(&request, false).finish(Err("constraint failed"));
    }

    #[test]
    fn an_error_is_redacted_before_it_is_cut() {
        let registered = "statement-trace-cut-value-4f1c9a";
        bookclerk_config::register_secret(registered);
        let error = format!("{}{registered}", "e".repeat(ERROR_CHARS - 10));
        let text = error_text(&error);
        bookclerk_config::unregister_secret(registered);
        // No message prints `text`: a failure must not echo the value.
        assert!(!text.contains("statement-t"), "a prefix survived the cut");
        assert!(
            text.chars().count() <= ERROR_CHARS + 1,
            "the cut did not hold"
        );
    }

    #[test]
    fn a_long_shape_is_cut() {
        let sql = format!("SELECT {} FROM t", vec!["column_name"; 80].join(", "));
        let request = ExecuteRequest {
            operation_id: "wide".into(),
            request_hash: String::new(),
            statements: vec![statement(&sql, Vec::new())],
            deadline_unix_ms: 0,
        };
        let trace = StatementTrace::of(&request, false);
        assert_eq!(trace.shape.chars().count(), SHAPE_CHARS + 1);
        assert!(trace.shape.ends_with('…'));
    }

    /// A writer that keeps what a subscriber prints.
    #[derive(Clone, Default)]
    struct Printed(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Printed {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Printed {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// One test for both states of the sink: the callsites' interest is
    /// cached for the process, and two tests that install subscribers at
    /// once can each see the other's answer.
    #[test]
    fn the_trace_is_off_until_a_sink_asks_and_then_prints_no_value() {
        let quiet = ExecuteRequest {
            operation_id: "quiet".into(),
            request_hash: String::new(),
            statements: vec![statement("SELECT 1", Vec::new())],
            deadline_unix_ms: 0,
        };
        tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
            assert!(StatementTrace::start(&quiet, false).is_none());
        });
        let printed = Printed::default();
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("sql_trace=debug"))
            .with_ansi(false)
            .with_writer(printed.clone())
            .finish();
        let request = ExecuteRequest {
            operation_id: "held-titles-0d9c5f0e-7c1b-4a6e-9d53-0a1b2c3d4e5f".into(),
            request_hash: String::new(),
            statements: vec![statement(
                "SELECT email FROM users WHERE email = 'reader@example.com' AND id = ?",
                vec![DbValue::Text("bound-secret".into())],
            )],
            deadline_unix_ms: 0,
        };
        let reply = ExecuteReply {
            operation_id: request.operation_id.clone(),
            statements: vec![StatementResult {
                rows: vec![DbRow {
                    values: vec![DbValue::Text("returned-secret".into())],
                }],
                columns: Vec::new(),
                rows_affected: 0,
            }],
            timing: DbTiming::default(),
        };
        tracing::subscriber::with_default(subscriber, || {
            let trace = StatementTrace::start(&request, false).expect("the sink asks");
            let answer = StatementTrace::end::<u8>(Some(trace), Ok(reply.clone()));
            assert_eq!(answer.as_ref(), Ok(&reply));
            // With no trace begun the answer passes through as it is.
            assert_eq!(StatementTrace::end::<u8>(None, Err(7)), Err(7));
            // A request that failed, and one whose caller stopped waiting.
            let failed = StatementTrace::start(&request, false).expect("the sink asks");
            assert_eq!(StatementTrace::end::<u8>(Some(failed), Err(7)), Err(7));
            drop(StatementTrace::start(&request, true).expect("the sink asks"));
        });
        let text = String::from_utf8(
            printed
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
        .unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "one event per request: {text}");
        assert!(
            lines[1].contains("outcome=\"failed\"") && lines[1].contains("error=\"7\""),
            "{text}"
        );
        assert!(
            lines[2].contains("outcome=\"abandoned\"") && lines[2].contains("in_transaction=true"),
            "{text}"
        );
        for kept in [
            "statements=1",
            "parameters=1",
            "rows=1",
            "bytes=15",
            "outcome=\"ok\"",
            "sql=SELECT email FROM users WHERE email = ? AND id = ?",
        ] {
            assert!(text.contains(kept), "{kept}: {text}");
        }
        for value in [
            "reader@example.com",
            "bound-secret",
            "returned-secret",
            "0d9c5f0e",
        ] {
            assert!(!text.contains(value), "{value}: {text}");
        }
    }
}
