//! D1 read views: a consistent export of the live database, loaded into a
//! local SQLite file.
//!
//! D1 has no read transaction a backup can hold across calls, so a read
//! view is built from D1's own export instead:
//!
//! 1. [`crate::d1::export_database`] asks D1 for an export, which reads at
//!    one bookmark and blocks other queries while it runs, and returns a
//!    presigned link to the SQL dump on the R2 export host.
//! 2. [`crate::d1::download_export`] downloads the dump.
//! 3. [`crate::dump::load_dump`] loads it into a new SQLite file under the
//!    guest's temporary folder, refusing any action a D1 export never takes.
//! 4. The file is opened like the SQLite adapter's own units and registered
//!    as a read view with [`bookclerk_db_guest::guest_open_read_view`], so
//!    capture reads it through the same handle calls as on SQLite.
//!
//! Closing the view deletes the file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use bookclerk_plugin_abi::{DbUnitHandle, PluginError};
use tokio::sync::Mutex;

use crate::D1Proxy;

/// Result of a read-view call, with a typed plugin error.
type Result<T> = std::result::Result<T, PluginError>;

/// A read view's local file and whether its handle is closed yet.
struct View {
    /// The SQLite file the view reads.
    path: PathBuf,
    /// Set once the guest handle is closed; the entry stays until the file
    /// is deleted, so a failed delete is reported and can be retried.
    closed: bool,
}

/// Read views of this guest process, by handle id, until their files are
/// deleted.
static VIEWS: LazyLock<Mutex<HashMap<String, View>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Turns a D1 or SQLite error into a typed plugin error.
fn internal(err: impl std::fmt::Display) -> PluginError {
    PluginError::internal(err.to_string())
}

/// Deletes a view's local file and its SQLite sidecars; a file that is
/// already gone is not an error.
///
/// # Errors
///
/// When a file exists and cannot be deleted, or the path is not UTF-8.
fn remove_files(path: &Path) -> Result<()> {
    let path = path
        .to_str()
        .ok_or_else(|| internal(format!("view path {} is not UTF-8", path.display())))?;
    bookclerk_plugin_database_sqlite::drop_unit_files(path).map_err(internal)
}

/// Loads `dump` into a new SQLite file at `path`.
///
/// # Errors
///
/// Returns when the file cannot be created or the dump is refused or does
/// not load.
fn load_file(path: &Path, dump: &str) -> Result<()> {
    let mut conn = rusqlite::Connection::open(path).map_err(internal)?;
    crate::dump::load_dump(&mut conn, dump).map_err(internal)?;
    conn.close().map_err(|(_, err)| internal(err))
}

/// A new, unused path for a view file in `dir`.
fn view_path(dir: &Path) -> PathBuf {
    dir.join(format!(
        "bookclerk-d1-view-{}.db",
        uuid::Uuid::new_v4().simple()
    ))
}

/// Exports the live database behind `live`, loads it locally and registers
/// it as a read view.
///
/// # Errors
///
/// Returns when the export, download or load fails; nothing is left behind.
pub async fn open_read_view(live: &D1Proxy) -> Result<DbUnitHandle> {
    let link = crate::d1::export_database(
        live.api_base(),
        live.account_id(),
        live.api_token(),
        live.database_id(),
    )
    .await
    .map_err(internal)?;
    let dump = crate::d1::download_export(&link).await.map_err(internal)?;
    open_view_from_dump(dump).await
}

/// Loads an export `dump` into a new local file and registers it as a read
/// view.
///
/// # Errors
///
/// Returns when the dump is refused or does not load; nothing is left
/// behind.
pub async fn open_view_from_dump(dump: String) -> Result<DbUnitHandle> {
    open_view_at(view_path(&std::env::temp_dir()), dump).await
}

/// [`open_view_from_dump`] into the file at `path`.
///
/// # Errors
///
/// As [`open_view_from_dump`]; a failed cleanup is named beside the error.
async fn open_view_at(path: PathBuf, dump: String) -> Result<DbUnitHandle> {
    let opened = async {
        // Loading parses and inserts up to a `MAX_D1_EXPORT_BYTES` dump: keep it off the
        // thread the guest's RPC tasks run on.
        let file = path.clone();
        tokio::task::spawn_blocking(move || load_file(&file, &dump))
            .await
            .map_err(internal)??;
        let conn = bookclerk_plugin_database_sqlite::open(&path)
            .await
            .map_err(internal)?;
        bookclerk_db_guest::guest_open_read_view(Some(conn)).await
    }
    .await;
    match opened {
        Ok(handle) => {
            VIEWS.lock().await.insert(
                handle.id.clone(),
                View {
                    path,
                    closed: false,
                },
            );
            Ok(handle)
        }
        Err(err) => match remove_files(&path) {
            Ok(()) => Err(err),
            Err(cleanup) => Err(internal(format!(
                "{err}; the partial view file was not deleted: {cleanup}"
            ))),
        },
    }
}

/// Whether `id` names one of this guest's read views.
pub async fn is_read_view(id: &str) -> bool {
    VIEWS.lock().await.contains_key(id)
}

/// Closes the read view `id` and deletes its file, or `None` when `id` is
/// not one.
///
/// A file that cannot be deleted is reported and stays registered, so a
/// later close of the same id retries the delete. The handle is closed only
/// once, so an error closing it is reported with the first close even when
/// the delete fails too.
pub async fn close_read_view(id: &str) -> Option<Result<()>> {
    let mut views = VIEWS.lock().await;
    let view = views.get_mut(id)?;
    let mut closed = Ok(());
    if !view.closed {
        closed = bookclerk_db_guest::guest_close_handle(id).await;
        view.closed = true;
    }
    if let Err(cleanup) = remove_files(&view.path) {
        return Some(Err(combine_close_errors(closed, cleanup)));
    }
    views.remove(id);
    Some(closed)
}

/// The error a close reports when the view file could not be deleted:
/// `cleanup` alone, or with the handle's close error when that failed too.
///
/// # Arguments
///
/// * `closed` - the result of closing the handle in this call.
/// * `cleanup` - why the view file could not be deleted.
fn combine_close_errors(closed: Result<()>, cleanup: PluginError) -> PluginError {
    match closed {
        Ok(()) => cleanup,
        Err(err) => internal(format!(
            "{err}; the view file was not deleted either: {cleanup}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_error_is_kept_when_the_delete_also_fails() {
        let cleanup = || internal("delete refused");
        let both = combine_close_errors(Err(internal("close refused")), cleanup());
        assert!(both.to_string().contains("close refused"), "{both}");
        assert!(both.to_string().contains("delete refused"), "{both}");
        let alone = combine_close_errors(Ok(()), cleanup());
        assert!(alone.to_string().contains("delete refused"), "{alone}");
        assert!(!alone.to_string().contains("close refused"), "{alone}");
    }

    /// The dump of a small binding.
    const DUMP: &str = "PRAGMA defer_foreign_keys=TRUE;\n\
        CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);\n\
        INSERT INTO \"notes\" (\"id\",\"body\") VALUES(1,'kept');\n\
        INSERT INTO \"sqlite_sequence\" VALUES('notes',1);\n";

    #[tokio::test]
    async fn a_view_reads_the_dump_and_closing_deletes_its_file() {
        let handle = open_view_from_dump(DUMP.into()).await.unwrap();
        assert!(!handle.replaces_in_place);
        assert!(is_read_view(&handle.id).await);
        let path = VIEWS.lock().await.get(&handle.id).unwrap().path.clone();
        assert!(path.exists());
        let identity = bookclerk_db_guest::guest_export_handle_identity(&handle.id)
            .await
            .unwrap();
        assert!(
            identity
                .iter()
                .any(|row| row.table == "notes" && row.last >= 1),
            "{identity:?}"
        );
        close_read_view(&handle.id).await.unwrap().unwrap();
        assert!(!path.exists());
        assert!(!is_read_view(&handle.id).await);
        assert!(close_read_view(&handle.id).await.is_none());
    }

    #[tokio::test]
    async fn a_refused_dump_leaves_no_view_or_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = view_path(dir.path());
        let err = open_view_at(path.clone(), "ATTACH DATABASE 'x.db' AS x;".into())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("refused"), "{err}");
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let file = format!("{}{suffix}", path.display());
            assert!(!Path::new(&file).exists(), "{file} was left behind");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_dump_that_leaves_a_transaction_open_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let err = open_view_at(
            view_path(dir.path()),
            "BEGIN TRANSACTION;\nCREATE TABLE t (a);\nINSERT INTO t VALUES (1);\n".into(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("transaction"), "{err}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
