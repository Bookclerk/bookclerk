//! Test helpers for this crate's tests: the library's shared helpers
//! (`bookclerk_library::test_support`, behind its `test-support` feature)
//! and SQLite profile stores.

pub(crate) use bookclerk_library::test_support::*;

/// In-memory and file-backed SQLite profile stores, as the library's own
/// tests open them. The library cannot offer these to other crates: the
/// SQLite plugin crate depends on the library.
pub(crate) mod sqlite {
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
}
