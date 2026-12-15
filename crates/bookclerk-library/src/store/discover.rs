//! Stored Discover data: per-subject storefront candidates, the shared
//! storefront answer cache, and each subject's ranked feed.
//!
//! Discover used to rebuild every shelf inside the page request. These
//! tables let queued jobs do that work instead (`docs/internals/discovery.md`,
//! *Precomputed shelves*): a `discover_candidates` job fetches storefront
//! titles from one subject's own seeds and writes them here store by store,
//! a `discover_feed` job ranks them into shelves, and the page only reads the
//! stored feed. All three tables hold derived data that the jobs can rebuild,
//! so a backend copy (`migrate_library_backend`) leaves them behind.
//!
//! The titles themselves live once, in the shared catalog pool
//! ([`super::catalog_listings`]): a candidate row and a cached store answer
//! refer to `store_listings` rows and keep only what is personal to the
//! subject or to the call.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveModelTrait, ActiveValue::NotSet, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
};

use bookclerk_plugin_abi::TypedDbStatement;

use super::catalog_listings::CatalogListingRecord;
use super::write_batches::WriteBatches;
use super::{now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::{
    discover_candidates, discover_feed_parts, discover_feeds, discover_fetches,
    discover_store_call_hits, discover_store_calls, discover_taste_generations,
    discover_taste_parts, discover_tastes, portal_identities, store_listings, users,
};
use crate::error::{LibraryError, Result};
use crate::models::{portal_prefs_key, user_prefs_key, OPERATOR_PREFS_KEY};
use crate::store_support::{batch, sea_probe, Bump, LiveTopic};

/// Rows read per query when a Discover listing walks a table, so no single
/// statement returns an unbounded result set.
///
/// Large enough that a typical subject's candidates arrive in one or two
/// reads. Candidate rows are references (a few hundred bytes); the listing
/// text is read from the pool in its own size-bounded chunks.
pub(super) const DISCOVER_READ_PAGE: u64 = 200;

/// Room a feed or taste profile piece's row takes in a reply beside its
/// body: its key columns and the reply's framing.
const FEED_PART_ROW_OVERHEAD: usize = 512;

/// Most hits read back for one cached storefront call; stores answer a few
/// dozen titles per call.
const STORE_CALL_MAX_HITS: u64 = 500;

/// The two statements that upsert one candidate row.
///
/// `UPDATE` first, then `INSERT OR IGNORE`: an existing row is rewritten
/// and the insert is ignored; a new row is missed by the update and
/// inserted. Canonical SQL-v1 has no `ON CONFLICT … DO UPDATE`, and the
/// pair is idempotent in either order across batches.
fn candidate_upsert(
    subject_key: &str,
    store: CandidateStore<'_>,
    scope: SeedScope,
    row: &CandidateRef,
    fetched_at: &str,
) -> [TypedDbStatement; 2] {
    let context = [
        batch::text(store.source),
        batch::text(scope.as_str()),
        batch::text(&row.origin),
        batch::text_opt(row.seed_title.as_deref()),
        batch::text_opt(row.seed_categories.as_deref()),
        batch::text_opt(row.starter_genre.as_deref()),
        batch::text(fetched_at),
    ];
    let mut update = context.to_vec();
    update.extend([
        batch::text(subject_key),
        batch::text(store.key),
        batch::text(&row.listing_id),
    ]);
    let mut insert = vec![
        batch::text(subject_key),
        batch::text(store.key),
        batch::text(&row.listing_id),
    ];
    insert.extend(context);
    [
        batch::exec(
            "UPDATE discover_candidates \
             SET source = ?, seed_scope = ?, origin = ?, seed_title = ?, seed_categories = ?, \
             starter_genre = ?, fetched_at = ? \
             WHERE subject_key = ? AND store_key = ? AND listing_id = ?",
            update,
        ),
        batch::exec(
            "INSERT OR IGNORE INTO discover_candidates \
             (subject_key, store_key, listing_id, source, seed_scope, origin, seed_title, \
              seed_categories, starter_genre, fetched_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            insert,
        ),
    ]
}

/// The statements that replace one cached storefront answer, in the order
/// they must run.
struct StoreCallStatements {
    /// Claims the call row for this write (its token, an expired fetch
    /// time) and deletes the previous answer's hits; one atomic group.
    head: Vec<TypedDbStatement>,
    /// One insert per hit, each applied only while the row carries this
    /// write's token.
    hits: Vec<TypedDbStatement>,
    /// Writes the fetch time, only while the row carries this write's token.
    stamp: TypedDbStatement,
}

/// Builds the statements that replace the answer cached under `call_key`.
///
/// # Arguments
///
/// * `call_key` - The call's key.
/// * `source` - Storefront plugin id that answered.
/// * `writer` - This write's random token, which fences its hits and stamp
///   against a later write of the same call.
/// * `hits` - The listings, in the store's order.
fn store_call_statements(
    call_key: &str,
    source: &str,
    writer: &str,
    hits: &[StoreCallHit],
) -> StoreCallStatements {
    let expired = DateTime::<Utc>::UNIX_EPOCH.to_rfc3339();
    let head = vec![
        batch::exec(
            "UPDATE discover_store_calls SET source = ?, fetched_at = ?, writer = ? \
             WHERE call_key = ?",
            vec![
                batch::text(source),
                batch::text(&expired),
                batch::text(writer),
                batch::text(call_key),
            ],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO discover_store_calls (call_key, source, fetched_at, writer) \
             VALUES (?, ?, ?, ?)",
            vec![
                batch::text(call_key),
                batch::text(source),
                batch::text(&expired),
                batch::text(writer),
            ],
        ),
        batch::exec(
            "DELETE FROM discover_store_call_hits WHERE call_key = ?",
            vec![batch::text(call_key)],
        ),
    ];
    let hits = (0_i64..)
        .zip(hits)
        .map(|(position, hit)| {
            batch::exec(
                "INSERT OR IGNORE INTO discover_store_call_hits \
                 (call_key, position, listing_id, origin, rank_hint) \
                 SELECT ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM discover_store_calls \
                 WHERE call_key = ? AND writer = ?)",
                vec![
                    batch::text(call_key),
                    batch::int(position),
                    batch::text(&hit.listing_id),
                    batch::text(&hit.origin),
                    batch::int_opt(hit.rank_hint.map(i64::from)),
                    batch::text(call_key),
                    batch::text(writer),
                ],
            )
        })
        .collect();
    let stamp = batch::exec(
        "UPDATE discover_store_calls SET fetched_at = ? WHERE call_key = ? AND writer = ?",
        vec![
            batch::text(&now_str()),
            batch::text(call_key),
            batch::text(writer),
        ],
    );
    StoreCallStatements { head, hits, stamp }
}

/// One title a store returned for a subject, as written: the shared
/// listing it is, plus why the subject got it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateRef {
    /// The `store_listings` row.
    pub listing_id: String,
    /// How the store found it (`related to …`, `deals`).
    pub origin: String,
    /// The subject's title that seeded it, when a seed did.
    pub seed_title: Option<String>,
    /// That seed's categories.
    pub seed_categories: Option<String>,
    /// Starter genre it was browsed from, for a thin taste.
    pub starter_genre: Option<String>,
}

/// One listing a cached storefront call answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreCallHit {
    /// The `store_listings` row the hit resolved to.
    pub listing_id: String,
    /// How the store found it for this call.
    pub origin: String,
    /// The store's own 1-based rank for the hit, when it gave one.
    pub rank_hint: Option<u32>,
}

/// Whose Discover shelves a stored row belongs to.
///
/// The same key as `user_preferences.subject_key`: the operator, a
/// first-party user, or a portal identity with no user.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DiscoverSubject {
    /// The operator (token, session, or auth disabled); seeded from the household.
    Operator,
    /// A first-party user, by `users.id`.
    User(i64),
    /// A portal identity that has no first-party user, by `portal_identities.id`.
    Portal(i64),
}

impl DiscoverSubject {
    /// Parses a stored subject key (`operator`, `user:<id>`, `portal:<id>`).
    ///
    /// # Returns
    ///
    /// `None` for any other text, including a non-numeric or negative id.
    #[must_use]
    pub fn parse(key: &str) -> Option<Self> {
        if key == OPERATOR_PREFS_KEY {
            return Some(Self::Operator);
        }
        let id = |rest: &str| rest.parse::<i64>().ok().filter(|id| *id >= 0);
        if let Some(rest) = key.strip_prefix("user:") {
            return id(rest).map(Self::User);
        }
        if let Some(rest) = key.strip_prefix("portal:") {
            return id(rest).map(Self::Portal);
        }
        None
    }

    /// The subject's stored key, the inverse of [`Self::parse`].
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Operator => OPERATOR_PREFS_KEY.to_string(),
            Self::User(id) => user_prefs_key(*id),
            Self::Portal(id) => portal_prefs_key(*id),
        }
    }
}

/// Which seeds a subject's candidates and feed were built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedScope {
    /// The subject's own books, listening, ratings and wishlist.
    Own,
    /// The whole household library, used while the subject has no taste of
    /// their own (and always for the operator).
    Household,
}

impl SeedScope {
    /// Wire and column text (`own`, `household`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Household => "household",
        }
    }

    /// Parses [`Self::as_str`] text; anything else is `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "own" => Some(Self::Own),
            "household" => Some(Self::Household),
            _ => None,
        }
    }
}

/// The storefront a set of a subject's candidates came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateStore<'a> {
    /// Plugin instance id of the storefront that answered, or its plugin id
    /// for a source that runs no instance. A subject's rows of one key are
    /// replaced together, so two instances of one storefront plugin keep
    /// their own rows.
    pub key: &'a str,
    /// Storefront plugin id that returned the titles (`audible`), the
    /// candidates' `source`.
    pub source: &'a str,
}

impl<'a> CandidateStore<'a> {
    /// A source that runs no plugin instance: its plugin id is its key.
    #[must_use]
    pub const fn standalone(source: &'a str) -> Self {
        Self {
            key: source,
            source,
        }
    }
}

/// One stored storefront candidate of a subject: the shared listing joined
/// with what is personal to the subject.
#[derive(Debug, Clone)]
pub struct StoredCandidate {
    /// Plugin instance id of the storefront that returned the title, or
    /// its plugin id for a source that runs no instance
    /// ([`CandidateStore::key`]).
    pub store_key: String,
    /// Storefront plugin id that returned the title (`audible`).
    pub source: String,
    /// The listing, read from the shared pool.
    pub listing: CatalogListingRecord,
    /// Seeds that produced the row.
    pub seed_scope: SeedScope,
    /// How the store found it.
    pub origin: String,
    /// The subject's title that seeded it, when a seed did.
    pub seed_title: Option<String>,
    /// That seed's categories.
    pub seed_categories: Option<String>,
    /// Starter genre it was browsed from, for a thin taste.
    pub starter_genre: Option<String>,
    /// When the store fetch that produced the row ran.
    pub fetched_at: DateTime<Utc>,
}

/// One subject's stored, ranked Discover feed.
#[derive(Debug, Clone)]
pub struct StoredFeed {
    /// The feed as JSON, before hidden shelves are filtered out.
    pub feed_json: String,
    /// Seeds the feed was ranked from.
    pub seed_scope: SeedScope,
    /// Newest candidate fetch the feed used, when it used any.
    pub candidates_fetched_at: Option<DateTime<Utc>>,
    /// When the feed was ranked.
    pub computed_at: DateTime<Utc>,
}

/// One subject's stored Discover taste: the generation its pointer names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDiscoverTaste {
    /// The taste as JSON (`bookclerk_discover::StoredTaste`).
    pub taste_json: String,
    /// Seeds the taste comes from.
    pub seed_scope: SeedScope,
    /// When the taste was computed.
    pub computed_at: DateTime<Utc>,
    /// The taste profile stored with it, as JSON
    /// (`bookclerk_discover::SemanticProfile`). `None` when the taste was
    /// stored without one: a profile is read whole or not at all.
    pub profile_json: Option<String>,
    /// The generation read, which a builder passes back as
    /// [`TasteBase::Replacing`] to fence its publication on it.
    pub generation: TasteGeneration,
    /// The subject's activation count when this generation was read.
    pub revision: TasteRevision,
    /// Digest of the inputs the generation was built from, when its
    /// writer supplied one.
    pub input_digest: Option<TasteInputDigest>,
    /// The input revisions the generation was activated at; `None` for a
    /// generation written before fences, which a reader takes as stale.
    pub input_fence: Option<TasteInputFence>,
}

/// How long a replaced taste generation stays readable, in milliseconds:
/// longer than a reader takes between reading the pointer and the last
/// piece, with room for clock skew between nodes.
pub(crate) const TASTE_READER_GRACE_MS: i64 = 10 * 60 * 1000;

/// How long a staged taste generation may wait for activation before a
/// sweep abandons it, in milliseconds: far longer than a build takes from
/// staging to activation, with room for clock skew between nodes.
pub(crate) const TASTE_ABANDON_AFTER_MS: i64 = 60 * 60 * 1000;

/// Reads of the pointer a taste read makes at most: the first, and one
/// more when the generation it named was swept under it.
const TASTE_READ_ATTEMPTS: usize = 2;

/// Unix milliseconds now: the one clock taste generations are stamped
/// with and swept by.
fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// Opaque digest of everything a taste build consumed (evidence,
/// exclusions, settings, member-vector generations, policy versions).
///
/// The Discover crate computes it; the store only records it on a
/// generation and compares two for equality.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TasteInputDigest(String);

pub use super::taste_inputs::TasteInputFence;

impl TasteInputDigest {
    /// Wraps a digest the Discover crate computed.
    #[must_use]
    pub fn new(digest: impl Into<String>) -> Self {
        Self(digest.into())
    }

    /// The digest's text, as stored.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Random id of one taste generation, never reused, so a fence on it
/// cannot be fooled by a later write that happens to look the same.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TasteGeneration(String);

impl TasteGeneration {
    /// Wraps a generation id read elsewhere, such as one recorded with a
    /// feed; [`LibraryStore::get_discover_taste`] returns the active one.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id's text, as stored.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How many activations a subject's taste has had, from 1; grows by one
/// with each, so a later generation has a larger revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TasteRevision(i64);

impl TasteRevision {
    /// Wraps a revision number read elsewhere, such as one recorded with
    /// a feed.
    #[must_use]
    pub fn new(revision: i64) -> Self {
        Self(revision)
    }

    /// The revision's number.
    #[must_use]
    pub fn get(self) -> i64 {
        self.0
    }
}

/// What a ranking read before it started, which must still stand when
/// its feed is stored ([`LibraryStore::put_discover_feed_if_current`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedGuard {
    /// The taste input revisions read before the taste; the decision
    /// counters (choices, scope, evidence) are the ones checked.
    pub inputs: TasteInputFence,
    /// The revision of the taste the feed was ranked by.
    pub profile: TasteRevision,
}

/// The taste a builder read when it started, which its publication must
/// still replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TasteBase {
    /// The subject had no stored taste; publishing refuses if one
    /// appeared since.
    Absent,
    /// The subject's active generation; publishing refuses if the pointer
    /// names another.
    Replacing {
        /// The generation read.
        generation: TasteGeneration,
        /// Its revision.
        revision: TasteRevision,
    },
}

impl TasteBase {
    /// The base for a build that started from `stored`
    /// ([`LibraryStore::get_discover_taste`]).
    #[must_use]
    pub fn of(stored: Option<&StoredDiscoverTaste>) -> Self {
        stored.map_or(Self::Absent, |taste| Self::Replacing {
            generation: taste.generation.clone(),
            revision: taste.revision,
        })
    }

    /// The replaced generation's id as recorded on a staged row; empty
    /// when there is none.
    fn generation(&self) -> &str {
        match self {
            Self::Absent => "",
            Self::Replacing { generation, .. } => generation.as_str(),
        }
    }

    /// The replaced generation's revision; 0 when there is none.
    fn revision(&self) -> i64 {
        match self {
            Self::Absent => 0,
            Self::Replacing { revision, .. } => revision.get(),
        }
    }
}

/// One taste to publish ([`LibraryStore::publish_discover_taste`]).
#[derive(Debug, Clone)]
pub struct TastePublication<'a> {
    /// The compact ranking context, as the Discover crate encodes it.
    pub taste_json: &'a str,
    /// The taste profile, when the taste has one; stored whole.
    pub profile_json: Option<&'a str>,
    /// Seeds it comes from.
    pub scope: SeedScope,
    /// Digest of the inputs the build read.
    pub built_from: TasteInputDigest,
    /// The input revisions read before the build read its inputs
    /// ([`LibraryStore::taste_input_fence`]).
    pub built_at: TasteInputFence,
}

/// What became of a publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum TastePublished {
    /// The new generation is active, at this revision.
    Active(TasteRevision),
    /// Another writer replaced the base generation first, or the staged
    /// generation was abandoned before activation; nothing changed.
    Superseded,
    /// The builder's inputs changed while it built, or kept changing
    /// while the store verified them; nothing changed.
    InputsChanged,
}

/// What became of one activation attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Activation {
    /// The generation is active, at this revision.
    Active(TasteRevision),
    /// The pointer moved, or the staged generation is no longer live and
    /// whole.
    Superseded,
    /// A decision counter moved after the fence was read.
    InputsMoved,
}

/// How often a publication verifies its inputs and tries to activate
/// before it gives up: once, and again each time a decision counter moved
/// between the verification and the activating statement.
const TASTE_VERIFY_ATTEMPTS: usize = 3;

/// A taste generation written but not yet activated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StagedTaste {
    /// Whose taste it is.
    pub(crate) subject_key: String,
    /// Its random id.
    pub(crate) generation: String,
    /// How many profile pieces it has; 0 when the profile is inline or
    /// absent.
    pub(crate) parts: i64,
}

impl LibraryStore {
    /// Reserves the next slot of a fetch's fixed store allowance before
    /// making an uncached request. Both the slot and request key are unique.
    /// A concurrent claim for the same slot, a replay, or a spent allowance
    /// returns false. A lost reply can leave an unused slot reserved.
    ///
    /// # Errors
    ///
    /// Returns the database error if the reservation could not be observed.
    pub async fn reserve_discover_call(
        &self,
        fetch_id: &str,
        store_id: &str,
        request_key: &str,
        allowance: usize,
    ) -> Result<bool> {
        let statement = batch::exec(
            "INSERT OR IGNORE INTO discover_call_slots (fetch_id, store_id, slot, request_key) \
             SELECT ?, ?, slots.used, ? FROM (SELECT COUNT(*) AS used FROM discover_call_slots \
             WHERE fetch_id = ? AND store_id = ?) AS slots WHERE slots.used < ?",
            vec![
                batch::text(fetch_id),
                batch::text(store_id),
                batch::text(request_key),
                batch::text(fetch_id),
                batch::text(store_id),
                batch::int(i64::try_from(allowance).unwrap_or(i64::MAX)),
            ],
        );
        let reply = self
            .execute_host_batch(batch::request(
                &format!("discover.reserve:{}", uuid::Uuid::new_v4()),
                vec![statement],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Whether a denied reservation can still be followed by a different
    /// request for this fetch and store. Only a successful reservation
    /// authorizes a call; a later claimant may take any remaining slot.
    ///
    /// # Errors
    ///
    /// Returns the database error if the number of reservations cannot be read.
    pub async fn discover_call_allowance_remaining(
        &self,
        fetch_id: &str,
        store_id: &str,
        allowance: usize,
    ) -> Result<bool> {
        use crate::entities::discover_call_slots::{Column, Entity};
        use sea_orm::PaginatorTrait as _;
        let used = Entity::find()
            .filter(Column::FetchId.eq(fetch_id))
            .filter(Column::StoreId.eq(store_id))
            .count(self.db())
            .await?;
        Ok(used < u64::try_from(allowance).unwrap_or(u64::MAX))
    }

    /// Replaces every candidate one store returned for one subject.
    ///
    /// Each row is upserted with this call's fetch time, then the store's
    /// rows for the subject that this call did not write are deleted. Other
    /// stores' rows for the subject are untouched.
    ///
    /// The writes go to the database plugin as canonical host batches, each
    /// one atomic request (one transaction) holding as many rows as the
    /// plugin's `maxStatements` and `maxRequestBytes` allow, so a few hundred
    /// candidates cost a handful of round trips instead of one per row. No
    /// interactive transaction is used: the external database adapters only
    /// take single statements and atomic batches, so `begin` is refused
    /// there. The delete rides in the last batch. A reader between two
    /// batches can see part of the new set next to old rows that are not
    /// deleted yet.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose candidates these are.
    /// * `store` - The storefront instance that returned them; only its
    ///   rows are replaced.
    /// * `scope` - Seeds that produced them.
    /// * `rows` - The candidates, as listing references; a listing named
    ///   twice keeps the last.
    ///
    /// # Errors
    ///
    /// Returns the database error, including when a single row is larger
    /// than one request may carry. Batches written before it stay; the old
    /// rows are only deleted once every new row is stored.
    pub async fn replace_discover_candidates(
        &self,
        subject: &DiscoverSubject,
        store: CandidateStore<'_>,
        scope: SeedScope,
        rows: &[CandidateRef],
    ) -> Result<()> {
        let subject_key = subject.key();
        let now = now_str();
        let mut unique: Vec<&CandidateRef> = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(pos) = unique
                .iter()
                .position(|seen| seen.listing_id == row.listing_id)
            {
                unique.remove(pos);
            }
            unique.push(row);
        }
        let mut batches = WriteBatches::new(self.db_capabilities(), "discover candidate");
        for row in unique {
            let pair = candidate_upsert(&subject_key, store, scope, row, &now);
            if let Some(full) = batches.push_group(pair.to_vec())? {
                self.run_candidate_batch(full).await?;
            }
        }
        let stale = batch::exec(
            "DELETE FROM discover_candidates \
             WHERE subject_key = ? AND store_key = ? AND fetched_at <> ?",
            vec![
                batch::text(&subject_key),
                batch::text(store.key),
                batch::text(&now),
            ],
        );
        if let Some(full) = batches.push(stale)? {
            self.run_candidate_batch(full).await?;
        }
        if let Some(last) = batches.finish() {
            self.run_candidate_batch(last).await?;
        }
        Ok(())
    }

    /// Deletes one store's candidates of a subject that were browsed for one
    /// of `genres`, leaving every other row as stored (its seed scope and
    /// fetch time included).
    ///
    /// A fetch whose store did not answer keeps that store's rows, except
    /// those browsed for a genre the fetch no longer browses.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose candidates these are.
    /// * `store_key` - The storefront instance whose rows are pruned.
    /// * `genres` - The `starter_genre` values to drop, exactly as stored.
    ///
    /// # Errors
    ///
    /// Returns the database error; nothing is deleted then when the
    /// deletes fit in one request.
    pub async fn forget_discover_candidates_of_genres(
        &self,
        subject: &DiscoverSubject,
        store_key: &str,
        genres: &[String],
    ) -> Result<()> {
        let subject_key = subject.key();
        let mut batches = WriteBatches::new(self.db_capabilities(), "discover candidate");
        for genre in genres {
            let delete = batch::exec(
                "DELETE FROM discover_candidates \
                 WHERE subject_key = ? AND store_key = ? AND starter_genre = ?",
                vec![
                    batch::text(&subject_key),
                    batch::text(store_key),
                    batch::text(genre),
                ],
            );
            if let Some(full) = batches.push(delete)? {
                self.run_candidate_batch(full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.run_candidate_batch(last).await?;
        }
        Ok(())
    }

    /// Sends one chunk of candidate writes as one atomic host batch.
    ///
    /// # Errors
    ///
    /// Returns the database error; nothing in the chunk is kept then.
    async fn run_candidate_batch(&self, statements: Vec<TypedDbStatement>) -> Result<()> {
        let operation_id = format!("discover-candidates-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Lists every stored candidate of one subject, oldest store fetch first,
    /// each joined with its listing from the shared pool.
    ///
    /// Candidate rows are read in id pages, then their listings in chunks
    /// that stay under the database plugin's result limit
    /// ([`LibraryStore::catalog_listings`]), then the rows are ordered by
    /// fetch time (ties keep id order). Rows whose scope text is unknown
    /// (written by a newer release), or whose listing is gone, are skipped,
    /// and so are a linked install's cards its sender has not named for
    /// [`super::person_records::LINKED_CARD_TTL`].
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn list_discover_candidates(
        &self,
        subject: &DiscoverSubject,
    ) -> Result<Vec<StoredCandidate>> {
        let key = subject.key();
        let mut page = super::keyset::result_page(self).min(DISCOVER_READ_PAGE);
        let rows = super::keyset::read_keyset_pages(
            self,
            discover_candidates::Entity::find()
                .filter(discover_candidates::Column::SubjectKey.eq(key.as_str())),
            &[discover_candidates::Column::Id],
            &mut page,
        )
        .await?;
        self.stored_candidates(rows).await
    }

    /// Lists the stored candidates of one subject whose listing sells one of
    /// `product_ids`, joined with their listings as
    /// [`LibraryStore::list_discover_candidates`] joins them.
    ///
    /// A feed read that returns only some of a feed's cards needs only those
    /// cards' pool rows, so it reads these instead of the subject's whole
    /// pool. Candidate rows are chosen in the database, through their
    /// listing (`listing_id IN (SELECT id FROM store_listings WHERE
    /// product_id IN (...))`), with the product ids in chunks that fit the
    /// database plugin's limits. A product id sold by two storefronts
    /// returns both stores' rows; the caller matches on the store too.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose pool to read.
    /// * `product_ids` - The store product ids of the cards being returned.
    ///
    /// # Returns
    ///
    /// The matching rows, oldest store fetch first.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn list_discover_candidates_for_products(
        &self,
        subject: &DiscoverSubject,
        product_ids: &[String],
    ) -> Result<Vec<StoredCandidate>> {
        let unique: Vec<String> = product_ids
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        let key = subject.key();
        let rows = super::library_model::find_chunked_paged::<discover_candidates::Entity, _>(
            self,
            &unique,
            &[discover_candidates::Column::Id],
            |part| {
                discover_candidates::Entity::find()
                    .filter(discover_candidates::Column::SubjectKey.eq(key.as_str()))
                    .filter(
                        discover_candidates::Column::ListingId.in_subquery(
                            sea_orm::sea_query::Query::select()
                                .column(store_listings::Column::Id)
                                .from(store_listings::Entity)
                                .and_where(
                                    store_listings::Column::ProductId.is_in(part.iter().cloned()),
                                )
                                .to_owned(),
                        ),
                    )
            },
        )
        .await?;
        // Chunks come back one after another; id order is the whole list's.
        let mut rows = rows;
        rows.sort_by_key(|row| row.id);
        self.stored_candidates(rows).await
    }

    /// Joins candidate rows with their listings, as the candidate list
    /// readers return them.
    ///
    /// Listings are read in chunks that stay under the database plugin's
    /// result limit ([`LibraryStore::catalog_listings`]), then the rows are
    /// ordered by fetch time (ties keep their order). Rows whose scope text
    /// is unknown (written by a newer release), or whose listing is gone,
    /// are skipped.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn stored_candidates(
        &self,
        rows: Vec<discover_candidates::Model>,
    ) -> Result<Vec<StoredCandidate>> {
        let ids: Vec<String> = rows.iter().map(|m| m.listing_id.clone()).collect();
        let listings: std::collections::HashMap<String, CatalogListingRecord> = self
            .catalog_listings(&ids)
            .await?
            .into_iter()
            .map(|l| (l.id.clone(), l))
            .collect();
        // A linked install's card counts only while its sender keeps
        // naming it.
        let linked_cutoff = Utc::now() - super::person_records::LINKED_CARD_TTL;
        let mut out: Vec<StoredCandidate> = rows
            .into_iter()
            .filter_map(|m| {
                let seed_scope = SeedScope::parse(&m.seed_scope)?;
                let fetched_at = parse_dt(&m.fetched_at);
                if m.store_key
                    .starts_with(super::person_records::LINKED_STORE_PREFIX)
                    && fetched_at < linked_cutoff
                {
                    return None;
                }
                // Two instances of one storefront can both return a
                // listing, so each row takes its own copy.
                let listing = listings.get(&m.listing_id)?.clone();
                Some(StoredCandidate {
                    store_key: m.store_key,
                    source: m.source,
                    listing,
                    seed_scope,
                    origin: m.origin,
                    seed_title: m.seed_title,
                    seed_categories: m.seed_categories,
                    starter_genre: m.starter_genre,
                    fetched_at,
                })
            })
            .collect();
        out.sort_by_key(|c| c.fetched_at);
        Ok(out)
    }

    /// Reports whether a Discover subject still exists.
    ///
    /// The operator always exists; a user or portal subject exists while
    /// its `users` or `portal_identities` row does. Jobs check this so a
    /// fetch or ranking queued before the subject was deleted does not
    /// write its rows back.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn discover_subject_exists(&self, subject: &DiscoverSubject) -> Result<bool> {
        let found = match subject {
            DiscoverSubject::Operator => return Ok(true),
            DiscoverSubject::User(id) => users::Entity::find_by_id(*id)
                .into_column::<i64, _>(users::Column::Id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?,
            DiscoverSubject::Portal(id) => portal_identities::Entity::find_by_id(*id)
                .into_column::<i64, _>(portal_identities::Column::Id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?,
        };
        Ok(found.is_some())
    }

    /// Deletes every stored Discover row of one subject (candidates, feed,
    /// taste, fetch marker and the subject's own taste choices).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn forget_discover_subject(&self, subject: &DiscoverSubject) -> Result<()> {
        let key = subject.key();
        discover_candidates::Entity::delete_many()
            .filter(discover_candidates::Column::SubjectKey.eq(key.clone()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let probe = discover_feeds::Entity::find()
            .filter(discover_feeds::Column::SubjectKey.eq(key.clone()));
        self.exec_bumped(
            discover_feeds::Entity::delete_many()
                .filter(discover_feeds::Column::SubjectKey.eq(key.clone())),
            LiveTopic::Discover,
            Bump::IfAny(sea_probe(&probe)?),
        )
        .await?;
        self.drop_unnamed_feed_parts(&key).await?;
        discover_tastes::Entity::delete_many()
            .filter(discover_tastes::Column::SubjectKey.eq(key.clone()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        self.drop_orphan_taste_generations(&key).await?;
        discover_fetches::Entity::delete_many()
            .filter(discover_fetches::Column::SubjectKey.eq(key.clone()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        self.forget_taste_choices(&key).await
    }

    /// Stores one subject's taste and its profile, replacing the active one
    /// whatever it is.
    ///
    /// A thin caller of [`Self::publish_discover_taste`] for the callers not
    /// yet moved to it: it fences on the generation it reads just before,
    /// records no input digest and retries once when another writer won in
    /// between. To be removed once the Discover crate publishes through
    /// [`Self::publish_discover_taste`], which a builder fences on what it
    /// read when it started.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose taste it is.
    /// * `taste_json` - The compact ranking context, as the Discover crate
    ///   encodes it.
    /// * `profile_json` - The taste profile, when the taste has one.
    /// * `scope` - Seeds it comes from.
    ///
    /// # Errors
    ///
    /// Returns the database error, or [`LibraryError::Conflict`] when
    /// another writer replaced the taste on both attempts.
    pub async fn put_discover_taste(
        &self,
        subject: &DiscoverSubject,
        taste_json: &str,
        profile_json: Option<&str>,
        scope: SeedScope,
    ) -> Result<()> {
        let digest = TasteInputDigest::new("");
        for _ in 0..2 {
            let built_at = self.taste_input_fence(subject).await?;
            let base = TasteBase::of(self.get_discover_taste(subject).await?.as_ref());
            let publication = TastePublication {
                taste_json,
                profile_json,
                scope,
                built_from: digest.clone(),
                built_at,
            };
            let published = self
                .publish_discover_taste(subject, base, publication, || {
                    let current = digest.clone();
                    async move { Ok(current) }
                })
                .await?;
            match published {
                TastePublished::Active(_) => return Ok(()),
                TastePublished::Superseded | TastePublished::InputsChanged => {}
            }
        }
        Err(LibraryError::Conflict(
            "another writer replaced the discover taste".into(),
        ))
    }

    /// Publishes one subject's taste and its profile as a new immutable
    /// generation, if nothing replaced the generation the builder started
    /// from and its inputs are unchanged.
    ///
    /// 1. The generation is staged: its row, then every profile piece
    ///    (the profile is never cut to fit; one wider than a piece the
    ///    database plugin carries goes into `discover_taste_parts`, in as
    ///    few batches as the limits allow). Readers do not see it yet.
    /// 2. The input revisions are read ([`Self::taste_input_fence`]). When
    ///    they are the ones the build started at
    ///    ([`TastePublication::built_at`]) nothing the build read has
    ///    changed. Otherwise `current_inputs` is asked for the digest of
    ///    the builder's inputs as they are now; when it differs from
    ///    [`TastePublication::built_from`] the generation is withdrawn and
    ///    [`TastePublished::InputsChanged`] returned.
    /// 3. One atomic batch moves the subject's pointer to the generation,
    ///    only while the pointer still names `base`'s generation, the
    ///    staged one is live with all its pieces **and the decision
    ///    counters still read as in step 2**, records those revisions on
    ///    the generation and marks the replaced generation retired. A
    ///    choice, a rating or a visibility change that commits after the
    ///    verification makes the statement change nothing, and step 2
    ///    runs again (at most `TASTE_VERIFY_ATTEMPTS` times). A reader
    ///    sees the earlier taste or the new one whole, never a mix.
    /// 4. Generations of the subject retired longer than the reader grace,
    ///    or staged and never activated for longer than the abandon age,
    ///    are deleted.
    ///
    /// A write that stops part way changes nothing a reader sees; the
    /// previous generation stays active and the partial one is abandoned.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose taste it is.
    /// * `base` - The taste the builder read when it started
    ///   ([`TasteBase::of`]).
    /// * `publication` - The taste, its profile and its input digest.
    /// * `current_inputs` - Computes the digest of the builder's inputs as
    ///   they are now; called after staging, each time the input
    ///   revisions are found moved, and not at all when they never moved.
    ///
    /// # Returns
    ///
    /// [`TastePublished::Active`] with the new revision, or why the
    /// generation was not activated (it is then withdrawn).
    ///
    /// # Errors
    ///
    /// Returns the database error or the error `current_inputs` returns;
    /// a generation staged before the error is abandoned.
    pub async fn publish_discover_taste<F, Fut>(
        &self,
        subject: &DiscoverSubject,
        base: TasteBase,
        publication: TastePublication<'_>,
        current_inputs: F,
    ) -> Result<TastePublished>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<TasteInputDigest>>,
    {
        let mut current_inputs = current_inputs;
        let staged = self
            .stage_taste_generation(subject, &base, &publication, now_ms())
            .await?;
        let mut published = TastePublished::InputsChanged;
        for _ in 0..TASTE_VERIFY_ATTEMPTS {
            // Read before the inputs are read again, so what the digest
            // covers is at least as new as the fence activation checks.
            let fence = self.taste_input_fence(subject).await?;
            if fence != publication.built_at && current_inputs().await? != publication.built_from {
                break;
            }
            match self
                .activate_taste_generation(&staged, &base, &fence, now_ms())
                .await?
            {
                Activation::Active(revision) => {
                    published = TastePublished::Active(revision);
                    break;
                }
                Activation::Superseded => {
                    published = TastePublished::Superseded;
                    break;
                }
                Activation::InputsMoved => {}
            }
        }
        if !matches!(published, TastePublished::Active(_)) {
            self.withdraw_taste_generation(&staged).await?;
        }
        self.sweep_taste_generations(&staged.subject_key, now_ms())
            .await?;
        Ok(published)
    }

    /// Writes one generation of `subject`'s taste, its row then its
    /// profile pieces, without activating it.
    ///
    /// Each piece is inserted only while the generation's row is live, so
    /// a generation abandoned under a slow writer gains no pieces after it
    /// is deleted.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose taste it is.
    /// * `base` - The taste it is staged to replace, recorded on the row.
    /// * `publication` - What to store.
    /// * `now_ms` - Unix milliseconds stamped as the write's start, from
    ///   the clock [`Self::sweep_taste_generations`] compares against.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn stage_taste_generation(
        &self,
        subject: &DiscoverSubject,
        base: &TasteBase,
        publication: &TastePublication<'_>,
        now_ms: i64,
    ) -> Result<StagedTaste> {
        let subject_key = subject.key();
        let generation = uuid::Uuid::new_v4().simple().to_string();
        let width = crate::store_support::chunk_bytes(self.db_capabilities());
        let (inline, pieces) = match publication.profile_json {
            None => ("", None),
            // Inline only when it and the taste cell together fit one
            // piece, so the row's one statement stays within the limits.
            Some(profile)
                if profile.len().saturating_add(publication.taste_json.len()) <= width =>
            {
                (profile, None)
            }
            Some(profile) => ("", Some(crate::store_support::json::cut(profile, width))),
        };
        let parts = pieces
            .as_ref()
            .map(|pieces| i64::try_from(pieces.len()))
            .transpose()
            .map_err(|_| LibraryError::Other(anyhow::anyhow!("too many taste profile pieces")))?;
        let row = batch::exec(
            "INSERT INTO discover_taste_generations \
             (subject_key, generation, taste_json, seed_scope, computed_at, input_digest, \
              base_generation, profile_json, profile_parts, started_ms, retired_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)",
            vec![
                batch::text(&subject_key),
                batch::text(&generation),
                batch::text(publication.taste_json),
                batch::text(publication.scope.as_str()),
                batch::text(&now_str()),
                batch::text(publication.built_from.as_str()),
                batch::text(base.generation()),
                batch::text(inline),
                batch::int_opt(parts),
                batch::int(now_ms),
            ],
        );
        self.execute_host_batch(batch::request(
            &format!("discover-taste-stage-{generation}"),
            vec![row],
        ))
        .await?;
        if let Some(pieces) = pieces {
            let mut batches = WriteBatches::new(self.db_capabilities(), "discover taste piece");
            let mut full = Vec::new();
            for (seq, body) in (0_i64..).zip(pieces) {
                let insert = batch::exec(
                    "INSERT INTO discover_taste_parts (subject_key, generation, seq, body) \
                     SELECT ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM discover_taste_generations \
                     WHERE subject_key = ? AND generation = ? AND retired_ms IS NULL)",
                    vec![
                        batch::text(&subject_key),
                        batch::text(&generation),
                        batch::int(seq),
                        batch::text(body),
                        batch::text(&subject_key),
                        batch::text(&generation),
                    ],
                );
                full.extend(batches.push(insert)?);
            }
            full.extend(batches.finish());
            for statements in full {
                let operation_id = format!("discover-taste-parts-{}", uuid::Uuid::new_v4());
                self.execute_host_batch(batch::request(&operation_id, statements))
                    .await?;
            }
        }
        Ok(StagedTaste {
            subject_key,
            generation,
            parts: parts.unwrap_or(0),
        })
    }

    /// Makes `staged` the subject's active taste in one atomic batch, if
    /// the pointer still names `base`'s generation, `staged` is live with
    /// all its pieces and the decision counters read as `fence` has them
    /// (`taste_inputs::decisions_stand`); `fence` is recorded on the
    /// generation and the one it replaces is marked retired at `now_ms`.
    ///
    /// The statement that moves the pointer decides, and it reads the
    /// counters itself: a write that bumped one and committed before the
    /// statement began is seen and nothing is activated, and one that
    /// commits after it is a change after this taste, which the recorded
    /// fence shows a reader. The replaced generation is retired by a
    /// later statement of the batch, only once the pointer names
    /// `staged`.
    ///
    /// The batch first locks the pointer row and then the staged row, each
    /// in a statement of its own, the order [`Self::sweep_taste_generations`]
    /// takes them in, so on an engine that reads each statement as of its
    /// start (PostgreSQL at `READ COMMITTED`) the deciding statements start
    /// after a concurrent writer or sweep committed and see its outcome.
    ///
    /// # Returns
    ///
    /// [`Activation::Active`] with the new revision;
    /// [`Activation::InputsMoved`] when nothing was activated and a
    /// decision counter no longer reads as in `fence`; otherwise
    /// [`Activation::Superseded`] (the pointer moved, or `staged` is no
    /// longer live and whole). `staged` is left for the caller to retry
    /// or withdraw.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn activate_taste_generation(
        &self,
        staged: &StagedTaste,
        base: &TasteBase,
        fence: &TasteInputFence,
        now_ms: i64,
    ) -> Result<Activation> {
        let key = staged.subject_key.as_str();
        let generation = staged.generation.as_str();
        let (stand, stand_binds) = super::taste_inputs::decisions_stand(key, fence);
        // `staged` is live and every piece is in.
        let ready = "EXISTS (SELECT 1 FROM discover_taste_generations \
                     WHERE subject_key = ? AND generation = ? AND retired_ms IS NULL) \
                     AND (SELECT COUNT(*) FROM discover_taste_parts \
                     WHERE subject_key = ? AND generation = ?) = ?";
        let ready_binds = || {
            vec![
                batch::text(key),
                batch::text(generation),
                batch::text(key),
                batch::text(generation),
                batch::int(staged.parts),
            ]
        };
        let mut statements = vec![
            batch::exec(
                "UPDATE discover_tastes SET revision = revision WHERE subject_key = ?",
                vec![batch::text(key)],
            ),
            // Locks the staged row and records the fence on it; a
            // generation that is then not activated is withdrawn.
            batch::exec(
                "UPDATE discover_taste_generations SET input_fence = ? \
                 WHERE subject_key = ? AND generation = ?",
                vec![
                    batch::text(&fence.encode()),
                    batch::text(key),
                    batch::text(generation),
                ],
            ),
        ];
        let deciding = match base {
            TasteBase::Absent => {
                let mut binds = vec![batch::text(key), batch::text(generation)];
                binds.extend(ready_binds());
                binds.extend(stand_binds);
                statements.push(batch::exec(
                    &format!(
                        "INSERT OR IGNORE INTO discover_tastes (subject_key, generation, revision) \
                         SELECT ?, ?, 1 WHERE {ready} AND {stand}"
                    ),
                    binds,
                ));
                statements.len() - 1
            }
            TasteBase::Replacing {
                generation: old, ..
            } => {
                let mut point = vec![
                    batch::text(generation),
                    batch::text(key),
                    batch::text(old.as_str()),
                ];
                point.extend(ready_binds());
                point.extend(stand_binds);
                statements.push(batch::exec(
                    &format!(
                        "UPDATE discover_tastes SET generation = ?, revision = revision + 1 \
                         WHERE subject_key = ? AND generation = ? AND {ready} AND {stand}"
                    ),
                    point,
                ));
                let deciding = statements.len() - 1;
                // Retired only once the pointer names `staged`.
                statements.push(batch::exec(
                    "UPDATE discover_taste_generations SET retired_ms = ? \
                     WHERE subject_key = ? AND generation = ? AND retired_ms IS NULL \
                     AND EXISTS (SELECT 1 FROM discover_tastes \
                     WHERE subject_key = ? AND generation = ?)",
                    vec![
                        batch::int(now_ms),
                        batch::text(key),
                        batch::text(old.as_str()),
                        batch::text(key),
                        batch::text(generation),
                    ],
                ));
                deciding
            }
        };
        let reply = self
            .execute_host_batch(batch::request(
                &format!("discover-taste-activate-{generation}"),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, deciding) != 1 {
            let now = self.taste_input_fence_of(key).await?;
            return Ok(if now.same_decisions(fence) {
                Activation::Superseded
            } else {
                Activation::InputsMoved
            });
        }
        let revision = discover_tastes::Entity::find()
            .filter(discover_tastes::Column::SubjectKey.eq(key))
            .filter(discover_tastes::Column::Generation.eq(generation))
            .into_column::<i64, _>(discover_tastes::Column::Revision)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        // A newer writer may already have replaced it; it was active.
        Ok(Activation::Active(TasteRevision(
            revision.unwrap_or_else(|| base.revision().saturating_add(1)),
        )))
    }

    /// Deletes `staged` and its pieces unless the subject's pointer names
    /// it: the caller's own generation that was not activated.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn withdraw_taste_generation(&self, staged: &StagedTaste) -> Result<()> {
        let key = staged.subject_key.as_str();
        let generation = staged.generation.as_str();
        let unnamed = "NOT EXISTS (SELECT 1 FROM discover_tastes \
                       WHERE subject_key = ? AND generation = ?)";
        let binds = || {
            vec![
                batch::text(key),
                batch::text(generation),
                batch::text(key),
                batch::text(generation),
            ]
        };
        self.execute_host_batch(batch::request(
            &format!("discover-taste-withdraw-{generation}"),
            vec![
                batch::exec(
                    "UPDATE discover_tastes SET revision = revision WHERE subject_key = ?",
                    vec![batch::text(key)],
                ),
                batch::exec(
                    &format!(
                        "DELETE FROM discover_taste_parts \
                         WHERE subject_key = ? AND generation = ? AND {unnamed}"
                    ),
                    binds(),
                ),
                batch::exec(
                    &format!(
                        "DELETE FROM discover_taste_generations \
                         WHERE subject_key = ? AND generation = ? AND {unnamed}"
                    ),
                    binds(),
                ),
            ],
        ))
        .await?;
        Ok(())
    }

    /// Deletes the subject's generations no reader or writer can still
    /// need: retired at least [`TASTE_READER_GRACE_MS`] before `now_ms`, or
    /// staged at least [`TASTE_ABANDON_AFTER_MS`] before it and never
    /// activated. The active generation is never deleted, whatever its age.
    ///
    /// Bounded by the subject: one batch over that subject's generations,
    /// which a publish leaves at most a few of. The batch locks the pointer
    /// row and then the doomed rows before deleting, the order activation
    /// takes them in, so an activation that commits first is seen and its
    /// generation kept, and one that comes after finds its staged row gone
    /// and refuses.
    ///
    /// # Arguments
    ///
    /// * `subject_key` - Whose generations to sweep.
    /// * `now_ms` - Unix milliseconds now, from the clock the generations
    ///   were stamped with.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn sweep_taste_generations(
        &self,
        subject_key: &str,
        now_ms: i64,
    ) -> Result<()> {
        let doomed = "subject_key = ? \
                      AND ((retired_ms IS NOT NULL AND retired_ms <= ?) \
                      OR (retired_ms IS NULL AND started_ms <= ?)) \
                      AND generation NOT IN \
                      (SELECT generation FROM discover_tastes WHERE subject_key = ?)";
        let binds = || {
            vec![
                batch::text(subject_key),
                batch::int(now_ms.saturating_sub(TASTE_READER_GRACE_MS)),
                batch::int(now_ms.saturating_sub(TASTE_ABANDON_AFTER_MS)),
                batch::text(subject_key),
            ]
        };
        let mut parts = vec![batch::text(subject_key)];
        parts.extend(binds());
        let operation_id = format!("discover-taste-sweep-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            vec![
                batch::exec(
                    "UPDATE discover_tastes SET revision = revision WHERE subject_key = ?",
                    vec![batch::text(subject_key)],
                ),
                batch::exec(
                    &format!(
                        "UPDATE discover_taste_generations SET started_ms = started_ms \
                         WHERE {doomed}"
                    ),
                    binds(),
                ),
                batch::exec(
                    &format!(
                        "DELETE FROM discover_taste_parts WHERE subject_key = ? AND generation IN \
                         (SELECT generation FROM discover_taste_generations WHERE {doomed})"
                    ),
                    parts,
                ),
                batch::exec(
                    &format!("DELETE FROM discover_taste_generations WHERE {doomed}"),
                    binds(),
                ),
            ],
        ))
        .await?;
        Ok(())
    }

    /// Deletes every taste generation and piece of `subject_key` whose
    /// pointer row is gone: after the subject itself was forgotten.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn drop_orphan_taste_generations(&self, subject_key: &str) -> Result<()> {
        let unnamed = "NOT EXISTS (SELECT 1 FROM discover_tastes WHERE subject_key = ?)";
        let operation_id = format!("discover-taste-orphans-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            vec![
                batch::exec(
                    &format!(
                        "DELETE FROM discover_taste_parts WHERE subject_key = ? AND {unnamed}"
                    ),
                    vec![batch::text(subject_key), batch::text(subject_key)],
                ),
                batch::exec(
                    &format!(
                        "DELETE FROM discover_taste_generations WHERE subject_key = ? AND {unnamed}"
                    ),
                    vec![batch::text(subject_key), batch::text(subject_key)],
                ),
            ],
        ))
        .await?;
        Ok(())
    }

    /// Returns one subject's active taste, when it has one, with its
    /// profile whole.
    ///
    /// Reads the pointer, then the generation it names. A generation that
    /// is retired and swept between the two reads (a reader slower than
    /// the grace) is not answered as "no profile": the read starts over
    /// once on the pointer as it is then.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn get_discover_taste(
        &self,
        subject: &DiscoverSubject,
    ) -> Result<Option<StoredDiscoverTaste>> {
        let key = subject.key();
        let mut last = None;
        for _ in 0..TASTE_READ_ATTEMPTS {
            let Some(pointer) = discover_tastes::Entity::find()
                .filter(discover_tastes::Column::SubjectKey.eq(key.clone()))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                return Ok(None);
            };
            if last.as_ref() == Some(&pointer) {
                break;
            }
            let generation = TasteGeneration(pointer.generation.clone());
            if let Some(taste) = self
                .read_taste_generation(&key, &generation, TasteRevision(pointer.revision))
                .await?
            {
                return Ok(Some(taste));
            }
            last = Some(pointer);
        }
        Ok(None)
    }

    /// One generation of `subject_key`'s taste, read whole: `None` when
    /// its row is gone or its pieces are not a gapless run from 0.
    ///
    /// # Arguments
    ///
    /// * `subject_key` - Whose taste.
    /// * `generation` - Which generation.
    /// * `revision` - The pointer's revision when it named `generation`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn read_taste_generation(
        &self,
        subject_key: &str,
        generation: &TasteGeneration,
        revision: TasteRevision,
    ) -> Result<Option<StoredDiscoverTaste>> {
        let Some(row) = discover_taste_generations::Entity::find()
            .filter(discover_taste_generations::Column::SubjectKey.eq(subject_key))
            .filter(discover_taste_generations::Column::Generation.eq(generation.as_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let profile_json = match row.profile_parts {
            Some(parts) => match self
                .read_taste_parts(subject_key, generation, parts)
                .await?
            {
                Some(profile) => Some(profile),
                None => return Ok(None),
            },
            None => Some(row.profile_json).filter(|json| !json.is_empty()),
        };
        Ok(
            SeedScope::parse(&row.seed_scope).map(|seed_scope| StoredDiscoverTaste {
                seed_scope,
                computed_at: parse_dt(&row.computed_at),
                taste_json: row.taste_json,
                profile_json,
                generation: generation.clone(),
                revision,
                input_digest: Some(TasteInputDigest(row.input_digest))
                    .filter(|digest| !digest.0.is_empty()),
                input_fence: TasteInputFence::parse(&row.input_fence),
            }),
        )
    }

    /// The profile text `generation`'s `parts` pieces join into, or `None`
    /// when they are not a gapless run from 0.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn read_taste_parts(
        &self,
        subject_key: &str,
        generation: &TasteGeneration,
        parts: i64,
    ) -> Result<Option<String>> {
        let caps = self.db_capabilities();
        let width = crate::store_support::chunk_bytes(caps).saturating_add(FEED_PART_ROW_OVERHEAD);
        let by_bytes = match caps.max_result_bytes {
            0 => u64::MAX,
            bytes => u64::from(bytes) / u64::try_from(width).unwrap_or(u64::MAX),
        };
        let mut page = super::keyset::result_page(self).min(by_bytes).max(1);
        let pieces = super::keyset::read_keyset_pages(
            self,
            discover_taste_parts::Entity::find()
                .filter(discover_taste_parts::Column::SubjectKey.eq(subject_key))
                .filter(discover_taste_parts::Column::Generation.eq(generation.as_str())),
            &[discover_taste_parts::Column::Seq],
            &mut page,
        )
        .await?;
        let gapless = i64::try_from(pieces.len()).ok() == Some(parts)
            && (0_i64..).zip(&pieces).all(|(seq, piece)| piece.seq == seq);
        Ok(gapless.then(|| pieces.into_iter().map(|piece| piece.body).collect()))
    }

    /// Records that one subject's candidate fetch finished at `at`.
    ///
    /// Recorded separately from the candidate rows, so a fetch that found
    /// nothing new still counts as fresh for a day.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn mark_discover_fetch(
        &self,
        subject: &DiscoverSubject,
        at: DateTime<Utc>,
    ) -> Result<()> {
        let key = subject.key();
        let existing = discover_fetches::Entity::find()
            .filter(discover_fetches::Column::SubjectKey.eq(key.clone()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        match existing {
            Some(model) => {
                let mut am: discover_fetches::ActiveModel = model.into();
                am.fetched_at = Set(at.to_rfc3339());
                am.update(&self.db).await.map_err(LibraryError::Orm)?;
            }
            None => {
                discover_fetches::ActiveModel {
                    id: NotSet,
                    subject_key: Set(key),
                    fetched_at: Set(at.to_rfc3339()),
                }
                .insert(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            }
        }
        Ok(())
    }

    /// Returns when one subject's last candidate fetch finished.
    ///
    /// # Returns
    ///
    /// `None` when no fetch has finished for the subject yet.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn newest_discover_candidate_fetch(
        &self,
        subject: &DiscoverSubject,
    ) -> Result<Option<DateTime<Utc>>> {
        let row = discover_fetches::Entity::find()
            .filter(discover_fetches::Column::SubjectKey.eq(subject.key()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.map(|m| parse_dt(&m.fetched_at)))
    }

    /// Returns a cached storefront answer no older than `max_age`.
    ///
    /// # Arguments
    ///
    /// * `call_key` - Key the caller derived from the store, call kind and query.
    /// * `max_age` - Oldest answer still worth reusing.
    ///
    /// # Returns
    ///
    /// The listings the call answered, in the store's order, or `None`
    /// when absent or too old.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn get_discover_store_call(
        &self,
        call_key: &str,
        max_age: chrono::Duration,
    ) -> Result<Option<Vec<StoreCallHit>>> {
        let row = discover_store_calls::Entity::find()
            .filter(discover_store_calls::Column::CallKey.eq(call_key))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if !row.is_some_and(|m| parse_dt(&m.fetched_at) + max_age > Utc::now()) {
            return Ok(None);
        }
        let hits = crate::store::keyset::read_keyset_limit(
            self,
            discover_store_call_hits::Entity::find()
                .filter(discover_store_call_hits::Column::CallKey.eq(call_key)),
            &[discover_store_call_hits::Column::Position],
            crate::store::keyset::KeyOrder::Ascending,
            STORE_CALL_MAX_HITS,
        )
        .await?;
        Ok(Some(
            hits.into_iter()
                .map(|m| StoreCallHit {
                    listing_id: m.listing_id,
                    origin: m.origin,
                    rank_hint: m.rank_hint.and_then(|r| u32::try_from(r).ok()),
                })
                .collect(),
        ))
    }

    /// [`Self::get_discover_store_call`] for many calls at once, in a few
    /// chunked reads instead of two per call.
    ///
    /// A discover fetch asks one store dozens of calls (deals, each seed,
    /// each starter genre); reading their cached answers up front saves two
    /// database round trips per call. Like the single read, a call row is
    /// read first and its hits after, so an answer being rewritten reads as
    /// expired, never as part of its hits.
    ///
    /// # Arguments
    ///
    /// * `call_keys` - Keys the caller derived; duplicates are read once.
    /// * `max_age` - Oldest answer still worth reusing.
    ///
    /// # Returns
    ///
    /// Each key with a fresh answer, mapped to its listings in the store's
    /// order (at most 500 per key). Absent or expired keys are
    /// left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn get_discover_store_calls(
        &self,
        call_keys: &[String],
        max_age: chrono::Duration,
    ) -> Result<HashMap<String, Vec<StoreCallHit>>> {
        let keys: Vec<String> = call_keys
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        let now = Utc::now();
        let fresh: Vec<String> = super::library_model::find_chunked::<
            discover_store_calls::Entity,
            _,
        >(self, &keys, |part| {
            discover_store_calls::Entity::find()
                .filter(discover_store_calls::Column::CallKey.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .filter(|m| parse_dt(&m.fetched_at) + max_age > now)
        .map(|m| m.call_key)
        .collect();
        let rows = super::library_model::find_chunked_paged::<discover_store_call_hits::Entity, _>(
            self,
            &fresh,
            &[
                discover_store_call_hits::Column::CallKey,
                discover_store_call_hits::Column::Position,
            ],
            |part| {
                discover_store_call_hits::Entity::find()
                    .filter(discover_store_call_hits::Column::CallKey.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let mut out: HashMap<String, Vec<StoreCallHit>> =
            fresh.into_iter().map(|key| (key, Vec::new())).collect();
        let cap = usize::try_from(STORE_CALL_MAX_HITS).unwrap_or(usize::MAX);
        for m in rows {
            let Some(hits) = out.get_mut(&m.call_key) else {
                continue;
            };
            if hits.len() < cap {
                hits.push(StoreCallHit {
                    listing_id: m.listing_id,
                    origin: m.origin,
                    rank_hint: m.rank_hint.and_then(|r| u32::try_from(r).ok()),
                });
            }
        }
        Ok(out)
    }

    /// Stores (or refreshes) one cached storefront answer: the call row and
    /// the listings it answered, replacing the previous answer's hits.
    ///
    /// The writes go as atomic host batches sized from the database
    /// plugin's limits. The first batch marks the call as fetched long ago
    /// and deletes the old hits; the new fetch time is written last, in the
    /// final batch. A reader between batches, or after a batch fails, sees
    /// an expired answer and asks the store again, never a fresh answer
    /// with only part of its hits. Each write claims the call row with its
    /// own random token, and its hits and fetch time apply only while the
    /// row still carries that token, so two concurrent answers to one call
    /// are never mixed: the later claim wins, and the earlier write adds
    /// nothing after it.
    ///
    /// # Arguments
    ///
    /// * `call_key` - The call's key.
    /// * `source` - Storefront plugin id that answered.
    /// * `hits` - The listings, in the store's order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn put_discover_store_call(
        &self,
        call_key: &str,
        source: &str,
        hits: &[StoreCallHit],
    ) -> Result<()> {
        let writer = uuid::Uuid::new_v4().simple().to_string();
        let parts = store_call_statements(call_key, source, &writer, hits);
        let mut batches = WriteBatches::new(self.db_capabilities(), "discover store call");
        if let Some(full) = batches.push_group(parts.head)? {
            self.run_candidate_batch(full).await?;
        }
        for stmt in parts.hits {
            if let Some(full) = batches.push(stmt)? {
                self.run_candidate_batch(full).await?;
            }
        }
        if let Some(full) = batches.push(parts.stamp)? {
            self.run_candidate_batch(full).await?;
        }
        if let Some(last) = batches.finish() {
            self.run_candidate_batch(last).await?;
        }
        Ok(())
    }

    /// Moves the fetch time of the cached storefront answer `call_key` to
    /// `at`, as if it had been fetched then. Test support only.
    ///
    /// # Panics
    ///
    /// When the write fails.
    #[cfg(any(test, feature = "test-support"))]
    #[allow(clippy::expect_used)] // Test support: a failed fixture write is a test failure.
    pub async fn backdate_discover_store_call_for_test(&self, call_key: &str, at: DateTime<Utc>) {
        self.execute_host_batch(batch::request(
            &format!("store-call-backdate-{}", uuid::Uuid::new_v4()),
            vec![batch::exec(
                "UPDATE discover_store_calls SET fetched_at = ? WHERE call_key = ?",
                vec![batch::text(&at.to_rfc3339()), batch::text(call_key)],
            )],
        ))
        .await
        .expect("backdate the cached store call");
    }

    /// Deletes cached storefront answers fetched before `cutoff`, except a
    /// store feed's answer, kept until `feed_cutoff`.
    ///
    /// A feed may declare a refresh interval longer than the daily
    /// `cutoff` (up to a month), and Discover reuses its answer for that
    /// long; an answer whose call key a stored feed descriptor
    /// (`store_feeds`) names therefore goes only once it is older than
    /// `feed_cutoff`, the longest interval honoured. The answer of a feed
    /// the store no longer lists goes at `cutoff` like any other.
    ///
    /// # Arguments
    ///
    /// * `cutoff` - Answers fetched before this go.
    /// * `feed_cutoff` - A store feed's answers fetched before this go.
    ///
    /// # Returns
    ///
    /// How many answers were deleted.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn prune_discover_store_calls(
        &self,
        cutoff: DateTime<Utc>,
        feed_cutoff: DateTime<Utc>,
    ) -> Result<u64> {
        // The call rows first, by one reading of `store_feeds`; then every
        // hit whose call row is gone, so a backend that does not enforce
        // the cascade keeps no orphans either. The second statement reads
        // only the call rows, never `store_feeds` again, so a feed listing
        // that changes between the two statements cannot take the hits of
        // a call row the first kept. A store answer's hits are written only
        // while its call row stands, so a hit with no call row is always an
        // orphan.
        let cutoff_text = cutoff.to_rfc3339();
        let feed_cutoff_text = feed_cutoff.to_rfc3339();
        let operation_id = format!("discover-store-call-prune-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(
                &operation_id,
                vec![
                    batch::exec(
                        "DELETE FROM discover_store_calls WHERE \
                         (fetched_at < ? AND call_key NOT IN (SELECT call_key FROM store_feeds)) \
                         OR fetched_at < ?",
                        vec![batch::text(&cutoff_text), batch::text(&feed_cutoff_text)],
                    ),
                    batch::exec(
                        "DELETE FROM discover_store_call_hits WHERE call_key NOT IN \
                         (SELECT call_key FROM discover_store_calls)",
                        vec![],
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0))
    }

    /// Stores (or replaces) one subject's ranked feed.
    ///
    /// One upsert writes the row without reading the old one first, so a
    /// stored feed too large to read back cannot block its replacement. A
    /// feed wider than one piece the database plugin carries (the smallest
    /// of its cell, statement and result limits) is cut into `discover_feed_parts` pieces under a new
    /// version first, in as few batches as its limits allow; the row then
    /// names that version, so it never names one whose pieces are not all
    /// in. Pieces the row no longer names are dropped afterwards.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose feed it is.
    /// * `feed_json` - The feed, before hidden shelves are filtered out.
    /// * `scope` - Seeds it was ranked from.
    /// * `candidates_fetched_at` - Newest candidate fetch it used, when any.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn put_discover_feed(
        &self,
        subject: &DiscoverSubject,
        feed_json: &str,
        scope: SeedScope,
        candidates_fetched_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let key = subject.key();
        let (inline, version, parts) = self.stage_feed_pieces(&key, feed_json).await?;
        let row = discover_feeds::ActiveModel {
            id: NotSet,
            subject_key: Set(key.clone()),
            feed_json: Set(inline),
            seed_scope: Set(scope.as_str().to_string()),
            candidates_fetched_at: Set(candidates_fetched_at.map(|t| t.to_rfc3339())),
            computed_at: Set(now_str()),
            feed_version: Set(version),
            feed_parts: Set(parts),
        };
        let upsert = discover_feeds::Entity::insert(row).on_conflict(
            OnConflict::column(discover_feeds::Column::SubjectKey)
                .update_columns([
                    discover_feeds::Column::FeedJson,
                    discover_feeds::Column::SeedScope,
                    discover_feeds::Column::CandidatesFetchedAt,
                    discover_feeds::Column::ComputedAt,
                    discover_feeds::Column::FeedVersion,
                    discover_feeds::Column::FeedParts,
                ])
                .to_owned(),
        );
        self.exec_bumped(upsert, LiveTopic::Discover, Bump::Always)
            .await?;
        self.drop_unnamed_feed_parts(&key).await
    }

    /// Writes the pieces of a feed wider than one piece the database
    /// plugin carries, under a new version no row names yet.
    ///
    /// # Returns
    ///
    /// What the subject's `discover_feeds` row is to hold: the feed whole
    /// with no version, or an empty text with the version and the count
    /// of its pieces.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn stage_feed_pieces(
        &self,
        key: &str,
        feed_json: &str,
    ) -> Result<(String, Option<String>, Option<i64>)> {
        let width = crate::store_support::chunk_bytes(self.db_capabilities());
        if feed_json.len() <= width {
            return Ok((feed_json.to_string(), None, None));
        }
        let version = uuid::Uuid::new_v4().simple().to_string();
        let pieces = crate::store_support::json::cut(feed_json, width);
        let mut batches = WriteBatches::new(self.db_capabilities(), "discover feed piece");
        let mut full = Vec::new();
        let mut count = 0_i64;
        for (seq, body) in (0_i64..).zip(pieces) {
            count = seq + 1;
            let insert = batch::exec(
                "INSERT INTO discover_feed_parts (subject_key, version, seq, body) \
                 VALUES (?, ?, ?, ?)",
                vec![
                    batch::text(key),
                    batch::text(&version),
                    batch::int(seq),
                    batch::text(body),
                ],
            );
            full.extend(batches.push(insert)?);
        }
        full.extend(batches.finish());
        for statements in full {
            let operation_id = format!("discover-feed-parts-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok((String::new(), Some(version), Some(count)))
    }

    /// Stores one subject's ranked feed only while what it was ranked by
    /// still stands: the decision counters of the subject's taste inputs
    /// read as `guard.inputs` has them, and the subject's active taste is
    /// the one at `guard.profile`. Both are checked in the statements
    /// that write the row, so a ranking that started before a choice, a
    /// rating, a wish, a visibility change or a newer taste cannot store
    /// its feed over one ranked after it, whichever finishes last.
    ///
    /// The feed is cut into pieces as [`Self::put_discover_feed`] cuts
    /// it; the pieces of a refused feed are dropped again.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose feed it is.
    /// * `feed_json` - The feed, before hidden shelves are filtered out.
    /// * `scope` - Seeds it was ranked from.
    /// * `candidates_fetched_at` - Newest candidate fetch it used, when any.
    /// * `guard` - What the ranking read before it started.
    /// * `announce` - Whether to bump the Discover live topic, so open
    ///   pages read the feed again; unset when its shelves are the ones
    ///   already stored and only the revisions it names moved.
    ///
    /// # Returns
    ///
    /// Whether the feed was stored. `false` leaves the stored feed as it
    /// was: the caller ranks again.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn put_discover_feed_if_current(
        &self,
        subject: &DiscoverSubject,
        feed_json: &str,
        scope: SeedScope,
        candidates_fetched_at: Option<DateTime<Utc>>,
        guard: &FeedGuard,
        announce: bool,
    ) -> Result<bool> {
        let key = subject.key();
        let (inline, version, parts) = self.stage_feed_pieces(&key, feed_json).await?;
        let (stand, stand_binds) = super::taste_inputs::decisions_stand(&key, &guard.inputs);
        let current = format!(
            "{stand} AND EXISTS (SELECT 1 FROM discover_tastes \
             WHERE subject_key = ? AND revision = ?)"
        );
        let current_binds = || {
            let mut binds = stand_binds.clone();
            binds.push(batch::text(&key));
            binds.push(batch::int(guard.profile.get()));
            binds
        };
        let fetched = candidates_fetched_at.map(|at| at.to_rfc3339());
        let now = now_str();
        let values = || {
            vec![
                batch::text(&inline),
                batch::text(scope.as_str()),
                batch::text_opt(fetched.as_deref()),
                batch::text(&now),
                batch::text_opt(version.as_deref()),
                batch::int_opt(parts),
            ]
        };
        let mut insert = vec![batch::text(&key)];
        insert.extend(values());
        insert.extend(current_binds());
        let mut update = values();
        update.push(batch::text(&key));
        update.extend(current_binds());
        // The row is created when there is none, then written: the
        // second statement counts 1 exactly when the feed is stored.
        let mut statements = vec![
            batch::exec(
                &format!(
                    "INSERT OR IGNORE INTO discover_feeds (subject_key, feed_json, seed_scope, \
                     candidates_fetched_at, computed_at, feed_version, feed_parts) \
                     SELECT ?, ?, ?, ?, ?, ?, ? WHERE {current}"
                ),
                insert,
            ),
            batch::exec(
                &format!(
                    "UPDATE discover_feeds SET feed_json = ?, seed_scope = ?, \
                     candidates_fetched_at = ?, computed_at = ?, feed_version = ?, \
                     feed_parts = ? WHERE subject_key = ? AND {current}"
                ),
                update,
            ),
        ];
        if announce {
            statements.push(crate::store_support::bump(LiveTopic::Discover));
        }
        let reply = self
            .execute_host_batch(batch::request(
                &format!("discover-feed-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        // Also drops the pieces of a feed that was refused.
        self.drop_unnamed_feed_parts(&key).await?;
        Ok(batch::rows_affected(&reply, 1) == 1)
    }

    /// The revision of `subject`'s active taste, without reading the
    /// taste; `None` when they have none.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn discover_taste_revision(
        &self,
        subject: &DiscoverSubject,
    ) -> Result<Option<TasteRevision>> {
        let revision = discover_tastes::Entity::find()
            .filter(discover_tastes::Column::SubjectKey.eq(subject.key()))
            .into_column::<i64, _>(discover_tastes::Column::Revision)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(revision.map(TasteRevision))
    }

    /// Drops `subject_key`'s feed pieces its `discover_feeds` row does not
    /// name: an earlier write's, or every piece when the feed is stored
    /// whole or gone.
    ///
    /// A ranking writing the same subject's feed at the same moment can
    /// lose pieces its row is about to name; reading that feed then finds
    /// pieces missing and answers no feed until the next ranking stores
    /// one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn drop_unnamed_feed_parts(&self, subject_key: &str) -> Result<()> {
        let operation_id = format!("discover-feed-parts-drop-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            vec![batch::exec(
                "DELETE FROM discover_feed_parts WHERE subject_key = ? AND version NOT IN \
                 (SELECT feed_version FROM discover_feeds WHERE subject_key = ? \
                 AND feed_version IS NOT NULL)",
                vec![batch::text(subject_key), batch::text(subject_key)],
            )],
        ))
        .await?;
        Ok(())
    }

    /// Returns one subject's stored feed, when it has one.
    ///
    /// A feed stored in pieces is read in keyset pages sized to the
    /// database plugin's result limits and joined again; one whose pieces
    /// are not all there (a concurrent write dropped them) reads as
    /// no feed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn get_discover_feed(&self, subject: &DiscoverSubject) -> Result<Option<StoredFeed>> {
        let key = subject.key();
        let Some(row) = discover_feeds::Entity::find()
            .filter(discover_feeds::Column::SubjectKey.eq(key.clone()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let feed_json = match (&row.feed_version, row.feed_parts) {
            (Some(version), Some(parts)) => {
                match self.read_feed_parts(&key, version, parts).await? {
                    Some(joined) => joined,
                    None => return Ok(None),
                }
            }
            _ => row.feed_json,
        };
        Ok(
            SeedScope::parse(&row.seed_scope).map(|seed_scope| StoredFeed {
                seed_scope,
                candidates_fetched_at: parse_dt_opt(row.candidates_fetched_at.as_deref()),
                computed_at: parse_dt(&row.computed_at),
                feed_json,
            }),
        )
    }

    /// The feed text `version`'s `parts` pieces join into, or `None` when
    /// they are not a gapless run from 0.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn read_feed_parts(
        &self,
        subject_key: &str,
        version: &str,
        parts: i64,
    ) -> Result<Option<String>> {
        let caps = self.db_capabilities();
        let width = crate::store_support::chunk_bytes(caps).saturating_add(FEED_PART_ROW_OVERHEAD);
        let by_bytes = match caps.max_result_bytes {
            0 => u64::MAX,
            bytes => u64::from(bytes) / u64::try_from(width).unwrap_or(u64::MAX),
        };
        let mut page = super::keyset::result_page(self).min(by_bytes).max(1);
        let pieces = super::keyset::read_keyset_pages(
            self,
            discover_feed_parts::Entity::find()
                .filter(discover_feed_parts::Column::SubjectKey.eq(subject_key))
                .filter(discover_feed_parts::Column::Version.eq(version)),
            &[discover_feed_parts::Column::Seq],
            &mut page,
        )
        .await?;
        let gapless = i64::try_from(pieces.len()).ok() == Some(parts)
            && (0_i64..).zip(&pieces).all(|(seq, piece)| piece.seq == seq);
        Ok(gapless.then(|| pieces.into_iter().map(|piece| piece.body).collect()))
    }

    /// Lists every subject that has a stored feed, so a shared change (the
    /// request queue) can re-rank them all.
    ///
    /// Keys that do not parse as a [`DiscoverSubject`] are skipped.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn list_discover_feed_subjects(&self) -> Result<Vec<DiscoverSubject>> {
        let mut out = Vec::new();
        let mut after: i64 = 0;
        let page = super::keyset::result_page(self).min(DISCOVER_READ_PAGE);
        loop {
            // Only the id and key: a feed body can be large, and this walk
            // touches every subject.
            let rows = discover_feeds::Entity::find()
                .select_only()
                .column(discover_feeds::Column::Id)
                .column(discover_feeds::Column::SubjectKey)
                .filter(discover_feeds::Column::Id.gt(after))
                .order_by_asc(discover_feeds::Column::Id)
                .limit(page)
                .into_model::<FeedSubjectRow>()
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            let Some(last) = rows.last() else { break };
            after = last.id;
            let full = u64::try_from(rows.len()).is_ok_and(|n| n >= page);
            out.extend(
                rows.iter()
                    .filter_map(|row| DiscoverSubject::parse(&row.subject_key)),
            );
            if !full {
                break;
            }
        }
        Ok(out)
    }
}

/// One stored feed's id and subject key, read by column name (#854).
#[derive(Debug, sea_orm::FromQueryResult)]
struct FeedSubjectRow {
    /// `discover_feeds.id`: the page cursor.
    id: i64,
    /// `discover_feeds.subject_key`: a [`DiscoverSubject`] key.
    subject_key: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::DbCapabilities;
    use sea_orm::PaginatorTrait as _;

    #[test]
    fn subject_keys_round_trip() {
        for subject in [
            DiscoverSubject::Operator,
            DiscoverSubject::User(7),
            DiscoverSubject::Portal(0),
        ] {
            assert_eq!(DiscoverSubject::parse(&subject.key()), Some(subject));
        }
        for bad in [
            "",
            "user:",
            "user:-1",
            "user:x",
            "portal:1.5",
            "other:1",
            "Operator",
        ] {
            assert_eq!(DiscoverSubject::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn seed_scope_round_trips() {
        for scope in [SeedScope::Own, SeedScope::Household] {
            assert_eq!(SeedScope::parse(scope.as_str()), Some(scope));
        }
        assert_eq!(SeedScope::parse("mine"), None);
    }

    /// An empty in-memory library with the host schema.
    async fn store() -> LibraryStore {
        LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        )
    }

    /// Catalog listings for `products` (one store, `us`), recorded into the
    /// pool, as candidate references whose origin is the product id.
    async fn refs(store: &LibraryStore, products: &[&str]) -> Vec<CandidateRef> {
        let listings: Vec<crate::CatalogListing> = products
            .iter()
            .map(|p| crate::CatalogListing {
                draft: bookclerk_resolve::ListingDraft {
                    plugin_key: String::from("libro"),
                    marketplace: Some(String::from("us")),
                    product_id: (*p).to_string(),
                    title: format!("Title {p}"),
                    credits: vec![(
                        format!("Author {p}"),
                        bookclerk_resolve::CreditRole::Author,
                        None,
                    )],
                    work_kind: Some(bookclerk_resolve::WorkKind::Book),
                    expression_kind: Some(bookclerk_resolve::ExpressionKind::Narration),
                    media_kind: Some(bookclerk_resolve::MediaKind::Audio),
                    ..bookclerk_resolve::ListingDraft::default()
                },
                detail: crate::ListingDetail::default(),
                offers: Vec::new(),
            })
            .collect();
        store
            .record_catalog_listings(&listings)
            .await
            .unwrap()
            .ids
            .into_iter()
            .zip(products)
            .map(|(id, p)| CandidateRef {
                listing_id: id.unwrap(),
                origin: (*p).to_string(),
                seed_title: None,
                seed_categories: None,
                starter_genre: None,
            })
            .collect()
    }

    /// Store call hits for listing references, in order.
    fn hits(refs: &[CandidateRef]) -> Vec<StoreCallHit> {
        refs.iter()
            .map(|r| StoreCallHit {
                listing_id: r.listing_id.clone(),
                origin: r.origin.clone(),
                rank_hint: None,
            })
            .collect()
    }

    /// Stands in for the database plugin's atomic batch: applies each host
    /// batch on the open connection without `BEGIN`, and records how many
    /// statements every batch carried.
    struct RecordingBatches {
        /// The store's own connection.
        db: sea_orm::DatabaseConnection,
        /// Statement count of each batch, in the order they arrived.
        sizes: std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
    }

    #[async_trait::async_trait]
    impl crate::TypedAtomicExec for RecordingBatches {
        async fn execute_typed(
            &self,
            envelope: bookclerk_db_exec::AdapterExecuteRequest,
        ) -> std::result::Result<
            bookclerk_plugin_abi::ExecuteReply,
            bookclerk_plugin_abi::PluginError,
        > {
            self.sizes
                .lock()
                .unwrap()
                .push(envelope.request.statements.len());
            bookclerk_db_exec::execute_typed_on_open_connection(
                &self.db,
                &envelope,
                bookclerk_db_exec::ExecCaps::from(8u32),
                bookclerk_db_exec::AtomicSession::from_deadline(None),
            )
            .await
            .map_err(|err| bookclerk_plugin_abi::PluginError::unavailable(err.to_string()))
        }
    }

    /// A store whose host batches go through [`RecordingBatches`], with
    /// `caps` as the plugin's advertised limits.
    async fn batch_store(
        caps: DbCapabilities,
    ) -> (LibraryStore, std::sync::Arc<std::sync::Mutex<Vec<usize>>>) {
        let store = store().await.with_db_capabilities(caps);
        let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let exec = RecordingBatches {
            db: store.db().clone(),
            sizes: sizes.clone(),
        };
        (store.with_typed_exec(std::sync::Arc::new(exec)), sizes)
    }

    #[tokio::test]
    async fn candidates_replace_per_store_and_subject() {
        let store = store().await;
        let alice = DiscoverSubject::User(1);
        let bob = DiscoverSubject::User(2);
        assert!(store
            .newest_discover_candidate_fetch(&alice)
            .await
            .unwrap()
            .is_none());
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &refs(&store, &["a", "b"]).await,
            )
            .await
            .unwrap();
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("chirp"),
                SeedScope::Own,
                &refs(&store, &["c"]).await,
            )
            .await
            .unwrap();
        store
            .replace_discover_candidates(
                &bob,
                CandidateStore::standalone("libro"),
                SeedScope::Household,
                &refs(&store, &["z"]).await,
            )
            .await
            .unwrap();
        // A new answer from one store replaces only that store's rows.
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &refs(&store, &["d"]).await,
            )
            .await
            .unwrap();

        let mut keys: Vec<(String, String)> = store
            .list_discover_candidates(&alice)
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.source, c.listing.product_id))
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                (String::from("chirp"), String::from("c")),
                (String::from("libro"), String::from("d")),
            ]
        );
        // A window reads only the subject's own rows for the named products.
        let window: Vec<(String, String)> = store
            .list_discover_candidates_for_products(
                &alice,
                &[String::from("c"), String::from("z"), String::from("a")],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.source, c.listing.product_id))
            .collect();
        assert_eq!(window, vec![(String::from("chirp"), String::from("c"))]);
        assert!(store
            .list_discover_candidates_for_products(&alice, &[])
            .await
            .unwrap()
            .is_empty());
        let bob_rows = store.list_discover_candidates(&bob).await.unwrap();
        assert_eq!(bob_rows.len(), 1);
        assert_eq!(bob_rows[0].seed_scope, SeedScope::Household);
        assert_eq!(bob_rows[0].origin, "z");
        assert_eq!(bob_rows[0].listing.title, "Title z");
        // Candidate rows alone do not mark a fetch; finishing one does, even
        // when it stored nothing, and a later finish moves the mark.
        assert!(store
            .newest_discover_candidate_fetch(&alice)
            .await
            .unwrap()
            .is_none());
        let first = Utc::now() - chrono::Duration::hours(2);
        store.mark_discover_fetch(&alice, first).await.unwrap();
        let later = Utc::now();
        store.mark_discover_fetch(&alice, later).await.unwrap();
        assert_eq!(
            store
                .newest_discover_candidate_fetch(&alice)
                .await
                .unwrap()
                .map(|t| t.timestamp()),
            Some(later.timestamp())
        );
        assert!(store
            .newest_discover_candidate_fetch(&bob)
            .await
            .unwrap()
            .is_none());
    }

    /// External database adapters refuse interactive transactions, so the
    /// write must not open one: a refused `begin` leaves it working. The
    /// writes go to the plugin as atomic batches instead.
    #[tokio::test]
    async fn candidates_replace_without_an_interactive_transaction() {
        let (store, sizes) = batch_store(DbCapabilities::advertised_sqlite()).await;
        let alice = DiscoverSubject::User(1);
        let pool = refs(&store, &["a", "b", "c"]).await;
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &pool[..2],
            )
            .await
            .unwrap();
        let mut again = vec![pool[1].clone(), pool[2].clone(), pool[2].clone()];
        again[0].origin = String::from("b2");
        again[2].origin = String::from("c2");
        sizes.lock().unwrap().clear();
        crate::inject_begin_failures(1);
        let replaced = store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Household,
                &again,
            )
            .await;
        let unused_injection = crate::consume_begin_injection();
        replaced.unwrap();
        assert!(unused_injection, "the write opened a transaction");
        // Two upsert pairs plus the delete, in one batch.
        assert_eq!(*sizes.lock().unwrap(), vec![5]);
        let mut got: Vec<(String, String, SeedScope)> = store
            .list_discover_candidates(&alice)
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.listing.product_id, c.origin, c.seed_scope))
            .collect();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            vec![
                (String::from("b"), String::from("b2"), SeedScope::Household),
                (String::from("c"), String::from("c2"), SeedScope::Household),
            ]
        );
    }

    /// A list longer than one batch is split by the plugin's statement cap,
    /// and the replace still keeps only the new rows of that store.
    #[tokio::test]
    async fn candidates_replace_in_batches_past_the_statement_cap() {
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.max_statements = bookclerk_plugin_abi::HOST_MIN_STATEMENTS;
        let (store, sizes) = batch_store(caps).await;
        let alice = DiscoverSubject::User(1);
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &refs(&store, &["old", "kept"]).await,
            )
            .await
            .unwrap();
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("chirp"),
                SeedScope::Own,
                &refs(&store, &["other"]).await,
            )
            .await
            .unwrap();
        let names: Vec<String> = (0..160).map(|i| format!("n{i:03}")).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut fresh = refs(&store, &["kept"]).await;
        fresh.extend(refs(&store, &name_refs).await);
        sizes.lock().unwrap().clear();
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Household,
                &fresh,
            )
            .await
            .unwrap();

        // 161 upsert pairs and the delete: 323 statements in batches of at most 100.
        let sent = sizes.lock().unwrap().clone();
        assert_eq!(sent.iter().sum::<usize>(), 323);
        assert!(sent.len() >= 4, "{sent:?}");
        assert!(sent.iter().all(|n| *n <= 100), "{sent:?}");
        let listed = store.list_discover_candidates(&alice).await.unwrap();
        let mut libro: Vec<&str> = listed
            .iter()
            .filter(|c| c.source == "libro")
            .map(|c| c.listing.product_id.as_str())
            .collect();
        libro.sort_unstable();
        assert_eq!(libro.len(), 161);
        assert!(!libro.contains(&"old"));
        assert!(libro.contains(&"kept"));
        assert!(listed
            .iter()
            .filter(|c| c.source == "libro")
            .all(|c| c.seed_scope == SeedScope::Household));
        assert_eq!(
            listed.iter().filter(|c| c.source == "chirp").count(),
            1,
            "another store's rows are untouched"
        );
    }

    /// A stored feed larger than one inline result reads back whole and is
    /// still replaced, since the write does not load the old row.
    #[tokio::test]
    async fn a_large_feed_reads_back_and_is_replaced() {
        let store = store().await;
        let alice = DiscoverSubject::User(1);
        let quoted = "\"".repeat(150_000);
        store
            .put_discover_feed(&alice, &quoted, SeedScope::Own, None)
            .await
            .unwrap();
        let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
        assert_eq!(feed.feed_json, quoted);
        store
            .put_discover_feed(&alice, "{}", SeedScope::Own, None)
            .await
            .unwrap();
        let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
        assert_eq!(feed.feed_json, "{}");
    }

    /// A feed wider than one piece the database plugin carries is stored
    /// in pieces and reads back whole under every database profile; a
    /// smaller feed written after it drops the pieces, and forgetting the
    /// subject drops them too.
    /// With no result limits from the plugin, pieces are read in pages of
    /// the most rows a keyset page takes.
    #[tokio::test]
    async fn a_feed_in_pieces_reads_back_when_the_plugin_sets_no_result_limits() {
        use crate::test_support::{sqlite, Profile};
        let caps = bookclerk_plugin_abi::DbCapabilities {
            max_result_rows: 0,
            max_result_bytes: 0,
            ..bookclerk_plugin_abi::DbCapabilities::advertised_sqlite()
        };
        let store = sqlite::memory(Profile::FirstParty)
            .await
            .into_store()
            .with_db_capabilities(caps);
        assert_eq!(super::super::keyset::result_page(&store), 256);
        let alice = DiscoverSubject::User(1);
        let wide = "w".repeat(3 * crate::store_support::chunk_bytes(store.db_capabilities()));
        store
            .put_discover_feed(&alice, &wide, SeedScope::Own, None)
            .await
            .unwrap();
        let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
        assert_eq!(feed.feed_json, wide);
    }

    #[tokio::test]
    async fn a_feed_wider_than_a_piece_is_stored_in_pieces_under_every_profile() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            // Multi-byte text, so a piece boundary can fall inside a character.
            let wide = "é\"".repeat(100_000);
            store
                .put_discover_feed(&alice, &wide, SeedScope::Household, None)
                .await
                .unwrap();
            let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
            assert_eq!(feed.feed_json, wide, "{name}");
            assert_eq!(feed.seed_scope, SeedScope::Household, "{name}");
            let pieces = discover_feed_parts::Entity::find()
                .count(store.db())
                .await
                .unwrap();
            assert!(pieces > 1, "{name}: stored in pieces");

            // A newer wide feed replaces the pieces, leaving only its own.
            let newer = "n".repeat(300_000);
            store
                .put_discover_feed(&alice, &newer, SeedScope::Own, None)
                .await
                .unwrap();
            let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
            assert_eq!(feed.feed_json, newer, "{name}");
            let versions: std::collections::BTreeSet<String> =
                crate::test_support::uncapped(discover_feed_parts::Entity::find().all(store.db()))
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|piece| piece.version)
                    .collect();
            assert_eq!(versions.len(), 1, "{name}: the older pieces are dropped");

            store
                .put_discover_feed(&alice, "{}", SeedScope::Own, None)
                .await
                .unwrap();
            let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
            assert_eq!(feed.feed_json, "{}", "{name}");
            assert_eq!(
                discover_feed_parts::Entity::find()
                    .count(store.db())
                    .await
                    .unwrap(),
                0,
                "{name}: a feed stored whole leaves no pieces"
            );

            store
                .put_discover_feed(&alice, &wide, SeedScope::Own, None)
                .await
                .unwrap();
            store.forget_discover_subject(&alice).await.unwrap();
            assert!(store.get_discover_feed(&alice).await.unwrap().is_none());
            assert_eq!(
                discover_feed_parts::Entity::find()
                    .count(store.db())
                    .await
                    .unwrap(),
                0,
                "{name}: forgetting the subject drops its pieces"
            );
        }
    }

    /// A feed whose pieces are not all there reads as no feed rather than
    /// as a truncated one.
    #[tokio::test]
    async fn a_feed_missing_a_piece_reads_as_no_feed() {
        use crate::test_support::{sqlite, Profile};
        let store = sqlite::memory(Profile::Minimum).await.into_store();
        let alice = DiscoverSubject::User(1);
        store
            .put_discover_feed(&alice, &"x".repeat(200_000), SeedScope::Own, None)
            .await
            .unwrap();
        discover_feed_parts::Entity::delete_many()
            .filter(discover_feed_parts::Column::Seq.eq(1))
            .exec(store.db())
            .await
            .unwrap();
        assert!(store.get_discover_feed(&alice).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_refreshed_store_lists_after_an_older_fetch() {
        let store = store().await;
        let alice = DiscoverSubject::User(1);
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &refs(&store, &["a"]).await,
            )
            .await
            .unwrap();
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("chirp"),
                SeedScope::Own,
                &refs(&store, &["b"]).await,
            )
            .await
            .unwrap();
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &refs(&store, &["a"]).await,
            )
            .await
            .unwrap();
        let order: Vec<String> = store
            .list_discover_candidates(&alice)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.source)
            .collect();
        assert_eq!(order, vec![String::from("chirp"), String::from("libro")]);
    }

    #[tokio::test]
    async fn concurrent_answers_to_one_call_are_never_mixed() {
        let store = store().await;
        let day = chrono::Duration::hours(24);
        let pool = refs(&store, &["a", "b", "c", "d"]).await;
        let run = |statements: Vec<TypedDbStatement>| {
            let store = &store;
            async move { store.run_candidate_batch(statements).await.unwrap() }
        };
        let first = super::store_call_statements("k1", "libro", "w1", &hits(&pool[..2]));
        let second = super::store_call_statements("k1", "libro", "w2", &hits(&pool[2..]));
        // The second write claims the call while the first is between
        // batches: the first write's hits and stamp no longer apply.
        run(first.head).await;
        run(second.head).await;
        run(first.hits).await;
        run(vec![first.stamp]).await;
        assert!(
            store
                .get_discover_store_call("k1", day)
                .await
                .unwrap()
                .is_none(),
            "a taken-over write never marks the answer fresh"
        );
        run(second.hits).await;
        run(vec![second.stamp]).await;
        assert_eq!(
            store.get_discover_store_call("k1", day).await.unwrap(),
            Some(hits(&pool[2..]))
        );
        // A write taken over after its hits landed loses them to the new
        // claim, and its late stamp changes nothing.
        let third = super::store_call_statements("k1", "libro", "w3", &hits(&pool[..1]));
        let fourth = super::store_call_statements("k1", "libro", "w4", &hits(&pool[1..2]));
        run(third.head).await;
        run(third.hits).await;
        run(fourth.head).await;
        run(vec![third.stamp]).await;
        assert!(store
            .get_discover_store_call("k1", day)
            .await
            .unwrap()
            .is_none());
        run(fourth.hits).await;
        run(vec![fourth.stamp]).await;
        assert_eq!(
            store.get_discover_store_call("k1", day).await.unwrap(),
            Some(hits(&pool[1..2]))
        );
    }

    #[tokio::test]
    async fn store_calls_read_together_match_reading_them_one_by_one() {
        for profile in crate::test_support::Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            store_calls_read_together_under(kit.store()).await;
        }
    }

    /// [`store_calls_read_together_match_reading_them_one_by_one`] on one
    /// database profile.
    async fn store_calls_read_together_under(store: &LibraryStore) {
        let day = chrono::Duration::hours(24);
        let pool = refs(store, &["a", "b", "c", "d"]).await;
        store
            .put_discover_store_call("k1", "libro", &hits(&pool[..2]))
            .await
            .unwrap();
        let reversed: Vec<_> = pool.iter().rev().cloned().collect();
        store
            .put_discover_store_call("k2", "chirp", &hits(&reversed))
            .await
            .unwrap();
        // A write still in progress reads as expired.
        let partial = super::store_call_statements("k3", "libro", "w1", &hits(&pool[..1]));
        store.run_candidate_batch(partial.head).await.unwrap();
        store.run_candidate_batch(partial.hits).await.unwrap();
        let keys: Vec<String> = ["k1", "k2", "k3", "absent", "k1"]
            .iter()
            .map(|k| (*k).to_string())
            .collect();
        let together = store.get_discover_store_calls(&keys, day).await.unwrap();
        for key in &keys {
            assert_eq!(
                together.get(key).cloned(),
                store.get_discover_store_call(key, day).await.unwrap(),
                "{key}"
            );
        }
        assert_eq!(together.len(), 2, "{together:?}");
        assert!(store
            .get_discover_store_calls(&keys, chrono::Duration::zero())
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .get_discover_store_calls(&[], day)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn store_calls_are_cached_refreshed_and_pruned() {
        let store = store().await;
        let day = chrono::Duration::hours(24);
        let pool = refs(&store, &["a", "b", "c"]).await;
        assert!(store
            .get_discover_store_call("k1", day)
            .await
            .unwrap()
            .is_none());
        store
            .put_discover_store_call("k1", "libro", &hits(&pool[..2]))
            .await
            .unwrap();
        assert_eq!(
            store.get_discover_store_call("k1", day).await.unwrap(),
            Some(hits(&pool[..2]))
        );
        // A newer answer for the same call replaces the old one, in its order.
        let newer = vec![pool[2].clone(), pool[0].clone()];
        store
            .put_discover_store_call("k1", "libro", &hits(&newer))
            .await
            .unwrap();
        assert_eq!(
            store.get_discover_store_call("k1", day).await.unwrap(),
            Some(hits(&newer))
        );
        // Too old to reuse.
        assert!(store
            .get_discover_store_call("k1", chrono::Duration::seconds(-1))
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            store
                .prune_discover_store_calls(Utc::now() - day, Utc::now() - day)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .prune_discover_store_calls(Utc::now() + day, Utc::now() + day)
                .await
                .unwrap(),
            1
        );
        assert!(store
            .get_discover_store_call("k1", day)
            .await
            .unwrap()
            .is_none());
        use sea_orm::PaginatorTrait as _;
        assert_eq!(
            discover_store_call_hits::Entity::find()
                .count(store.db())
                .await
                .unwrap(),
            0,
            "the pruned call's hits went with it"
        );
    }

    #[tokio::test]
    async fn a_deleted_subject_is_missing_and_forgotten() {
        let store = store().await;
        assert!(store
            .discover_subject_exists(&DiscoverSubject::Operator)
            .await
            .unwrap());
        assert!(!store
            .discover_subject_exists(&DiscoverSubject::User(41))
            .await
            .unwrap());
        assert!(!store
            .discover_subject_exists(&DiscoverSubject::Portal(42))
            .await
            .unwrap());
        let user = store
            .create_user(crate::models::UserRole::Member, Some("Ann"), None)
            .await
            .unwrap();
        let identity = store
            .upsert_portal_identity("oidc", "ann", Some("Ann"))
            .await
            .unwrap();
        assert!(store
            .discover_subject_exists(&DiscoverSubject::User(user.id))
            .await
            .unwrap());
        assert!(store
            .discover_subject_exists(&DiscoverSubject::Portal(identity.id))
            .await
            .unwrap());

        let gone = DiscoverSubject::User(41);
        let kept = DiscoverSubject::User(user.id);
        for subject in [&gone, &kept] {
            store
                .replace_discover_candidates(
                    subject,
                    CandidateStore::standalone("libro"),
                    SeedScope::Own,
                    &refs(&store, &["k"]).await,
                )
                .await
                .unwrap();
            store
                .put_discover_feed(subject, "{}", SeedScope::Own, None)
                .await
                .unwrap();
            store
                .mark_discover_fetch(subject, Utc::now())
                .await
                .unwrap();
        }
        store.forget_discover_subject(&gone).await.unwrap();
        assert!(store
            .list_discover_candidates(&gone)
            .await
            .unwrap()
            .is_empty());
        assert!(store.get_discover_feed(&gone).await.unwrap().is_none());
        assert!(store
            .newest_discover_candidate_fetch(&gone)
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            store.list_discover_candidates(&kept).await.unwrap().len(),
            1
        );
        assert!(store.get_discover_feed(&kept).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn listings_walk_past_one_read_page() {
        let store = store().await;
        let alice = DiscoverSubject::User(1);
        let count = usize::try_from(DISCOVER_READ_PAGE).unwrap() * 2 + 3;
        let keys: Vec<String> = (0..count).map(|i| format!("k{i}")).collect();
        let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        store
            .replace_discover_candidates(
                &alice,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &refs(&store, &key_refs).await,
            )
            .await
            .unwrap();
        let listed = store.list_discover_candidates(&alice).await.unwrap();
        assert_eq!(listed.len(), count);
        assert_eq!(listed[0].listing.product_id, "k0");
        assert_eq!(
            listed[count - 1].listing.product_id,
            format!("k{}", count - 1)
        );

        for id in 0..count {
            store
                .put_discover_feed(
                    &DiscoverSubject::User(i64::try_from(id).unwrap()),
                    "{}",
                    SeedScope::Own,
                    None,
                )
                .await
                .unwrap();
        }
        assert_eq!(
            store.list_discover_feed_subjects().await.unwrap().len(),
            count
        );
    }

    #[tokio::test]
    async fn feeds_are_stored_per_subject_and_listed() {
        let store = store().await;
        assert!(store
            .list_discover_feed_subjects()
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .get_discover_feed(&DiscoverSubject::Operator)
            .await
            .unwrap()
            .is_none());
        let fetched = Utc::now() - chrono::Duration::minutes(5);
        store
            .put_discover_feed(&DiscoverSubject::Operator, "{}", SeedScope::Household, None)
            .await
            .unwrap();
        store
            .put_discover_feed(
                &DiscoverSubject::Portal(4),
                "{\"shelves\":[]}",
                SeedScope::Own,
                Some(fetched),
            )
            .await
            .unwrap();
        // Ranking again replaces the subject's feed.
        store
            .put_discover_feed(
                &DiscoverSubject::Operator,
                "{\"v\":2}",
                SeedScope::Household,
                Some(fetched),
            )
            .await
            .unwrap();

        let operator = store
            .get_discover_feed(&DiscoverSubject::Operator)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(operator.feed_json, "{\"v\":2}");
        assert_eq!(operator.seed_scope, SeedScope::Household);
        assert_eq!(
            operator.candidates_fetched_at.map(|t| t.timestamp()),
            Some(fetched.timestamp())
        );
        let mut subjects: Vec<String> = store
            .list_discover_feed_subjects()
            .await
            .unwrap()
            .iter()
            .map(DiscoverSubject::key)
            .collect();
        subjects.sort();
        assert_eq!(subjects, vec!["operator", "portal:4"]);
    }

    #[tokio::test]
    async fn a_stored_taste_is_replaced_and_forgotten_with_its_subject() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            let alice = DiscoverSubject::User(1);
            let bob = DiscoverSubject::User(2);
            assert_eq!(
                store.get_discover_taste(&alice).await.unwrap(),
                None,
                "{name}"
            );
            store
                .put_discover_taste(&alice, "{\"v\":1}", None, SeedScope::Household)
                .await
                .unwrap();
            store
                .put_discover_taste(&alice, "{\"v\":2}", Some("{\"p\":2}"), SeedScope::Own)
                .await
                .unwrap();
            store
                .put_discover_taste(&bob, "{}", None, SeedScope::Household)
                .await
                .unwrap();
            let got = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(got.taste_json, "{\"v\":2}", "{name}");
            assert_eq!(got.profile_json.as_deref(), Some("{\"p\":2}"), "{name}");
            assert_eq!(got.seed_scope, SeedScope::Own, "{name}");
            assert!(got.computed_at <= Utc::now(), "{name}");
            let bobs = store.get_discover_taste(&bob).await.unwrap().unwrap();
            assert_eq!(bobs.profile_json, None, "{name}");

            store.forget_discover_subject(&alice).await.unwrap();
            assert_eq!(
                store.get_discover_taste(&alice).await.unwrap(),
                None,
                "{name}"
            );
            assert!(
                store.get_discover_taste(&bob).await.unwrap().is_some(),
                "{name}"
            );
        }
    }

    /// The pieces of every stored taste profile.
    async fn taste_pieces(store: &LibraryStore) -> Vec<discover_taste_parts::Model> {
        crate::test_support::uncapped(discover_taste_parts::Entity::find().all(store.db()))
            .await
            .unwrap()
    }

    /// The ids of every stored taste generation, active or not.
    async fn taste_generations(store: &LibraryStore) -> BTreeSet<String> {
        crate::test_support::uncapped(discover_taste_generations::Entity::find().all(store.db()))
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.generation)
            .collect()
    }

    /// The generations that own at least one stored piece.
    async fn pieced_generations(store: &LibraryStore) -> BTreeSet<String> {
        taste_pieces(store)
            .await
            .into_iter()
            .map(|piece| piece.generation)
            .collect()
    }

    /// A profile wider than one piece under every profile's limits, with
    /// multi-byte text so a boundary can fall inside a character.
    fn wide_profile(tag: char) -> String {
        format!("{tag}é\"").repeat(100_000)
    }

    /// A publication of `taste_json` with `profile_json`, built from
    /// inputs digested as `digest`.
    fn publication<'a>(
        taste_json: &'a str,
        profile_json: Option<&'a str>,
        digest: &str,
    ) -> TastePublication<'a> {
        TastePublication {
            taste_json,
            profile_json,
            scope: SeedScope::Own,
            built_from: TasteInputDigest::new(digest),
            built_at: TasteInputFence::default(),
        }
    }

    /// `subject`'s stored taste and the base a builder starting now
    /// fences on.
    async fn base_of(store: &LibraryStore, subject: &DiscoverSubject) -> TasteBase {
        TasteBase::of(store.get_discover_taste(subject).await.unwrap().as_ref())
    }

    /// Publishes `taste_json` with `profile_json` over `base`, with inputs
    /// unchanged.
    async fn publish(
        store: &LibraryStore,
        subject: &DiscoverSubject,
        base: TasteBase,
        taste_json: &str,
        profile_json: Option<&str>,
    ) -> TastePublished {
        store
            .publish_discover_taste(
                subject,
                base,
                publication(taste_json, profile_json, "inputs"),
                || async { Ok(TasteInputDigest::new("inputs")) },
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_wide_taste_profile_is_stored_whole_in_pieces_under_every_profile() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            let wide = wide_profile('a');
            let first = publish(&store, &alice, TasteBase::Absent, "{}", Some(&wide)).await;
            assert_eq!(first, TastePublished::Active(TasteRevision(1)), "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.profile_json.as_deref(), Some(wide.as_str()), "{name}");
            assert_eq!(taste.revision, TasteRevision(1), "{name}");
            assert_eq!(
                taste.input_digest,
                Some(TasteInputDigest::new("inputs")),
                "{name}"
            );
            assert!(taste_pieces(&store).await.len() > 1, "{name}: in pieces");

            // A newer wide profile becomes active; the older generation is
            // retired and kept for readers still part way through it.
            let newer = "n".repeat(300_000);
            let second = publish(
                &store,
                &alice,
                base_of(&store, &alice).await,
                "{}",
                Some(&newer),
            )
            .await;
            assert_eq!(second, TastePublished::Active(TasteRevision(2)), "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(
                taste.profile_json.as_deref(),
                Some(newer.as_str()),
                "{name}"
            );
            assert_eq!(
                pieced_generations(&store).await.len(),
                2,
                "{name}: in grace"
            );
            // Once the grace is over, only the active generation is left.
            store
                .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS)
                .await
                .unwrap();
            assert_eq!(
                pieced_generations(&store).await,
                BTreeSet::from([taste.generation.as_str().to_string()]),
                "{name}"
            );
            assert_eq!(taste_generations(&store).await.len(), 1, "{name}");

            // A profile that fits one piece, and a taste without one, are
            // stored with no pieces.
            let small = publish(
                &store,
                &alice,
                base_of(&store, &alice).await,
                "{}",
                Some("{\"small\":1}"),
            )
            .await;
            assert!(matches!(small, TastePublished::Active(_)), "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(
                taste.profile_json.as_deref(),
                Some("{\"small\":1}"),
                "{name}"
            );
            let none = publish(&store, &alice, base_of(&store, &alice).await, "{}", None).await;
            assert_eq!(none, TastePublished::Active(TasteRevision(4)), "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.profile_json, None, "{name}");
            store
                .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS)
                .await
                .unwrap();
            assert!(taste_pieces(&store).await.is_empty(), "{name}");

            // Forgetting the subject drops every generation and piece.
            let again = publish(
                &store,
                &alice,
                base_of(&store, &alice).await,
                "{}",
                Some(&wide),
            )
            .await;
            assert!(matches!(again, TastePublished::Active(_)), "{name}");
            store.forget_discover_subject(&alice).await.unwrap();
            assert!(store.get_discover_taste(&alice).await.unwrap().is_none());
            assert!(taste_pieces(&store).await.is_empty(), "{name}");
            assert!(taste_generations(&store).await.is_empty(), "{name}");
        }
    }

    /// Two writers that started from the same taste: whichever activates
    /// first wins, the other is refused whatever order they staged in, and
    /// the loser's generation is never named by the pointer.
    #[tokio::test]
    async fn of_two_racing_taste_writers_only_the_first_activation_wins() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            let (a, b) = (wide_profile('a'), wide_profile('b'));
            // Once over no taste, once over a stored one.
            for _ in 0..2 {
                let base = base_of(&store, &alice).await;
                let first = store
                    .stage_taste_generation(
                        &alice,
                        &base,
                        &publication("{\"w\":\"a\"}", Some(&a), "i"),
                        now_ms(),
                    )
                    .await
                    .unwrap();
                let second = store
                    .stage_taste_generation(
                        &alice,
                        &base,
                        &publication("{\"w\":\"b\"}", Some(&b), "i"),
                        now_ms(),
                    )
                    .await
                    .unwrap();
                // The writer that staged second activates first.
                let won = store
                    .activate_taste_generation(
                        &second,
                        &base,
                        &TasteInputFence::default(),
                        now_ms(),
                    )
                    .await
                    .unwrap();
                assert!(matches!(won, Activation::Active(_)), "{name}");
                let lost = store
                    .activate_taste_generation(&first, &base, &TasteInputFence::default(), now_ms())
                    .await
                    .unwrap();
                assert_eq!(lost, Activation::Superseded, "{name}");
                store.withdraw_taste_generation(&first).await.unwrap();
                let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
                assert_eq!(taste.taste_json, "{\"w\":\"b\"}", "{name}");
                assert_eq!(taste.profile_json.as_deref(), Some(b.as_str()), "{name}");
                assert_eq!(taste.generation.as_str(), second.generation, "{name}");
                assert!(
                    !taste_generations(&store).await.contains(&first.generation),
                    "{name}: the loser is withdrawn"
                );
                assert!(
                    !pieced_generations(&store).await.contains(&first.generation),
                    "{name}"
                );
            }
            // The same race through the whole publish: the second is told.
            let base = base_of(&store, &alice).await;
            let won = publish(&store, &alice, base.clone(), "{\"w\":1}", Some(&a)).await;
            assert!(matches!(won, TastePublished::Active(_)), "{name}");
            let lost = publish(&store, &alice, base, "{\"w\":2}", Some(&b)).await;
            assert_eq!(lost, TastePublished::Superseded, "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"w\":1}", "{name}");
            // A builder whose base no longer exists (the subject was
            // forgotten and stored again) cannot activate either.
            store.forget_discover_subject(&alice).await.unwrap();
            let fresh = publish(&store, &alice, TasteBase::Absent, "{\"w\":3}", None).await;
            assert_eq!(fresh, TastePublished::Active(TasteRevision(1)), "{name}");
            let stale = publish(
                &store,
                &alice,
                TasteBase::of(Some(&taste)),
                "{\"w\":4}",
                None,
            )
            .await;
            assert_eq!(stale, TastePublished::Superseded, "{name}");
            let late = publish(&store, &alice, TasteBase::Absent, "{\"w\":5}", None).await;
            assert_eq!(late, TastePublished::Superseded, "{name}");
        }
    }

    /// A reader that read the pointer before a writer replaced it still
    /// reads the generation it was named whole through the grace; after
    /// the grace that generation is gone and a fresh read takes the new one.
    #[tokio::test]
    async fn a_taste_reader_keeps_its_generation_through_a_write_and_sweep() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            let (old, new) = (wide_profile('o'), wide_profile('n'));
            let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", Some(&old)).await;
            // The reader has the pointer.
            let read = store.get_discover_taste(&alice).await.unwrap().unwrap();
            // A writer replaces it and sweeps.
            let replaced = publish(
                &store,
                &alice,
                TasteBase::of(Some(&read)),
                "{\"v\":2}",
                Some(&new),
            )
            .await;
            assert!(matches!(replaced, TastePublished::Active(_)), "{name}");
            store
                .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS - 1_000)
                .await
                .unwrap();
            // The reader goes on to the pieces: all there.
            let late = store
                .read_taste_generation(&alice.key(), &read.generation, read.revision)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(late.profile_json.as_deref(), Some(old.as_str()), "{name}");
            // Past the grace the retired generation is swept; a read of it
            // finds nothing and a fresh read takes the active one whole.
            store
                .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS)
                .await
                .unwrap();
            assert_eq!(
                store
                    .read_taste_generation(&alice.key(), &read.generation, read.revision)
                    .await
                    .unwrap(),
                None,
                "{name}"
            );
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"v\":2}", "{name}");
            assert_eq!(taste.profile_json.as_deref(), Some(new.as_str()), "{name}");
            assert_eq!(taste.revision, TasteRevision(2), "{name}");
        }
    }

    /// A rebuild that stops after staging, or part way through its pieces,
    /// changes nothing a reader sees: the previous profile stays active and
    /// whole, an incomplete generation cannot be activated, and a sweep
    /// abandons the staged one only after the abandon age, never sooner,
    /// and never the active one however old.
    #[tokio::test]
    async fn an_interrupted_taste_rebuild_leaves_the_previous_profile_in_use() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let (alice, bob) = (DiscoverSubject::User(1), DiscoverSubject::User(2));
            let (good, next) = (wide_profile('g'), wide_profile('x'));
            let _ = publish(&store, &bob, TasteBase::Absent, "{}", Some(&good)).await;
            let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", Some(&good)).await;
            let base = base_of(&store, &alice).await;
            let started = now_ms();

            // A write that stopped after staging (it never activated), and
            // one that stopped part way through its pieces.
            let stopped = store
                .stage_taste_generation(
                    &alice,
                    &base,
                    &publication("{\"v\":2}", Some(&next), "i"),
                    started,
                )
                .await
                .unwrap();
            let partial = store
                .stage_taste_generation(
                    &alice,
                    &base,
                    &publication("{\"v\":3}", Some(&next), "i"),
                    started,
                )
                .await
                .unwrap();
            discover_taste_parts::Entity::delete_many()
                .filter(discover_taste_parts::Column::Generation.eq(partial.generation.clone()))
                .filter(discover_taste_parts::Column::Seq.eq(1))
                .exec(store.db())
                .await
                .unwrap();
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"v\":1}", "{name}");
            assert_eq!(taste.profile_json.as_deref(), Some(good.as_str()), "{name}");

            // The incomplete one is refused and changes nothing.
            let refused = store
                .activate_taste_generation(&partial, &base, &TasteInputFence::default(), now_ms())
                .await
                .unwrap();
            assert_eq!(refused, Activation::Superseded, "{name}");
            assert_eq!(base_of(&store, &alice).await, base, "{name}");

            // Before the abandon age a sweep (even past the reader grace)
            // keeps both: they may still be in flight.
            store
                .sweep_taste_generations(&alice.key(), started + TASTE_ABANDON_AFTER_MS - 1)
                .await
                .unwrap();
            let generations = taste_generations(&store).await;
            assert!(generations.contains(&stopped.generation), "{name}");
            assert!(generations.contains(&partial.generation), "{name}");

            // At the abandon age both go; the active ones stay, whatever
            // their age, and so does another subject's.
            store
                .sweep_taste_generations(&alice.key(), started + 10 * TASTE_ABANDON_AFTER_MS)
                .await
                .unwrap();
            let generations = taste_generations(&store).await;
            assert!(!generations.contains(&stopped.generation), "{name}");
            assert!(!generations.contains(&partial.generation), "{name}");
            let pieced = pieced_generations(&store).await;
            assert!(!pieced.contains(&stopped.generation), "{name}");
            assert!(!pieced.contains(&partial.generation), "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.profile_json.as_deref(), Some(good.as_str()), "{name}");
            let bobs = store.get_discover_taste(&bob).await.unwrap().unwrap();
            assert_eq!(bobs.profile_json.as_deref(), Some(good.as_str()), "{name}");

            // The stopped writer wakes up: its generation was abandoned, so
            // it cannot be activated and leaves nothing behind.
            let stale = store
                .activate_taste_generation(&stopped, &base, &TasteInputFence::default(), now_ms())
                .await
                .unwrap();
            assert_eq!(stale, Activation::Superseded, "{name}");
            assert_eq!(base_of(&store, &alice).await, base, "{name}");
        }
    }

    /// A staged generation records the base it was staged against, a
    /// sweep leaves a staging younger than the abandon age alone while it
    /// is waiting, and a build whose inputs changed while it ran is not
    /// published.
    #[tokio::test]
    async fn a_taste_build_is_published_only_over_its_base_with_unchanged_inputs() {
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            let wide = wide_profile('w');
            let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", None).await;
            let base = base_of(&store, &alice).await;

            // Staged, then waiting past the reader grace but short of the
            // abandon age while another subject's sweep and its own run.
            let staged = store
                .stage_taste_generation(
                    &alice,
                    &base,
                    &publication("{\"v\":2}", Some(&wide), "i"),
                    now_ms(),
                )
                .await
                .unwrap();
            let row = discover_taste_generations::Entity::find()
                .filter(
                    discover_taste_generations::Column::Generation.eq(staged.generation.clone()),
                )
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.base_generation, base.generation(), "{name}");
            store
                .sweep_taste_generations(&alice.key(), now_ms() + 2 * TASTE_READER_GRACE_MS)
                .await
                .unwrap();
            let live = store
                .activate_taste_generation(&staged, &base, &TasteInputFence::default(), now_ms())
                .await
                .unwrap();
            assert_eq!(live, Activation::Active(TasteRevision(2)), "{name}");

            // The inputs moved while the build ran: nothing is published
            // and the staged generation is withdrawn at once.
            store
                .bump_taste_inputs(super::super::taste_inputs::TasteInputKey::Catalog)
                .await
                .unwrap();
            let before = taste_generations(&store).await;
            let moved = store
                .publish_discover_taste(
                    &alice,
                    base_of(&store, &alice).await,
                    publication("{\"v\":3}", Some(&wide), "inputs-at-start"),
                    || async { Ok(TasteInputDigest::new("inputs-now")) },
                )
                .await
                .unwrap();
            assert_eq!(moved, TastePublished::InputsChanged, "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"v\":2}", "{name}");
            assert_eq!(taste_generations(&store).await, before, "{name}");

            // An error while digesting leaves the active taste alone too.
            let failed = store
                .publish_discover_taste(
                    &alice,
                    base_of(&store, &alice).await,
                    publication("{\"v\":4}", None, "i"),
                    || async { Err(LibraryError::Unavailable("embedder".into())) },
                )
                .await;
            assert!(failed.is_err(), "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"v\":2}", "{name}");
        }
    }

    /// A publication at the fence read now, with `digest` as its inputs.
    async fn fenced<'a>(
        store: &LibraryStore,
        subject: &DiscoverSubject,
        taste_json: &'a str,
        digest: &str,
    ) -> TastePublication<'a> {
        TastePublication {
            built_at: store.taste_input_fence(subject).await.unwrap(),
            ..publication(taste_json, None, digest)
        }
    }

    /// A feed is stored only while what it was ranked by stands: a
    /// ranking that read its inputs before a decision, or ranked by a
    /// taste since replaced, does not store over a newer one, and its
    /// pieces are dropped.
    #[tokio::test]
    async fn a_feed_ranked_before_a_change_is_not_stored_under_every_profile() {
        use super::super::taste_inputs::TasteInputKey;
        use crate::test_support::{sqlite, Profile};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            let guard = |inputs: TasteInputFence, profile: i64| FeedGuard {
                inputs,
                profile: TasteRevision(profile),
            };
            let put = |json: &'static str, guard: FeedGuard| {
                let store = &store;
                let alice = &alice;
                async move {
                    store
                        .put_discover_feed_if_current(
                            alice,
                            json,
                            SeedScope::Own,
                            None,
                            &guard,
                            true,
                        )
                        .await
                        .unwrap()
                }
            };
            let stored = || async {
                store
                    .get_discover_feed(&alice)
                    .await
                    .unwrap()
                    .map(|feed| feed.feed_json)
            };
            let start = store.taste_input_fence(&alice).await.unwrap();
            assert_eq!(store.discover_taste_revision(&alice).await.unwrap(), None);
            // No taste at all: nothing it could have been ranked by.
            assert!(!put("{\"n\":0}", guard(start, 1)).await, "{name}");
            assert_eq!(stored().await, None, "{name}");

            let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", None).await;
            assert_eq!(
                store.discover_taste_revision(&alice).await.unwrap(),
                Some(TasteRevision(1)),
                "{name}"
            );
            // The first feed creates the row; the next replaces it.
            assert!(put("{\"n\":1}", guard(start, 1)).await, "{name}");
            assert!(put("{\"n\":2}", guard(start, 1)).await, "{name}");
            assert_eq!(stored().await.as_deref(), Some("{\"n\":2}"), "{name}");

            // Each decision counter refuses a ranking from before it, and
            // lets one from after it through; a catalog counter does not.
            let alice_key = alice.key();
            let mut at = start;
            for key in [
                TasteInputKey::Subject(&alice_key),
                TasteInputKey::Scope,
                TasteInputKey::Evidence,
            ] {
                store.bump_taste_inputs(key).await.unwrap();
                assert!(!put("{\"old\":1}", guard(at, 1)).await, "{name} {key:?}");
                assert_eq!(stored().await.as_deref(), Some("{\"n\":2}"), "{name}");
                at = store.taste_input_fence(&alice).await.unwrap();
                assert!(put("{\"n\":2}", guard(at, 1)).await, "{name} {key:?}");
            }
            store
                .bump_taste_inputs(TasteInputKey::Catalog)
                .await
                .unwrap();
            assert!(put("{\"n\":3}", guard(at, 1)).await, "{name}");
            // Someone else's choice is not this subject's.
            store
                .bump_taste_inputs(TasteInputKey::Subject("user:2"))
                .await
                .unwrap();
            assert!(put("{\"n\":3}", guard(at, 1)).await, "{name}");

            // A newer taste: the ranking by the older one finishes last
            // and is refused, wide feed and all.
            let base = base_of(&store, &alice).await;
            let _ = publish(&store, &alice, base, "{\"v\":2}", None).await;
            let at = store.taste_input_fence(&alice).await.unwrap();
            assert!(put("{\"n\":4}", guard(at, 2)).await, "{name}");
            let wide = "w".repeat(300_000);
            assert!(
                !store
                    .put_discover_feed_if_current(
                        &alice,
                        &wide,
                        SeedScope::Own,
                        None,
                        &guard(at, 1),
                        true
                    )
                    .await
                    .unwrap(),
                "{name}"
            );
            assert_eq!(stored().await.as_deref(), Some("{\"n\":4}"), "{name}");
            assert_eq!(
                discover_feed_parts::Entity::find()
                    .count(store.db())
                    .await
                    .unwrap(),
                0,
                "{name}: the refused feed's pieces are dropped"
            );
            assert!(
                store
                    .put_discover_feed_if_current(
                        &alice,
                        &wide,
                        SeedScope::Own,
                        None,
                        &guard(at, 2),
                        true
                    )
                    .await
                    .unwrap(),
                "{name}"
            );
            assert_eq!(stored().await.as_deref(), Some(wide.as_str()), "{name}");
        }
    }

    /// The fence is checked by the statement that activates: a decision
    /// made after the inputs were verified, and before activation, keeps
    /// the generation from becoming active, whichever decision it is, and
    /// the last good generation stays.
    #[tokio::test]
    async fn a_decision_after_verification_refuses_the_activation_under_every_profile() {
        use super::super::taste_inputs::TasteInputKey;
        use crate::test_support::{sqlite, Profile};
        use crate::{LibraryPrior, TasteWorkId};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", None).await;
            let work = TasteWorkId::parse("w1").unwrap();
            for step in 0..5 {
                let base = base_of(&store, &alice).await;
                let before = taste_generations(&store).await;
                let staged = store
                    .stage_taste_generation(
                        &alice,
                        &base,
                        &publication("{\"v\":2}", None, "i"),
                        now_ms(),
                    )
                    .await
                    .unwrap();
                // Verified: the inputs are as the build read them.
                let verified = store.taste_input_fence(&alice).await.unwrap();
                // Then the person, or an administrator, decides.
                match step {
                    0 => assert!(
                        store
                            .set_taste_exclusion(&alice, &work, true)
                            .await
                            .unwrap(),
                        "{name}"
                    ),
                    1 => assert!(
                        store
                            .set_taste_library_prior(&alice, LibraryPrior::Off)
                            .await
                            .unwrap(),
                        "{name}"
                    ),
                    2 => assert!(store.reset_taste_choices(&alice).await.unwrap(), "{name}"),
                    3 => store.bump_taste_inputs(TasteInputKey::Scope).await.unwrap(),
                    _ => store
                        .bump_taste_inputs(TasteInputKey::Evidence)
                        .await
                        .unwrap(),
                }
                let refused = store
                    .activate_taste_generation(&staged, &base, &verified, now_ms())
                    .await
                    .unwrap();
                assert_eq!(refused, Activation::InputsMoved, "{name} step {step}");
                store.withdraw_taste_generation(&staged).await.unwrap();
                let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
                assert_eq!(taste.taste_json, "{\"v\":1}", "{name} step {step}");
                assert_eq!(
                    taste_generations(&store).await,
                    before,
                    "{name} step {step}"
                );
            }
            // Another person's choice is no input of hers.
            let base = base_of(&store, &alice).await;
            let staged = store
                .stage_taste_generation(
                    &alice,
                    &base,
                    &publication("{\"v\":2}", None, "i"),
                    now_ms(),
                )
                .await
                .unwrap();
            let verified = store.taste_input_fence(&alice).await.unwrap();
            assert!(
                store
                    .set_taste_exclusion(&DiscoverSubject::User(2), &work, true)
                    .await
                    .unwrap(),
                "{name}"
            );
            // Nor does a catalog write keep a verified taste back.
            store
                .bump_taste_inputs(TasteInputKey::Catalog)
                .await
                .unwrap();
            let live = store
                .activate_taste_generation(&staged, &base, &verified, now_ms())
                .await
                .unwrap();
            assert_eq!(live, Activation::Active(TasteRevision(2)), "{name}");
            // The fence is on the generation, and the catalog write
            // after it shows a reader the taste is from before it.
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.input_fence, Some(verified), "{name}");
            let now = store.taste_input_fence(&alice).await.unwrap();
            assert!(now.same_decisions(&verified), "{name}");
            assert_ne!(now, verified, "{name}");
        }
    }

    /// A publication reads its inputs again only when a revision moved,
    /// verifies again when a decision lands between its verification and
    /// its activation, and gives up, leaving the active taste alone, when
    /// they keep landing.
    #[tokio::test]
    async fn a_publication_verifies_again_when_a_decision_lands_under_every_profile() {
        use super::super::taste_inputs::TasteInputKey;
        use crate::test_support::{sqlite, Profile};
        use crate::TasteWorkId;
        use std::sync::atomic::{AtomicUsize, Ordering};
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);

            // Nothing moved: the inputs are not read again.
            let asked = AtomicUsize::new(0);
            let first = store
                .publish_discover_taste(
                    &alice,
                    TasteBase::Absent,
                    fenced(&store, &alice, "{\"v\":1}", "a").await,
                    || async {
                        asked.fetch_add(1, Ordering::SeqCst);
                        Ok(TasteInputDigest::new("a"))
                    },
                )
                .await
                .unwrap();
            assert_eq!(first, TastePublished::Active(TasteRevision(1)), "{name}");
            assert_eq!(asked.load(Ordering::SeqCst), 0, "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(
                taste.input_fence,
                Some(store.taste_input_fence(&alice).await.unwrap()),
                "{name}"
            );

            // The catalog moved while it was built and the digest is the
            // same; a work is left out right after that verification.
            // The activation refuses, the inputs are read again, and
            // they are no longer what was built from.
            let publication = fenced(&store, &alice, "{\"v\":2}", "a").await;
            store
                .bump_taste_inputs(TasteInputKey::Catalog)
                .await
                .unwrap();
            let asked = AtomicUsize::new(0);
            let work = TasteWorkId::parse("w1").unwrap();
            let before = taste_generations(&store).await;
            let moved = store
                .publish_discover_taste(
                    &alice,
                    base_of(&store, &alice).await,
                    publication,
                    || async {
                        if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                            store.set_taste_exclusion(&alice, &work, true).await?;
                            Ok(TasteInputDigest::new("a"))
                        } else {
                            Ok(TasteInputDigest::new("a without w1"))
                        }
                    },
                )
                .await
                .unwrap();
            assert_eq!(moved, TastePublished::InputsChanged, "{name}");
            assert_eq!(asked.load(Ordering::SeqCst), 2, "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"v\":1}", "{name}");
            assert_eq!(taste_generations(&store).await, before, "{name}");

            // Decisions that do not change the digest and land once: the
            // second verification activates.
            let publication = fenced(&store, &alice, "{\"v\":3}", "b").await;
            store
                .bump_taste_inputs(TasteInputKey::Catalog)
                .await
                .unwrap();
            let asked = AtomicUsize::new(0);
            let landed = store
                .publish_discover_taste(
                    &alice,
                    base_of(&store, &alice).await,
                    publication,
                    || async {
                        if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                            store.bump_taste_inputs(TasteInputKey::Evidence).await?;
                        }
                        Ok(TasteInputDigest::new("b"))
                    },
                )
                .await
                .unwrap();
            assert_eq!(landed, TastePublished::Active(TasteRevision(2)), "{name}");
            assert_eq!(asked.load(Ordering::SeqCst), 2, "{name}");
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(
                taste.input_fence,
                Some(store.taste_input_fence(&alice).await.unwrap()),
                "{name}"
            );

            // They land every time: it gives up after a few rounds.
            let publication = fenced(&store, &alice, "{\"v\":4}", "c").await;
            store
                .bump_taste_inputs(TasteInputKey::Catalog)
                .await
                .unwrap();
            let asked = AtomicUsize::new(0);
            let before = taste_generations(&store).await;
            let busy = store
                .publish_discover_taste(
                    &alice,
                    base_of(&store, &alice).await,
                    publication,
                    || async {
                        asked.fetch_add(1, Ordering::SeqCst);
                        store.bump_taste_inputs(TasteInputKey::Scope).await?;
                        Ok(TasteInputDigest::new("c"))
                    },
                )
                .await
                .unwrap();
            assert_eq!(busy, TastePublished::InputsChanged, "{name}");
            assert_eq!(
                asked.load(Ordering::SeqCst),
                TASTE_VERIFY_ATTEMPTS,
                "{name}"
            );
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"v\":3}", "{name}");
            assert_eq!(taste_generations(&store).await, before, "{name}");
        }
    }
}
