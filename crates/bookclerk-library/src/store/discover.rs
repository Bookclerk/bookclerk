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
pub const DISCOVER_READ_PAGE: u64 = 200;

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

/// How long a cached storefront answer is kept
/// ([`LibraryStore::prune_discover_store_calls`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreCallKind {
    /// Titles near a seed, a genre's popular titles, deals or a store
    /// feed: asked again daily, or when the feed says.
    Daily,
    /// What a store sells under one ISBN, which changes rarely: kept as
    /// long as the longest-lived feed answer, so successive fetches can
    /// each ask about other ISBNs.
    EditionLookup,
}

impl StoreCallKind {
    /// The stored spelling (`discover_store_calls.kind`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::EditionLookup => "edition_lookup",
        }
    }
}

/// The statements that replace one cached storefront answer, in the order
/// they must run. Readers see the earlier answer until the last one.
pub struct StoreCallStatements {
    /// Claims the call row for this write (its `staged` token) and deletes
    /// hits that are not the cached answer's: those of an earlier answer,
    /// or of a write that never finished; one atomic group.
    pub head: Vec<TypedDbStatement>,
    /// One insert per hit, each applied only while the row carries this
    /// write's staged token.
    pub hits: Vec<TypedDbStatement>,
    /// Makes this write's hits the cached answer, with its source and
    /// fetch time, only while the row carries its staged token.
    pub activate: TypedDbStatement,
}

/// Builds the statements that replace the answer cached under `call_key`.
///
/// # Arguments
///
/// * `call_key` - The call's key.
/// * `source` - Storefront plugin id that answered.
/// * `kind` - How long the answer is kept.
/// * `writer` - This write's random token, which marks its hits and fences
///   them against a later write of the same call.
/// * `hits` - The listings, in the store's order.
pub fn store_call_statements(
    call_key: &str,
    source: &str,
    kind: StoreCallKind,
    writer: &str,
    hits: &[StoreCallHit],
) -> StoreCallStatements {
    let expired = DateTime::<Utc>::UNIX_EPOCH.to_rfc3339();
    let head = vec![
        batch::exec(
            "UPDATE discover_store_calls SET staged = ? WHERE call_key = ?",
            vec![batch::text(writer), batch::text(call_key)],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO discover_store_calls \
             (call_key, source, kind, fetched_at, writer, staged) \
             VALUES (?, ?, ?, ?, '', ?)",
            vec![
                batch::text(call_key),
                batch::text(source),
                batch::text(kind.as_str()),
                batch::text(&expired),
                batch::text(writer),
            ],
        ),
        batch::exec(
            "DELETE FROM discover_store_call_hits WHERE call_key = ? AND writer NOT IN \
             (SELECT writer FROM discover_store_calls WHERE call_key = ?)",
            vec![batch::text(call_key), batch::text(call_key)],
        ),
    ];
    let hits = (0_i64..)
        .zip(hits)
        .map(|(position, hit)| {
            batch::exec(
                "INSERT OR IGNORE INTO discover_store_call_hits \
                 (call_key, writer, position, listing_id, origin, rank_hint) \
                 SELECT ?, ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM discover_store_calls \
                 WHERE call_key = ? AND staged = ?)",
                vec![
                    batch::text(call_key),
                    batch::text(writer),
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
    let activate = batch::exec(
        "UPDATE discover_store_calls SET source = ?, kind = ?, fetched_at = ?, writer = ?, \
         staged = '' WHERE call_key = ? AND staged = ?",
        vec![
            batch::text(source),
            batch::text(kind.as_str()),
            batch::text(&now_str()),
            batch::text(writer),
            batch::text(call_key),
            batch::text(writer),
        ],
    );
    StoreCallStatements {
        head,
        hits,
        activate,
    }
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
pub const TASTE_READER_GRACE_MS: i64 = 10 * 60 * 1000;

/// How long a staged taste generation may wait for activation before a
/// sweep abandons it, in milliseconds: far longer than a build takes from
/// staging to activation, with room for clock skew between nodes.
pub const TASTE_ABANDON_AFTER_MS: i64 = 60 * 60 * 1000;

/// Reads of the pointer a taste read makes at most: the first, and one
/// more when the generation it named was swept under it.
const TASTE_READ_ATTEMPTS: usize = 2;

/// Unix milliseconds now: the one clock taste generations are stamped
/// with and swept by.
pub fn now_ms() -> i64 {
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
pub struct TasteRevision(pub i64);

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
    pub fn generation(&self) -> &str {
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
pub enum Activation {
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
pub const TASTE_VERIFY_ATTEMPTS: usize = 3;

/// A taste generation written but not yet activated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedTaste {
    /// Whose taste it is.
    pub subject_key: String,
    /// Its random id.
    pub generation: String,
    /// How many profile pieces it has; 0 when the profile is inline or
    /// absent.
    pub parts: i64,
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
    #[doc(hidden)]
    pub async fn run_candidate_batch(&self, statements: Vec<TypedDbStatement>) -> Result<()> {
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
    #[doc(hidden)]
    pub async fn stage_taste_generation(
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
    #[doc(hidden)]
    pub async fn activate_taste_generation(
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
    #[doc(hidden)]
    pub async fn withdraw_taste_generation(&self, staged: &StagedTaste) -> Result<()> {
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
    #[doc(hidden)]
    pub async fn sweep_taste_generations(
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

    /// Names `subject`'s active taste without reading it: the generation
    /// [`Self::get_discover_taste`] would answer. A generation is written
    /// once and its id is never reused, so a reader that kept what it read
    /// of one may use it as long as this answers the same id.
    ///
    /// # Returns
    ///
    /// `None` when the subject has no taste.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn active_taste_generation(
        &self,
        subject: &DiscoverSubject,
    ) -> Result<Option<TasteGeneration>> {
        Ok(discover_tastes::Entity::find()
            .filter(discover_tastes::Column::SubjectKey.eq(subject.key()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|pointer| TasteGeneration(pointer.generation)))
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
    #[doc(hidden)]
    pub async fn read_taste_generation(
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

    /// Lists every subject whose candidate fetch has finished, whether or
    /// not a feed was ranked from it yet.
    ///
    /// Keys that do not parse as a [`DiscoverSubject`] are skipped.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn list_discover_fetched_subjects(&self) -> Result<Vec<DiscoverSubject>> {
        let mut out = Vec::new();
        let mut after: i64 = 0;
        let page = super::keyset::result_page(self).min(DISCOVER_READ_PAGE);
        loop {
            let rows = discover_fetches::Entity::find()
                .filter(discover_fetches::Column::Id.gt(after))
                .order_by_asc(discover_fetches::Column::Id)
                .limit(page)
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
        let Some(call) = row.filter(|m| parse_dt(&m.fetched_at) + max_age > Utc::now()) else {
            return Ok(None);
        };
        let hits = crate::store::keyset::read_keyset_limit(
            self,
            discover_store_call_hits::Entity::find()
                .filter(discover_store_call_hits::Column::CallKey.eq(call_key))
                .filter(discover_store_call_hits::Column::Writer.eq(call.writer)),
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
    /// read first and then the hits of the write it names, so an answer
    /// being replaced reads as the earlier one, never as a mix of both.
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
        let fresh: HashMap<String, String> = super::library_model::find_chunked::<
            discover_store_calls::Entity,
            _,
        >(self, &keys, |part| {
            discover_store_calls::Entity::find()
                .filter(discover_store_calls::Column::CallKey.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .filter(|m| parse_dt(&m.fetched_at) + max_age > now)
        .map(|m| (m.call_key, m.writer))
        .collect();
        let mut fresh_keys: Vec<String> = fresh.keys().cloned().collect();
        fresh_keys.sort();
        let rows = super::library_model::find_chunked_paged::<discover_store_call_hits::Entity, _>(
            self,
            &fresh_keys,
            &[
                discover_store_call_hits::Column::CallKey,
                discover_store_call_hits::Column::Writer,
                discover_store_call_hits::Column::Position,
            ],
            |part| {
                discover_store_call_hits::Entity::find()
                    .filter(discover_store_call_hits::Column::CallKey.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let mut out: HashMap<String, Vec<StoreCallHit>> =
            fresh_keys.into_iter().map(|key| (key, Vec::new())).collect();
        let cap = usize::try_from(STORE_CALL_MAX_HITS).unwrap_or(usize::MAX);
        for m in rows {
            // Hits of a replacement still being written, or of the answer
            // before this one.
            if fresh.get(&m.call_key) != Some(&m.writer) {
                continue;
            }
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
    /// the listings it answered, replacing the previous answer.
    ///
    /// The writes go as atomic host batches sized from the database
    /// plugin's limits. The new hits are staged beside the cached answer
    /// under this write's random token, and one statement at the end
    /// switches the call row to them, with their fetch time. A reader
    /// between batches, or after a batch fails, still sees the earlier
    /// answer whole (or none, for a first answer), and a failed write leaves it
    /// as it was. Hits and the switch apply only while the call row
    /// carries this write's token as the one staged, so two concurrent
    /// answers to one call are never mixed: the later claim wins, and the
    /// earlier write adds nothing after it.
    ///
    /// The replaced answer's hits stay until the call's next write or the
    /// next [`Self::prune_discover_store_calls`], so a reader that has just
    /// read the call row still finds the hits it named.
    ///
    /// # Arguments
    ///
    /// * `call_key` - The call's key.
    /// * `source` - Storefront plugin id that answered.
    /// * `kind` - How long the answer is kept.
    /// * `hits` - The listings, in the store's order.
    ///
    /// # Errors
    ///
    /// Returns the database error; the earlier answer then stands.
    pub async fn put_discover_store_call(
        &self,
        call_key: &str,
        source: &str,
        kind: StoreCallKind,
        hits: &[StoreCallHit],
    ) -> Result<()> {
        let writer = uuid::Uuid::new_v4().simple().to_string();
        let parts = store_call_statements(call_key, source, kind, &writer, hits);
        let mut batches = WriteBatches::new(self.db_capabilities(), "discover store call");
        if let Some(full) = batches.push_group(parts.head)? {
            self.run_candidate_batch(full).await?;
        }
        for stmt in parts.hits {
            if let Some(full) = batches.push(stmt)? {
                self.run_candidate_batch(full).await?;
            }
        }
        if let Some(full) = batches.push(parts.activate)? {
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
    /// store feed's answer and an ISBN lookup's
    /// ([`StoreCallKind::EditionLookup`]), kept until `feed_cutoff`.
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
    /// * `feed_cutoff` - A store feed's or ISBN lookup's answers fetched
    ///   before this go.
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
        // hit whose write no call row names as its answer or as staged: an
        // answer since replaced, a write another took over, or an orphan
        // on a backend that does not enforce the cascade. The second statement reads
        // only the call rows, never `store_feeds` again, so a feed listing
        // that changes between the two statements cannot take the hits of
        // a call row the first kept. A store answer's hits are written only
        // while its call row stages them, so a hit its call row does not
        // name is never one still being written.
        let cutoff_text = cutoff.to_rfc3339();
        let feed_cutoff_text = feed_cutoff.to_rfc3339();
        let operation_id = format!("discover-store-call-prune-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(
                &operation_id,
                vec![
                    batch::exec(
                        "DELETE FROM discover_store_calls WHERE \
                         (fetched_at < ? AND kind <> ? \
                         AND call_key NOT IN (SELECT call_key FROM store_feeds)) \
                         OR fetched_at < ?",
                        vec![
                            batch::text(&cutoff_text),
                            batch::text(StoreCallKind::EditionLookup.as_str()),
                            batch::text(&feed_cutoff_text),
                        ],
                    ),
                    batch::exec(
                        "DELETE FROM discover_store_call_hits WHERE NOT EXISTS \
                         (SELECT 1 FROM discover_store_calls c \
                         WHERE c.call_key = discover_store_call_hits.call_key \
                         AND (c.writer = discover_store_call_hits.writer \
                         OR c.staged = discover_store_call_hits.writer))",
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
