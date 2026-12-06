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

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_storefront::EntityKind;
use chrono::{DateTime, Utc};
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, Set};

use super::keyset::{read_keyset, read_keyset_limit, KeyOrder};
use super::library_model::find_chunked;
use super::LibraryStore;
use crate::entities::{
    catalog_fill_calls, contributor_identifiers, contributors, credits, editions, expressions,
    holdings, series, series_entries, series_identifiers, store_entities, store_listings,
    title_requests,
};
use crate::error::{LibraryError, Result};
use crate::RequestStatus;

/// Credit roles whose people get pages (and so get listed).
const LISTED_ROLES: [&str; 2] = ["author", "narrator"];

/// One store id of a series or person.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StoreEntityKey {
    /// Series or contributor.
    pub kind: StoreEntityKindKey,
    /// The store's plugin key.
    pub scheme: String,
    /// Lower-cased marketplace; empty when the store's ids have none.
    pub marketplace: String,
    /// The store's id.
    pub value: String,
}

/// [`EntityKind`] in a form that orders, for [`StoreEntityKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StoreEntityKindKey {
    /// A series.
    Series,
    /// A contributor.
    Contributor,
}

impl From<StoreEntityKindKey> for EntityKind {
    fn from(kind: StoreEntityKindKey) -> Self {
        match kind {
            StoreEntityKindKey::Series => Self::Series,
            StoreEntityKindKey::Contributor => Self::Contributor,
        }
    }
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
    /// Stored spelling (`series`, `contributor`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        EntityKind::from(self).as_str()
    }
}

/// A store id due for listing, with the library's name for its entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillTarget {
    /// The store id.
    pub key: StoreEntityKey,
    /// The name of the series or person the id names in the library, a hint
    /// for stores that list people by a name search.
    pub name: Option<String>,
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

        let entries = read_many(
            self,
            work_ids,
            &[
                series_entries::Column::SeriesId,
                series_entries::Column::WorkId,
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
        for id in read_many(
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
            read_many(self, work_ids, &[expressions::Column::Id], |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|e| e.id)
            .collect();
        let mut people: BTreeSet<String> = BTreeSet::new();
        for (kind, targets) in [("work", work_ids), ("expression", &expression_ids[..])] {
            for credit in read_many(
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
        for id in read_many(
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

        let schemes: BTreeSet<String> = keys.iter().map(|k| k.scheme.clone()).collect();
        let keys: Vec<StoreEntityKey> = keys.into_iter().collect();
        let wanted_at = now.to_rfc3339();
        // Six binds per row (the profile columns stay unset, so NULL); the
        // chunk keeps each insert within the backend's bind limit.
        for chunk in keys.chunks((self.lookup_chunk() / 6).max(1)) {
            let rows = chunk.iter().map(|k| store_entities::ActiveModel {
                kind: Set(k.kind.as_str().to_string()),
                scheme: Set(k.scheme.clone()),
                marketplace: Set(k.marketplace.clone()),
                value: Set(k.value.clone()),
                found: Set(1),
                wanted_at: Set(wanted_at.clone()),
                ..Default::default()
            });
            store_entities::Entity::insert_many(rows)
                .on_conflict(
                    OnConflict::columns([
                        store_entities::Column::Kind,
                        store_entities::Column::Scheme,
                        store_entities::Column::Marketplace,
                        store_entities::Column::Value,
                    ])
                    .do_nothing()
                    .to_owned(),
                )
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
        let mut select = holdings::Entity::find();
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
        kinds: &[EntityKind],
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
                Condition::any()
                    .add(store_entities::Column::FilledAt.is_null())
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
                let kind = EntityKind::parse(&row.kind)?;
                Some(FillTarget {
                    key: StoreEntityKey {
                        kind: kind.into(),
                        scheme: row.scheme,
                        marketplace: row.marketplace,
                        value: row.value,
                    },
                    name: None,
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
            }
        }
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
            };
        }
        Ok(())
    }

    /// Moves a store id to the back of the fill queue, as if wanted at
    /// `now`, after its listing failed, so ids behind it are not starved
    /// by one that keeps failing. A listed or unknown id is unchanged.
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
        store_entities::Entity::insert(store_entities::ActiveModel {
            kind: Set(key.kind.as_str().to_string()),
            scheme: Set(key.scheme.clone()),
            marketplace: Set(key.marketplace.clone()),
            value: Set(key.value.clone()),
            name: Set(profile.name.clone()),
            description: Set(profile.description.clone()),
            image_url: Set(profile.image_url.clone()),
            page_url: Set(profile.page_url.clone()),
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
            .update_columns([
                store_entities::Column::Name,
                store_entities::Column::Description,
                store_entities::Column::ImageUrl,
                store_entities::Column::PageUrl,
                store_entities::Column::BookCount,
                store_entities::Column::Found,
                store_entities::Column::FilledAt,
            ])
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

/// Rows of `E` that `query` selects for `ids`, where one id may match many
/// rows: the ids are read in chunks within the bind limit, and each
/// chunk's rows in keyset pages by `key` within the result-row limit.
///
/// # Arguments
///
/// * `store` - The store to read.
/// * `ids` - The ids to look up.
/// * `key` - Columns unique together among the rows, all `NOT NULL`.
/// * `query` - The filtered, unordered select for one chunk of ids.
///
/// # Errors
///
/// Returns the database error.
async fn read_many<E, F>(
    store: &LibraryStore,
    ids: &[String],
    key: &[E::Column],
    query: F,
) -> Result<Vec<E::Model>>
where
    E: EntityTrait,
    F: Fn(&[String]) -> sea_orm::Select<E>,
{
    let mut rows = Vec::new();
    for chunk in ids.chunks(store.lookup_chunk().max(1)) {
        rows.extend(read_keyset(store, query(chunk), key).await?);
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "store_entities_tests.rs"]
mod tests;
