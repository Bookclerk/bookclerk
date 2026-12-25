//! The closed grammar for the lists inside binding `CREATE TABLE` and
//! `CREATE INDEX` statements.
//!
//! [`super::authorize_binding_ddl`] settles the statement around the list
//! (idempotency, object names, functions). This module reads the list itself
//! token by token, so that a statement it accepts is one that SQLite and
//! PostgreSQL both compile: every column, constraint and predicate is parsed
//! to its end, and the rules an engine applies to the list as a whole (one
//! primary key, distinct names, constraints after the columns, constraint
//! columns that exist) are checked here as well. What stays outside is what
//! only the live catalog knows, such as whether a referenced table exists.
//!
//! The grammar is written out in `docs/plugins/sql-contract/v1.md`.

use std::collections::BTreeSet;

use super::{
    check_binding_ddl_name, deny_binding_v1_operators, deny_v1_ddl_tail, parse_default_value,
    parse_v1_expr, parse_v1_ident, skip_quoted_string, v1_grammar_err, Scan,
};
use crate::Result;

/// The SQL v1 column types, folded.
const V1_COLUMN_TYPES: &[&str] = &["integer", "real", "text", "blob", "boolean"];

/// Column names PostgreSQL refuses in every table because its system columns
/// carry them.
const POSTGRES_SYSTEM_COLUMNS: &[&str] = &["cmax", "cmin", "ctid", "tableoid", "xmax", "xmin"];

/// Functions that aggregate over rows whatever their argument count.
const AGGREGATE_FUNCTIONS: &[&str] = &["avg", "count", "group_concat", "sum", "total"];

/// What a `CREATE TABLE` list has declared so far, for the rules that span
/// more than one of its items.
#[derive(Default)]
struct TableList {
    /// Folded names of the columns declared so far.
    columns: BTreeSet<String>,
    /// Folded names given with `CONSTRAINT`.
    constraint_names: BTreeSet<String>,
    /// Folded column names that `PRIMARY KEY`, `UNIQUE` and `FOREIGN KEY`
    /// constraints list.
    constrained: BTreeSet<String>,
    /// True once a column or a table constraint declared the primary key.
    has_primary_key: bool,
}

impl TableList {
    /// Records the table's primary key.
    ///
    /// # Errors
    ///
    /// Returns [`crate::PluginError::invalid_params`] when the table already
    /// has one.
    fn declare_primary_key(&mut self, index: usize) -> Result<()> {
        if self.has_primary_key {
            return Err(v1_grammar_err(
                index,
                "a table has at most one PRIMARY KEY; list several columns in one table constraint",
            ));
        }
        self.has_primary_key = true;
        Ok(())
    }

    /// Reads the name after `CONSTRAINT`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::PluginError::invalid_params`] when the name is not a
    /// SQL v1 identifier or the table already uses it.
    fn read_constraint_name(&mut self, index: usize, scan: &mut Scan<'_>) -> Result<()> {
        let name = parse_v1_ident(index, scan)?;
        if self.constraint_names.contains(&name) {
            return Err(v1_grammar_err(
                index,
                &format!("constraint name {name} is used twice"),
            ));
        }
        self.constraint_names.insert(name);
        Ok(())
    }
}

/// Validates the parenthesized list of a binding `CREATE TABLE` and refuses
/// anything after it.
///
/// # Arguments
///
/// * `index` - Position of the statement in its request, for messages.
/// * `inner` - The text between the outer parentheses.
/// * `tail` - The text after the closing parenthesis.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when the column list or the
/// table tail is not portable SQL v1.
pub(super) fn validate_binding_create_table_v1(
    index: usize,
    inner: &str,
    tail: &str,
) -> Result<()> {
    deny_v1_ddl_tail(index, tail, false)?;
    let mut scan = Scan { sql: inner, i: 0 };
    let mut list = TableList::default();
    let mut in_constraints = false;
    loop {
        if at_end(&mut scan) {
            return Err(v1_grammar_err(
                index,
                if list.columns.is_empty() {
                    "CREATE TABLE requires at least one column"
                } else {
                    "CREATE TABLE column list ends in a comma"
                },
            ));
        }
        if at_table_constraint(&mut scan) {
            if list.columns.is_empty() {
                return Err(v1_grammar_err(
                    index,
                    "CREATE TABLE requires a column before its table constraints",
                ));
            }
            in_constraints = true;
            parse_table_constraint(index, &mut scan, &mut list)?;
        } else if in_constraints {
            return Err(v1_grammar_err(
                index,
                "CREATE TABLE columns come before the table constraints",
            ));
        } else {
            parse_column_def(index, &mut scan, &mut list)?;
        }
        if scan.take_byte(b',') {
            continue;
        }
        if !at_end(&mut scan) {
            return Err(v1_grammar_err(
                index,
                "CREATE TABLE column list has trailing tokens",
            ));
        }
        break;
    }
    if let Some(unknown) = list.constrained.difference(&list.columns).next() {
        return Err(v1_grammar_err(
            index,
            &format!("table constraint names unknown column {unknown}"),
        ));
    }
    Ok(())
}

/// Validates the key list and the optional `WHERE` predicate of a binding
/// `CREATE INDEX`.
///
/// # Arguments
///
/// * `index` - Position of the statement in its request, for messages.
/// * `inner` - The text between the parentheses of the key list.
/// * `tail` - The text after the closing parenthesis.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when the key list or the
/// tail is not portable SQL v1.
pub(super) fn validate_binding_create_index_v1(
    index: usize,
    inner: &str,
    tail: &str,
) -> Result<()> {
    deny_v1_ddl_tail(index, tail, true)?;
    deny_binding_v1_operators(index, inner)?;
    let mut scan = Scan { sql: inner, i: 0 };
    loop {
        parse_v1_ident(index, &mut scan)?;
        if !scan.take_kw("ASC") {
            let _ = scan.take_kw("DESC");
        }
        if scan.take_byte(b',') {
            continue;
        }
        if !at_end(&mut scan) {
            return Err(v1_grammar_err(
                index,
                "CREATE INDEX column list has trailing tokens",
            ));
        }
        break;
    }
    let mut scan = Scan { sql: tail, i: 0 };
    if scan.take_kw("WHERE") {
        validate_row_predicate(index, scan.rest(), "CREATE INDEX WHERE")?;
    }
    Ok(())
}

/// True when only whitespace and comments are left.
fn at_end(scan: &mut Scan<'_>) -> bool {
    scan.skip();
    scan.i >= scan.sql.len()
}

/// True when the next list item is a table constraint rather than a column.
/// The words are reserved, so no column can carry them as its name.
fn at_table_constraint(scan: &mut Scan<'_>) -> bool {
    ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"]
        .iter()
        .any(|kw| scan.peek_kw(kw))
}

/// Reads one `name TYPE constraint…` item.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when the column name, type,
/// or constraints are not portable SQL v1, or the name is taken.
fn parse_column_def(index: usize, scan: &mut Scan<'_>, list: &mut TableList) -> Result<()> {
    let name = parse_v1_ident(index, scan)?;
    if POSTGRES_SYSTEM_COLUMNS.contains(&name.as_str()) {
        return Err(v1_grammar_err(
            index,
            &format!("column name {name} is a PostgreSQL system column"),
        ));
    }
    if list.columns.contains(&name) {
        return Err(v1_grammar_err(
            index,
            &format!("column {name} is declared twice"),
        ));
    }
    list.columns.insert(name);
    let ty = parse_v1_ident(index, scan)?;
    if !V1_COLUMN_TYPES.contains(&ty.as_str()) {
        return Err(v1_grammar_err(
            index,
            &format!("column type {ty} is not portable; use INTEGER, REAL, TEXT, BLOB, or BOOLEAN"),
        ));
    }
    if scan.peek_byte(b'(') {
        return Err(v1_grammar_err(
            index,
            "column type parameters (VARCHAR(n), NUMERIC(p,s)) are not portable",
        ));
    }
    parse_column_constraints(index, scan, &ty, list)
}

/// Reads the constraints of one column, in any order and each at most once,
/// up to the comma or the end of the list.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when a constraint is not
/// portable SQL v1, repeats, or contradicts another.
fn parse_column_constraints(
    index: usize,
    scan: &mut Scan<'_>,
    ty: &str,
    list: &mut TableList,
) -> Result<()> {
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    loop {
        if at_end(scan) || scan.peek_byte(b',') {
            break;
        }
        if scan.take_kw("CONSTRAINT") {
            // SQLite reads a dangling `CONSTRAINT name`; PostgreSQL does not.
            // The constraint it names must follow, which the reads below
            // refuse when it is missing.
            list.read_constraint_name(index, scan)?;
        }
        let constraint = if scan.take_kw("PRIMARY") {
            parse_column_primary_key(index, scan, ty, list)?;
            "PRIMARY KEY"
        } else if scan.take_kw("AUTOINCREMENT") {
            return Err(v1_grammar_err(
                index,
                "AUTOINCREMENT is only valid immediately after INTEGER PRIMARY KEY",
            ));
        } else if scan.take_kw("NOT") {
            if !scan.take_kw("NULL") {
                return Err(v1_grammar_err(index, "NOT NULL required"));
            }
            "NOT NULL"
        } else if scan.take_kw("NULL") {
            "NULL"
        } else if scan.take_kw("UNIQUE") {
            "UNIQUE"
        } else if scan.take_kw("CHECK") {
            parse_check(index, scan)?;
            "CHECK"
        } else if scan.take_kw("DEFAULT") {
            parse_default_value(index, scan, ty)?;
            "DEFAULT"
        } else if scan.take_kw("REFERENCES") {
            parse_references(index, scan, 1)?;
            "REFERENCES"
        } else {
            let unknown = scan.read_ident().unwrap_or_else(|| "token".to_string());
            return Err(v1_grammar_err(
                index,
                &format!("constraint {unknown} is not portable"),
            ));
        };
        if !seen.insert(constraint) {
            return Err(v1_grammar_err(
                index,
                &format!("column constraint {constraint} appears twice"),
            ));
        }
    }
    if seen.contains("NULL") && (seen.contains("NOT NULL") || seen.contains("PRIMARY KEY")) {
        return Err(v1_grammar_err(
            index,
            "a NULL column cannot also be NOT NULL or PRIMARY KEY",
        ));
    }
    Ok(())
}

/// Reads `KEY [AUTOINCREMENT]` after a column's `PRIMARY`.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when `KEY` is missing, the
/// table already has a primary key, or `AUTOINCREMENT` follows a type other
/// than `INTEGER`.
fn parse_column_primary_key(
    index: usize,
    scan: &mut Scan<'_>,
    ty: &str,
    list: &mut TableList,
) -> Result<()> {
    if !scan.take_kw("KEY") {
        return Err(v1_grammar_err(index, "PRIMARY KEY required"));
    }
    list.declare_primary_key(index)?;
    if scan.take_kw("AUTOINCREMENT") && ty != "integer" {
        return Err(v1_grammar_err(
            index,
            "AUTOINCREMENT is only valid as INTEGER PRIMARY KEY AUTOINCREMENT",
        ));
    }
    Ok(())
}

/// Reads one table constraint.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when the constraint is not
/// portable SQL v1.
fn parse_table_constraint(index: usize, scan: &mut Scan<'_>, list: &mut TableList) -> Result<()> {
    if scan.take_kw("CONSTRAINT") {
        list.read_constraint_name(index, scan)?;
    }
    if scan.take_kw("PRIMARY") {
        if !scan.take_kw("KEY") {
            return Err(v1_grammar_err(index, "PRIMARY KEY required"));
        }
        list.declare_primary_key(index)?;
        list.constrained.extend(parse_column_names(index, scan)?);
        return Ok(());
    }
    if scan.take_kw("UNIQUE") {
        list.constrained.extend(parse_column_names(index, scan)?);
        return Ok(());
    }
    if scan.take_kw("CHECK") {
        return parse_check(index, scan);
    }
    if scan.take_kw("FOREIGN") {
        if !scan.take_kw("KEY") {
            return Err(v1_grammar_err(index, "FOREIGN KEY required"));
        }
        let columns = parse_column_names(index, scan)?;
        if !scan.take_kw("REFERENCES") {
            return Err(v1_grammar_err(index, "FOREIGN KEY requires REFERENCES"));
        }
        parse_references(index, scan, columns.len())?;
        list.constrained.extend(columns);
        return Ok(());
    }
    Err(v1_grammar_err(index, "unsupported table constraint"))
}

/// Reads a parenthesized, comma-separated list of distinct column names.
///
/// # Returns
///
/// The folded names; never empty.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when the list is missing,
/// empty, malformed, or names a column twice.
fn parse_column_names(index: usize, scan: &mut Scan<'_>) -> Result<BTreeSet<String>> {
    if !scan.take_byte(b'(') {
        return Err(v1_grammar_err(index, "expected '(' before column names"));
    }
    let mut names = BTreeSet::new();
    loop {
        let name = parse_v1_ident(index, scan)?;
        if names.contains(&name) {
            return Err(v1_grammar_err(
                index,
                &format!("column {name} is listed twice in one constraint"),
            ));
        }
        names.insert(name);
        if !scan.take_byte(b',') {
            break;
        }
    }
    if !scan.take_byte(b')') {
        return Err(v1_grammar_err(
            index,
            "a constraint lists plain column names",
        ));
    }
    Ok(names)
}

/// Reads the parenthesized predicate after `CHECK`.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when the parentheses are
/// missing or the predicate is refused by [`validate_row_predicate`].
fn parse_check(index: usize, scan: &mut Scan<'_>) -> Result<()> {
    if !scan.take_byte(b'(') {
        return Err(v1_grammar_err(index, "expected '(' after CHECK"));
    }
    let inner = scan
        .take_balanced_inner()
        .ok_or_else(|| v1_grammar_err(index, "unbalanced parentheses"))?;
    validate_row_predicate(index, inner, "CHECK")
}

/// Validates a predicate the engine evaluates on one row and stores with the
/// schema: a complete SQL v1 expression with no placeholder, subquery or
/// aggregate. Its types and column names are checked by the type pass.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when `sql` is anything
/// else; `what` names the clause in the message.
fn validate_row_predicate(index: usize, sql: &str, what: &str) -> Result<()> {
    let mut scan = Scan { sql, i: 0 };
    parse_v1_expr(index, &mut scan)?;
    if !at_end(&mut scan) {
        return Err(v1_grammar_err(
            index,
            &format!("{what} has trailing tokens"),
        ));
    }
    let refuse = |found: &str| Err(v1_grammar_err(index, &format!("{what} cannot use {found}")));
    let mut scan = Scan { sql, i: 0 };
    while !at_end(&mut scan) {
        if scan.peek_byte(b'\'') {
            if !skip_quoted_string(&mut scan, b'\'') {
                return Err(v1_grammar_err(index, "unterminated string literal"));
            }
            continue;
        }
        if scan.take_byte(b'?') {
            return refuse("a placeholder");
        }
        if ["SELECT", "VALUES", "WITH", "EXISTS"]
            .iter()
            .any(|kw| scan.peek_kw(kw))
        {
            return refuse("a subquery");
        }
        if let Some(name) = scan.read_ident() {
            if scan.peek_byte(b'(') && is_aggregate_call(&name, scan) {
                return refuse(&format!("the aggregate {name}"));
            }
            continue;
        }
        let ch = scan.rest().chars().next().unwrap_or('\0');
        scan.i += ch.len_utf8();
    }
    Ok(())
}

/// True when the call `name(…)`, with `scan` at its `(`, aggregates over
/// rows. `min` and `max` do so with one argument and compare their arguments
/// with more.
fn is_aggregate_call(name: &str, mut scan: Scan<'_>) -> bool {
    if AGGREGATE_FUNCTIONS.contains(&name) {
        return true;
    }
    if !matches!(name, "min" | "max") {
        return false;
    }
    let inner = scan
        .take_byte(b'(')
        .then(|| scan.take_balanced_inner())
        .flatten()
        .unwrap_or_default();
    let mut args = Scan { sql: inner, i: 0 };
    while !at_end(&mut args) {
        if args.peek_byte(b'\'') {
            if !skip_quoted_string(&mut args, b'\'') {
                return true;
            }
        } else if args.take_byte(b'(') {
            if args.take_balanced_inner().is_none() {
                return true;
            }
        } else if args.take_byte(b',') {
            return false;
        } else {
            let ch = args.rest().chars().next().unwrap_or('\0');
            args.i += ch.len_utf8();
        }
    }
    true
}

/// Reads `table [(column…)] [ON DELETE action] [ON UPDATE action]` after
/// `REFERENCES`; the two actions may come in either order.
///
/// # Arguments
///
/// * `index` - Position of the statement in its request, for messages.
/// * `scan` - Positioned after `REFERENCES`.
/// * `referencing` - How many columns the foreign key has.
///
/// # Errors
///
/// Returns [`crate::PluginError::invalid_params`] when the target is missing
/// or reserved, the column counts differ, or an action is not portable or
/// repeats.
fn parse_references(index: usize, scan: &mut Scan<'_>, referencing: usize) -> Result<()> {
    check_binding_ddl_name(index, scan, "REFERENCES target")?;
    if scan.peek_byte(b'(') {
        let referenced = parse_column_names(index, scan)?.len();
        if referenced != referencing {
            return Err(v1_grammar_err(
                index,
                &format!("a foreign key of {referencing} column(s) references {referenced}"),
            ));
        }
    }
    let mut on_delete = false;
    let mut on_update = false;
    while scan.take_kw("ON") {
        let seen = if scan.take_kw("DELETE") {
            &mut on_delete
        } else if scan.take_kw("UPDATE") {
            &mut on_update
        } else {
            return Err(v1_grammar_err(index, "ON DELETE/UPDATE required"));
        };
        if std::mem::replace(seen, true) {
            return Err(v1_grammar_err(
                index,
                "ON DELETE and ON UPDATE may each appear only once",
            ));
        }
        if scan.take_kw("NO") {
            if !scan.take_kw("ACTION") {
                return Err(v1_grammar_err(index, "NO ACTION required"));
            }
        } else if scan.take_kw("SET") {
            if !scan.take_kw("NULL") && !scan.take_kw("DEFAULT") {
                return Err(v1_grammar_err(index, "SET NULL/DEFAULT required"));
            }
        } else if !scan.take_kw("CASCADE") && !scan.take_kw("RESTRICT") {
            return Err(v1_grammar_err(index, "unsupported REFERENCES action"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    /// The refusal message for a `CREATE TABLE` list, or `None` when it is
    /// admitted.
    fn table_refusal(list: &str) -> Option<String> {
        validate_binding_create_table_v1(0, list, "")
            .err()
            .map(|e| e.to_string())
    }

    /// The refusal message for a `CREATE INDEX` key list and tail, or `None`
    /// when they are admitted.
    fn index_refusal(keys: &str, tail: &str) -> Option<String> {
        validate_binding_create_index_v1(0, keys, tail)
            .err()
            .map(|e| e.to_string())
    }

    #[test]
    fn admits_every_form_of_the_table_grammar() {
        for list in [
            "id INTEGER PRIMARY KEY AUTOINCREMENT",
            "id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE DEFAULT ''",
            "a TEXT NULL, b REAL DEFAULT 1.5, c BOOLEAN DEFAULT TRUE, d BLOB",
            "a TEXT CONSTRAINT a_set NOT NULL CONSTRAINT a_short CHECK (length(a) < 9)",
            "a INTEGER CHECK (a BETWEEN 1 AND max(2, 3) OR a IN (7, 8))",
            "a TEXT CHECK (a <> 'SELECT ?, sum(x)')",
            "a INTEGER REFERENCES other ON UPDATE CASCADE ON DELETE SET NULL",
            "a INTEGER REFERENCES other (id) ON DELETE NO ACTION NOT NULL",
            "a TEXT, b TEXT, PRIMARY KEY (a, b), UNIQUE (b), CHECK (a <> b)",
            "a TEXT, b TEXT, CONSTRAINT f FOREIGN KEY (a, b) REFERENCES o (c, d) ON DELETE RESTRICT",
            "/* one */ a TEXT -- two\n, b TEXT /* three */",
        ] {
            assert_eq!(table_refusal(list), None, "{list}");
        }
    }

    #[test]
    fn refuses_table_lists_an_engine_would_not_compile() {
        for (list, reason) in [
            ("", "at least one column"),
            ("/* only a comment */", "at least one column"),
            ("a TEXT,", "ends in a comma"),
            ("a TEXT, /* gone */", "ends in a comma"),
            ("PRIMARY KEY (a)", "before its table constraints"),
            ("a TEXT, UNIQUE (a), b TEXT", "columns come before"),
            ("a TEXT, UNIQUE (a) b", "trailing tokens"),
            ("a TEXT, A TEXT", "declared twice"),
            ("ctid TEXT", "system column"),
            ("a VARCHAR", "not portable"),
            ("a TEXT(3)", "type parameters"),
            (
                "a INTEGER PRIMARY KEY, b INTEGER PRIMARY KEY",
                "at most one PRIMARY KEY",
            ),
            (
                "a INTEGER PRIMARY KEY, PRIMARY KEY (a)",
                "at most one PRIMARY KEY",
            ),
            ("a TEXT PRIMARY", "PRIMARY KEY required"),
            ("a TEXT, PRIMARY (a)", "PRIMARY KEY required"),
            (
                "a TEXT PRIMARY KEY AUTOINCREMENT",
                "INTEGER PRIMARY KEY AUTOINCREMENT",
            ),
            ("a INTEGER AUTOINCREMENT", "immediately after"),
            ("a TEXT NOT", "NOT NULL required"),
            ("a TEXT NULL NOT NULL", "cannot also be"),
            ("a TEXT NULL PRIMARY KEY", "cannot also be"),
            ("a TEXT UNIQUE UNIQUE", "appears twice"),
            ("a TEXT DEFAULT 'x' DEFAULT 'y'", "appears twice"),
            ("a TEXT CONSTRAINT c", "not portable"),
            (
                "a TEXT CONSTRAINT c UNIQUE, CONSTRAINT c UNIQUE (a)",
                "used twice",
            ),
            ("a TEXT, CONSTRAINT c", "unsupported table constraint"),
            ("a TEXT GENERATED", "constraint generated is not portable"),
            ("a TEXT, PRIMARY KEY a", "expected '('"),
            ("a TEXT, UNIQUE (a, a)", "listed twice"),
            ("a TEXT, UNIQUE (a DESC)", "plain column names"),
            ("a TEXT, UNIQUE (b)", "unknown column b"),
            ("a TEXT, FOREIGN (a)", "FOREIGN KEY required"),
            ("a TEXT, FOREIGN KEY (a)", "requires REFERENCES"),
            (
                "a TEXT, FOREIGN KEY (a) REFERENCES o (b, c)",
                "1 column(s) references 2",
            ),
            ("a TEXT REFERENCES o ON", "ON DELETE/UPDATE required"),
            (
                "a TEXT REFERENCES o ON DELETE",
                "unsupported REFERENCES action",
            ),
            ("a TEXT REFERENCES o ON DELETE NO", "NO ACTION required"),
            (
                "a TEXT REFERENCES o ON DELETE SET",
                "SET NULL/DEFAULT required",
            ),
            (
                "a TEXT REFERENCES o ON DELETE CASCADE ON DELETE CASCADE",
                "only once",
            ),
            ("a TEXT CHECK a", "expected '(' after CHECK"),
            ("a TEXT CHECK (a = 'x'", "unbalanced"),
            ("a TEXT CHECK (a = 'x' b)", "trailing tokens"),
            ("a TEXT CHECK (a = ?)", "a placeholder"),
            ("a INTEGER CHECK (1 + sum(a) > 1)", "the aggregate sum"),
            ("a INTEGER CHECK (max(a) > 1)", "the aggregate max"),
            (
                "a INTEGER CHECK (min((a), 'x,') > 1 AND min('x,y') > 1)",
                "the aggregate min",
            ),
        ] {
            let refusal = table_refusal(list).unwrap_or_else(|| panic!("admitted: {list}"));
            assert!(refusal.contains(reason), "{list}: {refusal}");
        }
    }

    #[test]
    fn index_keys_and_predicates_are_read_to_their_end() {
        for (keys, tail) in [
            ("a", ""),
            ("a ASC, b DESC, c", ""),
            ("a", "WHERE a IS NOT NULL AND length(b) > 2"),
        ] {
            assert_eq!(index_refusal(keys, tail), None, "{keys} {tail}");
        }
        for (keys, tail) in [
            ("", ""),
            ("a,", ""),
            ("a ASC DESC", ""),
            ("lower(a)", ""),
            ("a", "WHERE"),
            ("a", "WHERE a = ?"),
            ("a", "WHERE count(a) > 1"),
            ("a", "WHERE a = 1 b"),
            ("a", "USING btree"),
        ] {
            assert!(index_refusal(keys, tail).is_some(), "{keys} {tail}");
        }
    }
}
