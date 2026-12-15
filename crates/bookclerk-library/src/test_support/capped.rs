//! A library over an adapter that refuses replies past byte, cell and bind
//! caps a test sets, the way a database plugin refuses a reply past its
//! advertised limits. For store and control-plane tests of paged reads.

#![allow(clippy::unwrap_used, clippy::missing_panics_doc)]

use crate::LibraryStore;

/// Work [`TextCapped`] runs after the first part page is read.
pub type PartPageSweep = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Stands in for an adapter that refuses a read whose rows carry more than
/// `cap` bytes of text, the way a plugin refuses a reply past its
/// `maxResultBytes`, at a cap the test picks.
pub struct TextCapped {
    /// The engine every statement goes to.
    pub inner: Box<dyn sea_orm::ProxyDatabaseTrait>,
    /// Most bytes of text one reply may carry, once set (0 until then, so
    /// the fixture can store a book the host's own writes read back whole).
    pub cap: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Most binds one read may carry (0: no limit), the way a plugin
    /// refuses a statement past its `maxBinds`.
    pub max_binds: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// How many reads were refused for exceeding the reply byte cap.
    pub reply_refusals: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Runs once after the first part page is read: a second connection's
    /// sweep of orphan parts, for a test of a sweep racing a read.
    pub sweep_on_part_page: std::sync::Mutex<Option<Box<dyn FnOnce() -> PartPageSweep + Send>>>,
    /// Most bytes one text cell of a reply may carry, once set (0 until
    /// then), the way a plugin refuses a cell past its `maxCellBytes`.
    pub max_cell: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl std::fmt::Debug for TextCapped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextCapped").finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl sea_orm::ProxyDatabaseTrait for TextCapped {
    async fn query(
        &self,
        statement: sea_orm::Statement,
    ) -> std::result::Result<Vec<sea_orm::ProxyRow>, sea_orm::DbErr> {
        let binds = statement.values.as_ref().map_or(0, |values| values.0.len());
        let max_binds = self.max_binds.load(std::sync::atomic::Ordering::SeqCst);
        if max_binds > 0 && binds > max_binds {
            return Err(sea_orm::DbErr::Custom(
                bookclerk_plugin_abi::LimitExceeded::new(
                    "maxBinds",
                    u64::try_from(max_binds).unwrap(),
                    u64::try_from(binds).unwrap(),
                )
                .to_message(),
            ));
        }
        let parts = statement.sql.contains("FROM \"window_book_parts\"");
        let rows = self.inner.query(statement).await?;
        if parts {
            let sweep = self.sweep_on_part_page.lock().unwrap().take();
            if let Some(sweep) = sweep {
                sweep().await;
            }
        }
        let max_cell = self.max_cell.load(std::sync::atomic::Ordering::SeqCst);
        let widest = rows
            .iter()
            .flat_map(|row| row.values.values())
            .map(|value| match value {
                sea_orm::Value::String(Some(text)) => text.len(),
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        if max_cell > 0 && widest > max_cell {
            return Err(sea_orm::DbErr::Custom(
                bookclerk_plugin_abi::LimitExceeded::new(
                    "maxCellBytes",
                    u64::try_from(max_cell).unwrap(),
                    u64::try_from(widest).unwrap(),
                )
                .to_message(),
            ));
        }
        let used: usize = rows
            .iter()
            .flat_map(|row| row.values.values())
            .map(|value| match value {
                sea_orm::Value::String(Some(text)) => text.len(),
                _ => 0,
            })
            .sum();
        let cap = self.cap.load(std::sync::atomic::Ordering::SeqCst);
        if cap > 0 && used > cap {
            self.reply_refusals
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Err(sea_orm::DbErr::Custom(
                bookclerk_plugin_abi::LimitExceeded::new(
                    "maxResultBytes",
                    u64::try_from(cap).unwrap(),
                    u64::try_from(used).unwrap(),
                )
                .to_message(),
            ));
        }
        Ok(rows)
    }

    async fn execute(
        &self,
        statement: sea_orm::Statement,
    ) -> std::result::Result<sea_orm::ProxyExecResult, sea_orm::DbErr> {
        self.inner.execute(statement).await
    }

    async fn begin(&self) {
        self.inner.begin().await;
    }

    async fn commit(&self) {
        self.inner.commit().await;
    }

    async fn rollback(&self) {
        self.inner.rollback().await;
    }

    async fn ping(&self) -> std::result::Result<(), sea_orm::DbErr> {
        self.inner.ping().await
    }
}

/// The caps of a `capped_store`, set once its fixture is stored.
#[derive(Default)]
pub struct Caps {
    /// Most bytes of text one reply may carry (0: no cap).
    pub reply: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Most bytes one text cell may carry (0: no cap).
    pub cell: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Most binds one read may carry (0: no cap).
    pub binds: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Reads that exceeded the reply byte cap.
    pub reply_refusals: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// A library over [`TextCapped`] around `inner` (the test crate's SQLite
/// engine on `dir/library.db`) with no caps yet, and the caps to set once
/// the fixture is stored.
pub async fn capped_store_over(
    dir: &std::path::Path,
    inner: Box<dyn sea_orm::ProxyDatabaseTrait>,
) -> (LibraryStore, Caps) {
    let caps = Caps::default();
    let engine = TextCapped {
        sweep_on_part_page: Default::default(),
        inner,
        cap: std::sync::Arc::clone(&caps.reply),
        max_binds: std::sync::Arc::clone(&caps.binds),
        reply_refusals: std::sync::Arc::clone(&caps.reply_refusals),
        max_cell: std::sync::Arc::clone(&caps.cell),
    };
    let db = sea_orm::Database::connect_proxy(
        sea_orm::DbBackend::Sqlite,
        std::sync::Arc::new(Box::new(engine)),
    )
    .await
    .unwrap();
    crate::apply_host_schema(&db).await.unwrap();
    crate::configure_master_key(dir).unwrap();
    (LibraryStore::from_connection(db), caps)
}
