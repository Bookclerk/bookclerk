//! Storefront scan state per account: sync tokens and pass checkpoints.
//!
//! A scan pass walks one account's library page by page
//! (`ContentSource.scan`, `docs/plugins/abi.md#paged-scans`). After the host writes a
//! page it checkpoints the next cursor here, so a scan job that stops part
//! way resumes from that page; the last page stores the plugin's opaque sync
//! token for the next pass. The host decides from this row whether the next
//! pass may be a delta ([`plan_pass`]).
//!
//! Every write is one atomic host batch: `UPDATE` then `INSERT OR IGNORE`,
//! because canonical SQL-v1 has no `ON CONFLICT … DO UPDATE`.

use chrono::{DateTime, Duration, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::{parse_dt, parse_dt_opt, LibraryStore};
use crate::entities::account_scan_state;
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, LiveTopic};

/// Longest time since the last complete pass before the host asks for a full
/// pass again, so a store whose deltas miss edits or removals is corrected.
pub const FULL_PASS_INTERVAL: Duration = Duration::days(7);

/// Longest time a stopped pass's cursor is resumed; an older one restarts
/// the pass (store cursors expire).
pub const RESUME_CURSOR_TTL: Duration = Duration::hours(24);

/// Where one account's scan stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanState {
    /// Opaque token from the end of the last pass; empty for none.
    pub sync_token: String,
    /// Cursor of a stopped pass's next page; empty when none.
    pub resume_cursor: String,
    /// Token the stopped pass started with.
    pub resume_token: String,
    /// When the last complete pass ended.
    pub last_complete_at: Option<DateTime<Utc>>,
    /// Id of the pass in progress or stopped; empty before the first and
    /// once a pass finished.
    pub pass_id: String,
    /// When the row was last written.
    pub updated_at: DateTime<Utc>,
}

impl ScanState {
    /// When a pass last read the whole account to its end, as well as the
    /// row can tell.
    ///
    /// `updated_at` also moves at each page, when a resumed pass starts over
    /// and when the state is reset, so it counts only for a finished pass
    /// that left a token. A pass that leaves none was complete, and one under
    /// way or stopped (it still has its id) does not count yet.
    ///
    /// # Returns
    ///
    /// `None` before the first finished pass.
    #[must_use]
    pub fn last_read_at(&self) -> Option<DateTime<Utc>> {
        if self.pass_id.is_empty() && !self.sync_token.is_empty() {
            Some(self.updated_at)
        } else {
            self.last_complete_at
        }
    }

    /// This state without the token a delta pass would start from, so
    /// [`plan_pass`] plans a full one. A stopped full pass still resumes; a
    /// stopped delta does not.
    #[must_use]
    pub fn for_full_pass(mut self) -> Self {
        self.sync_token.clear();
        if !self.resume_token.is_empty() {
            self.resume_token.clear();
            self.resume_cursor.clear();
        }
        self
    }
}

impl From<account_scan_state::Model> for ScanState {
    fn from(row: account_scan_state::Model) -> Self {
        Self {
            sync_token: row.sync_token,
            resume_cursor: row.resume_cursor,
            resume_token: row.resume_token,
            last_complete_at: parse_dt_opt(row.last_complete_at.as_deref()),
            pass_id: row.pass_id,
            updated_at: parse_dt(&row.updated_at),
        }
    }
}

/// How the next pass of one account starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassStart {
    /// Cursor of the first page to ask for; empty starts at the beginning.
    pub cursor: String,
    /// Sync token to send; empty asks for a full pass.
    pub sync_token: String,
    /// True when the pass resumes one that stopped part way.
    pub resumed: bool,
    /// Id of the pass, stamped on every holding a page lists
    /// (`holdings.seen_pass`); a resumed pass keeps the id its earlier
    /// pages stamped.
    pub pass_id: String,
}

/// A new pass id.
fn new_pass_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Decides how the next pass of an account starts.
///
/// A stopped pass whose cursor is younger than [`RESUME_CURSOR_TTL`] resumes
/// with the token and pass id it started with (a row without a pass id
/// starts over, since its earlier pages stamped no holdings). Otherwise a pass starts from the
/// beginning, as a delta from the stored token unless no complete pass ended
/// within [`FULL_PASS_INTERVAL`], in which case it is full.
///
/// # Arguments
///
/// * `state` - The stored row, `None` before the account's first pass.
/// * `now` - The current time.
#[must_use]
pub fn plan_pass(state: Option<&ScanState>, now: DateTime<Utc>) -> PassStart {
    let Some(state) = state else {
        return PassStart {
            cursor: String::new(),
            sync_token: String::new(),
            resumed: false,
            pass_id: new_pass_id(),
        };
    };
    if !state.resume_cursor.is_empty()
        && !state.pass_id.is_empty()
        && now - state.updated_at <= RESUME_CURSOR_TTL
    {
        return PassStart {
            cursor: state.resume_cursor.clone(),
            sync_token: state.resume_token.clone(),
            resumed: true,
            pass_id: state.pass_id.clone(),
        };
    }
    let fresh = state
        .last_complete_at
        .is_some_and(|at| now - at <= FULL_PASS_INTERVAL);
    PassStart {
        cursor: String::new(),
        sync_token: if fresh {
            state.sync_token.clone()
        } else {
            String::new()
        },
        resumed: false,
        pass_id: new_pass_id(),
    }
}

/// Where the quality-upgrade check of one account stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QualityCheckState {
    /// Holding id the next check continues after; empty to start from the
    /// account's first holding.
    pub cursor: String,
    /// When the check last ran; `None` before it first ran.
    pub checked_at: Option<DateTime<Utc>>,
}

impl LibraryStore {
    /// Reads where an account's quality-upgrade check stands.
    ///
    /// # Returns
    ///
    /// `None` when the account has no scan state yet (it was never
    /// scanned, so it holds nothing to check).
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn quality_check_state(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Option<QualityCheckState>> {
        Ok(account_scan_state::Entity::find()
            .filter(account_scan_state::Column::PluginKey.eq(plugin_key))
            .filter(account_scan_state::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|row| QualityCheckState {
                cursor: row.quality_cursor,
                checked_at: parse_dt_opt(row.quality_checked_at.as_deref()),
            }))
    }

    /// Records that a quality-upgrade check of an account ran at `at` and
    /// continues after holding `cursor` next time (empty starts over).
    ///
    /// Writes only an existing row of an account that is not revoked; the
    /// scan creates the row.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn save_quality_check(
        &self,
        plugin_key: &str,
        account_id: &str,
        cursor: &str,
        at: DateTime<Utc>,
    ) -> Result<()> {
        let at = at.to_rfc3339();
        let operation_id = format!("quality-check-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            vec![batch::exec(
                "UPDATE account_scan_state SET quality_cursor = ?, quality_checked_at = ? \
                 WHERE plugin_key = ? AND account_id = ? AND NOT EXISTS (SELECT 1 FROM \
                 accounts WHERE plugin_key = ? AND account_id = ? AND \
                 connection_status = 'revoked')",
                vec![
                    batch::text(cursor),
                    batch::text(&at),
                    batch::text(plugin_key),
                    batch::text(account_id),
                    batch::text(plugin_key),
                    batch::text(account_id),
                ],
            )],
        ))
        .await?;
        Ok(())
    }

    /// Reads where an account's scan stands.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn scan_state(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Option<ScanState>> {
        Ok(account_scan_state::Entity::find()
            .filter(account_scan_state::Column::PluginKey.eq(plugin_key))
            .filter(account_scan_state::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(ScanState::from))
    }

    /// Records that a pass wrote a page and continues at `cursor`.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account.
    /// * `cursor` - The next page's cursor.
    /// * `pass_token` - The sync token the pass started with.
    /// * `pass_id` - The pass's id ([`PassStart::pass_id`]), kept so a
    ///   resumed pass stamps the same one.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn save_scan_checkpoint(
        &self,
        plugin_key: &str,
        account_id: &str,
        cursor: &str,
        pass_token: &str,
        pass_id: &str,
    ) -> Result<()> {
        let now = super::now_str();
        self.write_scan_state(
            "UPDATE account_scan_state SET resume_cursor = ?, resume_token = ?, pass_id = ?, \
             updated_at = ? WHERE plugin_key = ? AND account_id = ?",
            Fence::Unrevoked,
            vec![
                batch::text(cursor),
                batch::text(pass_token),
                batch::text(pass_id),
                batch::text(&now),
                batch::text(plugin_key),
                batch::text(account_id),
            ],
            InsertRow {
                plugin_key,
                account_id,
                sync_token: "",
                resume_cursor: cursor,
                resume_token: pass_token,
                last_complete_at: None,
                pass_id,
                now: &now,
            },
        )
        .await
    }

    /// Records the end of a pass: stores the plugin's next sync token, drops
    /// the resume cursor and pass id, and stamps `last_complete_at` for a complete pass.
    /// Open Accounts pages hear of it.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn finish_scan_pass(
        &self,
        plugin_key: &str,
        account_id: &str,
        sync_token: &str,
        complete: bool,
    ) -> Result<()> {
        let now = super::now_str();
        let (sql, mut params) = if complete {
            (
                "UPDATE account_scan_state SET sync_token = ?, resume_cursor = '', \
                 resume_token = '', pass_id = '', last_complete_at = ?, updated_at = ? \
                 WHERE plugin_key = ? AND account_id = ?",
                vec![batch::text(sync_token), batch::text(&now)],
            )
        } else {
            (
                "UPDATE account_scan_state SET sync_token = ?, resume_cursor = '', \
                 resume_token = '', pass_id = '', updated_at = ? \
                 WHERE plugin_key = ? AND account_id = ?",
                vec![batch::text(sync_token)],
            )
        };
        params.extend([
            batch::text(&now),
            batch::text(plugin_key),
            batch::text(account_id),
        ]);
        self.write_scan_state(
            sql,
            Fence::Unrevoked,
            params,
            InsertRow {
                plugin_key,
                account_id,
                sync_token,
                resume_cursor: "",
                resume_token: "",
                last_complete_at: complete.then_some(now.as_str()),
                pass_id: "",
                now: &now,
            },
        )
        .await?;
        self.bump_live_topic(LiveTopic::Accounts).await
    }

    /// Forgets an account's sync token and resume cursor (the plugin called
    /// one invalid), so its next pass is full and starts at the beginning.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn reset_scan_state(&self, plugin_key: &str, account_id: &str) -> Result<()> {
        let now = super::now_str();
        self.write_scan_state(
            "UPDATE account_scan_state SET sync_token = '', resume_cursor = '', \
             resume_token = '', updated_at = ? WHERE plugin_key = ? AND account_id = ?",
            Fence::None,
            vec![
                batch::text(&now),
                batch::text(plugin_key),
                batch::text(account_id),
            ],
            InsertRow {
                plugin_key,
                account_id,
                sync_token: "",
                resume_cursor: "",
                resume_token: "",
                last_complete_at: None,
                pass_id: "",
                now: &now,
            },
        )
        .await
    }

    /// Runs `update` and the matching insert of a missing row as one batch.
    ///
    /// Under [`Fence::Unrevoked`] neither statement writes once the account
    /// is revoked, so a pass still in flight when its account was revoked
    /// cannot store a token or cursor the revoke cleared.
    async fn write_scan_state(
        &self,
        update: &str,
        fence: Fence,
        mut update_params: Vec<bookclerk_plugin_abi::DbValue>,
        row: InsertRow<'_>,
    ) -> Result<()> {
        let (guard, guard_params) = match fence {
            Fence::None => ("", Vec::new()),
            Fence::Unrevoked => (
                " AND NOT EXISTS (SELECT 1 FROM accounts WHERE plugin_key = ? \
                 AND account_id = ? AND connection_status = 'revoked')",
                vec![batch::text(row.plugin_key), batch::text(row.account_id)],
            ),
        };
        update_params.extend(guard_params.iter().cloned());
        let mut insert_params = vec![
            batch::text(row.plugin_key),
            batch::text(row.account_id),
            batch::text(row.sync_token),
            batch::text(row.resume_cursor),
            batch::text(row.resume_token),
            batch::text_opt(row.last_complete_at),
            batch::text(row.pass_id),
            batch::text(row.now),
        ];
        insert_params.extend(guard_params);
        let insert = batch::exec(
            &format!(
                "INSERT OR IGNORE INTO account_scan_state \
                 (plugin_key, account_id, sync_token, resume_cursor, resume_token, \
                  last_complete_at, pass_id, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE 1 = 1{guard}"
            ),
            insert_params,
        );
        let operation_id = format!("scan-state-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            vec![
                batch::exec(&format!("{update}{guard}"), update_params),
                insert,
            ],
        ))
        .await?;
        Ok(())
    }
}

/// Whether a scan-state write stands down for a revoked account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fence {
    /// The write runs whatever the account's state (a reset).
    None,
    /// The write runs only while the account is not revoked (a pass's
    /// checkpoint or finish).
    Unrevoked,
}

/// The row [`LibraryStore::write_scan_state`] inserts when none exists.
struct InsertRow<'a> {
    /// The account's plugin.
    plugin_key: &'a str,
    /// The account.
    account_id: &'a str,
    /// Sync token to store.
    sync_token: &'a str,
    /// Resume cursor to store.
    resume_cursor: &'a str,
    /// Resume token to store.
    resume_token: &'a str,
    /// `last_complete_at` to store.
    last_complete_at: Option<&'a str>,
    /// `pass_id` to store.
    pass_id: &'a str,
    /// Write time.
    now: &'a str,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(cursor: &str, updated_hours_ago: i64, complete_days_ago: Option<i64>) -> ScanState {
        let now = Utc::now();
        ScanState {
            sync_token: "tok".into(),
            resume_cursor: cursor.into(),
            resume_token: "pass-tok".into(),
            last_complete_at: complete_days_ago.map(|d| now - Duration::days(d)),
            pass_id: "pass-1".into(),
            updated_at: now - Duration::hours(updated_hours_ago),
        }
    }

    /// Asked for a full pass, a stored token and a stopped delta are dropped
    /// while a stopped full pass goes on.
    #[test]
    fn a_full_pass_drops_the_token_and_a_stopped_delta() {
        let now = Utc::now();
        let state = |resume_token: &str| ScanState {
            sync_token: "t1".into(),
            resume_cursor: "page:2".into(),
            resume_token: resume_token.into(),
            last_complete_at: Some(now),
            pass_id: "p-1".into(),
            updated_at: now,
        };
        let delta = plan_pass(Some(&state("t0").for_full_pass()), now);
        assert_eq!((delta.cursor.as_str(), delta.sync_token.as_str()), ("", ""));
        assert!(!delta.resumed);
        let full = plan_pass(Some(&state("").for_full_pass()), now);
        assert_eq!((full.cursor.as_str(), full.sync_token.as_str()), ("page:2", ""));
        assert!(full.resumed);
    }

    #[test]
    fn a_first_pass_is_full() {
        let start = plan_pass(None, Utc::now());
        assert_eq!(start.cursor, "");
        assert_eq!(start.sync_token, "");
        assert!(!start.resumed);
    }

    #[test]
    fn a_fresh_stopped_pass_resumes_with_its_own_token() {
        let start = plan_pass(Some(&state("page:3", 1, Some(1))), Utc::now());
        assert_eq!(start.cursor, "page:3");
        assert_eq!(start.sync_token, "pass-tok");
        assert_eq!(start.pass_id, "pass-1", "earlier pages stamped this id");
        assert!(start.resumed);
    }

    #[test]
    fn a_stopped_pass_without_an_id_starts_over() {
        let mut stopped = state("page:3", 1, Some(1));
        stopped.pass_id.clear();
        let start = plan_pass(Some(&stopped), Utc::now());
        assert_eq!(start.cursor, "");
        assert!(!start.resumed);
        assert!(!start.pass_id.is_empty());
    }

    #[test]
    fn every_new_pass_gets_a_new_id() {
        let done = state("", 0, Some(1));
        let a = plan_pass(Some(&done), Utc::now()).pass_id;
        let b = plan_pass(Some(&done), Utc::now()).pass_id;
        assert_ne!(a, b);
        assert_ne!(a, done.pass_id);
    }

    #[test]
    fn a_stale_cursor_restarts_the_pass() {
        let start = plan_pass(Some(&state("page:3", 25, Some(1))), Utc::now());
        assert_eq!(start.cursor, "");
        assert_eq!(start.sync_token, "tok");
        assert!(!start.resumed);
    }

    #[test]
    fn deltas_need_a_recent_complete_pass() {
        assert_eq!(
            plan_pass(Some(&state("", 0, Some(6))), Utc::now()).sync_token,
            "tok"
        );
        assert_eq!(
            plan_pass(Some(&state("", 0, Some(8))), Utc::now()).sync_token,
            ""
        );
        assert_eq!(
            plan_pass(Some(&state("", 0, None)), Utc::now()).sync_token,
            ""
        );
    }

    /// A pass still in flight when its account is revoked stores no token
    /// or cursor, so reconnecting runs a full pass; a reset still runs.
    #[tokio::test]
    async fn a_revoked_account_keeps_no_pass_progress() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account("plugin:audible", "a1", "us", None, true, "audible")
                .await
                .unwrap();
            store
                .upsert_account("plugin:audible", "a2", "us", None, true, "audible")
                .await
                .unwrap();
            store
                .revoke_credentials("plugin:audible", "a1")
                .await
                .unwrap();
            store
                .save_scan_checkpoint("plugin:audible", "a1", "page:2", "t0", "p-1")
                .await
                .unwrap();
            store
                .finish_scan_pass("plugin:audible", "a1", "t1", true)
                .await
                .unwrap();
            let row = store
                .scan_state("plugin:audible", "a1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.sync_token, "", "{profile:?}");
            assert_eq!(row.resume_cursor, "", "{profile:?}");
            assert!(row.last_complete_at.is_none(), "{profile:?}");

            // A revoked account with no row yet gets none.
            store
                .upsert_account("plugin:audible", "a3", "us", None, true, "audible")
                .await
                .unwrap();
            store
                .revoke_credentials("plugin:audible", "a3")
                .await
                .unwrap();
            sea_orm::ConnectionTrait::execute_unprepared(
                &store.db,
                "DELETE FROM account_scan_state WHERE account_id = 'a3'",
            )
            .await
            .unwrap();
            store
                .finish_scan_pass("plugin:audible", "a3", "t1", true)
                .await
                .unwrap();
            assert_eq!(
                store.scan_state("plugin:audible", "a3").await.unwrap(),
                None,
                "{profile:?}"
            );

            // Another account is not fenced.
            store
                .finish_scan_pass("plugin:audible", "a2", "t9", true)
                .await
                .unwrap();
            let row = store
                .scan_state("plugin:audible", "a2")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.sync_token, "t9", "{profile:?}");
        }
    }

    /// Every write lands under each database profile, and removing the
    /// account removes its row.
    #[tokio::test]
    async fn writes_round_trip_under_every_profile() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account("plugin:audible", "a1", "us", None, true, "audible")
                .await
                .unwrap();
            assert_eq!(
                store.scan_state("plugin:audible", "a1").await.unwrap(),
                None
            );

            store
                .save_scan_checkpoint("plugin:audible", "a1", "page:2", "t0", "p-1")
                .await
                .unwrap();
            let row = store
                .scan_state("plugin:audible", "a1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                (row.resume_cursor.as_str(), row.resume_token.as_str()),
                ("page:2", "t0"),
                "{profile:?}"
            );
            assert_eq!(row.sync_token, "");
            assert_eq!(row.pass_id, "p-1", "{profile:?}");
            assert!(row.last_complete_at.is_none());

            store
                .finish_scan_pass("plugin:audible", "a1", "t1", true)
                .await
                .unwrap();
            let row = store
                .scan_state("plugin:audible", "a1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.sync_token, "t1");
            assert_eq!(row.resume_cursor, "");
            let completed = row.last_complete_at.expect("complete pass stamped");

            store
                .finish_scan_pass("plugin:audible", "a1", "t2", false)
                .await
                .unwrap();
            let row = store
                .scan_state("plugin:audible", "a1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.sync_token, "t2");
            assert_eq!(row.last_complete_at, Some(completed), "a delta keeps it");

            store
                .reset_scan_state("plugin:audible", "a1")
                .await
                .unwrap();
            let row = store
                .scan_state("plugin:audible", "a1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.sync_token, "");
            assert_eq!(row.last_complete_at, Some(completed));

            // A first write may also be the end of a pass or a reset.
            store
                .upsert_account("plugin:audible", "a2", "us", None, true, "audible")
                .await
                .unwrap();
            store
                .finish_scan_pass("plugin:audible", "a2", "t9", true)
                .await
                .unwrap();
            let row = store
                .scan_state("plugin:audible", "a2")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.sync_token, "t9");
            assert!(row.last_complete_at.is_some());
            store
                .upsert_account("plugin:audible", "a3", "us", None, true, "audible")
                .await
                .unwrap();
            store
                .reset_scan_state("plugin:audible", "a3")
                .await
                .unwrap();
            assert!(store
                .scan_state("plugin:audible", "a3")
                .await
                .unwrap()
                .is_some());

            // Remapping an account drops the old id's row with the account,
            // so the new id starts with a full pass.
            store
                .remap_account_id("plugin:audible", "a1", "a9")
                .await
                .unwrap();
            assert_eq!(
                store.scan_state("plugin:audible", "a1").await.unwrap(),
                None
            );
            assert_eq!(
                store.scan_state("plugin:audible", "a9").await.unwrap(),
                None
            );
        }
    }

    #[tokio::test]
    async fn an_account_counts_as_read_only_once_a_pass_finished() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account("p", "a", "us", None, true, "audible")
                .await
                .unwrap();
            let read_at = || async {
                let state = store.scan_state("p", "a").await.unwrap();
                state.and_then(|state| state.last_read_at())
            };
            // Signed out before any scan, then a pass stopped after one page.
            store.reset_scan_state("p", "a").await.unwrap();
            assert_eq!(read_at().await, None);
            store
                .save_scan_checkpoint("p", "a", "page-2", "", "pass-1")
                .await
                .unwrap();
            assert_eq!(read_at().await, None);
            let before = store.topic_counter(LiveTopic::Accounts).await.unwrap();
            store.finish_scan_pass("p", "a", "t1", true).await.unwrap();
            assert_ne!(before, store.topic_counter(LiveTopic::Accounts).await.unwrap());
            let complete = read_at().await.expect("read");
            // A delta counts too; a reset goes back to what is known.
            store.finish_scan_pass("p", "a", "t2", false).await.unwrap();
            assert!(read_at().await.expect("read") >= complete);
            // A later pass that stopped and then failed from its start again
            // read nothing to the end, though the old token is still there.
            for cursor in ["page-2", ""] {
                store
                    .save_scan_checkpoint("p", "a", cursor, "", "pass-2")
                    .await
                    .unwrap();
                assert_eq!(read_at().await, Some(complete), "stopped at {cursor:?}");
            }
            store.reset_scan_state("p", "a").await.unwrap();
            assert_eq!(read_at().await, Some(complete));
        }
    }
}
