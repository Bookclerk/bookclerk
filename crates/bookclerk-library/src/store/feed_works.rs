//! Store feed entries that are work recommendations (`store_feed_works`)
//! and the queue of ISBNs the metadata providers place under their works
//! (`edition_lookups`).
//!
//! A feed whose storefront sells nothing (a bestseller list) names print
//! and ebook editions by ISBN. Each such entry is recorded here against the
//! feed's cached store call, and its ISBN is queued once for the
//! `edition_lookup` job, which asks the metadata providers'
//! `MetadataProvider.editions` for the work it belongs to and that work's
//! audio editions. Discover then matches the entry to candidates by work and
//! looks the audio ISBNs up at the storefronts that sell them (see
//! `docs/adr/storefront-feeds.md`).

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::keyset::{read_keyset, read_keyset_limit, KeyOrder};
use super::library_model::find_chunked;
use super::LibraryStore;
use crate::entities::{edition_lookups, store_feed_works};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// How long a placed or not-found ISBN stays answered before it is asked
/// again, so new audio editions of a listed work are found.
pub const EDITION_LOOKUP_REFRESH: Duration = Duration::days(30);

/// The first wait after a failed lookup; each further failure doubles it up
/// to [`EDITION_LOOKUP_MAX_BACKOFF`].
pub const EDITION_LOOKUP_BASE_BACKOFF: Duration = Duration::seconds(60);

/// The longest wait between failed lookups of one ISBN.
pub const EDITION_LOOKUP_MAX_BACKOFF: Duration = Duration::hours(1);

/// The most audio ISBNs kept for one placed ISBN.
pub const MAX_LOOKUP_AUDIO_ISBNS: usize = 16;

/// Feed entries one multi-row insert carries: six binds each keeps a
/// statement far under the smallest `maxBinds` a database plugin may
/// advertise, and a 100-entry feed is nine statements.
const FEED_WORK_ROWS_PER_STATEMENT: usize = 25;

/// Longest title or author text kept for a feed entry, in bytes, so a
/// full feed's batch stays within the smallest request payload.
const MAX_FEED_WORK_TEXT_BYTES: usize = 256;

/// Lookups one batch finishes: one statement each, well under the
/// smallest `maxStatements` floor.
const FINISH_LOOKUPS_PER_BATCH: usize = 50;

/// `text` cut to at most [`MAX_FEED_WORK_TEXT_BYTES`] bytes, at a
/// character boundary.
///
/// # Arguments
///
/// * `text` - A title or author line from a feed entry.
///
/// # Returns
///
/// The longest prefix within the cap.
fn clip(text: &str) -> &str {
    if text.len() <= MAX_FEED_WORK_TEXT_BYTES {
        return text;
    }
    let mut end = MAX_FEED_WORK_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// One print or ebook entry of a feed, as Discover records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedWork {
    /// Position of the entry in the feed's answer, from 0.
    pub position: u32,
    /// Rank on the list, from 1.
    pub rank: u32,
    /// The entry's ISBN-13.
    pub isbn: String,
    /// The entry's title as the feed gave it.
    pub title: String,
    /// The entry's authors, comma-separated, when given.
    pub authors: Option<String>,
}

/// A recorded feed entry with what the edition lookup found for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedFeedWork {
    /// Key of the cached store call that holds the feed's answer.
    pub call_key: String,
    /// The entry as recorded.
    pub entry: FeedWork,
    /// The catalog work the lookup placed it under; `None` until placed.
    pub work_id: Option<String>,
    /// ISBN-13s of that work's audio editions; empty until placed or when
    /// it has none.
    pub audio_isbns: Vec<String>,
}

/// One ISBN due for a lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionLookup {
    /// The ISBN-13 to place.
    pub isbn: String,
    /// The title the feed entry gave.
    pub title: String,
    /// The authors the feed entry gave, comma-separated, when given.
    pub authors: Option<String>,
    /// Failed attempts since the last answer.
    pub attempts: u32,
}

/// What one lookup found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionLookupOutcome {
    /// A provider placed the ISBN under the catalog work `work_id`.
    Placed {
        /// The catalog work the ISBN's edition belongs to.
        work_id: String,
        /// ISBN-13s of the work's audio editions (at most
        /// [`MAX_LOOKUP_AUDIO_ISBNS`] are kept).
        audio_isbns: Vec<String>,
    },
    /// Every provider answered and none knew the ISBN.
    Missed,
    /// No provider could answer (unavailable, rate limited); asked again
    /// after a backoff.
    Failed,
}

/// `at` as RFC 3339 in whole UTC seconds, the form `retry_at` is stored in
/// so that it compares as text.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The wait before the next lookup of an ISBN that has now failed
/// `attempts` times in a row.
///
/// # Arguments
///
/// * `attempts` - Failed attempts so far, this one included.
///
/// # Returns
///
/// `EDITION_LOOKUP_BASE_BACKOFF` (one minute) doubled per earlier failure, at most
/// `EDITION_LOOKUP_MAX_BACKOFF` (one hour).
pub fn edition_lookup_backoff(attempts: u32) -> Duration {
    let doublings = attempts.saturating_sub(1).min(16);
    let wait = EDITION_LOOKUP_BASE_BACKOFF * (1_i32 << doublings);
    wait.min(EDITION_LOOKUP_MAX_BACKOFF)
}

impl LibraryStore {
    /// Replaces the work-recommendation entries recorded for the feed
    /// answer `call_key` with `works`, and queues every ISBN the edition
    /// lookup has not seen, in one atomic batch.
    ///
    /// # Arguments
    ///
    /// * `call_key` - Key of the cached store call that holds the feed's
    ///   answer.
    /// * `works` - The answer's print and ebook entries. Empty removes them
    ///   all.
    /// * `now` - When the answer was read; a new ISBN is due from then.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when two entries share a position,
    /// or the database error.
    pub async fn replace_store_feed_works(
        &self,
        call_key: &str,
        works: &[FeedWork],
        now: DateTime<Utc>,
    ) -> Result<()> {
        let mut positions: Vec<u32> = works.iter().map(|w| w.position).collect();
        positions.sort_unstable();
        positions.dedup();
        if positions.len() != works.len() {
            return Err(LibraryError::Invalid(
                "two feed entries share a position".into(),
            ));
        }
        let due = stamp(now);
        // Rows go in multi-row inserts, so a full feed is a handful of
        // statements whatever its length, within every database plugin's
        // statement and bind floors.
        let mut statements = vec![batch::exec(
            "DELETE FROM store_feed_works WHERE call_key = ?",
            vec![batch::text(call_key)],
        )];
        for rows in works.chunks(FEED_WORK_ROWS_PER_STATEMENT) {
            let mut binds = Vec::with_capacity(rows.len() * 6);
            for work in rows {
                binds.extend([
                    batch::text(call_key),
                    batch::int(i64::from(work.position)),
                    batch::int(i64::from(work.rank)),
                    batch::text(&work.isbn),
                    batch::text(clip(&work.title)),
                    batch::text_opt(work.authors.as_deref().map(clip)),
                ]);
            }
            statements.push(batch::exec(
                &format!(
                    "INSERT INTO store_feed_works (call_key, position, rank, isbn, title, authors) \
                     VALUES {}",
                    vec!["(?, ?, ?, ?, ?, ?)"; rows.len()].join(", ")
                ),
                binds,
            ));
            let mut binds = Vec::with_capacity(rows.len() * 4);
            for work in rows {
                binds.extend([
                    batch::text(&work.isbn),
                    batch::text(clip(&work.title)),
                    batch::text_opt(work.authors.as_deref().map(clip)),
                    batch::text(&due),
                ]);
            }
            statements.push(batch::exec(
                &format!(
                    "INSERT OR IGNORE INTO edition_lookups (isbn, title, authors, state, attempts, \
                     retry_at, work_id, audio_isbns) VALUES {}",
                    vec!["(?, ?, ?, 'queued', 0, ?, NULL, NULL)"; rows.len()].join(", ")
                ),
                binds,
            ));
        }
        let operation_id = format!("store-feed-works-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The work-recommendation entries recorded for the feed answers
    /// `call_keys`, each with what the edition lookup found for its ISBN,
    /// by call key and then position.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_feed_works(&self, call_keys: &[String]) -> Result<Vec<PlacedFeedWork>> {
        let rows = find_chunked::<store_feed_works::Entity, _>(self, call_keys, |part| {
            store_feed_works::Entity::find()
                .filter(store_feed_works::Column::CallKey.is_in(part.to_vec()))
        })
        .await?;
        let mut isbns: Vec<String> = rows.iter().map(|r| r.isbn.clone()).collect();
        isbns.sort_unstable();
        isbns.dedup();
        let lookups = find_chunked::<edition_lookups::Entity, _>(self, &isbns, |part| {
            edition_lookups::Entity::find()
                .filter(edition_lookups::Column::Isbn.is_in(part.to_vec()))
                .filter(edition_lookups::Column::State.eq("placed"))
        })
        .await?;
        let placed: std::collections::HashMap<String, edition_lookups::Model> =
            lookups.into_iter().map(|m| (m.isbn.clone(), m)).collect();
        let mut out: Vec<PlacedFeedWork> = rows
            .into_iter()
            .map(|r| {
                let found = placed.get(&r.isbn);
                PlacedFeedWork {
                    call_key: r.call_key,
                    entry: FeedWork {
                        position: u32::try_from(r.position).unwrap_or(u32::MAX),
                        rank: u32::try_from(r.rank).unwrap_or(u32::MAX),
                        isbn: r.isbn,
                        title: r.title,
                        authors: r.authors,
                    },
                    work_id: found.and_then(|m| m.work_id.clone()),
                    audio_isbns: found
                        .and_then(|m| m.audio_isbns.as_deref())
                        .map(|s| s.split_whitespace().map(str::to_string).collect())
                        .unwrap_or_default(),
                }
            })
            .collect();
        out.sort_by(|a, b| {
            (a.call_key.as_str(), a.entry.position).cmp(&(b.call_key.as_str(), b.entry.position))
        });
        Ok(out)
    }

    /// Whether any ISBN is due for a lookup at `now`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn edition_lookups_are_due(&self, now: DateTime<Utc>) -> Result<bool> {
        Ok(!self.edition_lookups_due(now, 1).await?.is_empty())
    }

    /// Up to `limit` ISBNs due for a lookup at `now`, longest due first.
    ///
    /// A placed or not-found ISBN is due again [`EDITION_LOOKUP_REFRESH`]
    /// after its answer; a failed one after its backoff.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn edition_lookups_due(
        &self,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<EditionLookup>> {
        let rows = read_keyset_limit(
            self,
            edition_lookups::Entity::find()
                .filter(edition_lookups::Column::RetryAt.lte(stamp(now))),
            &[
                edition_lookups::Column::RetryAt,
                edition_lookups::Column::Isbn,
            ],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|m| EditionLookup {
                isbn: m.isbn,
                title: m.title,
                authors: m.authors,
                attempts: u32::try_from(m.attempts).unwrap_or(u32::MAX),
            })
            .collect())
    }

    /// Records what the lookups of `outcomes` found, in one atomic batch.
    ///
    /// # Arguments
    ///
    /// * `outcomes` - Each looked-up ISBN with its outcome and the failed
    ///   attempts it had before this one ([`EditionLookup::attempts`]).
    /// * `now` - When the lookups finished; the next lookup is due from it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn finish_edition_lookups(
        &self,
        outcomes: &[(EditionLookup, EditionLookupOutcome)],
        now: DateTime<Utc>,
    ) -> Result<()> {
        if outcomes.is_empty() {
            return Ok(());
        }
        let refresh = stamp(now + EDITION_LOOKUP_REFRESH);
        for part in outcomes.chunks(FINISH_LOOKUPS_PER_BATCH) {
            self.finish_edition_lookup_batch(part, &refresh, now)
                .await?;
        }
        Ok(())
    }

    /// Records one batch of [`Self::finish_edition_lookups`]: each row's
    /// update stands on its own, so batches need not be atomic together.
    ///
    /// # Arguments
    ///
    /// * `outcomes` - At most [`FINISH_LOOKUPS_PER_BATCH`] outcomes.
    /// * `refresh` - When a placed or missed ISBN is looked up again.
    /// * `now` - When the lookups finished.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn finish_edition_lookup_batch(
        &self,
        outcomes: &[(EditionLookup, EditionLookupOutcome)],
        refresh: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let statements = outcomes
            .iter()
            .map(|(lookup, outcome)| match outcome {
                EditionLookupOutcome::Placed {
                    work_id,
                    audio_isbns,
                } => {
                    let audio: Vec<&str> = audio_isbns
                        .iter()
                        .take(MAX_LOOKUP_AUDIO_ISBNS)
                        .map(String::as_str)
                        .collect();
                    batch::exec(
                        "UPDATE edition_lookups SET state = 'placed', attempts = 0, \
                         retry_at = ?, work_id = ?, audio_isbns = ? WHERE isbn = ?",
                        vec![
                            batch::text(refresh),
                            batch::text(work_id),
                            batch::text(&audio.join(" ")),
                            batch::text(&lookup.isbn),
                        ],
                    )
                }
                // A placed ISBN no provider knows any more keeps its
                // placement: a provider may have been removed, or may have
                // left the book out of a cut-short answer, and neither
                // makes the work it was placed under wrong.
                EditionLookupOutcome::Missed => batch::exec(
                    "UPDATE edition_lookups SET \
                     state = CASE WHEN state = 'placed' THEN 'placed' ELSE 'missed' END, \
                     attempts = 0, retry_at = ? WHERE isbn = ?",
                    vec![batch::text(refresh), batch::text(&lookup.isbn)],
                ),
                EditionLookupOutcome::Failed => {
                    let attempts = lookup.attempts.saturating_add(1);
                    // A placed ISBN that fails its refresh keeps its
                    // placement; only `state` and the schedule change for
                    // the others.
                    batch::exec(
                        "UPDATE edition_lookups SET \
                         state = CASE WHEN state = 'placed' THEN 'placed' ELSE 'failed' END, \
                         attempts = ?, retry_at = ? WHERE isbn = ?",
                        vec![
                            batch::int(i64::from(attempts)),
                            batch::text(&stamp(now + edition_lookup_backoff(attempts))),
                            batch::text(&lookup.isbn),
                        ],
                    )
                }
            })
            .collect();
        let operation_id = format!("edition-lookups-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Every ISBN in the lookup queue, by ISBN, read in keyset pages (for
    /// tests and diagnostics).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn edition_lookup_states(&self) -> Result<Vec<(String, String)>> {
        let rows = read_keyset(
            self,
            edition_lookups::Entity::find(),
            &[edition_lookups::Column::Isbn],
        )
        .await?;
        Ok(rows.into_iter().map(|m| (m.isbn, m.state)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The time the tests' feeds are read.
    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-09T00:00:00Z")
            .map(|d| d.with_timezone(&Utc))
            .unwrap()
    }

    /// An entry at `position` for `isbn`.
    fn entry(position: u32, isbn: &str) -> FeedWork {
        FeedWork {
            position,
            rank: position + 1,
            isbn: isbn.into(),
            title: format!("Title {isbn}"),
            authors: Some("A. Author".into()),
        }
    }

    #[test]
    fn long_text_is_clipped_at_a_character_boundary() {
        assert_eq!(clip("short"), "short");
        let long = "é".repeat(MAX_FEED_WORK_TEXT_BYTES);
        let cut = clip(&long);
        assert!(cut.len() <= MAX_FEED_WORK_TEXT_BYTES);
        assert_eq!(cut.len(), MAX_FEED_WORK_TEXT_BYTES);
        let odd = format!("a{long}");
        assert_eq!(clip(&odd).len(), MAX_FEED_WORK_TEXT_BYTES - 1);
    }

    #[tokio::test]
    async fn a_full_feed_fits_every_profile() {
        for profile in crate::test_support::Profile::ALL {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            let works: Vec<FeedWork> = (0..100u32)
                .map(|i| {
                    let mut work = entry(i, &format!("978{i:010}"));
                    work.title = "T".repeat(2 * MAX_FEED_WORK_TEXT_BYTES);
                    work.authors = Some("A".repeat(2 * MAX_FEED_WORK_TEXT_BYTES));
                    work
                })
                .collect();
            store
                .replace_store_feed_works("feed-full", &works, at())
                .await
                .unwrap_or_else(|e| panic!("{profile:?}: {e}"));
            // Replaced again, the same rows stay and nothing is queued twice.
            store
                .replace_store_feed_works("feed-full", &works, at())
                .await
                .unwrap_or_else(|e| panic!("{profile:?}: {e}"));
            let read = store
                .store_feed_works(&["feed-full".to_string()])
                .await
                .unwrap();
            assert_eq!(read.len(), 100, "{profile:?}");
            assert_eq!(read[99].entry.position, 99);
            assert_eq!(read[0].entry.title.len(), MAX_FEED_WORK_TEXT_BYTES);
            let states = store.edition_lookup_states().await.unwrap();
            assert_eq!(states.len(), 100, "{profile:?}");

            // Finishing more lookups than one batch holds.
            let due = store.edition_lookups_due(at(), 100).await.unwrap();
            assert_eq!(due.len(), 100, "{profile:?}");
            let outcomes: Vec<_> = due
                .into_iter()
                .map(|l| (l, EditionLookupOutcome::Missed))
                .collect();
            store.finish_edition_lookups(&outcomes, at()).await.unwrap();
            assert!(store
                .edition_lookups_due(at(), 100)
                .await
                .unwrap()
                .is_empty());
        }
    }

    #[test]
    fn backoff_doubles_up_to_an_hour() {
        assert_eq!(edition_lookup_backoff(1), Duration::seconds(60));
        assert_eq!(edition_lookup_backoff(2), Duration::seconds(120));
        assert_eq!(edition_lookup_backoff(6), Duration::seconds(1920));
        assert_eq!(edition_lookup_backoff(7), Duration::hours(1));
        assert_eq!(edition_lookup_backoff(u32::MAX), Duration::hours(1));
    }

    #[tokio::test]
    async fn entries_queue_their_isbns_once_and_read_with_their_placement() {
        for profile in crate::test_support::Profile::ALL {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            let a = "9780000000001";
            let b = "9780000000002";
            store
                .replace_store_feed_works("feed-1", &[entry(0, a), entry(3, b)], at())
                .await
                .unwrap();
            store
                .replace_store_feed_works("feed-2", &[entry(0, b)], at())
                .await
                .unwrap();
            let due = store.edition_lookups_due(at(), 10).await.unwrap();
            assert_eq!(due.len(), 2, "{profile:?}");
            assert!(store
                .edition_lookups_due(at() - Duration::seconds(1), 10)
                .await
                .unwrap()
                .is_empty());

            let by = |isbn: &str| due.iter().find(|l| l.isbn == isbn).unwrap().clone();
            store
                .finish_edition_lookups(
                    &[
                        (
                            by(a),
                            EditionLookupOutcome::Placed {
                                work_id: "work-a".into(),
                                audio_isbns: vec!["9781111111111".into(), "9782222222222".into()],
                            },
                        ),
                        (by(b), EditionLookupOutcome::Failed),
                    ],
                    at(),
                )
                .await
                .unwrap();
            let works = store
                .store_feed_works(&["feed-1".to_string(), "feed-2".to_string()])
                .await
                .unwrap();
            assert_eq!(works.len(), 3);
            assert_eq!(works[0].call_key, "feed-1");
            assert_eq!(works[0].work_id.as_deref(), Some("work-a"));
            assert_eq!(works[0].audio_isbns, ["9781111111111", "9782222222222"]);
            assert_eq!(works[1].entry.position, 3);
            assert_eq!(works[1].work_id, None);
            assert_eq!(works[2].call_key, "feed-2");

            // The failed ISBN is due after a minute, the placed one after
            // thirty days.
            let later = at() + Duration::seconds(60);
            let due = store.edition_lookups_due(later, 10).await.unwrap();
            assert_eq!(due.len(), 1);
            assert_eq!(due[0].isbn, b);
            assert_eq!(due[0].attempts, 1);
            let refreshed = store
                .edition_lookups_due(at() + EDITION_LOOKUP_REFRESH, 10)
                .await
                .unwrap();
            assert_eq!(refreshed.len(), 2);

            // A refresh that fails or finds nothing keeps the placement.
            let a_due = refreshed.iter().find(|l| l.isbn == a).unwrap().clone();
            for outcome in [EditionLookupOutcome::Failed, EditionLookupOutcome::Missed] {
                store
                    .finish_edition_lookups(
                        &[(a_due.clone(), outcome)],
                        at() + EDITION_LOOKUP_REFRESH,
                    )
                    .await
                    .unwrap();
                let works = store
                    .store_feed_works(&["feed-1".to_string()])
                    .await
                    .unwrap();
                assert_eq!(works[0].work_id.as_deref(), Some("work-a"));
                assert_eq!(works[0].audio_isbns, ["9781111111111", "9782222222222"]);
            }

            store
                .finish_edition_lookups(&[(by(b), EditionLookupOutcome::Missed)], later)
                .await
                .unwrap();
            let states = store.edition_lookup_states().await.unwrap();
            assert_eq!(
                states,
                [
                    (a.to_string(), "placed".to_string()),
                    (b.to_string(), "missed".to_string())
                ]
            );

            // Replacing the entries keeps the queue.
            store
                .replace_store_feed_works("feed-1", &[], at())
                .await
                .unwrap();
            assert!(store
                .store_feed_works(&["feed-1".to_string()])
                .await
                .unwrap()
                .is_empty());
            assert_eq!(store.edition_lookup_states().await.unwrap().len(), 2);

            let twice = store
                .replace_store_feed_works("feed-1", &[entry(0, a), entry(0, b)], at())
                .await;
            assert!(matches!(twice, Err(LibraryError::Invalid(_))), "{twice:?}");
        }
    }
}
