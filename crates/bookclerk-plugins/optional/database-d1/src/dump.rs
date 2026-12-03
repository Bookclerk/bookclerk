//! Loading a D1 export dump into a local SQLite file.
//!
//! A D1 export is a SQL script (`PRAGMA defer_foreign_keys`, `CREATE TABLE`,
//! `INSERT INTO`, `CREATE INDEX`, and the `sqlite_sequence` rows). The guest
//! did not write it, so it runs only under an authorizer that admits those
//! actions on the `main` schema and refuses everything else: no `ATTACH`,
//! triggers, views, virtual tables, drops, schema changes, other pragmas or
//! functions beyond the ones a dump uses to spell text. SQLite itself parses
//! the script, so what the authorizer sees is exactly what would run.
//!
//! This module is sans-IO over an open [`rusqlite::Connection`]: the guest,
//! the unit tests and the `d1_export_dump` fuzz target all call
//! [`load_dump`].

use std::sync::{Arc, Mutex};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::Connection;

/// Pragmas a D1 export may set.
const ALLOWED_PRAGMAS: &[&str] = &["defer_foreign_keys", "foreign_keys"];

/// Scalar functions a dump may call to spell text and blobs.
const ALLOWED_FUNCTIONS: &[&str] = &["char", "replace", "unhex", "unistr"];

/// Tables a dump may delete rows from (it resets the AUTOINCREMENT
/// sequence before re-inserting it).
const DELETABLE_TABLES: &[&str] = &["sqlite_sequence"];

/// Why a dump was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DumpError {
    /// The script asked for an action the loader does not admit; the string
    /// names it.
    Refused(String),
    /// SQLite could not run the script (syntax, constraint or I/O error).
    Sql(String),
}

impl std::fmt::Display for DumpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(what) => write!(f, "D1 export refused: {what}"),
            Self::Sql(err) => write!(f, "D1 export did not load: {err}"),
        }
    }
}

impl std::error::Error for DumpError {}

/// The schema an action targets is the local file's own (`main`), or none.
fn on_main(ctx: &AuthContext<'_>) -> bool {
    matches!(ctx.database_name, None | Some("main"))
}

/// The authorizer's verdict on one action, as `Err(description)` when it is
/// refused.
///
/// # Arguments
///
/// * `ctx` - the action SQLite is about to take while preparing a statement.
///
/// # Returns
///
/// `Ok(())` when a D1 export may take the action.
fn admit(ctx: &AuthContext<'_>) -> Result<(), String> {
    if !on_main(ctx) {
        return Err(format!(
            "an action on schema `{}`",
            ctx.database_name.unwrap_or_default()
        ));
    }
    match ctx.action {
        AuthAction::CreateTable { table_name } if !table_name.starts_with("_cf_") => Ok(()),
        AuthAction::CreateIndex { table_name, .. } if !table_name.starts_with("_cf_") => Ok(()),
        // CREATE writes its row into the schema table, and AUTOINCREMENT
        // inserts keep `sqlite_sequence` current.
        AuthAction::Insert { table_name } if !table_name.starts_with("_cf_") => Ok(()),
        AuthAction::Update {
            table_name: "sqlite_master" | "sqlite_sequence",
            ..
        } => Ok(()),
        AuthAction::Delete { table_name } if DELETABLE_TABLES.contains(&table_name) => Ok(()),
        AuthAction::Pragma { pragma_name, .. }
            if ALLOWED_PRAGMAS.contains(&pragma_name.to_ascii_lowercase().as_str()) =>
        {
            Ok(())
        }
        AuthAction::Function { function_name }
            if ALLOWED_FUNCTIONS.contains(&function_name.to_ascii_lowercase().as_str()) =>
        {
            Ok(())
        }
        // CREATE INDEX fills the new index through a REINDEX of it.
        AuthAction::Read { .. }
        | AuthAction::Select
        | AuthAction::Transaction { .. }
        | AuthAction::Reindex { .. } => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

/// Runs a D1 export script against `conn` under the dump authorizer.
///
/// `conn` should be a new, empty database file that the caller deletes when
/// loading fails: statements before a refused or failing one stay applied.
///
/// # Arguments
///
/// * `conn` - the local SQLite file the dump is loaded into.
/// * `script` - the export's SQL text.
///
/// # Errors
///
/// [`DumpError::Refused`] when the script asks for an action a D1 export
/// does not take, [`DumpError::Sql`] when SQLite cannot run it or it ends
/// with a transaction still open (closing the file would roll that back,
/// leaving a view without the rows the script wrote).
pub fn load_dump(conn: &mut Connection, script: &str) -> Result<(), DumpError> {
    let refused: Arc<Mutex<Option<String>>> = Arc::default();
    let seen = Arc::clone(&refused);
    conn.authorizer(Some(move |ctx: AuthContext<'_>| match admit(&ctx) {
        Ok(()) => Authorization::Allow,
        Err(what) => {
            if let Ok(mut slot) = seen.lock() {
                slot.get_or_insert(what);
            }
            Authorization::Deny
        }
    }))
    .map_err(|err| DumpError::Sql(err.to_string()))?;
    let result = conn.execute_batch(script);
    let unhook = conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
    let refused = refused.lock().ok().and_then(|mut slot| slot.take());
    match (result, refused) {
        (_, Some(what)) => Err(DumpError::Refused(what)),
        (Err(err), None) => Err(DumpError::Sql(err.to_string())),
        (Ok(()), None) => {
            unhook.map_err(|err| DumpError::Sql(err.to_string()))?;
            if conn.is_autocommit() {
                Ok(())
            } else {
                Err(DumpError::Sql(
                    "the dump ends with a transaction still open".into(),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dump in the shape D1's export writes.
    const DUMP: &str = "PRAGMA defer_foreign_keys=TRUE;\n\
        CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);\n\
        INSERT INTO \"notes\" (\"id\",\"body\") VALUES(1,'a;b');\n\
        INSERT INTO \"notes\" (\"id\",\"body\") VALUES(2,replace('x\\ny','\\n',char(10)));\n\
        DELETE FROM sqlite_sequence;\n\
        INSERT INTO \"sqlite_sequence\" VALUES('notes',2);\n\
        CREATE INDEX notes_body ON notes (body);\n";

    fn memory() -> Connection {
        Connection::open_in_memory().unwrap()
    }

    #[test]
    fn a_d1_export_loads() {
        let mut conn = memory();
        load_dump(&mut conn, DUMP).unwrap();
        let bodies: Vec<String> = conn
            .prepare("SELECT body FROM notes ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(bodies, ["a;b", "x\ny"]);
        let seq: i64 = conn
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'notes'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(seq, 2);
    }

    #[test]
    fn actions_a_dump_never_takes_are_refused() {
        for script in [
            "ATTACH DATABASE '/tmp/x.db' AS x;",
            "CREATE TABLE t (a); CREATE TRIGGER g AFTER INSERT ON t BEGIN DELETE FROM t; END;",
            "CREATE VIEW v AS SELECT 1;",
            "CREATE TABLE t (a); DROP TABLE t;",
            "PRAGMA writable_schema=ON;",
            "CREATE TABLE t (a); INSERT INTO t VALUES (load_extension('x'));",
            "CREATE TEMP TABLE t (a);",
            "CREATE TABLE t (a); ALTER TABLE t ADD COLUMN b;",
            "CREATE TABLE t (a); DELETE FROM t;",
            "CREATE TABLE _cf_KV (k);",
        ] {
            let mut conn = memory();
            let err = load_dump(&mut conn, script).unwrap_err();
            assert!(matches!(err, DumpError::Refused(_)), "{script}: {err}");
            let forbidden: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type IN ('trigger', 'view') \
                     OR name LIKE '\\_cf\\_%' ESCAPE '\\'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(forbidden, 0, "{script} created a refused object");
            let attached: i64 = conn
                .query_row("SELECT COUNT(*) FROM pragma_database_list", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(attached, 1, "{script} attached a database");
        }
    }

    #[test]
    fn a_broken_script_is_a_sql_error() {
        let mut conn = memory();
        let err = load_dump(&mut conn, "CREATE TABLE t (a); INSERT INTO t VALUES (").unwrap_err();
        assert!(matches!(err, DumpError::Sql(_)), "{err}");
    }

    #[test]
    fn a_dump_may_carry_its_own_transaction() {
        let mut conn = memory();
        load_dump(
            &mut conn,
            "BEGIN TRANSACTION; CREATE TABLE t (a); INSERT INTO t VALUES (1); COMMIT;",
        )
        .unwrap();
    }
}
