//! The library's works as Discover reads them: one [`TasteTitle`] per work
//! the library holds, built from holdings, listings, editions and works
//! rather than from per-account title rows.
//!
//! A work held through several accounts, stores or editions is one title.
//! Its bibliographic fields come from the work (credits, series, subjects)
//! and from one representative edition and listing; a
//! person's finished flag, ratings and tags come from `user_title_state`
//! and are applied afterwards ([`apply_user_states`]), so one household
//! read serves every subject.
//!
//! Every read is chunked by key and sized to the database plugin's limits
//! ([`super::library_model::find_chunked`]); the holdings themselves are
//! read in keyset pages.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::library_model::{find_chunked, find_chunked_paged};
use super::{parse_dt, LibraryStore};
use crate::entities::{
    accounts, credits, edition_files, edition_identifiers, editions, entity_merges, expressions, holdings, series,
    series_entries, store_listings, user_title_state,
};
use crate::error::{LibraryError, Result};
use crate::models::{HeldAs, TasteHolder, TasteTitle, UserTitleState};

/// How long the household's taste titles are kept after they were read.
///
/// Long enough for the jobs of one pass (a fetch, the ranking after it and
/// the wishlist ranking, for each subject) to share one read of the
/// library, short enough that an idle daemon does not hold a large
/// library's titles in memory.
const TASTE_TITLES_KEPT: Duration = Duration::from_secs(120);

/// The household's taste titles as one read found them, and the revisions
/// they were read at.
#[derive(Debug)]
struct KeptTitles {
    /// What the input fence read of the held works
    /// ([`super::taste_inputs::TasteInputFence::library`]) and, for
    /// titles read from the model, the catalog counter (else 0), read
    /// before the titles were.
    at: (i64, i64),
    /// When the titles were kept.
    kept: Instant,
    /// The titles.
    titles: Arc<Vec<TasteTitle>>,
}

/// How long the titles of the stored rows are brought up to date from
/// changed rows before every row is read again.
///
/// The changed-rows read trusts that the `*held` counter only counts up
/// and that every change of a row moved it. A database restored under a
/// running daemon, or a row removed with a work that was not joined into
/// another, breaks that without a trace; reading every row a few times a day bounds how long such titles
/// can stay wrong, at a cost that does not follow how often books change.
const HELD_TITLES_KEPT: Duration = Duration::from_secs(6 * 60 * 60);

/// The held works' titles as the stored rows had them when the `*held`
/// counter read [`Self::rev`].
#[derive(Debug, Clone)]
struct HeldTitles {
    /// When every row was last read for these titles; reads of changed
    /// rows since do not move it.
    read: Instant,
    /// The `*held` counter, read before the rows were: the titles hold
    /// every change counted up to it, and perhaps later ones.
    rev: i64,
    /// The titles, in work id order.
    titles: Arc<Vec<TasteTitle>>,
}

/// The household's taste titles as this process last read them, shared by
/// the clones of a store.
///
/// A taste is built from every held work, and a pass over one subject
/// builds or verifies it several times (the fetch, its verification when
/// an input moved, the ranking, the wishlist ranking), as does every other
/// subject's pass. Two copies are kept, for the two ways the titles are
/// read:
///
/// - **From the stored rows** (the rows have a finished build): the titles
///   stay, beside the `*held` counter value they were read at. When the counter has moved, only the rows marked
///   above that value are read and merged in
///   ([`LibraryStore::read_taste_rows_after`]), so a book added to a large
///   library costs one row. A new process reads every row once, and
///   every row is read again [`HELD_TITLES_KEPT`] after the last time.
/// - **From the model** (no finished build yet): the titles are the same
///   while the `library` topic and the catalog counter stand still, and
///   are kept for [`TASTE_TITLES_KEPT`] only.
#[derive(Debug, Clone, Default)]
pub(crate) struct TasteTitlesCache {
    /// The last read from the model, while it is fresh.
    model: Arc<Mutex<Option<KeptTitles>>>,
    /// The titles of the stored rows.
    held: Arc<Mutex<Option<HeldTitles>>>,
}

impl TasteTitlesCache {
    /// The kept titles, when they were read at `at` and are not older
    /// than [`TASTE_TITLES_KEPT`]. Titles kept too long, or read at other
    /// revisions, are dropped at once: while the library keeps changing
    /// (an import), no stale copy is held beside the one being read.
    fn get(&self, at: (i64, i64)) -> Option<Arc<Vec<TasteTitle>>> {
        let mut slot = self.model.lock().unwrap_or_else(PoisonError::into_inner);
        if slot
            .as_ref()
            .is_some_and(|kept| kept.at != at || kept.kept.elapsed() > TASTE_TITLES_KEPT)
        {
            *slot = None;
        }
        slot.as_ref().map(|kept| Arc::clone(&kept.titles))
    }

    /// Keeps `titles` as read at `at`, and drops them again after
    /// [`TASTE_TITLES_KEPT`] unless a later read replaced them.
    fn put(&self, at: (i64, i64), titles: Arc<Vec<TasteTitle>>) {
        let kept = Instant::now();
        *self.model.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(KeptTitles { at, kept, titles });
        // Without a runtime nothing is spawned, and the next read drops
        // titles kept too long.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let slot = Arc::clone(&self.model);
            bookclerk_config::task::spawn_on(&runtime, async move {
                tokio::time::sleep(TASTE_TITLES_KEPT).await;
                let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
                if slot.as_ref().is_some_and(|held| held.kept == kept) {
                    *slot = None;
                }
            });
        }
    }

    /// The titles of the stored rows as last read, if any.
    fn held(&self) -> Option<HeldTitles> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps `titles` as the stored rows' at counter value `rev`.
    ///
    /// Titles of a later value, kept meanwhile by another read, stay: an
    /// older read that finishes late does not replace a newer one. The
    /// exception is a counter that went back (the rows were built again
    /// from nothing): the read that saw the kept value `seen` and found
    /// the counter below it replaces those titles while they are still
    /// the kept ones, or every later read would read every row again
    /// until the counter passed the old value.
    ///
    /// # Arguments
    ///
    /// * `seen` - The kept titles' counter value when the read began, if
    ///   any were kept.
    /// * `rev` - The counter value `titles` were read at.
    /// * `read` - When every row was last read for `titles`.
    /// * `titles` - The titles.
    fn keep_held(&self, seen: Option<i64>, rev: i64, read: Instant, titles: Arc<Vec<TasteTitle>>) {
        let mut slot = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if slot
            .as_ref()
            .is_none_or(|kept| kept.rev <= rev || Some(kept.rev) == seen)
        {
            *slot = Some(HeldTitles { read, rev, titles });
        }
    }

    /// Drops the titles of the stored rows: the rows have no finished
    /// build any more, so what they held is not the library's titles.
    fn drop_held(&self) {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Most holdings read per keyset page; the page is narrowed further to the
/// database plugin's `maxResultRows`, and halved when a reply is refused
/// as over a negotiated limit.
const HOLDINGS_PAGE: u64 = 1_000;

/// The columns of one holding a taste read needs.
#[derive(Debug, sea_orm::FromQueryResult)]
struct HoldingRow {
    /// `holdings.id`, the keyset cursor.
    id: String,
    /// The listing held.
    listing_id: String,
    /// The account's plugin; `None` for a branch (node) holding.
    plugin_key: Option<String>,
    /// The account id; `None` for a branch (node) holding.
    account_id: Option<String>,
    /// When the account bought the title, RFC 3339, when known.
    purchased_at: Option<String>,
    /// Why the holder may use the title (`holdings.entitlement`).
    entitlement: String,
}

impl HoldingRow {
    /// How the holder came by the title. An entitlement a newer release
    /// wrote counts as [`HeldAs::Included`], which says least.
    fn held_as(&self) -> HeldAs {
        use resolve::Entitlement;
        match Entitlement::parse(&self.entitlement) {
            Some(Entitlement::Purchase | Entitlement::Own) => HeldAs::Bought,
            Some(Entitlement::Plus | Entitlement::Loan | Entitlement::Free) | None => {
                HeldAs::Included
            }
        }
    }
}

/// What one account holds of a work, over all its listings of it.
#[derive(Default)]
struct AccountHolds {
    /// Its newest purchase of the work, RFC 3339, when known.
    purchased_at: Option<String>,
    /// How it came by a dramatisation of the work.
    dramatised: Option<HeldAs>,
    /// How it came by another recording of the work.
    narrated: Option<HeldAs>,
}

/// One edition's place in the model, read once per edition.
#[derive(Debug, Clone)]
struct EditionPlace {
    /// The edition row.
    edition: editions::Model,
    /// Its expression's work.
    work_id: String,
    /// Its expression's language.
    language: Option<String>,
    /// Whether its expression is abridged.
    abridged: bool,
    /// Whether its expression is a dramatisation.
    dramatised: bool,
}

/// One held listing of a work, a candidate for the representative.
#[derive(Debug, Clone)]
struct HeldListing {
    /// The listing row.
    listing: store_listings::Model,
    /// The newest purchase date any holder of it recorded.
    purchased_at: Option<String>,
    /// Whether its edition has files at a destination.
    acquired: bool,
}

impl LibraryStore {
    /// Every work the library holds, one [`TasteTitle`] each, in work id
    /// order, with no person's state applied.
    ///
    /// A work is held when an account or a branch holds a listing of one
    /// of its editions. [`TasteTitle::holders`] lists the accounts that
    /// hold it (a branch-held work has none).
    ///
    /// The titles are read from the rows the page index refresh keeps per
    /// work (`store::taste_rows`), so the read costs a narrow table, not
    /// every held work's model, and this process reads that table whole
    /// only once: afterwards it reads the rows changed since its last
    /// read. While those rows have no finished build the titles are read
    /// from the model, and one read is shared for a short while by
    /// everything that asks at the same revisions.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn taste_titles(&self) -> Result<Vec<TasteTitle>> {
        // Read before the titles are, so what is kept under these
        // revisions is at least as new as they are. No subject: the
        // titles are the household's, the same for all.
        let fence = self.taste_input_fence_of("").await?;
        if fence.held_rows_built() {
            let titles = self.held_taste_titles(fence.library).await?;
            return Ok(Arc::unwrap_or_clone(titles));
        }
        self.taste_titles_cache.drop_held();
        // The model changes with the library and with a metadata fill,
        // which the catalog counter counts.
        let at = (fence.library, fence.catalog);
        if let Some(titles) = self.taste_titles_cache.get(at) {
            return Ok(titles.as_ref().clone());
        }
        let titles = Arc::new(self.read_taste_titles().await?);
        self.taste_titles_cache.put(at, Arc::clone(&titles));
        Ok(Arc::unwrap_or_clone(titles))
    }

    /// [`Self::taste_titles`] while the stored rows have a finished build
    /// and the `*held` counter reads `rev`: the kept titles when they were
    /// read at `rev`, the kept titles with the rows changed since merged
    /// in when they were read earlier, and every row otherwise (the first
    /// read of a process, and again once [`HELD_TITLES_KEPT`] has passed
    /// since every row was read).
    ///
    /// The counter moves in the batch that changes a row and marks the
    /// row with its new value, and every such batch holds the counter's
    /// row until it commits, so the rows marked up to `rev` were all
    /// visible once `rev` was read: titles kept at one value plus the
    /// rows marked above it miss nothing counted since.
    ///
    /// # Arguments
    ///
    /// * `rev` - The `*held` counter, read before this call.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn held_taste_titles(&self, rev: i64) -> Result<Arc<Vec<TasteTitle>>> {
        let kept = self.taste_titles_cache.held();
        let seen = kept.as_ref().map(|kept| kept.rev);
        let fresh = kept.filter(|kept| kept.read.elapsed() <= HELD_TITLES_KEPT);
        let (read, titles) = match fresh {
            Some(kept) if kept.rev == rev => return Ok(kept.titles),
            Some(kept) if kept.rev < rev => (kept.read, self.held_titles_since(&kept).await?),
            // Nothing kept, titles kept too long, or a counter that went
            // back (the rows were rebuilt from nothing): read them all.
            Some(_) | None => (Instant::now(), self.stored_taste_titles().await?),
        };
        let titles = Arc::new(titles);
        self.taste_titles_cache
            .keep_held(seen, rev, read, Arc::clone(&titles));
        Ok(titles)
    }

    /// `kept` brought up to date: its titles with the rows changed since
    /// they were read put in place of the kept ones, in work id order.
    ///
    /// A changed row that is wrong (see [`Self::stored_taste_titles`]) is
    /// read from the library's model for that work alone, and refreshed. A
    /// work joined into a changed one has no row any more; its title goes.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn held_titles_since(&self, kept: &HeldTitles) -> Result<Vec<TasteTitle>> {
        let rows = self.read_taste_rows_after(kept.rev).await?;
        // Each changed work's title now; `None` when nobody holds it.
        let mut changed: BTreeMap<String, Option<TasteTitle>> =
            rows.gone.into_iter().map(|work| (work, None)).collect();
        if !rows.wrong.is_empty() {
            tracing::warn!(
                works = rows.wrong.len(),
                "changed taste rows did not match their checksums; reading those works instead"
            );
            changed.extend(rows.wrong.iter().cloned().map(|work| (work, None)));
            for title in self.taste_titles_of(&rows.wrong).await? {
                changed.insert(title.work_id.clone(), Some(title));
            }
            if let Err(err) = self.refresh_taste_work_rows(&rows.wrong).await {
                tracing::warn!(error = %err, "could not refresh the mismatched taste rows");
            }
        }
        changed.extend(
            rows.titles
                .into_iter()
                .map(|title| (title.work_id.clone(), Some(title))),
        );
        // A join marks the row of the work that stays.
        let stayed: Vec<String> = changed.keys().cloned().collect();
        let joined = find_chunked_paged(
            self,
            &stayed,
            &[entity_merges::Column::Id],
            |part| {
                entity_merges::Entity::find()
                    .filter(entity_merges::Column::Kind.eq("work"))
                    .filter(entity_merges::Column::SurvivorId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        changed.extend(joined.into_iter().map(|merge| (merge.loser_id, None)));
        let mut titles: Vec<TasteTitle> = kept
            .titles
            .iter()
            .filter(|title| !changed.contains_key(&title.work_id))
            .cloned()
            .collect();
        titles.extend(changed.into_values().flatten());
        titles.sort_by(|a, b| a.work_id.cmp(&b.work_id));
        Ok(titles)
    }

    /// [`Self::taste_titles`] from the stored rows (`taste_work_rows`).
    ///
    /// A row that does not match its checksum, lacks a piece or does not
    /// parse makes this read go to the library's model instead, and the
    /// works with such rows are refreshed so the next read finds them
    /// right.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn stored_taste_titles(&self) -> Result<Vec<TasteTitle>> {
        let rows = self.read_taste_rows().await?;
        if rows.wrong.is_empty() {
            return Ok(rows.titles);
        }
        tracing::warn!(
            works = rows.wrong.len(),
            "taste rows did not match their checksums; reading the library instead"
        );
        let titles = self.read_taste_titles().await?;
        if let Err(err) = self.refresh_taste_work_rows(&rows.wrong).await {
            tracing::warn!(error = %err, "could not refresh the mismatched taste rows");
        }
        Ok(titles)
    }

    /// [`Self::taste_titles`], read from the library: every holding, then
    /// the works they hold.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    #[doc(hidden)]
    pub async fn read_taste_titles(&self) -> Result<Vec<TasteTitle>> {
        let held = self.held_listing_rows().await?;
        if held.is_empty() {
            return Ok(Vec::new());
        }
        let listing_ids: Vec<String> = held.keys().cloned().collect();
        let listings = find_chunked(self, &listing_ids, |part| {
            store_listings::Entity::find()
                .filter(store_listings::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        self.assemble_taste_titles(held, listings).await
    }

    /// The [`TasteTitle`]s of the works among `work_ids` the library
    /// holds, in work id order, with no person's state applied: what
    /// [`Self::taste_titles`] holds for those works, read for them alone.
    ///
    /// The cost follows the works asked about, not the library: their
    /// expressions, editions, listings and holdings are read by key.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Works to read; one the library does not hold, or
    ///   does not know, has no title.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    #[doc(hidden)]
    pub async fn taste_titles_of(&self, work_ids: &[String]) -> Result<Vec<TasteTitle>> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let expression_ids: Vec<String> =
            find_chunked_paged(self, &ids, &[expressions::Column::Id], |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| x.id)
            .collect();
        let edition_ids: Vec<String> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| e.id)
            .collect();
        let mut listings =
            find_chunked_paged(self, &edition_ids, &[store_listings::Column::Id], |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            })
            .await?;
        let listing_ids: Vec<String> = listings.iter().map(|l| l.id.clone()).collect();
        let mut held: BTreeMap<String, Vec<HoldingRow>> = BTreeMap::new();
        for row in find_chunked_paged(self, &listing_ids, &[holdings::Column::Id], |part| {
            // Without `share_title`, which may be wider than one cell.
            super::holdings::find_holdings()
                .filter(holdings::Column::ListingId.is_in(part.iter().cloned()))
        })
        .await?
        {
            held.entry(row.listing_id.clone())
                .or_default()
                .push(HoldingRow {
                    id: row.id,
                    listing_id: row.listing_id,
                    plugin_key: row.plugin_key,
                    account_id: row.account_id,
                    purchased_at: row.purchased_at,
                    entitlement: row.entitlement,
                });
        }
        listings.retain(|listing| held.contains_key(&listing.id));
        self.assemble_taste_titles(held, listings).await
    }

    /// Builds the titles of the works `listings` belong to.
    ///
    /// # Arguments
    ///
    /// * `held` - Each held listing id with the holdings that hold it.
    /// * `listings` - The rows of those listings.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn assemble_taste_titles(
        &self,
        held: BTreeMap<String, Vec<HoldingRow>>,
        listings: Vec<store_listings::Model>,
    ) -> Result<Vec<TasteTitle>> {
        if listings.is_empty() {
            return Ok(Vec::new());
        }
        let edition_ids: Vec<String> = listings
            .iter()
            .map(|l| l.edition_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let places = self.edition_places(&edition_ids).await?;
        let acquired = self.editions_with_files(&edition_ids).await?;
        let account_ids: Vec<String> = held
            .values()
            .flatten()
            .filter_map(|r| r.account_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let sources = self.account_sources(&account_ids).await?;

        // Group held listings by work.
        let mut by_work: BTreeMap<String, Vec<HeldListing>> = BTreeMap::new();
        // Each work's holders, with what each holds of it.
        let mut holders_of: BTreeMap<String, BTreeMap<(String, String), AccountHolds>> =
            BTreeMap::new();
        // How each work's dramatisations, and its other recordings, are held.
        let mut dramatised: BTreeMap<String, HeldAs> = BTreeMap::new();
        let mut narrated: BTreeMap<String, HeldAs> = BTreeMap::new();
        for listing in listings {
            let Some(place) = places.get(&listing.edition_id) else {
                continue;
            };
            let rows = held.get(&listing.id).map(Vec::as_slice).unwrap_or_default();
            // Some stores type a dramatisation as a narration and say what
            // it is only in its text.
            let drama = place.dramatised
                || resolve::labels::names_dramatisation(&listing.title)
                || listing
                    .subtitle
                    .as_deref()
                    .is_some_and(resolve::labels::names_dramatisation)
                || listing
                    .narrators
                    .as_deref()
                    .is_some_and(resolve::labels::credits_full_cast);
            if let Some(held_as) = rows.iter().map(HoldingRow::held_as).max() {
                let recordings = if drama {
                    &mut dramatised
                } else {
                    &mut narrated
                };
                let known = recordings.entry(place.work_id.clone()).or_insert(held_as);
                *known = (*known).max(held_as);
            }
            let purchased_at = rows.iter().filter_map(|r| r.purchased_at.clone()).max();
            let holders = holders_of.entry(place.work_id.clone()).or_default();
            for row in rows {
                if let (Some(plugin_key), Some(account_id)) = (&row.plugin_key, &row.account_id) {
                    let holds = holders
                        .entry((plugin_key.clone(), account_id.clone()))
                        .or_default();
                    holds.purchased_at = holds.purchased_at.take().max(row.purchased_at.clone());
                    let recording = if drama {
                        &mut holds.dramatised
                    } else {
                        &mut holds.narrated
                    };
                    *recording = (*recording).max(Some(row.held_as()));
                }
            }
            by_work
                .entry(place.work_id.clone())
                .or_default()
                .push(HeldListing {
                    acquired: acquired.contains(&listing.edition_id),
                    listing,
                    purchased_at,
                });
        }

        let work_ids: Vec<String> = by_work.keys().cloned().collect();
        let works = self.works_by_ids(&work_ids).await?;
        let primary_series = self.primary_series(&work_ids).await?;
        // The newest purchase of any of a work's listings, whichever
        // listing represents it.
        let newest_purchase: BTreeMap<String, String> = by_work
            .iter()
            .filter_map(|(work, candidates)| {
                let newest = candidates
                    .iter()
                    .filter_map(|c| c.purchased_at.clone())
                    .max()?;
                Some((work.clone(), newest))
            })
            .collect();
        let reps: BTreeMap<String, HeldListing> = by_work
            .into_iter()
            .filter_map(|(work, mut candidates)| {
                candidates.sort_by(representative_order);
                Some((work, candidates.into_iter().next()?))
            })
            .collect();
        let rep_editions: Vec<String> = reps
            .values()
            .map(|r| r.listing.edition_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let identifiers = self.edition_ids_by_scheme(&rep_editions).await?;
        let publishers = self.edition_publishers(&rep_editions).await?;

        let mut out = Vec::with_capacity(reps.len());
        for (work_id, rep) in reps {
            let Some(work) = works.get(&work_id) else {
                continue;
            };
            let Some(place) = places.get(&rep.listing.edition_id) else {
                continue;
            };
            let edition_id = rep.listing.edition_id.clone();
            let ids = identifiers.get(&edition_id);
            let holders: Vec<TasteHolder> = holders_of
                .remove(&work_id)
                .unwrap_or_default()
                .into_iter()
                .map(|((plugin_key, account_id), holds)| TasteHolder {
                    source: sources
                        .get(&(plugin_key.clone(), account_id.clone()))
                        .cloned()
                        .unwrap_or_else(|| plugin_key.clone()),
                    plugin_key,
                    account_id,
                    purchased_at: holds.purchased_at.as_deref().map(parse_dt),
                    dramatised: holds.dramatised,
                    narrated: holds.narrated,
                })
                .collect();
            let source = holders
                .iter()
                .find(|h| h.plugin_key == rep.listing.plugin_key)
                .map_or_else(|| rep.listing.plugin_key.clone(), |h| h.source.clone());
            let series_store_id = rep
                .listing
                .series_product_id
                .clone()
                .filter(|id| !id.trim().is_empty());
            out.push(TasteTitle {
                work_id: work_id.clone(),
                edition_id,
                plugin_key: rep.listing.plugin_key.clone(),
                source,
                product_id: rep.listing.product_id.clone(),
                marketplace: rep.listing.marketplace.clone(),
                asin: ids.and_then(|m| m.get("asin").cloned()),
                isbn: ids.and_then(|m| m.get("isbn").cloned()),
                title: work.title.clone(),
                subtitle: place
                    .edition
                    .subtitle
                    .clone()
                    .or_else(|| rep.listing.subtitle.clone()),
                authors: join_names(&work.credits),
                narrators: join_names(&work.narrators),
                series: primary_series
                    .get(&work_id)
                    .map(|(name, _)| name.clone())
                    .or_else(|| work.series.first().cloned()),
                series_index: primary_series
                    .get(&work_id)
                    .and_then(|(_, position)| position.clone()),
                series_store_id,
                publisher: publishers.get(&place.edition.id).cloned(),
                categories: rep
                    .listing
                    .categories
                    .clone()
                    .or_else(|| work.categories.clone()),
                subjects: work.subjects.clone(),
                language: place.language.clone(),
                cover_url: place
                    .edition
                    .cover_url
                    .clone()
                    .or_else(|| work.cover_url.clone()),
                length_minutes: place.edition.duration_minutes,
                published_at: place.edition.published_at.clone(),
                is_abridged: place.abridged,
                dramatised: dramatised.get(&work_id).copied(),
                narrated: narrated.get(&work_id).copied(),
                is_podcast: is_podcast_kind(&work.kind) || work.parent_work_id.is_some(),
                purchased_at: newest_purchase
                    .get(&work_id)
                    .map(String::as_str)
                    .map(parse_dt),
                acquired: rep.acquired,
                holders,
                is_finished: false,
                rating_overall: None,
                rating_performance: None,
                rating_story: None,
                tags: None,
            });
        }
        Ok(out)
    }

    /// The stored state of every user for the given works, read in chunks.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Works whose state to read.
    ///
    /// # Returns
    ///
    /// The stored rows, ordered by work then user.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn user_title_states_for_works(
        &self,
        work_ids: &[String],
    ) -> Result<Vec<UserTitleState>> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        // Several people may hold state on one work, so the rows are read
        // in pages that fit the backend's result cap.
        let mut rows: Vec<UserTitleState> = find_chunked_paged(
            self,
            &ids,
            &[
                user_title_state::Column::WorkId,
                user_title_state::Column::UserId,
            ],
            |part| {
                user_title_state::Entity::find()
                    .filter(user_title_state::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(super::user_title_state::map_state)
        .collect();
        rows.sort_by(|a, b| {
            a.work_id
                .cmp(&b.work_id)
                .then_with(|| a.user_id.cmp(&b.user_id))
        });
        Ok(rows)
    }

    /// Every held listing id with the holdings that hold it, read in keyset
    /// pages over `holdings.id`.
    async fn held_listing_rows(&self) -> Result<BTreeMap<String, Vec<HoldingRow>>> {
        let mut out: BTreeMap<String, Vec<HoldingRow>> = BTreeMap::new();
        let mut after: Option<String> = None;
        let mut page_size = HOLDINGS_PAGE.min(u64::from(self.max_result_rows.max(1)));
        loop {
            let mut query = holdings::Entity::find()
                .select_only()
                .column(holdings::Column::Id)
                .column(holdings::Column::ListingId)
                .column(holdings::Column::PluginKey)
                .column(holdings::Column::AccountId)
                .column(holdings::Column::PurchasedAt)
                .column(holdings::Column::Entitlement)
                .order_by_asc(holdings::Column::Id)
                .limit(page_size);
            if let Some(after) = &after {
                query = query.filter(holdings::Column::Id.gt(after.as_str()));
            }
            let page = match query.into_model::<HoldingRow>().all(&self.db).await {
                Ok(page) => page,
                Err(err)
                    if page_size > 1
                        && bookclerk_plugin_abi::LimitExceeded::from_message(&err.to_string())
                            .is_some() =>
                {
                    page_size /= 2;
                    continue;
                }
                Err(err) => return Err(LibraryError::Orm(err)),
            };
            let short = u64::try_from(page.len()).unwrap_or(u64::MAX) < page_size;
            after = page.last().map(|r| r.id.clone());
            for row in page {
                out.entry(row.listing_id.clone()).or_default().push(row);
            }
            if short || after.is_none() {
                return Ok(out);
            }
        }
    }

    /// Each edition with its expression's work, language and abridgement.
    async fn edition_places(
        &self,
        edition_ids: &[String],
    ) -> Result<BTreeMap<String, EditionPlace>> {
        let editions = find_chunked(self, edition_ids, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        let expression_ids: Vec<String> = editions
            .iter()
            .map(|e| e.expression_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let expressions: BTreeMap<String, expressions::Model> =
            find_chunked(self, &expression_ids, |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id.clone(), x))
            .collect();
        Ok(editions
            .into_iter()
            .filter_map(|edition| {
                let expression = expressions.get(&edition.expression_id)?;
                Some((
                    edition.id.clone(),
                    EditionPlace {
                        work_id: expression.work_id.clone(),
                        language: expression.language.clone(),
                        abridged: expression.abridgement == resolve::Abridgement::Abridged.as_str(),
                        dramatised: expression.kind
                            == resolve::ExpressionKind::Dramatisation.as_str(),
                        edition,
                    },
                ))
            })
            .collect())
    }

    /// The editions among `edition_ids` that have at least one recorded
    /// file.
    async fn editions_with_files(&self, edition_ids: &[String]) -> Result<BTreeSet<String>> {
        Ok(find_chunked_paged(
            self,
            edition_ids,
            &[
                edition_files::Column::Destination,
                edition_files::Column::StorageKey,
            ],
            |part| {
                edition_files::Entity::find()
                    .filter(edition_files::Column::OwnerKind.eq("edition"))
                    .filter(edition_files::Column::OwnerId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|f| f.owner_id)
        .collect())
    }

    /// The storefront id of each holding account, by plugin key and
    /// account id, read in chunks of account ids.
    async fn account_sources(
        &self,
        account_ids: &[String],
    ) -> Result<BTreeMap<(String, String), String>> {
        Ok(
            find_chunked_paged(self, account_ids, &[accounts::Column::Id], |part| {
                accounts::Entity::find()
                    .filter(accounts::Column::AccountId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|a| ((a.plugin_key, a.account_id), a.source))
            .collect(),
        )
    }

    /// Each work's primary series entry: its series name and the work's
    /// display position there, taken from one entry so the two always
    /// describe the same series. The primary entry is the first with a
    /// position (by sort position, then series id), or else the first by
    /// series id.
    async fn primary_series(
        &self,
        work_ids: &[String],
    ) -> Result<BTreeMap<String, (String, Option<String>)>> {
        let mut entries = find_chunked_paged(
            self,
            work_ids,
            &[
                series_entries::Column::SeriesId,
                series_entries::Column::WorkId,
            ],
            |part| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        entries.sort_by(|a, b| {
            a.work_id
                .cmp(&b.work_id)
                .then_with(|| a.position.is_none().cmp(&b.position.is_none()))
                .then_with(|| {
                    a.sort_position
                        .unwrap_or(f64::INFINITY)
                        .total_cmp(&b.sort_position.unwrap_or(f64::INFINITY))
                })
                .then_with(|| a.series_id.cmp(&b.series_id))
        });
        let mut primary: BTreeMap<String, series_entries::Model> = BTreeMap::new();
        for entry in entries {
            primary.entry(entry.work_id.clone()).or_insert(entry);
        }
        let series_ids: Vec<String> = primary
            .values()
            .map(|e| e.series_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let names: BTreeMap<String, String> = find_chunked(self, &series_ids, |part| {
            series::Entity::find().filter(series::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|s| (s.id, s.name))
        .collect();
        Ok(primary
            .into_iter()
            .filter_map(|(work_id, entry)| {
                let name = names.get(&entry.series_id)?.clone();
                Some((work_id, (name, entry.position)))
            })
            .collect())
    }

    /// Each edition's ASIN and ISBN, by scheme (the first of each, in value
    /// order).
    async fn edition_ids_by_scheme(
        &self,
        edition_ids: &[String],
    ) -> Result<BTreeMap<String, BTreeMap<String, String>>> {
        let mut rows = find_chunked_paged(
            self,
            edition_ids,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Value,
                edition_identifiers::Column::Marketplace,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.iter().cloned()))
                    .filter(edition_identifiers::Column::Scheme.is_in([
                        resolve::IdentifierScheme::Asin.as_str(),
                        resolve::IdentifierScheme::Isbn.as_str(),
                    ]))
            },
        )
        .await?;
        rows.sort_by(|a, b| a.value.cmp(&b.value));
        let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for row in rows {
            out.entry(row.edition_id)
                .or_default()
                .entry(row.scheme)
                .or_insert(row.value);
        }
        Ok(out)
    }

    /// Each edition's first credited publisher.
    async fn edition_publishers(&self, edition_ids: &[String]) -> Result<BTreeMap<String, String>> {
        use crate::entities::contributors;
        let mut rows = find_chunked_paged(
            self,
            edition_ids,
            &[credits::Column::TargetId, credits::Column::ContributorId],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::TargetKind.eq(resolve::Level::Edition.as_str()))
                    .filter(credits::Column::Role.eq(resolve::CreditRole::Publisher.as_str()))
                    .filter(credits::Column::TargetId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        rows.sort_by_key(|c| c.position);
        let contributor_ids: Vec<String> = rows
            .iter()
            .map(|c| c.contributor_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let names: BTreeMap<String, String> = find_chunked(self, &contributor_ids, |part| {
            contributors::Entity::find()
                .filter(contributors::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|c| (c.id, c.name))
        .collect();
        let mut out = BTreeMap::new();
        for row in rows {
            if let Some(name) = names.get(&row.contributor_id) {
                out.entry(row.target_id).or_insert_with(|| name.clone());
            }
        }
        Ok(out)
    }
}

/// Applies the state of `users` to `titles`, merged per work.
///
/// A work is finished when any of the users finished it; each rating is
/// the mean of the users who gave one; tags are the users' tags joined,
/// each tag once. A title without state from any of `users` keeps the
/// unfinished, unrated, untagged default. `users` empty means every user
/// whose state is in `states` (the household).
///
/// # Arguments
///
/// * `titles` - Titles to fill, as [`LibraryStore::taste_titles`] returns
///   them.
/// * `states` - Stored state rows for the titles' works.
/// * `users` - Whose state counts; empty for everyone's.
pub fn apply_user_states(titles: &mut [TasteTitle], states: &[UserTitleState], users: &[i64]) {
    let counts = |s: &&UserTitleState| users.is_empty() || users.contains(&s.user_id);
    let mut by_work: BTreeMap<&str, Vec<&UserTitleState>> = BTreeMap::new();
    for state in states.iter().filter(counts) {
        by_work
            .entry(state.work_id.as_str())
            .or_default()
            .push(state);
    }
    for title in titles {
        let Some(rows) = by_work.get(title.work_id.as_str()) else {
            continue;
        };
        title.is_finished = rows.iter().any(|s| s.is_finished);
        title.rating_overall = mean(rows.iter().filter_map(|s| s.rating_overall));
        title.rating_performance = mean(rows.iter().filter_map(|s| s.rating_performance));
        title.rating_story = mean(rows.iter().filter_map(|s| s.rating_story));
        let mut tags: Vec<String> = Vec::new();
        for row in rows {
            for tag in row.tags.iter().flat_map(|t| t.split_whitespace()) {
                if !tags.iter().any(|t| t == tag) {
                    tags.push(tag.to_string());
                }
            }
        }
        title.tags = (!tags.is_empty()).then(|| tags.join(" "));
    }
}

/// The mean of `values` as `f32`, or `None` when there are none.
fn mean(values: impl Iterator<Item = f64>) -> Option<f32> {
    let (sum, n) = values.fold((0.0_f64, 0_u32), |(s, n), v| (s + v, n + 1));
    #[allow(clippy::cast_possible_truncation)] // A 0..=5 rating fits an f32.
    (n > 0).then(|| (sum / f64::from(n)) as f32)
}

/// Names joined with `", "`, or `None` when there are none.
fn join_names(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| names.join(", "))
}

/// True for a stored podcast work kind (a show or an episode).
fn is_podcast_kind(kind: &str) -> bool {
    kind.starts_with("podcast")
}

/// The order that puts a work's representative listing first: one whose
/// edition has files, then the most recently bought, then the lowest
/// listing id (so the choice is stable).
fn representative_order(a: &HeldListing, b: &HeldListing) -> std::cmp::Ordering {
    b.acquired
        .cmp(&a.acquired)
        .then_with(|| b.purchased_at.cmp(&a.purchased_at))
        .then_with(|| a.listing.id.cmp(&b.listing.id))
}

impl LibraryStore {
    /// The works among `work_ids` the library holds: an account or a branch
    /// holds a listing of one of their editions.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Works to check.
    ///
    /// # Returns
    ///
    /// The held ones.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn held_works(&self, work_ids: &[String]) -> Result<BTreeSet<String>> {
        Ok(self
            .held_editions_of_works(work_ids)
            .await?
            .into_iter()
            .map(|held| held.work_id)
            .collect())
    }

    /// The languages the library holds each of `work_ids` in: the language
    /// of each held edition's expression, and every language its stored
    /// audio reads in ([`Self::edition_stream_languages`]), so a work held
    /// only as a second stream of another language's file counts in that
    /// language too.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Works to check.
    ///
    /// # Returns
    ///
    /// Each held work's normalized language codes, in code order; a held
    /// work with no known language maps to an empty set, and an unheld one
    /// is left out.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn held_work_languages(
        &self,
        work_ids: &[String],
    ) -> Result<BTreeMap<String, BTreeSet<String>>> {
        let held = self.held_editions_of_works(work_ids).await?;
        let edition_ids: Vec<String> = held.iter().map(|h| h.edition_id.clone()).collect();
        let own: std::collections::HashMap<String, Option<String>> = held
            .iter()
            .map(|h| (h.edition_id.clone(), h.language.clone()))
            .collect();
        let mut streams = self.edition_stream_languages(&edition_ids, &own).await?;
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for h in held {
            let languages = out.entry(h.work_id).or_default();
            if let Some(language) = h.language.as_deref() {
                languages.insert(bookclerk_resolve::listing::canonical_language(language));
            }
            for language in streams.remove(&h.edition_id).unwrap_or_default() {
                languages.insert(language.language);
            }
        }
        Ok(out)
    }

    /// The editions of `work_ids` an account or a branch holds a listing
    /// of, each with its work and its expression's language.
    async fn held_editions_of_works(&self, work_ids: &[String]) -> Result<Vec<HeldEdition>> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let expression_of: BTreeMap<String, (String, Option<String>)> =
            find_chunked_paged(self, &ids, &[expressions::Column::Id], |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id, (x.work_id, x.language)))
            .collect();
        let expression_ids: Vec<String> = expression_of.keys().cloned().collect();
        let edition_of: BTreeMap<String, (String, Option<String>)> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|e| Some((e.id, expression_of.get(&e.expression_id)?.clone())))
            .collect();
        let edition_ids: Vec<String> = edition_of.keys().cloned().collect();
        let edition_of_listing: BTreeMap<String, String> =
            find_chunked_paged(self, &edition_ids, &[store_listings::Column::Id], |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|l| (l.id, l.edition_id))
            .collect();
        let listing_ids: Vec<String> = edition_of_listing.keys().cloned().collect();
        let held: BTreeSet<String> =
            find_chunked_paged(self, &listing_ids, &[holdings::Column::Id], |part| {
                super::holdings::find_holdings()
                    .filter(holdings::Column::ListingId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|h| edition_of_listing.get(&h.listing_id).cloned())
            .collect();
        Ok(held
            .into_iter()
            .filter_map(|edition_id| {
                let (work_id, language) = edition_of.get(&edition_id)?.clone();
                Some(HeldEdition {
                    edition_id,
                    work_id,
                    language,
                })
            })
            .collect())
    }
}

/// An edition the library holds, as [`LibraryStore::held_editions_of_works`]
/// reads it.
struct HeldEdition {
    /// The edition id.
    edition_id: String,
    /// The work its expression realises.
    work_id: String,
    /// Its expression's language, as stored.
    language: Option<String>,
}

/// Which of a set of store identifiers belong to titles the library holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldIdentifiers {
    /// Upper-cased ASINs of held editions.
    pub asins: BTreeSet<String>,
    /// ISBNs of held editions, as stored (canonical ISBN-13).
    pub isbns: BTreeSet<String>,
    /// Store product ids of held listings.
    pub product_ids: BTreeSet<String>,
}

impl LibraryStore {
    /// Which of `asins`, `isbns` and `product_ids` belong to a title the
    /// library holds, so a ranking can drop candidates the library already
    /// has without reading the whole library.
    ///
    /// An ASIN or ISBN is held when it identifies an edition one of whose
    /// listings an account or a branch holds; a product id is held when a
    /// held listing carries it, on any store.
    ///
    /// # Arguments
    ///
    /// * `asins` - ASINs to check, in any case.
    /// * `isbns` - ISBNs to check, as stored (canonical ISBN-13).
    /// * `product_ids` - Store product ids to check.
    ///
    /// # Returns
    ///
    /// The held ones; ASINs upper-cased.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn held_identifiers(
        &self,
        asins: &[String],
        isbns: &[String],
        product_ids: &[String],
    ) -> Result<HeldIdentifiers> {
        let distinct = |values: &mut dyn Iterator<Item = String>| -> Vec<String> {
            values
                .filter(|v| !v.trim().is_empty())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        let asins = distinct(&mut asins.iter().map(|a| a.to_ascii_uppercase()));
        let isbns = distinct(&mut isbns.iter().cloned());
        let product_ids = distinct(&mut product_ids.iter().cloned());
        let mut identified: Vec<edition_identifiers::Model> = Vec::new();
        for (scheme, values) in [
            (resolve::IdentifierScheme::Asin, &asins),
            (resolve::IdentifierScheme::Isbn, &isbns),
        ] {
            identified.extend(
                find_chunked_paged(
                    self,
                    values,
                    &[
                        edition_identifiers::Column::EditionId,
                        edition_identifiers::Column::Value,
                        edition_identifiers::Column::Marketplace,
                    ],
                    |part| {
                        edition_identifiers::Entity::find()
                            .filter(edition_identifiers::Column::Scheme.eq(scheme.as_str()))
                            .filter(edition_identifiers::Column::Value.is_in(part.iter().cloned()))
                    },
                )
                .await?,
            );
        }
        let edition_ids: Vec<String> = identified
            .iter()
            .map(|i| i.edition_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut listings =
            find_chunked_paged(self, &edition_ids, &[store_listings::Column::Id], |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            })
            .await?;
        listings.extend(
            find_chunked_paged(self, &product_ids, &[store_listings::Column::Id], |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
            })
            .await?,
        );
        let listing_ids: Vec<String> = listings
            .iter()
            .map(|l| l.id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let held_listings: BTreeSet<String> =
            find_chunked_paged(self, &listing_ids, &[holdings::Column::Id], |part| {
                super::holdings::find_holdings()
                    .filter(holdings::Column::ListingId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|h| h.listing_id)
            .collect();
        let mut out = HeldIdentifiers::default();
        let mut held_editions: BTreeSet<String> = BTreeSet::new();
        let wanted: BTreeSet<&str> = product_ids.iter().map(String::as_str).collect();
        for listing in listings {
            if !held_listings.contains(&listing.id) {
                continue;
            }
            if wanted.contains(listing.product_id.as_str()) {
                out.product_ids.insert(listing.product_id.clone());
            }
            held_editions.insert(listing.edition_id);
        }
        for id in identified {
            if !held_editions.contains(&id.edition_id) {
                continue;
            }
            if id.scheme == resolve::IdentifierScheme::Asin.as_str() {
                out.asins.insert(id.value.to_ascii_uppercase());
            } else {
                out.isbns.insert(id.value);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UserRole;
    use crate::store::{NewBook, UserBookFields};
    use crate::test_support::{sqlite, Profile};

    /// A newer read's titles are not replaced by an older read that
    /// finishes late, but a counter that went back replaces what the
    /// read saw, once.
    #[test]
    fn kept_held_titles_follow_the_counter_forward_and_a_reset_back() {
        let cache = TasteTitlesCache::default();
        let titles = || Arc::new(Vec::new());
        cache.keep_held(None, 5, Instant::now(), titles());
        // An older read (it began with nothing kept) finishing late.
        cache.keep_held(None, 3, Instant::now(), titles());
        assert_eq!(cache.held().map(|kept| kept.rev), Some(5));
        cache.keep_held(Some(5), 9, Instant::now(), titles());
        assert_eq!(cache.held().map(|kept| kept.rev), Some(9));
        // The counter went back: the read that saw 9 replaces it.
        cache.keep_held(Some(9), 2, Instant::now(), titles());
        assert_eq!(cache.held().map(|kept| kept.rev), Some(2));
        // A second read that also saw 9 no longer does.
        cache.keep_held(Some(9), 1, Instant::now(), titles());
        assert_eq!(cache.held().map(|kept| kept.rev), Some(2));
        cache.drop_held();
        assert!(cache.held().is_none());
    }

    /// Titles kept at the counter's value are served while they are
    /// fresh, and every row is read again once they were kept too long,
    /// so titles that went wrong without the counter moving do not stay.
    #[tokio::test]
    async fn held_titles_kept_too_long_are_read_again_from_every_row() {
        let store = sqlite::memory(Profile::FirstParty).await.into_store();
        store
            .upsert_account("audible", "acct-1", "us", None, true, "audible")
            .await
            .unwrap();
        let saved = store
            .upsert_book(&NewBook::minimal("B0KEPT0001", "acct-1", "us", "Kept"))
            .await
            .unwrap();
        let work = store
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        store.refresh_taste_work_rows(&[work]).await.unwrap();
        store.finish_library_index_build().await.unwrap();
        let right = store.taste_titles().await.unwrap();
        assert_eq!(right.len(), 1);
        let rev = store.taste_input_fence_of("").await.unwrap().library;

        // Wrong titles at the same counter value, as a database restored
        // under the daemon would leave them.
        let wrong = Arc::new(Vec::new());
        store
            .taste_titles_cache
            .keep_held(Some(rev), rev, Instant::now(), Arc::clone(&wrong));
        assert!(store.taste_titles().await.unwrap().is_empty());
        let Some(long_ago) = Instant::now().checked_sub(HELD_TITLES_KEPT + Duration::from_secs(1))
        else {
            // A clock that started less than that long ago cannot say.
            return;
        };
        store
            .taste_titles_cache
            .keep_held(Some(rev), rev, long_ago, wrong);
        assert_eq!(store.taste_titles().await.unwrap(), right);
        // The read replaced what was kept.
        assert_eq!(store.taste_titles().await.unwrap(), right);
    }

    /// Scans `product` on `account` (plugin `audible`) with an ASIN, an
    /// author, a narrator and a series.
    async fn scan(store: &LibraryStore, product: &str, account: &str, title: &str) -> String {
        let mut book = NewBook::minimal(product, account, "us", title);
        book.asin = Some(product.into());
        book.authors = Some("Ann Leckie".into());
        book.narrators = Some("Adjoa Andoh".into());
        book.series = Some("Imperial Radch".into());
        book.series_index = Some("1".into());
        book.series_asin = Some("B0SERIES".into());
        let row = store.upsert_book(&book).await.unwrap();
        store
            .work_of_holding(&row.holding_id)
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn a_work_held_on_two_accounts_is_one_title_with_both_holders() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            for account in ["a1", "a2"] {
                store
                    .upsert_account("audible", account, "us", None, true, "audible")
                    .await
                    .unwrap();
            }
            assert!(store.taste_titles().await.unwrap().is_empty(), "{name}");
            let work = scan(store, "B0JUSTICE", "a1", "Ancillary Justice").await;
            let again = scan(store, "B0JUSTICE", "a2", "Ancillary Justice").await;
            assert_eq!(work, again, "{name}");
            let other = scan(store, "B0SWORD", "a2", "Ancillary Sword").await;

            // The titles read a moment ago are kept while the library's
            // revision stands, so the jobs of one pass read the library
            // once. A write that moves the revision, as a holdings write does,
            // makes the next read a new one.
            assert!(store.taste_titles().await.unwrap().is_empty(), "{name}");
            store
                .bump_live_topic(crate::store_support::LiveTopic::Library)
                .await
                .unwrap();
            let titles = store.taste_titles().await.unwrap();
            assert_eq!(titles.len(), 2, "{name}");
            // Kept again: the same titles without another read.
            assert_eq!(store.taste_titles().await.unwrap(), titles, "{name}");
            let justice = titles.iter().find(|t| t.work_id == work).unwrap();
            assert_eq!(justice.title, "Ancillary Justice", "{name}");
            assert_eq!(justice.asin.as_deref(), Some("B0JUSTICE"), "{name}");
            assert_eq!(justice.product_id, "B0JUSTICE", "{name}");
            assert_eq!(justice.source, "audible", "{name}");
            assert_eq!(justice.authors.as_deref(), Some("Ann Leckie"), "{name}");
            assert_eq!(justice.narrators.as_deref(), Some("Adjoa Andoh"), "{name}");
            assert_eq!(justice.series.as_deref(), Some("Imperial Radch"), "{name}");
            assert_eq!(justice.series_index.as_deref(), Some("1"), "{name}");
            assert_eq!(
                justice.series_store_id.as_deref(),
                Some("B0SERIES"),
                "{name}"
            );
            assert!(!justice.acquired, "{name}");
            assert!(!justice.is_podcast, "{name}");
            assert!(!justice.is_finished, "{name}");
            let holders: Vec<&str> = justice
                .holders
                .iter()
                .map(|h| h.account_id.as_str())
                .collect();
            assert_eq!(holders, ["a1", "a2"], "{name}");

            let held = store
                .held_works(&[work.clone(), other.clone(), "no-such-work".into()])
                .await
                .unwrap();
            assert_eq!(held, BTreeSet::from([work.clone(), other]), "{name}");
            assert!(store.held_works(&[]).await.unwrap().is_empty(), "{name}");
        }
    }

    #[tokio::test]
    async fn state_is_merged_per_work_for_the_people_asked_about() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            store
                .upsert_account("audible", "a1", "us", None, true, "audible")
                .await
                .unwrap();
            let work = scan(store, "B0JUSTICE", "a1", "Ancillary Justice").await;
            let ana = store
                .create_user(UserRole::Owner, Some("Ana"), None)
                .await
                .unwrap();
            let ben = store
                .create_user(UserRole::Member, Some("Ben"), None)
                .await
                .unwrap();
            for (user, finished, rating, tags) in [
                (ana.id, true, 5.0, "space ai"),
                (ben.id, false, 3.0, "ai favourite"),
            ] {
                store
                    .set_user_title_state(
                        user,
                        &work,
                        &UserBookFields {
                            is_finished: Some(finished),
                            rating_overall: Some(rating),
                            tags: Some(tags.into()),
                            ..UserBookFields::default()
                        },
                    )
                    .await
                    .unwrap();
            }
            let base = store.taste_titles().await.unwrap();
            let states = store
                .user_title_states_for_works(&[work.clone(), work.clone()])
                .await
                .unwrap();
            assert_eq!(states.len(), 2, "{name}");

            let mut household = base.clone();
            apply_user_states(&mut household, &states, &[]);
            assert!(household[0].is_finished, "{name}");
            assert_eq!(household[0].rating_overall, Some(4.0), "{name}");
            assert_eq!(household[0].rating_story, None, "{name}");
            assert_eq!(
                household[0].tags.as_deref(),
                Some("space ai favourite"),
                "{name}"
            );

            let mut bens = base.clone();
            apply_user_states(&mut bens, &states, &[ben.id]);
            assert!(!bens[0].is_finished, "{name}");
            assert_eq!(bens[0].rating_overall, Some(3.0), "{name}");

            let mut nobody = base;
            apply_user_states(&mut nobody, &states, &[ben.id + ana.id + 100]);
            assert_eq!(nobody[0].rating_overall, None, "{name}");
            assert_eq!(nobody[0].tags, None, "{name}");
        }
    }

    #[tokio::test]
    async fn series_name_and_position_come_from_the_same_entry() {
        use sea_orm::{ActiveValue::Set, EntityTrait};
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            store
                .upsert_account("audible", "a1", "us", None, true, "audible")
                .await
                .unwrap();
            let work = scan(store, "B0JUSTICE", "a1", "Ancillary Justice").await;
            // A second series that sorts first by id and gives no position:
            // the title keeps the series that has one.
            series::Entity::insert(series::ActiveModel {
                id: Set("0-omnibus".into()),
                name: Set("Radch Omnibus".into()),
                name_key: Set("radch omnibus".into()),
                created_at: Set("2026-01-01T00:00:00Z".into()),
            })
            .exec(&store.db)
            .await
            .unwrap();
            series_entries::Entity::insert(series_entries::ActiveModel {
                series_id: Set("0-omnibus".into()),
                work_id: Set(work.clone()),
                position: Set(None),
                sort_position: Set(None),
                created_at: Set("2026-01-01T00:00:00Z".into()),
            })
            .exec(&store.db)
            .await
            .unwrap();

            let titles = store.taste_titles().await.unwrap();
            assert_eq!(titles.len(), 1, "{name}");
            assert_eq!(
                titles[0].series.as_deref(),
                Some("Imperial Radch"),
                "{name}"
            );
            assert_eq!(titles[0].series_index.as_deref(), Some("1"), "{name}");
        }
    }

    #[tokio::test]
    async fn an_edition_with_several_identifiers_reads_them_all_under_every_cap() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            store
                .upsert_account("audible", "a1", "us", None, true, "audible")
                .await
                .unwrap();
            // An ASIN and an ISBN on one edition are two rows for one key,
            // more than a one-row result holds.
            let mut book = NewBook::minimal("B0JUSTICE", "a1", "us", "Ancillary Justice");
            book.asin = Some("B0JUSTICE".into());
            book.isbn = Some("9780316246620".into());
            // Two authors and two narrators are likewise two credits each.
            book.authors = Some("Ann Leckie, Second Author".into());
            book.narrators = Some("Adjoa Andoh, Second Narrator".into());
            store.upsert_book(&book).await.unwrap();
            let titles = store.taste_titles().await.unwrap();
            assert_eq!(titles.len(), 1, "{name}");
            assert_eq!(titles[0].asin.as_deref(), Some("B0JUSTICE"), "{name}");
            assert_eq!(titles[0].isbn.as_deref(), Some("9780316246620"), "{name}");
            let authors = titles[0].authors.clone().unwrap_or_default();
            assert!(
                authors.contains("Ann Leckie") && authors.contains("Second Author"),
                "{name}: {authors}"
            );
            let narrators = titles[0].narrators.clone().unwrap_or_default();
            assert!(
                narrators.contains("Adjoa Andoh") && narrators.contains("Second Narrator"),
                "{name}: {narrators}"
            );
        }
    }

    #[tokio::test]
    async fn held_identifiers_name_only_what_the_library_holds() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            store
                .upsert_account("audible", "a1", "us", None, true, "audible")
                .await
                .unwrap();
            let none = store.held_identifiers(&[], &[], &[]).await.unwrap();
            assert_eq!(none, HeldIdentifiers::default(), "{name}");
            scan(store, "B0JUSTICE", "a1", "Ancillary Justice").await;
            let held = store
                .held_identifiers(
                    &["b0justice".into(), "B0OTHER".into()],
                    &["9780000000000".into()],
                    &["B0JUSTICE".into(), "B0OTHER".into(), " ".into()],
                )
                .await
                .unwrap();
            assert_eq!(
                held.asins,
                BTreeSet::from(["B0JUSTICE".to_string()]),
                "{name}"
            );
            assert!(held.isbns.is_empty(), "{name}");
            assert_eq!(
                held.product_ids,
                BTreeSet::from(["B0JUSTICE".to_string()]),
                "{name}"
            );
        }
    }
}
