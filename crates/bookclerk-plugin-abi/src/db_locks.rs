//! Named transaction-scoped locks and skip-locked claims
//! (`AdapterExecuteRequest.locks` and `skipLockedStatements`).
//!
//! A host request may name locks the adapter takes before its first
//! statement and holds until its transaction ends ([`TxnLockName`]). Every
//! adapter honours them: PostgreSQL maps each name to
//! `pg_advisory_xact_lock` on [`TxnLockName::engine_key`], and a
//! single-writer engine (SQLite) already holds its writer lock for the whole
//! transaction. Locks are always taken in ascending engine-key order
//! ([`ordered_lock_keys`]), so the locks of one request never wait on each
//! other in a cycle. A transaction handle keeps the locks its earlier
//! requests took, so handles that take locks over several requests can still
//! deadlock; the engine then aborts one of them.
//!
//! A request may also mark statements as **skip-locked claims**: an
//! `UPDATE` whose `WHERE` starts with `<column> IN (SELECT <column> FROM
//! <same table> ...)`, so choosing a candidate and claiming it is one
//! statement ([`claim_subquery_end`]). PostgreSQL appends
//! `FOR UPDATE SKIP LOCKED` to that subquery, so claimers pass over each
//! other's rows instead of queueing; other engines run it as written.
//!
//! Everything here is sans-IO, so the `abi_decode` fuzz target, the host
//! and the adapters drive the same checks.

use sha2::{Digest, Sha256};

use crate::{PluginError, Result};

/// Most locks, and most skip-locked statements, on one adapter execute
/// request.
pub const MAX_TXN_LOCKS_PER_REQUEST: u32 = crate::plugin_capnp::MAX_TXN_LOCKS_PER_REQUEST;

/// Longest [`TxnLockName`], in bytes.
pub const MAX_TXN_LOCK_NAME_BYTES: u32 = crate::plugin_capnp::MAX_TXN_LOCK_NAME_BYTES;

/// Domain separator hashed in front of a lock name to derive its engine key.
const ENGINE_KEY_DOMAIN: &[u8] = b"bookclerk-txn-lock-v1\0";

/// A validated transaction lock name: 1 to [`MAX_TXN_LOCK_NAME_BYTES`]
/// bytes of `a`-`z`, `0`-`9`, `_`, `-`, `.` and `:`, starting with a
/// letter.
///
/// The name carries no authority; it only says which callers exclude each
/// other. Names are compared byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TxnLockName(
    /// The name; always valid by construction.
    String,
);

impl TxnLockName {
    /// Parses a lock name.
    ///
    /// # Errors
    ///
    /// `invalid_params` when `name` is empty, too long, does not start with
    /// `a`-`z`, or holds a byte outside `a`-`z`, `0`-`9`, `_`, `-`, `.`, `:`.
    pub fn parse(name: &str) -> Result<Self> {
        let max = usize::try_from(MAX_TXN_LOCK_NAME_BYTES).unwrap_or(usize::MAX);
        let valid = !name.is_empty()
            && name.len() <= max
            && name.as_bytes()[0].is_ascii_lowercase()
            && name.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'_' | b'-' | b'.' | b':')
            });
        if !valid {
            return Err(PluginError::invalid_params(format!(
                "a transaction lock name is 1 to {MAX_TXN_LOCK_NAME_BYTES} bytes of a-z, 0-9, \
                 '_', '-', '.' or ':', starting with a letter"
            )));
        }
        Ok(Self(name.to_string()))
    }

    /// The name as it travels on the wire.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The signed 64-bit engine key the name maps to: the first eight bytes
    /// of SHA-256 over a fixed domain separator and the name, big-endian.
    ///
    /// Stable across releases and processes, so every host and adapter on
    /// one database maps a name to the same key. Two names that collide only
    /// exclude each other more than they need to; they never exclude less.
    #[must_use]
    pub fn engine_key(&self) -> i64 {
        let mut hasher = Sha256::new();
        hasher.update(ENGINE_KEY_DOMAIN);
        hasher.update(self.0.as_bytes());
        let digest = hasher.finalize();
        let mut head = [0u8; 8];
        head.copy_from_slice(&digest[..8]);
        i64::from_be_bytes(head)
    }
}

impl std::fmt::Display for TxnLockName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Checks a request's lock list: at most [`MAX_TXN_LOCKS_PER_REQUEST`]
/// names and no name twice.
///
/// # Errors
///
/// `invalid_params` when the list is too long or repeats a name.
pub fn validate_txn_locks(locks: &[TxnLockName]) -> Result<()> {
    let max = usize::try_from(MAX_TXN_LOCKS_PER_REQUEST).unwrap_or(usize::MAX);
    if locks.len() > max {
        return Err(PluginError::invalid_params(format!(
            "at most {MAX_TXN_LOCKS_PER_REQUEST} transaction locks per request"
        )));
    }
    let mut seen: Vec<&TxnLockName> = locks.iter().collect();
    seen.sort();
    if seen.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(PluginError::invalid_params(
            "a transaction lock is named twice in one request",
        ));
    }
    Ok(())
}

/// The engine keys of `locks` in the order every adapter takes them:
/// ascending, each key once (two names whose keys collide take one lock).
#[must_use]
pub fn ordered_lock_keys(locks: &[TxnLockName]) -> Vec<i64> {
    let mut keys: Vec<i64> = locks.iter().map(TxnLockName::engine_key).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// Checks a request's skip-locked statement indexes against its statements'
/// SQL: at most [`MAX_TXN_LOCKS_PER_REQUEST`] indexes, each below the
/// statement count, no repeats, and each naming a statement of the claim
/// shape ([`claim_subquery_end`]).
///
/// # Errors
///
/// `invalid_params` when an index is out of range or repeated, the list is
/// too long, or a marked statement is not a claim.
pub fn validate_skip_locked_statements(indexes: &[u32], statement_sql: &[&str]) -> Result<()> {
    let max = usize::try_from(MAX_TXN_LOCKS_PER_REQUEST).unwrap_or(usize::MAX);
    if indexes.len() > max {
        return Err(PluginError::invalid_params(format!(
            "at most {MAX_TXN_LOCKS_PER_REQUEST} skip-locked statements per request"
        )));
    }
    let mut sorted = indexes.to_vec();
    sorted.sort_unstable();
    if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(PluginError::invalid_params(
            "a skip-locked statement is listed twice",
        ));
    }
    for index in indexes {
        let Some(sql) = usize::try_from(*index)
            .ok()
            .and_then(|i| statement_sql.get(i))
        else {
            return Err(PluginError::invalid_params(format!(
                "skip-locked statement {index} is past the request's statements"
            )));
        };
        claim_subquery_end(sql)?;
    }
    Ok(())
}

/// One lexical token of a claim statement.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A bare word (keyword or identifier), as written.
    Word(String),
    /// `(`
    Open,
    /// `)`, with the byte offset of the parenthesis.
    Close(usize),
    /// `,`
    Comma,
    /// A quoted name (`"jobs"` or `` `jobs` ``), unquoted; never a keyword.
    Quoted(String),
    /// Anything else: an operator, a string literal, a placeholder.
    Other,
}

/// Splits `sql` into [`Token`]s, skipping quoted literals and names whole.
///
/// # Errors
///
/// `invalid_params` for a comment or an unterminated quote (a claim
/// statement carries neither).
fn tokens(sql: &str) -> Result<Vec<Token>> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b if b.is_ascii_whitespace() => i += 1,
            b'(' => {
                out.push(Token::Open);
                i += 1;
            }
            b')' => {
                out.push(Token::Close(i));
                i += 1;
            }
            b',' => {
                out.push(Token::Comma);
                i += 1;
            }
            b'\'' | b'"' | b'`' => {
                let quote = b;
                let mut j = i + 1;
                loop {
                    match bytes.get(j) {
                        None => {
                            return Err(PluginError::invalid_params(
                                "a skip-locked claim has an unterminated quote",
                            ))
                        }
                        Some(&c) if c == quote => {
                            // A doubled quote is an escaped quote.
                            if bytes.get(j + 1) == Some(&quote) {
                                j += 2;
                            } else {
                                j += 1;
                                break;
                            }
                        }
                        Some(_) => j += 1,
                    }
                }
                out.push(if quote == b'\'' {
                    Token::Other
                } else {
                    // Lowering may quote names; the name compares unquoted.
                    let q = char::from(quote);
                    Token::Quoted(sql[i + 1..j - 1].replace(&format!("{q}{q}"), &q.to_string()))
                });
                i = j;
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                return Err(PluginError::invalid_params(
                    "a skip-locked claim carries no comments",
                ))
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                return Err(PluginError::invalid_params(
                    "a skip-locked claim carries no comments",
                ))
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(Token::Word(sql[start..i].to_string()));
            }
            _ => {
                // A run of other bytes (operators, digits, `?`, `$1`, `.`) is
                // one token; multi-byte UTF-8 is never a keyword.
                i += 1;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b'(' | b')' | b',' | b'\'' | b'"' | b'`')
                    && !bytes[i].is_ascii_alphabetic()
                    && bytes[i] != b'_'
                {
                    i += 1;
                }
                out.push(Token::Other);
            }
        }
    }
    Ok(out)
}

/// True when `token` is the keyword `word` (ASCII case-insensitive).
fn is_kw(token: Option<&Token>, word: &str) -> bool {
    matches!(token, Some(Token::Word(w)) if w.eq_ignore_ascii_case(word))
}

/// An identifier: a quoted name, or a bare word that is not a reserved
/// word of the claim grammar.
fn ident(token: Option<&Token>) -> Option<&str> {
    match token {
        Some(Token::Quoted(name)) => Some(name.as_str()),
        Some(Token::Word(w))
            if !["SELECT", "FROM", "WHERE", "SET", "IN", "UPDATE"]
                .iter()
                .any(|kw| w.eq_ignore_ascii_case(kw)) =>
        {
            Some(w.as_str())
        }
        _ => None,
    }
}

/// The column at `toks[i]`: a name, or a name with a collation the
/// adapter's lowering added (`(id COLLATE "C")`). Answers the name and the
/// index of the token after it.
fn column_at(toks: &[Token], i: usize) -> Option<(&str, usize)> {
    if let Some(name) = ident(toks.get(i)) {
        return Some((name, i + 1));
    }
    if toks.get(i) != Some(&Token::Open) || !is_kw(toks.get(i + 2), "COLLATE") {
        return None;
    }
    let name = ident(toks.get(i + 1))?;
    let collation = matches!(toks.get(i + 3), Some(Token::Quoted(_) | Token::Word(_)));
    (collation && matches!(toks.get(i + 4), Some(Token::Close(_)))).then_some((name, i + 5))
}

/// Words that may not appear at the top level of a claim's subquery: they
/// would make it read more than one row source, or aggregate, or lock in a
/// way of its own.
const SUBQUERY_FORBIDDEN: &[&str] = &[
    "JOIN",
    "GROUP",
    "HAVING",
    "DISTINCT",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "FOR",
    "WINDOW",
    "OVER",
];

/// Finds the candidate subquery of a skip-locked claim and answers the byte
/// offset of its closing parenthesis, where PostgreSQL appends
/// `FOR UPDATE SKIP LOCKED`.
///
/// The claim shape, in canonical or lowered SQL:
///
/// ```text
/// UPDATE <table> SET ... WHERE <column> IN (
///     SELECT <column> FROM <table> [WHERE ...] [ORDER BY ...] [LIMIT ...]
/// ) [AND ...] [RETURNING ...]
/// ```
///
/// The subquery reads the updated table alone (no join, no second source,
/// no grouping, aggregation window or set operation), selects the column
/// the outer `WHERE` compares, and the statement carries no comments.
///
/// # Errors
///
/// `invalid_params` when `sql` is not of that shape.
pub fn claim_subquery_end(sql: &str) -> Result<usize> {
    let not_claim = |why: &str| {
        PluginError::invalid_params(format!(
            "a skip-locked statement must be `UPDATE <table> SET ... WHERE <column> IN \
             (SELECT <column> FROM <table> ...)`: {why}"
        ))
    };
    let toks = tokens(sql)?;
    if !is_kw(toks.first(), "UPDATE") {
        return Err(not_claim("it does not start with UPDATE"));
    }
    let table = ident(toks.get(1)).ok_or_else(|| not_claim("no table name"))?;
    if !is_kw(toks.get(2), "SET") {
        return Err(not_claim("no SET after the table"));
    }
    // The first top-level WHERE after SET.
    let mut depth = 0usize;
    let mut where_at = None;
    for (i, tok) in toks.iter().enumerate().skip(3) {
        match tok {
            Token::Open => depth += 1,
            Token::Close(_) => depth = depth.saturating_sub(1),
            Token::Word(w) if depth == 0 && w.eq_ignore_ascii_case("WHERE") => {
                where_at = Some(i);
                break;
            }
            _ => {}
        }
    }
    let w = where_at.ok_or_else(|| not_claim("no WHERE"))?;
    let (column, at) = column_at(&toks, w + 1).ok_or_else(|| not_claim("no column after WHERE"))?;
    if !is_kw(toks.get(at), "IN") || toks.get(at + 1) != Some(&Token::Open) {
        return Err(not_claim("the WHERE does not start with `<column> IN (`"));
    }
    if !is_kw(toks.get(at + 2), "SELECT") {
        return Err(not_claim("the IN list is not a SELECT"));
    }
    let (picked, at) =
        column_at(&toks, at + 3).ok_or_else(|| not_claim("the subquery selects no column"))?;
    if !picked.eq_ignore_ascii_case(column) {
        return Err(not_claim("the subquery selects another column"));
    }
    if !is_kw(toks.get(at), "FROM") {
        return Err(not_claim("the subquery selects more than one column"));
    }
    let source = ident(toks.get(at + 1)).ok_or_else(|| not_claim("the subquery has no table"))?;
    if !source.eq_ignore_ascii_case(table) {
        return Err(not_claim("the subquery reads another table"));
    }
    // What follows the source: optionally a WHERE / ORDER / LIMIT, never a
    // second source; then the rest up to the matching `)`.
    let mut depth = 0usize;
    for tok in toks.iter().skip(at + 2) {
        match tok {
            Token::Open => depth += 1,
            Token::Close(at) if depth == 0 => return Ok(*at),
            Token::Close(_) => depth -= 1,
            Token::Comma if depth == 0 => {
                return Err(not_claim("the subquery reads more than one row source"))
            }
            Token::Word(word)
                if depth == 0
                    && SUBQUERY_FORBIDDEN
                        .iter()
                        .any(|kw| word.eq_ignore_ascii_case(kw)) =>
            {
                return Err(not_claim(&format!(
                    "the subquery uses {}",
                    word.to_ascii_uppercase()
                )))
            }
            _ => {}
        }
    }
    Err(not_claim("the subquery is not closed"))
}

/// `sql` with `FOR UPDATE SKIP LOCKED` appended to its claim subquery
/// ([`claim_subquery_end`]), for PostgreSQL.
///
/// # Errors
///
/// `invalid_params` when `sql` is not of the claim shape.
pub fn postgres_skip_locked_claim(sql: &str) -> Result<String> {
    let end = claim_subquery_end(sql)?;
    let mut out = String::with_capacity(sql.len() + 24);
    out.push_str(sql[..end].trim_end());
    out.push_str(" FOR UPDATE SKIP LOCKED");
    out.push_str(&sql[end..]);
    Ok(out)
}

#[cfg(test)]
#[allow(
    clippy::missing_panics_doc,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]
mod tests {
    use super::*;

    const CLAIM: &str = "UPDATE jobs SET state = 'running', lease_owner = ? \
         WHERE id IN (SELECT id FROM jobs WHERE id = ? AND state = 'pending' \
         ORDER BY priority DESC LIMIT 1) AND state = 'pending'";

    #[test]
    fn lock_names_follow_the_alphabet() {
        for ok in ["job-queue", "event-inflight:p.x:network", "a", "owners_1"] {
            assert_eq!(TxnLockName::parse(ok).unwrap().as_str(), ok);
        }
        let long = "a".repeat(65);
        for bad in ["", "1abc", "Job", "a b", "a/b", long.as_str(), "é"] {
            assert!(TxnLockName::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            TxnLockName::parse(&"a".repeat(64)).unwrap().as_str().len(),
            64
        );
        assert_eq!(MAX_TXN_LOCKS_PER_REQUEST, 16);
        assert_eq!(MAX_TXN_LOCK_NAME_BYTES, 64);
    }

    #[test]
    fn engine_keys_are_stable_and_ordered() {
        let a = TxnLockName::parse("job-queue").unwrap();
        // Pinned: every host and adapter must agree on the key.
        assert_eq!(
            a.engine_key(),
            TxnLockName::parse("job-queue").unwrap().engine_key()
        );
        assert_eq!(a.engine_key(), -5_828_544_921_633_015_622);
        let b = TxnLockName::parse("owners").unwrap();
        let keys = ordered_lock_keys(&[b.clone(), a.clone(), b]);
        assert_eq!(keys.len(), 2);
        assert!(keys[0] < keys[1]);
        assert_eq!(a.to_string(), "job-queue");
    }

    #[test]
    fn lock_lists_are_bounded_and_unique() {
        let a = TxnLockName::parse("a").unwrap();
        assert!(validate_txn_locks(&[]).is_ok());
        assert!(validate_txn_locks(std::slice::from_ref(&a)).is_ok());
        assert!(validate_txn_locks(&[a.clone(), a]).is_err());
        let many: Vec<TxnLockName> = (0..17)
            .map(|i| TxnLockName::parse(&format!("l{i}")).unwrap())
            .collect();
        assert!(validate_txn_locks(&many[..16]).is_ok());
        assert!(validate_txn_locks(&many).is_err());
    }

    #[test]
    fn the_claim_shape_is_found_in_canonical_and_lowered_sql() {
        let end = claim_subquery_end(CLAIM).unwrap();
        assert_eq!(&CLAIM[end..end + 1], ")");
        assert!(CLAIM[..end].ends_with("LIMIT 1"));
        let lowered = "UPDATE jobs SET state = 'running', lease_owner = $1 \
             WHERE id IN (SELECT id FROM jobs WHERE id = $2 AND (name COLLATE \"C\") = $3 \
             AND state = 'it''s' LIMIT 1) AND state = 'pending' RETURNING id";
        let pg = postgres_skip_locked_claim(lowered).unwrap();
        assert!(
            pg.contains("LIMIT 1 FOR UPDATE SKIP LOCKED) AND state"),
            "{pg}"
        );
        let bare = "update t set a = 1 where id in (select id from t)";
        assert_eq!(
            postgres_skip_locked_claim(bare).unwrap(),
            "update t set a = 1 where id in (select id from t FOR UPDATE SKIP LOCKED)"
        );
        let nested = "UPDATE t SET a = (SELECT 1) WHERE id IN (SELECT id FROM t WHERE x IN \
             (SELECT x FROM u, v)) AND y = 1";
        assert!(claim_subquery_end(nested).is_ok());
        // Lowering may quote names.
        let quoted = "UPDATE \"jobs\" SET \"state\" = $1 WHERE \"id\" IN (SELECT \"id\" \
             FROM \"jobs\" WHERE \"id\" = $2)";
        let pg = postgres_skip_locked_claim(quoted).unwrap();
        assert!(pg.ends_with("= $2 FOR UPDATE SKIP LOCKED)"), "{pg}");
        let mixed = "UPDATE jobs SET a = 1 WHERE \"id\" IN (SELECT id FROM \"jobs\")";
        assert!(claim_subquery_end(mixed).is_ok());
        // Typed lowering may add a collation to a text column.
        let collated =
            "UPDATE jobs SET state = ('running' COLLATE \"C\") WHERE (id COLLATE \"C\") \
             IN (SELECT (id COLLATE \"C\") FROM jobs WHERE (state COLLATE \"C\") = $1)";
        let pg = postgres_skip_locked_claim(collated).unwrap();
        assert!(pg.ends_with("= $1 FOR UPDATE SKIP LOCKED)"), "{pg}");
        assert!(claim_subquery_end(
            "UPDATE t SET a = 1 WHERE (id COLLATE \"C\") IN (SELECT (x COLLATE \"C\") FROM t)"
        )
        .is_err());
        // A quoted keyword is a name, not the keyword.
        let named_select = "UPDATE t SET a = 1 WHERE \"select\" IN (SELECT \"select\" FROM t)";
        assert!(claim_subquery_end(named_select).is_ok());
    }

    #[test]
    fn other_shapes_are_refused() {
        for bad in [
            "SELECT id FROM jobs",
            "DELETE FROM jobs WHERE id IN (SELECT id FROM jobs)",
            "UPDATE jobs SET a = 1",
            "UPDATE jobs SET a = 1 WHERE id = ?",
            "UPDATE jobs SET a = 1 WHERE id IN (1, 2)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT other FROM jobs)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id, x FROM jobs)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM leases)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs, leases)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs JOIN l ON 1 = 1)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs GROUP BY id)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT DISTINCT id FROM jobs)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs FOR UPDATE)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs UNION SELECT 1)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs -- x\n)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs /* x */)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs WHERE a = 'x)",
            "UPDATE jobs SET a = 1 WHERE id IN (SELECT id FROM jobs",
            "",
        ] {
            assert!(claim_subquery_end(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn skip_locked_indexes_are_checked() {
        let sqls = [CLAIM, "SELECT 1"];
        assert!(validate_skip_locked_statements(&[], &sqls).is_ok());
        assert!(validate_skip_locked_statements(&[0], &sqls).is_ok());
        assert!(validate_skip_locked_statements(&[1], &sqls).is_err());
        assert!(validate_skip_locked_statements(&[2], &sqls).is_err());
        assert!(validate_skip_locked_statements(&[0, 0], &sqls).is_err());
        let many: Vec<u32> = (0..17).collect();
        let all = [CLAIM; 17];
        assert!(validate_skip_locked_statements(&many[..16], &all).is_ok());
        assert!(validate_skip_locked_statements(&many, &all).is_err());
    }
}
