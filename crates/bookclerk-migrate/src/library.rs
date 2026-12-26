//! Import classic `LibationContext.db` into bookclerk library.db.

use std::collections::HashMap;
use std::path::Path;

use bookclerk_library::{
    content_kind_from_classic, AcquireStatus, LibraryStore, NewBook, UserBookFields,
};
use chrono::{DateTime, NaiveDateTime, Utc};

use crate::error::Result;
use crate::files::{storage_key_for, AudioPathMap};
use crate::libation_db::{read_libation_db, LibationDbLimits};

#[derive(Debug, Default)]
/// Counts and warnings from importing a classic `LibationContext.db`.
pub struct LibraryImportSummary {
    /// Library rows upserted from classic `LibraryBooks` (deleted rows skipped).
    pub books: usize,
    /// Titles whose classic `BookStatus` maps to [`AcquireStatus::Acquired`].
    pub acquired: usize,
    /// Titles that resolved a local audio path under `books_root`.
    pub storage_keys: usize,
    /// Operator-facing import notes (reserved; currently unused by the importer).
    pub warnings: Vec<String>,
}

/// Import books from classic EF Core SQLite `LibationContext.db`.
///
/// # Arguments
///
/// * `classic_db` - Filesystem path (`classic_db`).
/// * `store` - `store` input for this call.
/// * `audio_paths` - Filesystem path (`audio_paths`).
/// * `books_root` - Filesystem path (`books_root`).
/// * `account_id_map` - String `account_id_map` for this call.
/// * `dry_run` - Boolean flag `dry_run`.
///
/// # Returns
///
/// On success, the inner `LibraryImportSummary` value.
///
/// # Errors
///
/// Returns an error when the file is not a Libation library, holds more than
/// [`read_libation_db`] accepts, or a store write fails.
pub async fn import_library_db(
    classic_db: &Path,
    store: &LibraryStore,
    plugin_key: &str,
    audio_paths: &AudioPathMap,
    books_root: &Path,
    account_id_map: &HashMap<(String, String), String>,
    _dry_run: bool,
) -> Result<LibraryImportSummary> {
    let mut summary = LibraryImportSummary::default();
    // Read up front: the connection can't be held across an `.await`.
    let rows = read_libation_db(classic_db, &LibationDbLimits::DEFAULT)?;

    for row in rows {
        if row.asin.is_empty() {
            continue;
        }

        let account_id = account_id_map
            .get(&(row.account.clone(), row.locale.clone()))
            .cloned()
            .or_else(|| {
                // Locale mismatch fallback: any mapping for this AccountId.
                account_id_map
                    .iter()
                    .find(|((id, _), _)| id == &row.account)
                    .map(|(_, v)| v.clone())
            })
            .unwrap_or_else(|| row.account.clone());

        // Ensure account row exists even if AccountsSettings was missing.
        let _ = store
            .upsert_account(plugin_key, &account_id, &row.locale, None, true, "audible")
            .await;

        let title = if row.subtitle.trim().is_empty() {
            row.title.clone()
        } else {
            format!("{}: {}", row.title, row.subtitle.trim())
        };

        let content_kind = content_kind_from_classic(row.content_type);
        // Classic clears series order on podcast parents.
        let series_index = if content_kind == "podcast" {
            None
        } else {
            row.series_order.filter(|s| !s.is_empty())
        };

        let record = store
            .upsert_book(&NewBook {
                product_id: row.asin.clone(),
                plugin_key: plugin_key.to_string(),
                asin: Some(row.asin.clone()),
                isbn: None,
                source: String::from("audible"),
                account_id: account_id.clone(),
                marketplace: row.locale.clone(),
                title,
                authors: row.authors.filter(|s| !s.is_empty()),
                narrators: row.narrators.filter(|s| !s.is_empty()),
                series: row.series_name.filter(|s| !s.is_empty()),
                series_index,
                series_asin: row.series_asin.filter(|s| !s.is_empty()),
                purchased_at: row.date_added.as_deref().and_then(parse_dt),
                publisher: None,
                length_minutes: row.length_minutes,
                is_abridged: row.is_abridged,
                content_kind,
                categories: None,
                subtitle: {
                    let s = row.subtitle.trim();
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.to_string())
                    }
                },
                published_at: row.date_published.as_deref().and_then(parse_dt),
            })
            .await?;

        let status = AcquireStatus::from_classic(row.book_status);
        let storage_key = audio_paths
            .get(&row.asin)
            .map(|p| storage_key_for(p, books_root));
        if storage_key.is_some() {
            summary.storage_keys += 1;
        }
        if status == AcquireStatus::Acquired {
            summary.acquired += 1;
        }

        store
            .set_holding_acquire_status(&record.holding_id, status, storage_key.as_deref(), None)
            .await?;

        let has_user_fields = row.tags.as_ref().is_some_and(|s| !s.is_empty())
            || row.rating_overall.is_some()
            || row.rating_performance.is_some()
            || row.rating_story.is_some()
            || row.is_finished;
        if has_user_fields {
            store
                .update_user_fields(
                    &record.holding_id,
                    &account_id,
                    &UserBookFields {
                        tags: row.tags.clone(),
                        rating_overall: row.rating_overall,
                        rating_performance: row.rating_performance,
                        rating_story: row.rating_story,
                        is_finished: Some(row.is_finished),
                    },
                )
                .await?;
        }

        summary.books += 1;
    }

    Ok(summary)
}

/// Parses a classic date as RFC 3339 or `YYYY-MM-DD HH:MM:SS[.frac]`; returns `None` when unparseable.
fn parse_dt(value: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f") {
        return Some(dt.and_utc());
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") {
        return Some(dt.and_utc());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    #[tokio::test]
    async fn imports_minimal_classic_db() {
        let dir = tempdir().unwrap();
        let classic = dir.path().join("LibationContext.db");
        {
            let conn = Connection::open(&classic).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE Books (
                    BookId INTEGER PRIMARY KEY,
                    AudibleProductId TEXT NOT NULL,
                    Title TEXT NOT NULL,
                    Subtitle TEXT NOT NULL DEFAULT '',
                    Description TEXT NOT NULL DEFAULT '',
                    LengthInMinutes INTEGER NOT NULL DEFAULT 0,
                    ContentType INTEGER NOT NULL DEFAULT 0,
                    Locale TEXT NOT NULL,
                    IsAbridged INTEGER NOT NULL DEFAULT 0,
                    IsSpatial INTEGER NOT NULL DEFAULT 0,
                    DatePublished TEXT,
                    Rating_OverallRating REAL NOT NULL DEFAULT 0,
                    Rating_PerformanceRating REAL NOT NULL DEFAULT 0,
                    Rating_StoryRating REAL NOT NULL DEFAULT 0
                );
                CREATE TABLE LibraryBooks (
                    BookId INTEGER PRIMARY KEY,
                    DateAdded TEXT NOT NULL,
                    Account TEXT NOT NULL,
                    IsDeleted INTEGER NOT NULL DEFAULT 0,
                    AbsentFromLastScan INTEGER NOT NULL DEFAULT 0,
                    IsAudiblePlus INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE UserDefinedItem (
                    BookId INTEGER PRIMARY KEY,
                    Tags TEXT NOT NULL DEFAULT '',
                    Rating_OverallRating REAL NOT NULL DEFAULT 0,
                    Rating_PerformanceRating REAL NOT NULL DEFAULT 0,
                    Rating_StoryRating REAL NOT NULL DEFAULT 0,
                    BookStatus INTEGER NOT NULL DEFAULT 0,
                    IsFinished INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE Contributors (
                    ContributorId INTEGER PRIMARY KEY,
                    Name TEXT NOT NULL
                );
                CREATE TABLE BookContributor (
                    BookId INTEGER NOT NULL,
                    ContributorId INTEGER NOT NULL,
                    Role INTEGER NOT NULL,
                    "Order" INTEGER NOT NULL,
                    PRIMARY KEY (BookId, ContributorId, Role)
                );
                CREATE TABLE Series (
                    SeriesId INTEGER PRIMARY KEY,
                    AudibleSeriesId TEXT NOT NULL,
                    Name TEXT
                );
                CREATE TABLE SeriesBook (
                    SeriesId INTEGER NOT NULL,
                    BookId INTEGER NOT NULL,
                    "Order" TEXT,
                    PRIMARY KEY (SeriesId, BookId)
                );

                INSERT INTO Books (BookId, AudibleProductId, Title, Subtitle, Locale)
                VALUES (1, 'B00TEST', 'Hello', 'World', 'us');
                INSERT INTO LibraryBooks (BookId, DateAdded, Account, IsDeleted)
                VALUES (1, '2024-01-02 03:04:05', 'user@example.com', 0);
                INSERT INTO UserDefinedItem (BookId, BookStatus) VALUES (1, 1);
                INSERT INTO Contributors (ContributorId, Name) VALUES (1, 'Ann Author');
                INSERT INTO BookContributor (BookId, ContributorId, Role, "Order")
                VALUES (1, 1, 1, 0);
                "#,
            )
            .unwrap();
        }

        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let mut paths = AudioPathMap::new();
        paths.insert(
            "B00TEST".into(),
            Path::new("/books/Ann Author/Hello/B00TEST.m4b").to_path_buf(),
        );
        let map = HashMap::from([(("user@example.com".into(), "us".into()), "cust-1".into())]);
        let summary = import_library_db(
            &classic,
            &store,
            "audible",
            &paths,
            Path::new("/books"),
            &map,
            false,
        )
        .await
        .unwrap();
        assert_eq!(summary.books, 1);
        assert_eq!(summary.acquired, 1);
        assert_eq!(summary.storage_keys, 1);
        let book = store
            .held_title("B00TEST", "cust-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.title, "Hello: World");
        assert_eq!(book.authors.as_deref(), Some("Ann Author"));
        assert_eq!(book.status, AcquireStatus::Acquired);
        assert_eq!(
            book.storage_key.as_deref(),
            Some("Ann Author/Hello/B00TEST.m4b")
        );
    }
}
