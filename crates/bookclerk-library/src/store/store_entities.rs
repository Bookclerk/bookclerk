//! What the stores say about their series and people, and which of them
//! the `catalog_fill` job lists next.
//!
//! A row of `store_entities` is keyed like the identifier rows that name a
//! series or contributor (`series_identifiers`, `contributor_identifiers`):
//! the store's plugin key, marketplace and own id. A held or wished book
//! makes rows for the store ids of its series and people
//! ([`LibraryStore::want_store_entities_for_works`]); the fill job takes
//! the rows due for one store ([`LibraryStore::due_store_entities`]), lists
//! each through the store, pools the books and records the store's text
//! ([`LibraryStore::record_store_entity_fill`]). Calls are counted per store
//! and day ([`LibraryStore::catalog_fill_calls_on`]) so the job keeps to its
//! daily cap. See `docs/internals/discovery.md`, *Catalog fill*.
//!
//! The held and wished listings themselves get `related` rows, keyed by the
//! store's product id: the fill asks the store for the listing's related
//! list and keeps it in `listing_relations`
//! ([`LibraryStore::record_listing_relations`]), which Discover's ranking
//! reads as edges ([`LibraryStore::listing_relations_from`]).

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_storefront::EntityKind;
use chrono::{DateTime, Utc};
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, Set};

use super::catalog_listings::cell_room;
use super::keyset::{read_keyset_limit, KeyOrder};
use super::library_model::{find_chunked, find_chunked_paged, find_chunked_paged_by};
use super::LibraryStore;
use crate::entities::{
    catalog_fill_calls, contributor_identifiers, contributors, credits, editions, expressions,
    holdings, listing_relations, series, series_entries, series_identifiers, store_entities,
    store_listings, title_request_sources, title_requests,
};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use crate::RequestStatus;

/// Trimmed store prose cut to `room` bytes at a character boundary; blank
/// is `None`.
fn prose_fit(value: Option<&str>, room: usize) -> Option<String> {
    let text = value.map(str::trim).filter(|v| !v.is_empty())?;
    let mut end = text.len().min(room);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = text[..end].trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

/// A trimmed store token (a link), or `None` when blank or wider than
/// `room` bytes: a cut link would be wrong.
fn token_fit(value: Option<&str>, room: usize) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= room)
        .map(str::to_string)
}

/// The condition that a store id waits for a listing: it never had one, or
/// it was wanted again since its last. Both times are written by the host
/// in RFC 3339 UTC, so the database compares them as text.
pub(super) fn awaits_listing() -> Condition {
    use sea_orm::sea_query::{Expr, ExprTrait as _};
    Condition::any()
        .add(store_entities::Column::FilledAt.is_null())
        .add(
            Expr::col(store_entities::Column::WantedAt)
                .gt(Expr::col(store_entities::Column::FilledAt)),
        )
}

/// Credit roles whose people get pages (and so get listed).
const LISTED_ROLES: [&str; 2] = ["author", "narrator"];

/// One store id of a series or person, or (for [`StoreEntityKindKey::Related`])
/// of a held or wished listing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct StoreEntityKey {
    /// Series, contributor or a listing's related list.
    pub kind: StoreEntityKindKey,
    /// The store's plugin key.
    pub scheme: String,
    /// Lower-cased marketplace; empty when the store's ids have none.
    pub marketplace: String,
    /// The store's id (its product id, for a related list).
    pub value: String,
}

/// What a `store_entities` row lists: an [`EntityKind`] (`listSeries`,
/// `listContributor`) or a listing's related list (`expandCandidates` with a
/// bare product id), in a form that orders, for [`StoreEntityKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum StoreEntityKindKey {
    /// A series.
    Series,
    /// A contributor.
    Contributor,
    /// The related list of one of the store's listings.
    Related,
}

impl From<EntityKind> for StoreEntityKindKey {
    fn from(kind: EntityKind) -> Self {
        match kind {
            EntityKind::Series => Self::Series,
            EntityKind::Contributor => Self::Contributor,
        }
    }
}

impl StoreEntityKindKey {
    /// Stored spelling (`series`, `contributor`, `related`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Series => EntityKind::Series.as_str(),
            Self::Contributor => EntityKind::Contributor.as_str(),
            Self::Related => "related",
        }
    }

    /// Reads the stored spelling back; `None` for any other text.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "related" => Some(Self::Related),
            other => EntityKind::parse(other).map(Self::from),
        }
    }

    /// The entity the store lists for this kind; `None` for a related list,
    /// which is not an entity listing.
    #[must_use]
    pub fn entity_kind(self) -> Option<EntityKind> {
        match self {
            Self::Series => Some(EntityKind::Series),
            Self::Contributor => Some(EntityKind::Contributor),
            Self::Related => None,
        }
    }
}

/// A store id due for listing, with the library's name for its entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillTarget {
    /// The store id.
    pub key: StoreEntityKey,
    /// The name of the series or person the id names in the library, a hint
    /// for stores that list people by a name search; a related target's
    /// listing title.
    pub name: Option<String>,
    /// For a related target, the pool listing whose related list it is
    /// (`store_listings.id`); `None` for series and people, and for a
    /// listing the pool no longer holds.
    pub listing_id: Option<String>,
}

/// The kind of a `listing_relations` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RelationKind {
    /// The store's own related list for the listing ("listeners also
    /// enjoyed").
    Related,
}

impl RelationKind {
    /// Stored spelling (`related`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Related => "related",
        }
    }
}

/// What a store's listing said about one of its series or people.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreEntityProfile {
    /// False when the store did not know the id.
    pub found: bool,
    /// The store's name for it.
    pub name: Option<String>,
    /// The store's series blurb or biography.
    pub description: Option<String>,
    /// The store's image.
    pub image_url: Option<String>,
    /// The store's page for it.
    pub page_url: Option<String>,
    /// How many books the store lists for it.
    pub book_count: Option<u32>,
}

impl LibraryStore {
    /// Makes a `store_entities` row for each store id of the series and
    /// people (authors and narrators) of `work_ids`; a row that exists
    /// stays as it is.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Works someone holds or wishes for.
    /// * `now` - When they were wanted.
    ///
    /// # Returns
    ///
    /// The plugin keys of the stores whose ids the works carry.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn want_store_entities_for_works(
        &self,
        work_ids: &[String],
        now: DateTime<Utc>,
    ) -> Result<BTreeSet<String>> {
        if work_ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let mut keys: BTreeSet<StoreEntityKey> = BTreeSet::new();

        let entries = find_chunked_paged(
            self,
            work_ids,
            &[
                series_entries::Column::SeriesId,
                series_entries::Column::WorkId,
                series_entries::Column::Language,
            ],
            |chunk| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::WorkId.is_in(chunk.iter().cloned()))
            },
        )
        .await?;
        let series_ids: Vec<String> = entries
            .into_iter()
            .map(|e| e.series_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for id in find_chunked_paged(
            self,
            &series_ids,
            &[
                series_identifiers::Column::Scheme,
                series_identifiers::Column::Marketplace,
                series_identifiers::Column::Value,
            ],
            |chunk| {
                series_identifiers::Entity::find()
                    .filter(series_identifiers::Column::SeriesId.is_in(chunk.iter().cloned()))
            },
        )
        .await?
        {
            keys.insert(StoreEntityKey {
                kind: StoreEntityKindKey::Series,
                scheme: id.scheme,
                marketplace: id.marketplace,
                value: id.value,
            });
        }

        // People are credited on the work, or (narrators) on one of its
        // expressions.
        let expression_ids: Vec<String> =
            find_chunked_paged(self, work_ids, &[expressions::Column::Id], |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| e.id)
            .collect();
        let mut people: BTreeSet<String> = BTreeSet::new();
        for (kind, targets) in [("work", work_ids), ("expression", &expression_ids[..])] {
            for credit in find_chunked_paged(
                self,
                targets,
                &[
                    credits::Column::TargetKind,
                    credits::Column::TargetId,
                    credits::Column::ContributorId,
                    credits::Column::Role,
                ],
                |chunk| {
                    credits::Entity::find()
                        .filter(credits::Column::TargetKind.eq(kind))
                        .filter(credits::Column::TargetId.is_in(chunk.iter().cloned()))
                        .filter(credits::Column::Role.is_in(LISTED_ROLES))
                },
            )
            .await?
            {
                people.insert(credit.contributor_id);
            }
        }
        let people: Vec<String> = people.into_iter().collect();
        for id in find_chunked_paged(
            self,
            &people,
            &[
                contributor_identifiers::Column::Scheme,
                contributor_identifiers::Column::Marketplace,
                contributor_identifiers::Column::Value,
            ],
            |chunk| {
                contributor_identifiers::Entity::find().filter(
                    contributor_identifiers::Column::ContributorId.is_in(chunk.iter().cloned()),
                )
            },
        )
        .await?
        {
            keys.insert(StoreEntityKey {
                kind: StoreEntityKindKey::Contributor,
                scheme: id.scheme,
                marketplace: id.marketplace,
                value: id.value,
            });
        }

        // The held and wished listings of the works: each store's related
        // list for them.
        keys.extend(self.related_keys_for_works(work_ids).await?);

        let schemes: BTreeSet<String> = keys.iter().map(|k| k.scheme.clone()).collect();
        let keys: Vec<StoreEntityKey> = keys.into_iter().collect();
        let wanted_at = now.to_rfc3339();
        // Six binds per row (the profile columns stay unset, so NULL); each
        // insert is as wide as the backend's binds and statement size admit.
        let insert = |chunk: &[StoreEntityKey]| {
            let rows = chunk.iter().map(|k| store_entities::ActiveModel {
                kind: Set(k.kind.as_str().to_string()),
                scheme: Set(k.scheme.clone()),
                marketplace: Set(k.marketplace.clone()),
                value: Set(k.value.clone()),
                found: Set(1),
                wanted_at: Set(wanted_at.clone()),
                ..Default::default()
            });
            store_entities::Entity::insert_many(rows).on_conflict(
                OnConflict::columns([
                    store_entities::Column::Kind,
                    store_entities::Column::Scheme,
                    store_entities::Column::Marketplace,
                    store_entities::Column::Value,
                ])
                .do_nothing()
                .to_owned(),
            )
        };
        let fits = |part: &[StoreEntityKey]| {
            crate::store_support::sea_exec(&insert(part))
                .map_or(true, |stmt| self.admits_read(&stmt))
        };
        for chunk in super::holdings::fitting_chunks(&keys, self.wide_lookup_chunk() / 6, fits) {
            insert(chunk)
                .exec_without_returning(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
        }
        Ok(schemes)
    }

    /// A page of the works the library holds (through any holding), in
    /// holding id order, for the fill job's weekly pass.
    ///
    /// # Arguments
    ///
    /// * `after` - The last holding id of the previous page, if any.
    /// * `limit` - Most holdings read.
    ///
    /// # Returns
    ///
    /// The works of the page's holdings, and the holding id to read after
    /// (`None` once the holdings are read).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn held_works_page(
        &self,
        after: Option<&str>,
        limit: u64,
    ) -> Result<(Vec<String>, Option<String>)> {
        // Without the branch's shared title, which may pass one cell.
        let mut select = super::holdings::find_holdings();
        if let Some(after) = after {
            select = select.filter(holdings::Column::Id.gt(after));
        }
        let rows = read_keyset_limit(
            self,
            select,
            &[holdings::Column::Id],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        let next = (u64::try_from(rows.len()).unwrap_or(u64::MAX) >= limit)
            .then(|| rows.last().map(|h| h.id.clone()))
            .flatten();
        let listing_ids: Vec<String> = rows
            .into_iter()
            .map(|h| h.listing_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let works = self.works_of_listings(&listing_ids).await?;
        Ok((works, next))
    }

    /// The works of holdings added at or after `since`, a page at a time in
    /// `(created_at, id)` order, for the fill loop's pass over new holdings.
    ///
    /// # Arguments
    ///
    /// * `since` - The earliest `created_at` read.
    /// * `after` - The last `(created_at, id)` of the previous page, if any.
    /// * `limit` - Most holdings read.
    ///
    /// # Returns
    ///
    /// The works of the page's holdings, and the key to read after (`None`
    /// once the holdings are read).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_held_since(
        &self,
        since: DateTime<Utc>,
        after: Option<&(String, String)>,
        limit: u64,
    ) -> Result<(Vec<String>, Option<(String, String)>)> {
        let mut select = super::holdings::find_holdings()
            .filter(holdings::Column::CreatedAt.gte(since.to_rfc3339()));
        if let Some((created, id)) = after {
            select = select.filter(
                Condition::any()
                    .add(holdings::Column::CreatedAt.gt(created.as_str()))
                    .add(
                        Condition::all()
                            .add(holdings::Column::CreatedAt.eq(created.as_str()))
                            .add(holdings::Column::Id.gt(id.as_str())),
                    ),
            );
        }
        let rows = read_keyset_limit(
            self,
            select,
            &[holdings::Column::CreatedAt, holdings::Column::Id],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        let next = (u64::try_from(rows.len()).unwrap_or(u64::MAX) >= limit)
            .then(|| rows.last().map(|h| (h.created_at.clone(), h.id.clone())))
            .flatten();
        let listing_ids: Vec<String> = rows
            .into_iter()
            .map(|h| h.listing_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let works = self.works_of_listings(&listing_ids).await?;
        Ok((works, next))
    }

    /// The works of `listing_ids`, through their editions and expressions.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_of_listings(&self, listing_ids: &[String]) -> Result<Vec<String>> {
        let edition_ids: Vec<String> =
            find_chunked::<store_listings::Entity, _>(self, listing_ids, |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|l| l.edition_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let expression_ids: Vec<String> =
            find_chunked::<editions::Entity, _>(self, &edition_ids, |chunk| {
                editions::Entity::find().filter(editions::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| e.expression_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(
            find_chunked::<expressions::Entity, _>(self, &expression_ids, |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| e.work_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        )
    }

    /// The works of the library's open wishes, at most `limit` of them.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wished_works(&self, limit: u64) -> Result<Vec<String>> {
        let rows = read_keyset_limit(
            self,
            title_requests::Entity::find()
                .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str())),
            &[title_requests::Column::Id],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| r.work_id)
            .filter(|w| !w.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect())
    }

    /// The store ids of `scheme` due for listing: never listed, or last
    /// listed before `stale_before`; oldest wanted first.
    ///
    /// # Arguments
    ///
    /// * `scheme` - The store's plugin key.
    /// * `kinds` - The kinds the store lists.
    /// * `stale_before` - Listings older than this are due again.
    /// * `limit` - Most targets returned.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn due_store_entities(
        &self,
        scheme: &str,
        kinds: &[StoreEntityKindKey],
        stale_before: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<FillTarget>> {
        if kinds.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let select = store_entities::Entity::find()
            .filter(store_entities::Column::Scheme.eq(scheme))
            .filter(store_entities::Column::Kind.is_in(kinds.iter().map(|k| k.as_str())))
            .filter(
                awaits_listing()
                    .add(store_entities::Column::FilledAt.lt(stale_before.to_rfc3339())),
            );
        let rows = read_keyset_limit(
            self,
            select,
            &[
                store_entities::Column::WantedAt,
                store_entities::Column::Kind,
                store_entities::Column::Marketplace,
                store_entities::Column::Value,
            ],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        let mut targets: Vec<FillTarget> = rows
            .into_iter()
            .filter_map(|row| {
                let kind = StoreEntityKindKey::parse(&row.kind)?;
                Some(FillTarget {
                    key: StoreEntityKey {
                        kind,
                        scheme: row.scheme,
                        marketplace: row.marketplace,
                        value: row.value,
                    },
                    name: None,
                    listing_id: None,
                })
            })
            .collect();
        self.name_targets(&mut targets).await?;
        Ok(targets)
    }

    /// Fills each target's [`FillTarget::name`] from the series or person
    /// its store id names.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn name_targets(&self, targets: &mut [FillTarget]) -> Result<()> {
        let mut series_of: BTreeMap<(String, String, String), String> = BTreeMap::new();
        let mut person_of: BTreeMap<(String, String, String), String> = BTreeMap::new();
        for target in targets.iter() {
            let k = &target.key;
            let triple = (k.scheme.clone(), k.marketplace.clone(), k.value.clone());
            match k.kind {
                StoreEntityKindKey::Series => {
                    if let Some(row) = series_identifiers::Entity::find_by_id(triple.clone())
                        .one(&self.db)
                        .await
                        .map_err(LibraryError::from_db_err)?
                    {
                        series_of.insert(triple, row.series_id);
                    }
                }
                StoreEntityKindKey::Contributor => {
                    if let Some(row) = contributor_identifiers::Entity::find_by_id(triple.clone())
                        .one(&self.db)
                        .await
                        .map_err(LibraryError::from_db_err)?
                    {
                        person_of.insert(triple, row.contributor_id);
                    }
                }
                StoreEntityKindKey::Related => {}
            }
        }
        self.name_related_targets(targets).await?;
        let series_ids: Vec<String> = series_of.values().cloned().collect();
        let series_names: BTreeMap<String, String> =
            find_chunked::<series::Entity, _>(self, &series_ids, |chunk| {
                series::Entity::find().filter(series::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect();
        let person_ids: Vec<String> = person_of.values().cloned().collect();
        let person_names: BTreeMap<String, String> =
            find_chunked::<contributors::Entity, _>(self, &person_ids, |chunk| {
                contributors::Entity::find()
                    .filter(contributors::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|c| (c.id, c.name))
            .collect();
        for target in targets.iter_mut() {
            let k = &target.key;
            let triple = (k.scheme.clone(), k.marketplace.clone(), k.value.clone());
            target.name = match k.kind {
                StoreEntityKindKey::Series => series_of
                    .get(&triple)
                    .and_then(|id| series_names.get(id))
                    .cloned(),
                StoreEntityKindKey::Contributor => person_of
                    .get(&triple)
                    .and_then(|id| person_names.get(id))
                    .cloned(),
                StoreEntityKindKey::Related => continue,
            };
        }
        Ok(())
    }

    /// The `related` keys of the pool listings of `work_ids` that someone
    /// holds or an open wish names: one per store listing (its plugin key,
    /// marketplace and product id).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn related_keys_for_works(&self, work_ids: &[String]) -> Result<Vec<StoreEntityKey>> {
        let expression_ids: Vec<String> =
            find_chunked_paged(self, work_ids, &[expressions::Column::Id], |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| e.id)
            .collect();
        let edition_ids: Vec<String> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |chunk| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| e.id)
            .collect();
        let mut listings =
            find_chunked_paged(self, &edition_ids, &[store_listings::Column::Id], |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(chunk.iter().cloned()))
            })
            .await?;
        let listing_ids: Vec<String> = listings.iter().map(|l| l.id.clone()).collect();
        let mut wanted: BTreeSet<String> =
            find_chunked_paged(self, &listing_ids, &[holdings::Column::Id], |chunk| {
                super::holdings::find_holdings()
                    .filter(holdings::Column::ListingId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|h| h.listing_id)
            .collect();
        // An open wish for one of the works names the listings it wants in
        // its sources, read from the wish itself: a wish may name a listing
        // of another work than its own (two pooled listings it was made
        // from that resolved apart).
        let open: Vec<i64> =
            find_chunked_paged(self, work_ids, &[title_requests::Column::Id], |chunk| {
                title_requests::Entity::find()
                    .filter(title_requests::Column::WorkId.is_in(chunk.iter().cloned()))
                    .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            })
            .await?
            .into_iter()
            .map(|r| r.id)
            .collect();
        let wished: BTreeSet<String> =
            find_chunked_paged_by(self, &open, &[title_request_sources::Column::Id], |chunk| {
                title_request_sources::Entity::find().filter(
                    title_request_sources::Column::TitleRequestId.is_in(chunk.iter().copied()),
                )
            })
            .await?
            .into_iter()
            .filter_map(|s| s.listing_id)
            .collect();
        let elsewhere: Vec<String> = wished
            .iter()
            .filter(|id| !listing_ids.contains(id))
            .cloned()
            .collect();
        listings.extend(
            find_chunked_paged(self, &elsewhere, &[store_listings::Column::Id], |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?,
        );
        wanted.extend(wished);
        Ok(listings
            .into_iter()
            .filter(|l| wanted.contains(&l.id))
            .map(|l| StoreEntityKey {
                kind: StoreEntityKindKey::Related,
                scheme: l.plugin_key,
                marketplace: l.marketplace,
                value: l.product_id,
            })
            .collect())
    }

    /// Fills each related target's [`FillTarget::listing_id`] and
    /// [`FillTarget::name`] from the pool listing its store id names.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn name_related_targets(&self, targets: &mut [FillTarget]) -> Result<()> {
        for target in targets
            .iter_mut()
            .filter(|t| t.key.kind == StoreEntityKindKey::Related)
        {
            let k = &target.key;
            let listing = store_listings::Entity::find()
                .filter(store_listings::Column::PluginKey.eq(k.scheme.as_str()))
                .filter(store_listings::Column::Marketplace.eq(k.marketplace.as_str()))
                .filter(store_listings::Column::ProductId.eq(k.value.as_str()))
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            // A listing no one holds or wishes for any more is not filled:
            // the target carries no listing, and the fill drops its row.
            if let Some(listing) = listing {
                if self.listing_is_wanted(&listing.id).await? {
                    target.name = Some(listing.title);
                    target.listing_id = Some(listing.id);
                }
            }
        }
        Ok(())
    }

    /// Whether someone holds the pool listing `listing_id`, or an open wish
    /// names it as a source.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn listing_is_wanted(&self, listing_id: &str) -> Result<bool> {
        let held = super::holdings::find_holdings()
            .filter(holdings::Column::ListingId.eq(listing_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        if held.is_some() {
            return Ok(true);
        }
        let request_ids: Vec<i64> = find_chunked_paged(
            self,
            &[listing_id.to_string()],
            &[title_request_sources::Column::Id],
            |chunk| {
                title_request_sources::Entity::find()
                    .filter(title_request_sources::Column::ListingId.is_in(chunk.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|s| s.title_request_id)
        .collect();
        let open = super::library_model::find_chunked_paged_by(
            self,
            &request_ids,
            &[title_requests::Column::Id],
            |chunk| {
                title_requests::Entity::find()
                    .filter(title_requests::Column::Id.is_in(chunk.iter().copied()))
                    .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
            },
        )
        .await?;
        Ok(!open.is_empty())
    }

    /// Drops one store id from the fill queue: a related target whose
    /// listing no one holds or wishes for. A later holding or wish queues
    /// it again, due at once.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn forget_store_entity(&self, key: &StoreEntityKey) -> Result<()> {
        store_entities::Entity::delete_many()
            .filter(store_entities::Column::Kind.eq(key.kind.as_str()))
            .filter(store_entities::Column::Scheme.eq(key.scheme.as_str()))
            .filter(store_entities::Column::Marketplace.eq(key.marketplace.as_str()))
            .filter(store_entities::Column::Value.eq(key.value.as_str()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(())
    }

    /// Replaces the `kind` relations of one listing with `to_listing_ids`,
    /// in the store's order, in one atomic batch.
    ///
    /// # Arguments
    ///
    /// * `from_listing_id` - The listing the store related titles to.
    /// * `kind` - The relation (`related`).
    /// * `to_listing_ids` - The related listings, best first; the listing
    ///   itself and repeats are skipped.
    /// * `now` - When the store was read.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_listing_relations(
        &self,
        from_listing_id: &str,
        kind: RelationKind,
        to_listing_ids: &[String],
        now: DateTime<Utc>,
    ) -> Result<()> {
        let stamp = now.to_rfc3339();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let ordered: Vec<&str> = to_listing_ids
            .iter()
            .map(String::as_str)
            .filter(|id| *id != from_listing_id && seen.insert(id))
            .collect();
        let mut statements = vec![batch::exec(
            "DELETE FROM listing_relations WHERE from_listing_id = ? AND kind = ?",
            vec![batch::text(from_listing_id), batch::text(kind.as_str())],
        )];
        // Five binds per row; each insert is as wide as the backend's binds
        // and statement size admit, so a store's related list usually
        // writes in one statement.
        let insert = |offset: i64, chunk: &[&str]| {
            let mut sql = String::from(
                "INSERT INTO listing_relations \
                 (from_listing_id, kind, to_listing_id, rank, observed_at) VALUES ",
            );
            let mut binds = Vec::new();
            for (i, (rank, to)) in (offset..).zip(chunk).enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                sql.push_str("(?, ?, ?, ?, ?)");
                binds.push(batch::text(from_listing_id));
                binds.push(batch::text(kind.as_str()));
                binds.push(batch::text(to));
                binds.push(batch::int(rank));
                binds.push(batch::text(&stamp));
            }
            batch::exec(&sql, binds)
        };
        let mut offset = 0_i64;
        for chunk in
            super::holdings::fitting_chunks(&ordered, self.wide_lookup_chunk() / 5, |part| {
                self.admits_statement(&insert(offset, part))
            })
        {
            statements.push(insert(offset, chunk));
            offset = offset.saturating_add(i64::try_from(chunk.len()).unwrap_or(i64::MAX));
        }
        let operation_id = format!("listing-relations-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The `kind` relations of `from_listing_ids` read since `fresh_since`,
    /// each listing's in the store's order.
    ///
    /// # Returns
    ///
    /// For each listing with relations, its related listing ids, best
    /// first. A listing whose relations are older than `fresh_since`, or
    /// that has none, is absent.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn listing_relations_from(
        &self,
        from_listing_ids: &[String],
        kind: RelationKind,
        fresh_since: DateTime<Utc>,
    ) -> Result<BTreeMap<String, Vec<String>>> {
        let stamp = fresh_since.to_rfc3339();
        let rows = find_chunked_paged(
            self,
            from_listing_ids,
            &[
                listing_relations::Column::FromListingId,
                listing_relations::Column::Kind,
                listing_relations::Column::ToListingId,
            ],
            |chunk| {
                listing_relations::Entity::find()
                    .filter(listing_relations::Column::FromListingId.is_in(chunk.iter().cloned()))
                    .filter(listing_relations::Column::Kind.eq(kind.as_str()))
                    .filter(listing_relations::Column::ObservedAt.gte(stamp.clone()))
            },
        )
        .await?;
        let mut ranked: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
        for row in rows {
            ranked
                .entry(row.from_listing_id)
                .or_default()
                .push((row.rank, row.to_listing_id));
        }
        Ok(ranked
            .into_iter()
            .map(|(from, mut to)| {
                to.sort();
                (from, to.into_iter().map(|(_, id)| id).collect())
            })
            .collect())
    }

    /// Moves a store id to the back of the fill queue, as if wanted at
    /// `now`, after its listing failed, so ids behind it are not starved
    /// by one that keeps failing. It stays due, and keeps the text of its
    /// last listing. An unknown id is unchanged.
    ///
    /// # Arguments
    ///
    /// * `key` - The store id.
    /// * `now` - The time it now counts as wanted.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn defer_store_entity(&self, key: &StoreEntityKey, now: DateTime<Utc>) -> Result<()> {
        store_entities::Entity::update_many()
            .col_expr(
                store_entities::Column::WantedAt,
                sea_orm::sea_query::Expr::value(now.to_rfc3339()),
            )
            .filter(store_entities::Column::Kind.eq(key.kind.as_str()))
            .filter(store_entities::Column::Scheme.eq(key.scheme.as_str()))
            .filter(store_entities::Column::Marketplace.eq(key.marketplace.as_str()))
            .filter(store_entities::Column::Value.eq(key.value.as_str()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(())
    }

    /// Records one listing of a store id: what the store said and when.
    ///
    /// A store that finds the id but gives no description or picture keeps
    /// the ones it gave before: a store plugin may fetch them apart from the
    /// books, and leaves them out when only that request fails.
    ///
    /// # Arguments
    ///
    /// * `key` - The store id.
    /// * `profile` - What the store's first page said.
    /// * `now` - When it was listed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_store_entity_fill(
        &self,
        key: &StoreEntityKey,
        profile: &StoreEntityProfile,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let stamp = now.to_rfc3339();
        // Store text wider than the session's cells could be written but
        // never read back, which would refuse every later read of the row
        // (and of the due list): prose is cut to fit, a link too wide is
        // dropped.
        let room = cell_room(self.db_capabilities().max_cell_bytes);
        let description = prose_fit(profile.description.as_deref(), room);
        let image_url = token_fit(profile.image_url.as_deref(), room);
        let mut replaced = vec![
            store_entities::Column::Name,
            store_entities::Column::PageUrl,
            store_entities::Column::BookCount,
            store_entities::Column::Found,
            store_entities::Column::FilledAt,
        ];
        if description.is_some() || !profile.found {
            replaced.push(store_entities::Column::Description);
        }
        if image_url.is_some() || !profile.found {
            replaced.push(store_entities::Column::ImageUrl);
        }
        store_entities::Entity::insert(store_entities::ActiveModel {
            kind: Set(key.kind.as_str().to_string()),
            scheme: Set(key.scheme.clone()),
            marketplace: Set(key.marketplace.clone()),
            value: Set(key.value.clone()),
            name: Set(prose_fit(profile.name.as_deref(), room)),
            description: Set(description),
            image_url: Set(image_url),
            page_url: Set(token_fit(profile.page_url.as_deref(), room)),
            book_count: Set(profile.book_count.map(i64::from)),
            found: Set(i64::from(profile.found)),
            wanted_at: Set(stamp.clone()),
            filled_at: Set(Some(stamp)),
        })
        .on_conflict(
            OnConflict::columns([
                store_entities::Column::Kind,
                store_entities::Column::Scheme,
                store_entities::Column::Marketplace,
                store_entities::Column::Value,
            ])
            .update_columns(replaced)
            .to_owned(),
        )
        .exec_without_returning(&self.db)
        .await
        .map_err(LibraryError::from_db_err)?;
        Ok(())
    }

    /// The stored profile of one store id, if it was ever listed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_entity_profile(
        &self,
        key: &StoreEntityKey,
    ) -> Result<Option<StoreEntityProfile>> {
        let row = store_entities::Entity::find_by_id((
            key.kind.as_str().to_string(),
            key.scheme.clone(),
            key.marketplace.clone(),
            key.value.clone(),
        ))
        .one(&self.db)
        .await
        .map_err(LibraryError::from_db_err)?;
        Ok(row
            .filter(|r| r.filled_at.is_some())
            .map(|r| StoreEntityProfile {
                found: r.found != 0,
                name: r.name,
                description: r.description,
                image_url: r.image_url,
                page_url: r.page_url,
                book_count: r.book_count.and_then(|n| u32::try_from(n).ok()),
            }))
    }

    /// Listing calls the fill job made to `scheme` on `day`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn catalog_fill_calls_on(&self, scheme: &str, day: &str) -> Result<u64> {
        let row = catalog_fill_calls::Entity::find_by_id((scheme.to_string(), day.to_string()))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(row.map_or(0, |r| u64::try_from(r.calls).unwrap_or(0)))
    }

    /// Adds `calls` to `scheme`'s count for `day`, and drops the counts of
    /// earlier days.
    ///
    /// One fill job runs per store at a time, so the count is read and
    /// written without a race between its own calls.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn add_catalog_fill_calls(&self, scheme: &str, day: &str, calls: u64) -> Result<()> {
        if calls == 0 {
            return Ok(());
        }
        let total = self
            .catalog_fill_calls_on(scheme, day)
            .await?
            .saturating_add(calls);
        catalog_fill_calls::Entity::insert(catalog_fill_calls::ActiveModel {
            scheme: Set(scheme.to_string()),
            day: Set(day.to_string()),
            calls: Set(i64::try_from(total).unwrap_or(i64::MAX)),
        })
        .on_conflict(
            OnConflict::columns([
                catalog_fill_calls::Column::Scheme,
                catalog_fill_calls::Column::Day,
            ])
            .update_column(catalog_fill_calls::Column::Calls)
            .to_owned(),
        )
        .exec_without_returning(&self.db)
        .await
        .map_err(LibraryError::from_db_err)?;
        catalog_fill_calls::Entity::delete_many()
            .filter(catalog_fill_calls::Column::Scheme.eq(scheme))
            .filter(catalog_fill_calls::Column::Day.lt(day))
            .exec(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(())
    }
}

impl LibraryStore {
    /// Whether a listing reports a series or contributor store id that its
    /// work's rows do not carry yet.
    ///
    /// A listing first recorded without store ids and then with them plans
    /// no bibliographic change, so the caller asks this before treating its
    /// identity as settled. A store id counts as carried when the series it
    /// names holds `work_id`, or the contributor it names is credited on
    /// `work_id` or one of its expressions.
    ///
    /// # Arguments
    ///
    /// * `listing` - The listing being linked.
    /// * `work_id` - The work its credits and series entries are on.
    ///
    /// # Returns
    ///
    /// `true` when any reported store id is missing or names an entity the
    /// work is not linked to; `false` when the listing reports none.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    #[doc(hidden)]
    pub async fn store_ids_unreconciled(
        &self,
        listing: &bookclerk_resolve::Listing,
        work_id: &str,
    ) -> Result<bool> {
        let scheme = listing.key.plugin_key.as_str();
        let marketplace = listing.key.marketplace.as_str();
        let series_values: Vec<String> = listing
            .series
            .iter()
            .filter_map(|e| e.store_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let people_values: Vec<String> = listing
            .credits
            .iter()
            .filter_map(|c| c.store_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if series_values.is_empty() && people_values.is_empty() {
            return Ok(false);
        }
        if !series_values.is_empty() {
            let named = find_chunked_paged(
                self,
                &series_values,
                &[
                    series_identifiers::Column::Scheme,
                    series_identifiers::Column::Marketplace,
                    series_identifiers::Column::Value,
                ],
                |chunk| {
                    series_identifiers::Entity::find()
                        .filter(series_identifiers::Column::Scheme.eq(scheme))
                        .filter(series_identifiers::Column::Marketplace.eq(marketplace))
                        .filter(series_identifiers::Column::Value.is_in(chunk.iter().cloned()))
                },
            )
            .await?;
            if named.len() < series_values.len() {
                return Ok(true);
            }
            let series_ids: Vec<String> = named
                .into_iter()
                .map(|row| row.series_id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let held: BTreeSet<String> = find_chunked_paged(
                self,
                &series_ids,
                &[
                    series_entries::Column::SeriesId,
                    series_entries::Column::WorkId,
                    series_entries::Column::Language,
                ],
                |chunk| {
                    series_entries::Entity::find()
                        .filter(series_entries::Column::WorkId.eq(work_id))
                        .filter(series_entries::Column::SeriesId.is_in(chunk.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| row.series_id)
            .collect();
            if series_ids.iter().any(|id| !held.contains(id)) {
                return Ok(true);
            }
        }
        if people_values.is_empty() {
            return Ok(false);
        }
        let named = find_chunked_paged(
            self,
            &people_values,
            &[
                contributor_identifiers::Column::Scheme,
                contributor_identifiers::Column::Marketplace,
                contributor_identifiers::Column::Value,
            ],
            |chunk| {
                contributor_identifiers::Entity::find()
                    .filter(contributor_identifiers::Column::Scheme.eq(scheme))
                    .filter(contributor_identifiers::Column::Marketplace.eq(marketplace))
                    .filter(contributor_identifiers::Column::Value.is_in(chunk.iter().cloned()))
            },
        )
        .await?;
        if named.len() < people_values.len() {
            return Ok(true);
        }
        let people: Vec<String> = named
            .into_iter()
            .map(|row| row.contributor_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut targets: Vec<String> = find_chunked_paged(
            self,
            &[work_id.to_string()],
            &[expressions::Column::Id],
            |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(chunk.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect();
        targets.push(work_id.to_string());
        // One person at a time, so only the targets are chunked.
        for person in &people {
            let credits = find_chunked_paged(
                self,
                &targets,
                &[
                    credits::Column::TargetKind,
                    credits::Column::TargetId,
                    credits::Column::ContributorId,
                    credits::Column::Role,
                ],
                |chunk| {
                    credits::Entity::find()
                        .filter(credits::Column::ContributorId.eq(person.as_str()))
                        .filter(credits::Column::TargetId.is_in(chunk.iter().cloned()))
                },
            )
            .await?;
            if credits.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
