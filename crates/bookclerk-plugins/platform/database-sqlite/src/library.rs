//! Libraries for tests, opened from a copy of a finished schema.
//!
//! Applying the host schema to an empty database takes most of a short
//! database test, and nearly every test needs one. The first test of a test
//! binary to ask applies the schema once and keeps the result in a file (the
//! template); every later one, in this process or another, starts from a
//! copy. Opening still runs [`apply_host_schema`], which finds the schema
//! current.
//!
//! Once the schema is in place, [`open_memory`] and [`open_library`]
//! type-check every plain statement against it the way the plugin host's
//! proxy does ([`check_host_statement`]): SQL that SQLite runs and the SQL
//! contract leaves out is refused here too. A test's own engine-specific SQL
//! goes through
//! [`with_uncapped_reads`](bookclerk_db_exec::begin_gate::with_uncapped_reads);
//! a test of the adapter itself opens [`open_memory_unchecked`] or
//! [`open_library_unchecked`].
//!
//! The template belongs to one build of one executable: its name covers the
//! executable's path, size and modification time. A change to the schema or to
//! the code that applies it rebuilds the executable, so a stale template is
//! never read. Tests of the schema and its migrations do not come through
//! here; they apply it to an empty database.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use bookclerk_db_exec::begin_gate::BeginGate;
use bookclerk_library_schema::test_support::check_host_statement;
use bookclerk_library_schema::{apply_host_schema, LibraryError, Result};
use sea_orm::{Database, DatabaseConnection, DbBackend, DbErr};
use tokio::sync::OnceCell;

use crate::sqlite::{connect, open, open_proxy, SqliteProxy};

/// Opens an in-memory library with the host schema applied, which holds
/// plain statements to the SQL contract.
///
/// # Errors
///
/// Returns [`LibraryError`] when the database cannot be opened or the schema
/// fails.
pub async fn open_memory() -> Result<DatabaseConnection> {
    checked(SqliteProxy::new(memory_connection().await?).map_err(other)?).await
}

/// [`open_memory`] without the statement check, for tests of the adapter
/// side, which runs SQL already lowered for SQLite.
///
/// # Errors
///
/// Returns [`LibraryError`] when the database cannot be opened or the schema
/// fails.
pub async fn open_memory_unchecked() -> Result<DatabaseConnection> {
    let db = connect(memory_connection().await?)
        .await
        .map_err(LibraryError::Orm)?;
    apply_host_schema(&db).await?;
    Ok(db)
}

/// Opens the library at `path` with the host schema applied, creating it
/// when no file is there. Plain statements are held to the SQL contract.
///
/// An existing database is opened as it is and brought up to the schema.
///
/// # Errors
///
/// Returns [`LibraryError`] when the database cannot be created or opened, or
/// the schema fails.
pub async fn open_library(path: &Path) -> Result<DatabaseConnection> {
    create_library(path).await?;
    checked(open_proxy(path).await.map_err(LibraryError::Orm)?).await
}

/// [`open_library`] without the statement check, for tests of the adapter
/// side, which runs SQL already lowered for SQLite.
///
/// # Errors
///
/// Returns [`LibraryError`] when the database cannot be created or opened, or
/// the schema fails.
pub async fn open_library_unchecked(path: &Path) -> Result<DatabaseConnection> {
    create_library(path).await?;
    let db = open(path).await.map_err(LibraryError::Orm)?;
    apply_host_schema(&db).await?;
    Ok(db)
}

/// Connects SeaORM to `proxy`, brings it up to the host schema and from then
/// on holds plain statements to the SQL contract.
///
/// # Errors
///
/// Returns [`LibraryError`] when the connection or the schema fails.
async fn checked(proxy: SqliteProxy) -> Result<DatabaseConnection> {
    let (gate, handle) = BeginGate::new(proxy);
    let db = Database::connect_proxy(DbBackend::Sqlite, Arc::new(Box::new(gate)))
        .await
        .map_err(LibraryError::Orm)?;
    apply_host_schema(&db).await?;
    handle.check_statements(Some(check_host_statement));
    Ok(db)
}

/// Creates the library file at `path` with the host schema applied, for a
/// test that opens the file itself. An existing file is left as it is.
///
/// # Errors
///
/// Returns [`LibraryError`] when the file cannot be written.
pub async fn create_library(path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(other)?;
    }
    std::fs::copy(template().await?, path).map_err(other)?;
    Ok(())
}

/// An in-memory connection holding the finished host schema, for a test that
/// wraps the connection itself.
///
/// # Errors
///
/// Returns [`LibraryError`] when the template cannot be built or read.
pub async fn memory_connection() -> Result<rusqlite::Connection> {
    let source = rusqlite::Connection::open_with_flags(
        template().await?,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(other)?;
    let mut conn = rusqlite::Connection::open_in_memory().map_err(other)?;
    rusqlite::backup::Backup::new(&source, &mut conn)
        .and_then(|backup| backup.step(-1))
        .map_err(other)?;
    Ok(conn)
}

/// The template file of this executable, built when it does not exist yet.
///
/// # Errors
///
/// Returns [`LibraryError`] when the executable cannot be identified or the
/// template cannot be built.
async fn template() -> Result<&'static Path> {
    /// The template of this process.
    static TEMPLATE: OnceCell<PathBuf> = OnceCell::const_new();
    TEMPLATE
        .get_or_try_init(|| async {
            let exe = std::env::current_exe().map_err(other)?;
            let (dir, name) = (template_dir(&exe), TemplateName::of(&exe)?);
            let path = dir.join(name.file());
            if !path.exists() {
                std::fs::create_dir_all(&dir).map_err(other)?;
                remove_older(&dir, &name);
                build(&dir, &path).await?;
            }
            Ok(path)
        })
        .await
        .map(PathBuf::as_path)
}

/// What a template's file name says about the executable it belongs to.
struct TemplateName {
    /// Hash of the executable's path: the same for every build of it.
    exe: u64,
    /// Hash of its size and modification time: another for every build.
    build: u64,
}

impl TemplateName {
    /// Names the template of the executable at `exe`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the executable's metadata cannot be read.
    fn of(exe: &Path) -> Result<Self> {
        let meta = std::fs::metadata(exe).map_err(other)?;
        let modified = meta
            .modified()
            .map_err(other)?
            .duration_since(UNIX_EPOCH)
            .map_err(other)?;
        Ok(Self {
            exe: hash_of(exe),
            build: hash_of((meta.len(), modified)),
        })
    }

    /// The start of the file name of every template of this executable.
    fn prefix(&self) -> String {
        format!("{:016x}-", self.exe)
    }

    /// The file name of this build's template.
    fn file(&self) -> String {
        format!("{}{:016x}.db", self.prefix(), self.build)
    }
}

/// Hashes `value` the same way in every process of one executable.
fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Where templates are kept: `tmp/library-schema` in the Cargo target
/// directory `exe` was built into, or under the system's temporary directory
/// when it runs from elsewhere (an extracted nextest archive).
fn template_dir(exe: &Path) -> PathBuf {
    exe.ancestors()
        .find(|dir| dir.join("CACHEDIR.TAG").is_file())
        .map_or_else(
            || std::env::temp_dir().join("bookclerk-library-schema"),
            |target| target.join("tmp").join("library-schema"),
        )
}

/// Removes the templates of earlier builds of the executable `name` is for.
///
/// Best effort: one that stays only takes up space.
fn remove_older(dir: &Path, name: &TemplateName) {
    let (prefix, current) = (name.prefix(), name.file());
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if file.ends_with(".db") && file.starts_with(&prefix) && *file != *current {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Applies the host schema to an empty database and puts it at `path`.
///
/// Several processes may do this at once: each builds a file of its own and
/// the last rename wins, so a reader never sees half a template.
///
/// # Errors
///
/// Returns [`LibraryError`] when the schema fails or the file cannot be
/// written.
async fn build(dir: &Path, path: &Path) -> Result<()> {
    let draft = dir.join(format!("{}.draft", uuid::Uuid::new_v4().simple()));
    let db = open(&draft).await.map_err(LibraryError::Orm)?;
    apply_host_schema(&db).await?;
    db.close().await.map_err(LibraryError::Orm)?;
    {
        // One plain file, with no write-ahead log beside it.
        let conn = rusqlite::Connection::open(&draft).map_err(other)?;
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(other)?;
        conn.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))
            .map_err(other)?;
    }
    match std::fs::rename(&draft, path) {
        // Windows refuses to replace a file another test is reading; that
        // file is the same template.
        Err(_) if path.exists() => {
            let _ = std::fs::remove_file(&draft);
            Ok(())
        }
        result => result.map_err(other),
    }
}

/// Wraps an error of the template's own steps.
fn other(err: impl std::fmt::Display) -> LibraryError {
    LibraryError::Orm(DbErr::Custom(format!("library schema template: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row and object of `conn` that does not hold a time or a process
    /// name, in a fixed order.
    fn contents(conn: &rusqlite::Connection) -> Vec<String> {
        let list = |sql: &str| -> Vec<String> {
            let mut stmt = conn.prepare(sql).unwrap();
            let columns = stmt.column_count();
            let rows = stmt
                .query_map([], |row| {
                    (0..columns)
                        .map(|i| row.get_ref(i).map(|v| format!("{v:?}")))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap();
            let mut out: Vec<String> = rows.map(|row| row.unwrap().join("|")).collect();
            out.sort();
            out
        };
        let mut out = list("SELECT type, name, tbl_name, sql FROM sqlite_schema");
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|name| name.unwrap())
            .collect();
        for table in tables {
            let columns: Vec<String> = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .map(|name| name.unwrap())
                .filter(|name| !name.ends_with("_at") && name != "holder")
                .map(|name| format!("\"{name}\""))
                .collect();
            for row in list(&format!("SELECT {} FROM \"{table}\"", columns.join(","))) {
                out.push(format!("{table}: {row}"));
            }
        }
        out
    }

    #[tokio::test]
    async fn a_copy_holds_what_applying_the_schema_makes() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("fresh.db");
        let db = open(&fresh).await.unwrap();
        apply_host_schema(&db).await.unwrap();
        db.close().await.unwrap();
        let copied = dir.path().join("nested").join("copied.db");
        open_library(&copied).await.unwrap().close().await.unwrap();

        let expected = contents(&rusqlite::Connection::open(&fresh).unwrap());
        assert!(expected.len() > 100, "the schema has objects");
        assert_eq!(
            contents(&rusqlite::Connection::open(&copied).unwrap()),
            expected
        );
        assert_eq!(contents(&memory_connection().await.unwrap()), expected);
    }

    #[tokio::test]
    async fn an_existing_library_is_opened_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE kept (id INTEGER); INSERT INTO kept VALUES (7)")
                .unwrap();
        }
        // Whether the schema applies over a foreign table is not this
        // test's concern, only that the file was not replaced.
        drop(open_library(&path).await);
        let conn = rusqlite::Connection::open(&path).unwrap();
        let kept: i64 = conn
            .query_row("SELECT id FROM kept", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, 7);
    }

    #[test]
    fn another_build_of_an_executable_gets_another_template() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("test-binary");
        std::fs::write(&exe, b"one").unwrap();
        let first = TemplateName::of(&exe).unwrap();
        std::fs::write(&exe, b"another").unwrap();
        let second = TemplateName::of(&exe).unwrap();
        assert_eq!(first.prefix(), second.prefix());
        assert_ne!(first.file(), second.file());

        let other_exe = dir.path().join("other.db");
        for file in [first.file(), second.file()] {
            std::fs::write(dir.path().join(file), b"").unwrap();
        }
        std::fs::write(&other_exe, b"").unwrap();
        remove_older(dir.path(), &second);
        assert!(!dir.path().join(first.file()).exists());
        assert!(dir.path().join(second.file()).exists());
        assert!(other_exe.exists());
    }

    #[test]
    fn templates_live_in_the_target_directory_when_there_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("debug").join("deps").join("test-binary");
        assert_eq!(
            template_dir(&exe),
            std::env::temp_dir().join("bookclerk-library-schema")
        );
        std::fs::write(dir.path().join("CACHEDIR.TAG"), b"").unwrap();
        assert_eq!(
            template_dir(&exe),
            dir.path().join("tmp").join("library-schema")
        );
    }
}
