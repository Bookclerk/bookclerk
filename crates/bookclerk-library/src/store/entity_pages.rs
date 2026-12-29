//! What the series, author and narrator pages read, and the Library's
//! browse lists of them.
//!
//! A page names its series or person by the library's own id (`series.id`,
//! `contributors.id`). An id that a merge retired still opens the page of
//! the row it merged into ([`LibraryStore::resolve_series`],
//! [`LibraryStore::resolve_contributor`]). The page reads stored data only:
//! the entries or credits, the pool listings of their works
//! ([`LibraryStore::pool_listings_of_works`]) and what the stores said about
//! the series or person ([`EntityStoreText`]). When that text is older than
//! a week, the daemon wants the store ids listed again
//! ([`LibraryStore::refresh_store_entities`]) and the catalog fill job
//! brings the rest in. See `docs/internals/discovery.md`, *Series, author
//! and narrator pages*.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use sea_orm::sea_query::{Expr, OnConflict, Query, SelectStatement};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set};

use super::keyset::after_key;
use super::library_index::held_works_in_scope;
use super::library_model::find_chunked_paged;
use super::series_books::{entries_by_work, of_held_recordings};
use super::store_entities::{StoreEntityKey, StoreEntityKindKey, StoreEntityProfile};
use super::LibraryStore;
use crate::entities::{
    contributor_identifiers, contributors, credits, editions, entity_merges, expressions, holdings, series,
    series_entries, series_identifiers, store_entities, store_listings, title_requests,
};
use crate::error::{LibraryError, Result};
use crate::{RequestStatus, WorkFormat, WorkPageQuery, WorkScope};

/// What a contributor did in a work, as far as a page about them tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PersonRole {
    /// Credited as an author (a host, for a podcast).
    Author,
    /// Credited as a narrator.
    Narrator,
}

impl PersonRole {
    /// Both roles.
    pub const ALL: [Self; 2] = [Self::Author, Self::Narrator];

    /// The `credits.role` spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Author => "author",
            Self::Narrator => "narrator",
        }
    }

    /// The `credits.role` values a person in this role is credited under:
    /// an author is also a podcast's host, as the Library lists hosts
    /// among a work's authors.
    #[must_use]
    pub fn credit_roles(self) -> &'static [&'static str] {
        match self {
            Self::Author => &["author", "host"],
            Self::Narrator => &["narrator"],
        }
    }
}

/// What a Library browse list lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowseKind {
    /// The series of held works.
    Series,
    /// The people credited on held works in a role.
    Person(PersonRole),
}

/// A series or person by the library's id and name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntityRef {
    /// `series.id` or `contributors.id`.
    pub id: String,
    /// The name as the library keeps it.
    pub name: String,
}

/// What the stores said about a series or person, through the store ids
/// the library keeps for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntityStoreText {
    /// The store ids of the series or person.
    pub keys: Vec<StoreEntityKey>,
    /// The fullest listed profile: the first (by store id) with a
    /// description, else the first found at all; `None` when no store id
    /// was listed yet or none was found.
    pub profile: Option<StoreEntityProfile>,
    /// The store id `profile` was listed under; `None` without one.
    pub profile_key: Option<StoreEntityKey>,
    /// The first listed image, by store id, with the id it was listed
    /// under. It may be another store's than `profile`.
    pub image: Option<(StoreEntityKey, String)>,
    /// When the oldest of the ids was last listed; `None` when one never
    /// was (or there are no ids).
    pub oldest_fill: Option<DateTime<Utc>>,
}

/// One entry of a series, in reading order.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesEntryRow {
    /// The entry's work.
    pub work_id: String,
    /// The languages whose recordings of the work the series lists, each
    /// with the work's place there: translations can be numbered otherwise
    /// than the original. An empty language stands for every one.
    pub places: BTreeMap<String, SeriesPlace>,
}

/// Where in its series a work stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeriesPlace {
    /// The position as the stores give it (`1`, `2.5`, `Prequel`).
    pub position: Option<String>,
    /// That position as a number, when it reads as one.
    pub sort_position: Option<f64>,
}

impl SeriesEntryRow {
    /// Whether the series lists the recordings of the work in `language`.
    ///
    /// # Arguments
    ///
    /// * `language` - The recordings' language; `None` when it is unknown,
    ///   which every series may list.
    #[must_use]
    pub fn covers(&self, language: Option<&str>) -> bool {
        self.places.contains_key("")
            || language.is_none_or(|language| self.places.contains_key(language))
    }

    /// The work's place among the recordings in `language`.
    ///
    /// # Arguments
    ///
    /// * `language` - The recordings' language; `None` when it is unknown.
    ///
    /// # Returns
    ///
    /// The place the series gives it in that language, else in every
    /// language, else in the first (by code) that numbers it.
    #[must_use]
    pub fn place_in(&self, language: Option<&str>) -> SeriesPlace {
        let numbered = |place: &&SeriesPlace| place.position.is_some();
        language
            .and_then(|language| self.places.get(language))
            .filter(numbered)
            .or_else(|| self.places.get("").filter(numbered))
            .or_else(|| self.places.values().find(numbered))
            .cloned()
            .unwrap_or_default()
    }
}

/// What a series page reads.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPageRows {
    /// The series (the survivor, when the id asked for was merged).
    pub series: EntityRef,
    /// Its entries: by position, unnumbered ones last, then by work id.
    pub entries: Vec<SeriesEntryRow>,
    /// What the stores said about it.
    pub store: EntityStoreText,
}

/// What a person page reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonPageRows {
    /// The person (the survivor, when the id asked for was merged).
    pub person: EntityRef,
    /// The works credited to them (on the work, one of its recordings or one
    /// of its editions), by work id, each with what they did in it: an
    /// author who reads their own book has both roles in one work.
    pub works: BTreeMap<String, BTreeSet<PersonRole>>,
    /// What the stores said about them.
    pub store: EntityStoreText,
}

impl PersonPageRows {
    /// Every work's id, in id order.
    #[must_use]
    pub fn work_ids(&self) -> Vec<String> {
        self.works.keys().cloned().collect()
    }
}

/// The role a person is listed and compared in when only one fits: the one
/// with more works, author when both have as many.
///
/// # Arguments
///
/// * `works` - Their roles in each work.
#[must_use]
pub fn main_role<'a>(works: impl IntoIterator<Item = &'a BTreeSet<PersonRole>>) -> PersonRole {
    let (mut wrote, mut read) = (0_usize, 0_usize);
    for roles in works {
        wrote += usize::from(roles.contains(&PersonRole::Author));
        read += usize::from(roles.contains(&PersonRole::Narrator));
    }
    if read > wrote {
        PersonRole::Narrator
    } else {
        PersonRole::Author
    }
}

/// Longest browse cursor token accepted, in bytes.
pub const MAX_BROWSE_CURSOR_BYTES: usize = 2048;

/// Longest field of a browse cursor accepted, in bytes.
pub const MAX_BROWSE_CURSOR_FIELD_BYTES: usize = 1024;

/// Where a browse list's next page starts: the last row's name key and id.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityBrowseCursor {
    /// `name_key` of the last row read; absent when it is too long for a
    /// token or hidden from the caller, and then read again from the row
    /// `id` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_key: Option<String>,
    /// Its id.
    pub id: String,
}

impl EntityBrowseCursor {
    /// The cursor after the row `id` whose name key is `name_key`.
    ///
    /// A name key longer than a cursor field may be, or one whose token
    /// would pass [`MAX_BROWSE_CURSOR_BYTES`], is left out, so every cursor
    /// a page hands out decodes again.
    #[must_use]
    pub fn after(name_key: &str, id: &str) -> Self {
        let full = Self {
            name_key: Some(name_key.to_string()),
            id: id.to_string(),
        };
        if name_key.len() <= MAX_BROWSE_CURSOR_FIELD_BYTES
            && !name_key.contains('\0')
            && full.encode().len() <= MAX_BROWSE_CURSOR_BYTES
        {
            full
        } else {
            Self {
                name_key: None,
                id: id.to_string(),
            }
        }
    }

    /// The opaque token a browse page carries as `next_cursor`.
    #[must_use]
    pub fn encode(&self) -> String {
        use base64::Engine as _;
        // Serializing a struct of strings cannot fail.
        let json = serde_json::to_vec(self).unwrap_or_default();
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
    }

    /// Reads a token made by [`Self::encode`], as the `cursor` query
    /// parameter of a Library browse list sends it back.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the token is not one: longer than
    /// [`MAX_BROWSE_CURSOR_BYTES`], not unpadded base64url, not a JSON
    /// object with exactly `id` and at most `name_key` besides, or a field
    /// longer than
    /// [`MAX_BROWSE_CURSOR_FIELD_BYTES`] or holding U+0000.
    pub fn decode(token: &str) -> Result<Self> {
        use base64::Engine as _;
        let invalid = || LibraryError::Invalid("invalid page cursor".into());
        if token.len() > MAX_BROWSE_CURSOR_BYTES {
            return Err(invalid());
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(token.as_bytes())
            .map_err(|_| invalid())?;
        // A struct also reads from a JSON array; a cursor is only ever the
        // object `encode` writes.
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err(invalid());
        }
        let cursor: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        // SQL-v1 refuses U+0000 in a bound text value.
        let bad = |f: &str| f.len() > MAX_BROWSE_CURSOR_FIELD_BYTES || f.contains('\0');
        if cursor.name_key.as_deref().is_some_and(bad) || bad(&cursor.id) {
            return Err(invalid());
        }
        Ok(cursor)
    }
}

/// Where the next page of the Library ordered or filtered by the caller's
/// taste starts.
///
/// Its token is an [`EntityBrowseCursor`]'s, with `position:page key` in
/// place of a name key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TastePageCursor {
    /// Id of the last work of the page before; the next page starts after
    /// it while it is still listed.
    pub after: String,
    /// How many works came before the next page, where that page starts
    /// when `after` is no longer listed.
    pub position: u64,
}

/// Why a token is no [`TastePageCursor`] of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TastePageCursorError {
    /// The token was not made by [`TastePageCursor::encode`].
    Invalid,
    /// The token belongs to a page with another key: another order, least
    /// match or filter.
    OtherPage,
}

impl TastePageCursor {
    /// The opaque token the page whose order and filters `key` names
    /// carries as `next_cursor`.
    ///
    /// # Arguments
    ///
    /// * `key` - Names the page's order and filters: a hash in hex, well
    ///   within a cursor field.
    #[must_use]
    pub fn encode(&self, key: &str) -> String {
        EntityBrowseCursor::after(&format!("{}:{key}", self.position), &self.after).encode()
    }

    /// Reads a token made by [`Self::encode`], as the `cursor` query
    /// parameter of `GET /api/library/works` sends it back.
    ///
    /// # Errors
    ///
    /// [`TastePageCursorError::Invalid`] when [`EntityBrowseCursor::decode`]
    /// refuses the token or what stands for its name key is not a position
    /// (a `u64` in decimal digits as written by [`Self::encode`]), a colon
    /// and a key; [`TastePageCursorError::OtherPage`] when that key is not
    /// `key`.
    pub fn decode(token: &str, key: &str) -> std::result::Result<Self, TastePageCursorError> {
        let invalid = TastePageCursorError::Invalid;
        let read = EntityBrowseCursor::decode(token).map_err(|_| invalid)?;
        let named = read.name_key.ok_or(invalid)?;
        let (digits, of) = named.split_once(':').ok_or(invalid)?;
        let position: u64 = digits.parse().map_err(|_| invalid)?;
        // A sign or leading zeros parse too, and `encode` writes neither.
        if position.to_string() != digits {
            return Err(invalid);
        }
        if of != key {
            return Err(TastePageCursorError::OtherPage);
        }
        Ok(Self {
            after: read.id,
            position,
        })
    }
}

/// One tile of a Library browse list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityBrowseRow {
    /// The series or person.
    pub entity: EntityRef,
    /// Held works (inside the scope) it names.
    pub works: u64,
    /// The ids of those works, in id order.
    pub work_ids: Vec<String>,
}

/// One page of a Library browse list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityBrowsePage {
    /// The tiles, by name.
    pub rows: Vec<EntityBrowseRow>,
    /// Where the next page starts; `None` on the last page.
    pub next: Option<EntityBrowseCursor>,
}

/// A series or person grouped with the works of a page that name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityWorks {
    /// The series or person.
    pub entity: EntityRef,
    /// The works, by id.
    pub work_ids: Vec<String>,
}

/// Credit levels a person is found at, from the work down.
const CREDIT_LEVELS: [&str; 3] = ["work", "expression", "edition"];

/// The rows ordered by reading position among the recordings in
/// `language`: numbered ones by number, then the rest; ties by work id.
pub(super) fn reading_order(
    a: &SeriesEntryRow,
    b: &SeriesEntryRow,
    language: Option<&str>,
) -> std::cmp::Ordering {
    match (
        a.place_in(language).sort_position,
        b.place_in(language).sort_position,
    ) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
    .then_with(|| a.work_id.cmp(&b.work_id))
}

impl LibraryStore {
    /// The `entity_merges` survivor of a retired id of `kind`, when one
    /// merged away.
    pub(super) async fn merge_survivor(&self, kind: &str, id: &str) -> Result<Option<String>> {
        Ok(entity_merges::Entity::find()
            .filter(entity_merges::Column::Kind.eq(kind))
            .filter(entity_merges::Column::LoserId.eq(id))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
            .map(|m| m.survivor_id))
    }

    /// The series an id names: its own row, or the row it merged into.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn resolve_series(&self, id: &str) -> Result<Option<EntityRef>> {
        let found = |row: Option<series::Model>| {
            row.map(|r| EntityRef {
                id: r.id,
                name: r.name,
            })
        };
        let own = series::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        if own.is_some() {
            return Ok(found(own));
        }
        let Some(survivor) = self.merge_survivor("series", id).await? else {
            return Ok(None);
        };
        Ok(found(
            series::Entity::find_by_id(survivor)
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?,
        ))
    }

    /// The person an id names: their own row, or the row it merged into.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn resolve_contributor(&self, id: &str) -> Result<Option<EntityRef>> {
        let found = |row: Option<contributors::Model>| {
            row.map(|r| EntityRef {
                id: r.id,
                name: r.name,
            })
        };
        let own = contributors::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        if own.is_some() {
            return Ok(found(own));
        }
        let Some(survivor) = self.merge_survivor("contributor", id).await? else {
            return Ok(None);
        };
        Ok(found(
            contributors::Entity::find_by_id(survivor)
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?,
        ))
    }

    /// What a series page reads, for the series `id` names.
    ///
    /// # Returns
    ///
    /// `None` when no series (and no merge) has the id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn series_page_rows(&self, id: &str) -> Result<Option<SeriesPageRows>> {
        let Some(series) = self.resolve_series(id).await? else {
            return Ok(None);
        };
        let one = [series.id.clone()];
        let entries = entries_by_work(
            find_chunked_paged(
                self,
                &one,
                &[
                    series_entries::Column::WorkId,
                    series_entries::Column::Language,
                ],
                |chunk| {
                    series_entries::Entity::find()
                        .filter(series_entries::Column::SeriesId.is_in(chunk.iter().cloned()))
                },
            )
            .await?,
        );
        let keys: Vec<StoreEntityKey> = find_chunked_paged(
            self,
            &one,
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
        .into_iter()
        .map(|i| StoreEntityKey {
            kind: StoreEntityKindKey::Series,
            scheme: i.scheme,
            marketplace: i.marketplace,
            value: i.value,
        })
        .collect();
        let store = self.entity_store_text(keys).await?;
        Ok(Some(SeriesPageRows {
            series,
            entries,
            store,
        }))
    }

    /// What a person page reads, for the person `id` names, in every role.
    ///
    /// # Returns
    ///
    /// `None` when no contributor (and no merge) has the id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_page_rows(
        &self,
        id: &str,
    ) -> Result<Option<PersonPageRows>> {
        let Some(person) = self.resolve_contributor(id).await? else {
            return Ok(None);
        };
        let one = [person.id.clone()];
        let credited = find_chunked_paged(
            self,
            &one,
            // The role too: somebody may have written and read one work.
            &[
                credits::Column::TargetKind,
                credits::Column::TargetId,
                credits::Column::Role,
            ],
            |chunk| {
                credits::Entity::find()
                    .filter(credits::Column::ContributorId.is_in(chunk.iter().cloned()))
                    .filter(credits::Column::Role.is_in(
                        PersonRole::ALL.iter().flat_map(|r| r.credit_roles().iter().copied()),
                    ))
                    .filter(credits::Column::TargetKind.is_in(CREDIT_LEVELS))
            },
        )
        .await?;
        let mut works: BTreeMap<String, BTreeSet<PersonRole>> = BTreeMap::new();
        for role in PersonRole::ALL {
            let targets = |level: &str| -> Vec<String> {
                credited
                    .iter()
                    .filter(|c| c.target_kind == level)
                    .filter(|c| role.credit_roles().contains(&c.role.as_str()))
                    .map(|c| c.target_id.clone())
                    .collect()
            };
            let (own, recordings, released) =
                (targets("work"), targets("expression"), targets("edition"));
            for work in self.works_of_targets(&own, &recordings, &released).await? {
                works.entry(work).or_default().insert(role);
            }
        }
        let keys: Vec<StoreEntityKey> = find_chunked_paged(
            self,
            &one,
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
        .into_iter()
        .map(|i| StoreEntityKey {
            kind: StoreEntityKindKey::Contributor,
            scheme: i.scheme,
            marketplace: i.marketplace,
            value: i.value,
        })
        .collect();
        let store = self.entity_store_text(keys).await?;
        Ok(Some(PersonPageRows {
            person,
            works,
            store,
        }))
    }

    /// The works of credit targets at each level.
    pub(super) async fn works_of_targets(
        &self,
        works: &[String],
        expression_ids: &[String],
        edition_ids: &[String],
    ) -> Result<BTreeSet<String>> {
        let mut out: BTreeSet<String> = works.iter().cloned().collect();
        let editions_of = self.editions_by_id(edition_ids).await?;
        let mut expression_ids: Vec<String> = expression_ids.to_vec();
        expression_ids.extend(editions_of.into_values().map(|e| e.expression_id));
        expression_ids.sort();
        expression_ids.dedup();
        out.extend(
            self.expressions_by_id(&expression_ids)
                .await?
                .into_values()
                .map(|x| x.work_id),
        );
        Ok(out)
    }

    /// The stored store text of `keys`.
    async fn entity_store_text(&self, keys: Vec<StoreEntityKey>) -> Result<EntityStoreText> {
        let mut profile: Option<StoreEntityProfile> = None;
        let mut profile_key: Option<StoreEntityKey> = None;
        let mut image: Option<(StoreEntityKey, String)> = None;
        let mut oldest: Option<Option<DateTime<Utc>>> = None;
        let mut keys = keys;
        keys.sort();
        for key in &keys {
            let row = store_entities::Entity::find_by_id((
                key.kind.as_str().to_string(),
                key.scheme.clone(),
                key.marketplace.clone(),
                key.value.clone(),
            ))
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
            let filled = row
                .as_ref()
                .and_then(|r| r.filled_at.as_deref())
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&Utc));
            oldest = Some(match oldest {
                None => filled,
                Some(None) => None,
                Some(Some(prev)) => filled.map(|f| f.min(prev)),
            });
            let Some(row) = row.filter(|r| r.filled_at.is_some() && r.found != 0) else {
                continue;
            };
            let listed = StoreEntityProfile {
                found: true,
                name: row.name,
                description: row.description,
                image_url: row.image_url,
                page_url: row.page_url,
                book_count: row.book_count.and_then(|n| u32::try_from(n).ok()),
            };
            if image.is_none() {
                image = listed.image_url.clone().map(|url| (key.clone(), url));
            }
            let better = match &profile {
                None => true,
                Some(current) => current.description.is_none() && listed.description.is_some(),
            };
            if better {
                profile = Some(listed);
                profile_key = Some(key.clone());
            }
        }
        Ok(EntityStoreText {
            keys,
            profile,
            profile_key,
            image,
            oldest_fill: oldest.flatten(),
        })
    }

    /// Wants `keys` listed again when they never were or were last listed
    /// before `stale_before`: a missing row is made, and a stale one is
    /// marked wanted after its last listing, so the store's next catalog
    /// fill lists it. The stored text stays readable until a fill replaces
    /// it, also when that fill fails.
    ///
    /// # Arguments
    ///
    /// * `keys` - Store ids of a series or person a page opened.
    /// * `now` - When they were wanted.
    /// * `stale_before` - Listings older than this are wanted again.
    ///
    /// # Returns
    ///
    /// The plugin keys of the stores with ids now due.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn refresh_store_entities(
        &self,
        keys: &[StoreEntityKey],
        now: DateTime<Utc>,
        stale_before: DateTime<Utc>,
    ) -> Result<BTreeSet<String>> {
        use sea_orm::sea_query::ExprTrait as _;
        let mut due = BTreeSet::new();
        let wanted_at = now.to_rfc3339();
        for key in keys {
            let id = (
                key.kind.as_str().to_string(),
                key.scheme.clone(),
                key.marketplace.clone(),
                key.value.clone(),
            );
            store_entities::Entity::insert(store_entities::ActiveModel {
                kind: Set(id.0.clone()),
                scheme: Set(id.1.clone()),
                marketplace: Set(id.2.clone()),
                value: Set(id.3.clone()),
                found: Set(1),
                wanted_at: Set(wanted_at.clone()),
                ..Default::default()
            })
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
            // A listing older than the cutoff is wanted again; a fresh one
            // (or one a concurrent fill just wrote) is not, and one wanted
            // already keeps its place in the queue.
            store_entities::Entity::update_many()
                .col_expr(
                    store_entities::Column::WantedAt,
                    Expr::value(wanted_at.clone()),
                )
                .filter(store_entities::Column::Kind.eq(id.0.clone()))
                .filter(store_entities::Column::Scheme.eq(id.1.clone()))
                .filter(store_entities::Column::Marketplace.eq(id.2.clone()))
                .filter(store_entities::Column::Value.eq(id.3.clone()))
                .filter(store_entities::Column::FilledAt.lt(stale_before.to_rfc3339()))
                .filter(
                    Expr::col(store_entities::Column::WantedAt)
                        .lte(Expr::col(store_entities::Column::FilledAt)),
                )
                .exec(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?;
            let waiting = store_entities::Entity::find()
                .filter(store_entities::Column::Kind.eq(id.0))
                .filter(store_entities::Column::Scheme.eq(id.1))
                .filter(store_entities::Column::Marketplace.eq(id.2))
                .filter(store_entities::Column::Value.eq(id.3))
                .filter(super::store_entities::awaits_listing())
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
                .is_some();
            if waiting {
                due.insert(key.scheme.clone());
            }
        }
        Ok(due)
    }

    /// The pool listings of each of `work_ids`: the listings of every
    /// edition of every recording of the work.
    ///
    /// # Returns
    ///
    /// Each work with listings, mapped to their ids (`store_listings.id`)
    /// in id order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn pool_listings_of_works(
        &self,
        work_ids: &[String],
    ) -> Result<BTreeMap<String, Vec<String>>> {
        let expressions_of: BTreeMap<String, String> =
            find_chunked_paged(self, work_ids, &[expressions::Column::Id], |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id, x.work_id))
            .collect();
        let expression_ids: Vec<String> = expressions_of.keys().cloned().collect();
        let editions_of: BTreeMap<String, String> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |chunk| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|e| {
                expressions_of
                    .get(&e.expression_id)
                    .map(|work| (e.id, work.clone()))
            })
            .collect();
        let edition_ids: Vec<String> = editions_of.keys().cloned().collect();
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for listing in
            find_chunked_paged(self, &edition_ids, &[store_listings::Column::Id], |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(chunk.iter().cloned()))
            })
            .await?
        {
            if let Some(work) = editions_of.get(&listing.edition_id) {
                out.entry(work.clone()).or_default().push(listing.id);
            }
        }
        for ids in out.values_mut() {
            ids.sort();
        }
        Ok(out)
    }

    /// The series of `work_ids`, each with the works of the list it has.
    ///
    /// A work shows the series of the recordings the library holds of it.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works.
    /// * `languages` - The languages the reader wants. Of a work the library
    ///   does not hold but knows in one of them, only the series of those
    ///   recordings are given. `None` gives the series of all of them.
    ///
    /// # Returns
    ///
    /// The series by name, then id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn series_of_works(
        &self,
        work_ids: &[String],
        languages: Option<&BTreeSet<String>>,
    ) -> Result<Vec<EntityWorks>> {
        let mut works_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for entry in self.series_rows_in(work_ids, languages).await? {
            works_of
                .entry(entry.series_id)
                .or_default()
                .insert(entry.work_id);
        }
        let ids: Vec<String> = works_of.keys().cloned().collect();
        let names: BTreeMap<String, String> =
            find_chunked_paged(self, &ids, &[series::Column::Id], |chunk| {
                series::Entity::find().filter(series::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect();
        Ok(named_groups(works_of, &names))
    }

    /// The people credited in `role` on `work_ids` (on the work, a
    /// recording or an edition), each with the works of the list they are
    /// credited on.
    ///
    /// # Returns
    ///
    /// The people by name, then id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn people_of_works(
        &self,
        work_ids: &[String],
        role: PersonRole,
    ) -> Result<Vec<EntityWorks>> {
        // Every recording and edition of the works, mapped to its work.
        let expressions_of: BTreeMap<String, String> =
            find_chunked_paged(self, work_ids, &[expressions::Column::Id], |chunk| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id, x.work_id))
            .collect();
        let expression_ids: Vec<String> = expressions_of.keys().cloned().collect();
        let editions_of: BTreeMap<String, String> =
            find_chunked_paged(self, &expression_ids, &[editions::Column::Id], |chunk| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|e| {
                expressions_of
                    .get(&e.expression_id)
                    .map(|work| (e.id, work.clone()))
            })
            .collect();
        let edition_ids: Vec<String> = editions_of.keys().cloned().collect();
        let mut works_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (level, targets) in [
            ("work", work_ids),
            ("expression", &expression_ids[..]),
            ("edition", &edition_ids[..]),
        ] {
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
                        .filter(credits::Column::TargetKind.eq(level))
                        .filter(credits::Column::TargetId.is_in(chunk.iter().cloned()))
                        .filter(credits::Column::Role.is_in(role.credit_roles().iter().copied()))
                },
            )
            .await?
            {
                let work = match level {
                    "work" => Some(credit.target_id.clone()),
                    "expression" => expressions_of.get(&credit.target_id).cloned(),
                    _ => editions_of.get(&credit.target_id).cloned(),
                };
                if let Some(work) = work {
                    works_of
                        .entry(credit.contributor_id)
                        .or_default()
                        .insert(work);
                }
            }
        }
        let ids: Vec<String> = works_of.keys().cloned().collect();
        let names: BTreeMap<String, String> =
            find_chunked_paged(self, &ids, &[contributors::Column::Id], |chunk| {
                contributors::Entity::find()
                    .filter(contributors::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|c| (c.id, c.name))
            .collect();
        Ok(named_groups(works_of, &names))
    }

    /// Every work of each of `series_ids`, held or not, in reading order.
    ///
    /// # Returns
    ///
    /// The works by series id; a series with none, or no such series, is
    /// left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_of_series(
        &self,
        series_ids: &[String],
    ) -> Result<BTreeMap<String, Vec<String>>> {
        let mut entries: BTreeMap<String, Vec<series_entries::Model>> = BTreeMap::new();
        for entry in find_chunked_paged(
            self,
            series_ids,
            &[
                series_entries::Column::SeriesId,
                series_entries::Column::WorkId,
                series_entries::Column::Language,
            ],
            |chunk| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::SeriesId.is_in(chunk.iter().cloned()))
            },
        )
        .await?
        {
            entries
                .entry(entry.series_id.clone())
                .or_default()
                .push(entry);
        }
        Ok(entries
            .into_iter()
            .map(|(id, rows)| {
                let works = entries_by_work(rows)
                    .into_iter()
                    .map(|entry| entry.work_id)
                    .collect();
                (id, works)
            })
            .collect())
    }

    /// Every work each of `person_ids` is credited on in `role` (on the
    /// work, a recording or an edition), held or not, in id order.
    ///
    /// # Returns
    ///
    /// The works by contributor id; a person with none is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_of_people(
        &self,
        person_ids: &[String],
        role: PersonRole,
    ) -> Result<BTreeMap<String, Vec<String>>> {
        let credited = find_chunked_paged(
            self,
            person_ids,
            &[
                credits::Column::TargetKind,
                credits::Column::TargetId,
                credits::Column::ContributorId,
                credits::Column::Role,
            ],
            |chunk| {
                credits::Entity::find()
                    .filter(credits::Column::ContributorId.is_in(chunk.iter().cloned()))
                    .filter(credits::Column::Role.is_in(role.credit_roles().iter().copied()))
                    .filter(credits::Column::TargetKind.is_in(CREDIT_LEVELS))
            },
        )
        .await?;
        let targets = |level: &str| -> Vec<String> {
            credited
                .iter()
                .filter(|credit| credit.target_kind == level)
                .map(|credit| credit.target_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        let editions_of = self.editions_by_id(&targets("edition")).await?;
        let mut expression_ids: BTreeSet<String> = targets("expression").into_iter().collect();
        expression_ids.extend(editions_of.values().map(|e| e.expression_id.clone()));
        let expression_ids: Vec<String> = expression_ids.into_iter().collect();
        let expressions_of = self.expressions_by_id(&expression_ids).await?;
        let mut works_of: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for credit in credited {
            let work = match credit.target_kind.as_str() {
                "work" => Some(credit.target_id),
                "expression" => expressions_of
                    .get(&credit.target_id)
                    .map(|x| x.work_id.clone()),
                _ => editions_of
                    .get(&credit.target_id)
                    .and_then(|e| expressions_of.get(&e.expression_id))
                    .map(|x| x.work_id.clone()),
            };
            if let Some(work) = work {
                works_of
                    .entry(credit.contributor_id)
                    .or_default()
                    .insert(work);
            }
        }
        Ok(works_of
            .into_iter()
            .map(|(id, works)| (id, works.into_iter().collect()))
            .collect())
    }

    /// The work each of `listing_ids` (`store_listings.id`) is a listing
    /// of, by listing id; one the pool no longer holds is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn work_by_listing(
        &self,
        listing_ids: &[String],
    ) -> Result<BTreeMap<String, String>> {
        let edition_of: BTreeMap<String, String> =
            find_chunked_paged(self, listing_ids, &[store_listings::Column::Id], |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|listing| (listing.id, listing.edition_id))
            .collect();
        let distinct = |ids: BTreeSet<String>| ids.into_iter().collect::<Vec<_>>();
        let editions_of = self
            .editions_by_id(&distinct(edition_of.values().cloned().collect()))
            .await?;
        let expressions_of = self
            .expressions_by_id(&distinct(
                editions_of
                    .values()
                    .map(|e| e.expression_id.clone())
                    .collect(),
            ))
            .await?;
        Ok(edition_of
            .into_iter()
            .filter_map(|(listing, edition)| {
                let expression = &editions_of.get(&edition)?.expression_id;
                Some((listing, expressions_of.get(expression)?.work_id.clone()))
            })
            .collect())
    }

    /// Which of `work_ids` an open wish of one wisher names, in one kind of
    /// recording.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works to look for.
    /// * `identity_id` - The wisher, as the wishlist routes key them: a
    ///   patron's identity, or `None` for the operator's own wishes.
    /// * `track` - Count only wishes this recording satisfies: a wish for
    ///   the same kind of recording, or one naming no edition (any
    ///   recording). `None` counts every wish.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wished_among(
        &self,
        work_ids: &[String],
        identity_id: Option<i64>,
        track: Option<&crate::RecordingTrack>,
    ) -> Result<BTreeSet<String>> {
        let wishes = find_chunked_paged(self, work_ids, &[title_requests::Column::Id], |chunk| {
            let select = title_requests::Entity::find()
                .filter(title_requests::Column::Status.eq(RequestStatus::Open.as_str()))
                .filter(title_requests::Column::WorkId.is_in(chunk.iter().cloned()));
            match identity_id {
                Some(id) => select.filter(title_requests::Column::IdentityId.eq(id)),
                None => select.filter(title_requests::Column::IdentityId.is_null()),
            }
        })
        .await?;
        let Some(track) = track else {
            return Ok(wishes.into_iter().map(|r| r.work_id).collect());
        };
        let editions: Vec<String> = wishes.iter().filter_map(|r| r.edition_id.clone()).collect();
        let tracks = self.wish_tracks(&editions).await?;
        Ok(wishes
            .into_iter()
            .filter(|r| {
                match r.edition_id.as_ref().map(|edition| tracks.get(edition)) {
                    // No edition, or one whose kind this version does not
                    // know: any recording answers it.
                    None | Some(None) => true,
                    Some(Some(wanted)) => wanted.accepts(track),
                }
            })
            .map(|r| r.work_id)
            .collect())
    }

    /// The name key of the series or person `id`, for a browse cursor that
    /// left it out.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when no such row exists (the cursor names
    /// nothing this list showed), or the database error.
    async fn browse_name_key(&self, kind: BrowseKind, id: &str) -> Result<String> {
        let key = match kind {
            BrowseKind::Series => series::Entity::find_by_id(id.to_string())
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
                .map(|s| s.name_key),
            BrowseKind::Person(_) => contributors::Entity::find_by_id(id.to_string())
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
                .map(|c| c.name_key),
        };
        key.ok_or_else(|| LibraryError::Invalid("invalid page cursor".into()))
    }

    /// One page of a Library browse list: the series, or the people in a
    /// role, of the held works inside `scope`, by name.
    ///
    /// # Arguments
    ///
    /// * `kind` - Series, authors or narrators.
    /// * `after` - The `next` of the previous page; `None` to start.
    /// * `limit` - Most tiles; at least 1, further capped at the database's
    ///   result-row limit.
    /// * `scope` - Count only the works inside this patron scope; `None`
    ///   for a caller who sees the whole library.
    /// * `format` - Count only the works the library has in this format.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when `after` left out its name key and
    /// names no row, or the database error.
    pub async fn library_entities_page(
        &self,
        kind: BrowseKind,
        after: Option<&EntityBrowseCursor>,
        limit: u64,
        scope: Option<&WorkScope>,
        format: Option<WorkFormat>,
    ) -> Result<EntityBrowsePage> {
        self.ensure_scope_keys(scope).await?;
        let cap = self.result_row_cap();
        let limit = limit.max(1).min(cap);
        let probe = limit.saturating_add(1).min(cap);
        let after = match after {
            Some(a) if a.name_key.is_none() => Some(EntityBrowseCursor {
                name_key: Some(self.browse_name_key(kind, &a.id).await?),
                id: a.id.clone(),
            }),
            other => other.cloned(),
        };
        let after = after.as_ref();
        let mut entities: Vec<(String, String, String)> = match kind {
            BrowseKind::Series => {
                let mut select = series::Entity::find()
                    .filter(series::Column::Id.in_subquery(series_of_held(scope, format)));
                if let Some(after) = after {
                    select = select.filter(after_key(
                        &[series::Column::NameKey, series::Column::Id],
                        &[
                            after.name_key.clone().unwrap_or_default().into(),
                            after.id.clone().into(),
                        ],
                    ));
                }
                select
                    .order_by_asc(series::Column::NameKey)
                    .order_by_asc(series::Column::Id)
                    .limit(probe)
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(|s| (s.id, s.name, s.name_key))
                    .collect()
            }
            BrowseKind::Person(role) => {
                let people = people_of_held(role, scope, format);
                let mut select = contributors::Entity::find()
                    .filter(contributors::Column::Id.in_subquery(people));
                if let Some(after) = after {
                    select = select.filter(after_key(
                        &[contributors::Column::NameKey, contributors::Column::Id],
                        &[
                            after.name_key.clone().unwrap_or_default().into(),
                            after.id.clone().into(),
                        ],
                    ));
                }
                select
                    .order_by_asc(contributors::Column::NameKey)
                    .order_by_asc(contributors::Column::Id)
                    .limit(probe)
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(|c| (c.id, c.name, c.name_key))
                    .collect()
            }
        };
        // At the row cap the look-ahead row cannot be read: a full page
        // then hands out a cursor, and the walk may end on an empty page.
        let fetched = u64::try_from(entities.len()).unwrap_or(u64::MAX);
        let more = fetched > limit || (probe == limit && fetched == limit);
        entities.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        // The caller leaves out a row whose name the scope hides, so its
        // cursor does not spell the name either.
        let hidden = |name: &str| {
            scope.is_some_and(|scope| match kind {
                BrowseKind::Series => scope.hides_series(name),
                BrowseKind::Person(_) => scope.hides_person(name),
            })
        };
        let next = more.then(|| {
            entities.last().map(|(id, name, key)| {
                if hidden(name) {
                    EntityBrowseCursor {
                        name_key: None,
                        id: id.clone(),
                    }
                } else {
                    EntityBrowseCursor::after(key, id)
                }
            })
        });
        let ids: Vec<String> = entities.iter().map(|(id, _, _)| id.clone()).collect();
        let held = self
            .held_works_of_entities(kind, &ids, scope, format)
            .await?;
        let rows = entities
            .into_iter()
            .map(|(id, name, _)| {
                let works = held.get(&id);
                EntityBrowseRow {
                    works: works.map_or(0, |w| u64::try_from(w.len()).unwrap_or(u64::MAX)),
                    work_ids: works.map_or_else(Vec::new, |w| w.iter().cloned().collect()),
                    entity: EntityRef { id, name },
                }
            })
            .collect();
        Ok(EntityBrowsePage {
            rows,
            next: next.flatten(),
        })
    }

    /// The held works inside `scope`, and in `format` when one is given, of
    /// each of `ids` (series, or people in a role).
    async fn held_works_of_entities(
        &self,
        kind: BrowseKind,
        ids: &[String],
        scope: Option<&WorkScope>,
        format: Option<WorkFormat>,
    ) -> Result<BTreeMap<String, BTreeSet<String>>> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        match kind {
            BrowseKind::Series => {
                for entry in find_chunked_paged(
                    self,
                    ids,
                    &[
                        series_entries::Column::SeriesId,
                        series_entries::Column::WorkId,
                        series_entries::Column::Language,
                    ],
                    |chunk| {
                        series_entries::Entity::find()
                            .filter(series_entries::Column::SeriesId.is_in(chunk.iter().cloned()))
                            .filter(
                                series_entries::Column::WorkId
                                    .in_subquery(held_works_in_scope(scope, format)),
                            )
                            .filter(of_held_recordings())
                    },
                )
                .await?
                {
                    out.entry(entry.series_id)
                        .or_default()
                        .insert(entry.work_id);
                }
            }
            BrowseKind::Person(role) => {
                let credited = find_chunked_paged(
                    self,
                    ids,
                    &[
                        credits::Column::TargetKind,
                        credits::Column::TargetId,
                        credits::Column::ContributorId,
                        credits::Column::Role,
                    ],
                    |chunk| {
                        credits::Entity::find()
                            .filter(credits::Column::ContributorId.is_in(chunk.iter().cloned()))
                            .filter(
                                credits::Column::Role.is_in(role.credit_roles().iter().copied()),
                            )
                            .filter(credited_on_held(role, scope, format))
                    },
                )
                .await?;
                let mut edition_ids: Vec<String> = credited
                    .iter()
                    .filter(|c| c.target_kind == "edition")
                    .map(|c| c.target_id.clone())
                    .collect();
                edition_ids.sort();
                edition_ids.dedup();
                let recording_of: BTreeMap<String, String> = self
                    .editions_by_id(&edition_ids)
                    .await?
                    .into_iter()
                    .map(|(id, e)| (id, e.expression_id))
                    .collect();
                let mut expression_ids: Vec<String> = credited
                    .iter()
                    .filter(|c| c.target_kind == "expression")
                    .map(|c| c.target_id.clone())
                    .chain(recording_of.values().cloned())
                    .collect();
                expression_ids.sort();
                expression_ids.dedup();
                let work_of = self.expressions_by_id(&expression_ids).await?;
                for credit in credited {
                    let recording = match credit.target_kind.as_str() {
                        "expression" => Some(&credit.target_id),
                        "edition" => recording_of.get(&credit.target_id),
                        _ => None,
                    };
                    let work = if credit.target_kind == "work" {
                        Some(credit.target_id)
                    } else {
                        recording
                            .and_then(|r| work_of.get(r))
                            .map(|x| x.work_id.clone())
                    };
                    if let Some(work) = work {
                        out.entry(credit.contributor_id).or_default().insert(work);
                    }
                }
            }
        }
        Ok(out)
    }

    /// The held works among `work_ids` inside `scope`, as the Library lists
    /// them, in the order given.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn held_works_among(
        &self,
        work_ids: &[String],
        scope: Option<&WorkScope>,
    ) -> Result<Vec<crate::LibraryWorkRow>> {
        let query = WorkPageQuery {
            scope: scope.cloned(),
            limit: 1,
            ..WorkPageQuery::default()
        };
        self.library_works_by_ids(work_ids, &query).await
    }
}

/// `works_of` named by `names`, by name then id; an id `names` lacks (a row
/// deleted between the reads) is left out.
fn named_groups(
    works_of: BTreeMap<String, BTreeSet<String>>,
    names: &BTreeMap<String, String>,
) -> Vec<EntityWorks> {
    let mut out: Vec<EntityWorks> = works_of
        .into_iter()
        .filter_map(|(id, works)| {
            names.get(&id).map(|name| EntityWorks {
                entity: EntityRef {
                    id,
                    name: name.clone(),
                },
                work_ids: works.into_iter().collect(),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        a.entity
            .name
            .to_lowercase()
            .cmp(&b.entity.name.to_lowercase())
            .then_with(|| a.entity.id.cmp(&b.entity.id))
    });
    out
}

/// The series of the held works inside `scope`, and in `format` when one is
/// given, as a subquery.
fn series_of_held(scope: Option<&WorkScope>, format: Option<WorkFormat>) -> SelectStatement {
    Query::select()
        .column(series_entries::Column::SeriesId)
        .from(series_entries::Entity)
        .and_where(series_entries::Column::WorkId.in_subquery(held_works_in_scope(scope, format)))
        .cond_where(of_held_recordings())
        .to_owned()
}

/// The recordings with a listing somebody holds, as a subquery.
pub(super) fn held_recordings() -> SelectStatement {
    let held_listings = Query::select()
        .column(holdings::Column::ListingId)
        .from(holdings::Entity)
        .to_owned();
    let held_editions = Query::select()
        .column(store_listings::Column::EditionId)
        .from(store_listings::Entity)
        .and_where(store_listings::Column::Id.in_subquery(held_listings))
        .to_owned();
    Query::select()
        .column(editions::Column::ExpressionId)
        .from(editions::Entity)
        .and_where(editions::Column::Id.in_subquery(held_editions))
        .to_owned()
}

/// A credit on a held work inside `scope`, on one of its recordings, or on
/// one of those recordings' editions. A narrator counts only for the
/// recordings the library holds, as in the works index's filter values: a
/// store also lists others, such as a translation. With `format`, only the
/// works the library has in it count.
fn credited_on_held(
    role: PersonRole,
    scope: Option<&WorkScope>,
    format: Option<WorkFormat>,
) -> Condition {
    let mut recordings = Query::select()
        .column(expressions::Column::Id)
        .from(expressions::Entity)
        .and_where(expressions::Column::WorkId.in_subquery(held_works_in_scope(scope, format)))
        .to_owned();
    if role == PersonRole::Narrator {
        recordings.and_where(expressions::Column::Id.in_subquery(held_recordings()));
    }
    let editions = Query::select()
        .column(editions::Column::Id)
        .from(editions::Entity)
        .and_where(editions::Column::ExpressionId.in_subquery(recordings.clone()))
        .to_owned();
    Condition::any()
        .add(
            Condition::all()
                .add(credits::Column::TargetKind.eq("work"))
                .add(credits::Column::TargetId.in_subquery(held_works_in_scope(scope, format))),
        )
        .add(
            Condition::all()
                .add(credits::Column::TargetKind.eq("expression"))
                .add(credits::Column::TargetId.in_subquery(recordings)),
        )
        .add(
            Condition::all()
                .add(credits::Column::TargetKind.eq("edition"))
                .add(credits::Column::TargetId.in_subquery(editions)),
        )
}

/// The people credited in `role` on the held works inside `scope`, and in
/// `format` when one is given, as a subquery.
pub(super) fn people_of_held(
    role: PersonRole,
    scope: Option<&WorkScope>,
    format: Option<WorkFormat>,
) -> SelectStatement {
    Query::select()
        .column(credits::Column::ContributorId)
        .from(credits::Entity)
        .and_where(credits::Column::Role.is_in(role.credit_roles().iter().copied()))
        .cond_where(credited_on_held(role, scope, format))
        .to_owned()
}
