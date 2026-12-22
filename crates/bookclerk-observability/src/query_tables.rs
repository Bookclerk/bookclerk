//! Which of a local store's tables an observability query reads, so the
//! node that takes the query asks the other replicas for their unwritten
//! rows of just those tables.
//!
//! The query is the SQL an operator sends to `POST /api/observability/query`,
//! so this reads untrusted text. It parses it with `sqlparser` (the parser
//! DataFusion uses in the store), names every relation the statements
//! read, and maps each the way the store does: one of its tables by name,
//! or, for any other bare lower-case name, a dataset of `data_points`. When
//! the text does not parse, it answers every table, since asking for too
//! many only fetches rows the store then ignores, while asking for too
//! few would answer with rows missing.

use std::collections::BTreeSet;
use std::ops::ControlFlow;

use bookclerk_plugin_abi::observability::OBSERVABILITY_STORE_TABLES;
use sqlparser::ast::{visit_relations, Ident, ObjectNamePart, Statement};
use sqlparser::dialect::GenericDialect;
use sqlparser::parser::Parser;

/// The table that holds every dataset's rows.
const DATA_POINTS: &str = "data_points";

/// Whether `name` can be a dataset's name (`[a-z][a-z0-9_]{0,62}`), as the
/// store reads one.
fn is_dataset_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 63
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// An identifier as DataFusion resolves it: as written when quoted,
/// otherwise in lower case.
fn normalized(ident: &Ident) -> String {
    if ident.quote_style.is_some() {
        ident.value.clone()
    } else {
        ident.value.to_ascii_lowercase()
    }
}

/// The store tables `sql` reads, in the order of
/// [`OBSERVABILITY_STORE_TABLES`].
///
/// Each relation named by one bare identifier counts: a store table by its
/// name in any case (as the store matches them), any other dataset-shaped
/// name as `data_points`. A common table
/// expression's name counts too, which only asks for more than needed.
/// Qualified names (`a.b`) read nothing the store keeps, and the store
/// refuses them.
///
/// # Arguments
///
/// * `sql` - The query as the operator sent it.
///
/// # Returns
///
/// The table names; every one of them when `sql` is not one query.
#[must_use]
pub fn store_tables_read(sql: &str) -> Vec<&'static str> {
    // Only one plain query is read closely; anything else (a statement
    // the store refuses, or text that doesn't parse) asks for every table.
    let statements = match Parser::parse_sql(&GenericDialect {}, sql) {
        Ok(statements) if matches!(statements.as_slice(), [Statement::Query(_)]) => statements,
        _ => return OBSERVABILITY_STORE_TABLES.to_vec(),
    };
    let mut read = BTreeSet::new();
    let _ = visit_relations(&statements, |name| {
        if let [ObjectNamePart::Identifier(ident)] = name.0.as_slice() {
            let name = normalized(ident);
            if let Some(table) = OBSERVABILITY_STORE_TABLES
                .iter()
                .find(|table| table.eq_ignore_ascii_case(&name))
            {
                read.insert(*table);
            } else if is_dataset_name(&name) {
                read.insert(DATA_POINTS);
            }
        }
        ControlFlow::<()>::Continue(())
    });
    OBSERVABILITY_STORE_TABLES
        .into_iter()
        .filter(|table| read.contains(table))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_those_a_query_reads() {
        assert_eq!(
            store_tables_read("SELECT * FROM Logs l JOIN spans s ON l.trace_id = s.trace_id"),
            ["logs", "spans"]
        );
        assert_eq!(
            store_tables_read("SELECT count(*) FROM \"metrics\""),
            ["metrics"]
        );
        // The store matches its own table names in any case, quoted or not.
        assert_eq!(store_tables_read("SELECT 1 FROM \"LOGS\""), ["logs"]);
        assert_eq!(
            store_tables_read("SELECT 1 FROM \"Data_Points\""),
            ["data_points"]
        );
        // A name only mentioned, not read, asks for nothing.
        assert!(store_tables_read("SELECT logs FROM (SELECT 1 AS logs) x").is_empty());
        assert!(store_tables_read("SELECT 'logs', 'FROM spans'").is_empty());
        // Any other bare name read is a dataset of `data_points`.
        assert_eq!(store_tables_read("SELECT 1 FROM logsx"), ["data_points"]);
        assert_eq!(
            store_tables_read("SELECT COUNT(*) FROM /* metrics */ downloads"),
            ["data_points"]
        );
        assert_eq!(
            store_tables_read("SELECT COUNT(*) FROM \"select\""),
            ["data_points"]
        );
        assert_eq!(
            store_tables_read(
                "SELECT COUNT(*) FROM logs l JOIN spans s ON l.trace_id = s.trace_id, downloads d"
            ),
            ["logs", "spans", "data_points"]
        );
        assert_eq!(
            store_tables_read("SELECT COUNT(*) FROM (downloads d CROSS JOIN logs l)"),
            ["logs", "data_points"]
        );
        assert_eq!(
            store_tables_read("SELECT COUNT(*) FROM (SELECT * FROM logs) l, downloads d"),
            ["logs", "data_points"]
        );
        // A quoted name that isn't lower case, or a qualified one, reads
        // nothing the store keeps.
        assert!(store_tables_read("SELECT 1 FROM \"Users\"").is_empty());
        assert!(store_tables_read("SELECT 1 FROM other.logs").is_empty());
        // Text that does not parse, or is not one query, asks for every
        // table.
        assert_eq!(store_tables_read("SELEC"), OBSERVABILITY_STORE_TABLES);
        assert_eq!(
            store_tables_read("COPY logs TO '/tmp/out.parquet'"),
            OBSERVABILITY_STORE_TABLES
        );
        assert_eq!(
            store_tables_read("SELECT 1; SELECT 2"),
            OBSERVABILITY_STORE_TABLES
        );
    }
}
