//! In-memory and file-backed SQLite profile stores for this crate's own
//! tests. Sibling crates open theirs through `bookclerk-db-testkit`.
//!
//! The integration-test targets under `tests/` include this file too, so the
//! moved store tests open their stores exactly as before.

use bookclerk_plugin_database_sqlite::library::{create_library, memory_connection};
use bookclerk_plugin_database_sqlite::sqlite::SqliteProxy;
use sea_orm::DbBackend;

use super::{Profile, ProfileStore};

/// An empty in-memory library under `profile`.
pub(crate) async fn memory(profile: Profile) -> ProfileStore {
    let conn = memory_connection().await.expect("open sqlite memory");
    let engine = SqliteProxy::new(conn).expect("sqlite proxy");
    ProfileStore::open(engine, DbBackend::Sqlite, profile)
        .await
        .expect("profile store")
}

/// An empty in-memory library held to `caps`, which may be narrower than
/// any adapter may advertise (see [`ProfileStore::open_with_capabilities`]).
// Only the integration-test targets under `tests/` call it now.
#[allow(dead_code)]
pub(crate) async fn memory_with(caps: bookclerk_plugin_abi::DbCapabilities) -> ProfileStore {
    let conn = memory_connection().await.expect("open sqlite memory");
    let engine = SqliteProxy::new(conn).expect("sqlite proxy");
    ProfileStore::open_with_capabilities(engine, DbBackend::Sqlite, Profile::Minimum, caps)
        .await
        .expect("profile store")
}

/// The store tests' default: the shipped adapters' advertisement.
// Only the integration-test targets under `tests/` call it now.
#[allow(dead_code)]
pub(crate) async fn store() -> crate::LibraryStore {
    memory(Profile::FirstParty).await.into_store()
}

/// A library on `dir/library.db` behind reply, cell and bind caps a
/// test sets ([`super::capped::capped_store_over`]).
pub(crate) async fn capped_store(
    dir: &std::path::Path,
) -> (crate::LibraryStore, super::capped::Caps) {
    let path = dir.join("library.db");
    create_library(&path).await.expect("create library");
    let conn = rusqlite::Connection::open(path).unwrap();
    let inner = SqliteProxy::new(conn).unwrap();
    super::capped::capped_store_over(dir, Box::new(inner)).await
}
