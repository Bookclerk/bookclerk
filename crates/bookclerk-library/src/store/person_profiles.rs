//! Biographies and pictures of authors and narrators: what the metadata
//! providers' `person` answered (`person_profiles`), when each person is
//! looked up again (`person_lookups`) and what this library wrote itself
//! (`person_biographies`).
//!
//! A provider such as the `audnexus` or `wikipedia` plugin answers
//! `MetadataProvider.person` with a biography, a picture or both, each with
//! the credit it must be shown with. The `person_lookup` job asks about the
//! people of held works, and first about the ones whose page is open. What
//! a store itself says about a person is separate ([`crate::EntityStoreText`]).
//! See `docs/internals/discovery.md`, *Biographies and pictures*.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bookclerk_node_proto::LookupIdentifier;
use bookclerk_plugin_abi::{PersonBiography, PersonPicture, TypedDbStatement};
use chrono::{DateTime, Duration, Utc};
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, IdenStatic as _, Iterable as _, QueryFilter, QueryOrder,
    QuerySelect, Select,
};
use serde::Deserialize;

use super::entity_pages::{people_of_held, PersonRole};
use super::keyset::{read_keyset_limit, KeyOrder};
use super::library_index::held_works_in_scope;
use super::library_model::{find_chunked, find_chunked_paged};
use super::store_entities::StoreEntityKindKey;
use super::work_passages::{passage_backoff, stamp};
use super::LibraryStore;
use crate::entities::{
    contributor_identifiers, contributors, credits, entity_merges, expressions, person_biographies,
    person_lookups, person_profiles, store_entities, works,
};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, identifiers_of};

/// How long an answer (found or none) stays current before the person is
/// asked about again.
pub const PERSON_REFRESH: Duration = Duration::days(30);

/// Works one lookup names the person by, held ones first. Providers find a
/// person through any one of them, so a few are enough.
const LOOKUP_WORKS: usize = 12;

/// Longest biography this library may write, in UTF-8 bytes: the longest a
/// provider may answer.
pub const MAX_WRITTEN_BIOGRAPHY_BYTES: usize = bookclerk_plugin_abi::MAX_BIOGRAPHY_BYTES;

/// One author or narrator due for a lookup, with what they are asked about
/// by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonToLookUp {
    /// The person (`contributors.id`).
    pub contributor_id: String,
    /// Their name as the library keeps it.
    pub name: String,
    /// The roles they are credited in; never empty.
    pub roles: Vec<PersonRole>,
    /// Ids stores and catalogs gave them, by scheme (a store's plugin key,
    /// or a catalog such as `openlibrary`).
    pub ids: Vec<PersonStoreId>,
    /// Identifiers of works credited to them, at most one per scheme and
    /// work, held works first; the first of every work before the second
    /// of any.
    pub work_identifiers: Vec<LookupIdentifier>,
    /// Lower-cased languages of those works' recordings, the most common
    /// first.
    pub languages: Vec<String>,
    /// Failed attempts since the last answer.
    pub attempts: u32,
}

/// An id a store or catalog gave a person.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PersonStoreId {
    /// The store's plugin key, or the catalog's name.
    pub scheme: String,
    /// The id as the store writes it.
    pub value: String,
    /// Lower-cased marketplace; empty when the ids have none.
    pub marketplace: String,
}

/// What one provider knows about a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonProfile {
    /// PluginKey of the provider that answered.
    pub provider: String,
    /// The biography to show, with its credit.
    pub biography: Option<PersonBiography>,
    /// The picture to show, with its credit.
    pub picture: Option<PersonPicture>,
}

/// A biography this library wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenBiography {
    /// The biography as plain text.
    pub text: String,
    /// When it was last written.
    pub updated_at: DateTime<Utc>,
}

/// A validated biography to store: trimmed plain text of 1 to
/// [`MAX_WRITTEN_BIOGRAPHY_BYTES`] bytes, its lines ended by `\n`, with no
/// other control characters than line breaks and tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiographyText(String);

impl BiographyText {
    /// Checks and normalizes `text`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for a blank or too long text, or
    /// one with control characters.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.replace("\r\n", "\n");
        let text = text.trim();
        if text.is_empty() {
            return Err(LibraryError::Invalid("a biography needs some text".into()));
        }
        if text.len() > MAX_WRITTEN_BIOGRAPHY_BYTES {
            return Err(LibraryError::Invalid(format!(
                "a biography is at most {MAX_WRITTEN_BIOGRAPHY_BYTES} bytes"
            )));
        }
        if text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(LibraryError::Invalid(
                "a biography is plain text without control characters".into(),
            ));
        }
        Ok(Self(text.to_string()))
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `PUT /api/contributors/{id}/biography` body: the biography an
/// Administrator writes.
#[derive(Debug, utoipa::ToSchema)]
// Read by the schema only (no unknown fields); `BiographyFields` enforces it.
#[serde(deny_unknown_fields)]
pub struct BiographyBody {
    /// The biography as plain text; paragraphs are separated by a blank
    /// line. At most 32,768 bytes once trimmed.
    #[schema(example = "James S. A. Corey is the pen name of Daniel Abraham and Ty Franck.")]
    text: String,
}

/// [`BiographyBody`]'s fields as JSON carries them; read only from a JSON
/// object ([`BiographyBody`]'s `Deserialize`), never from an array.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BiographyFields {
    /// See [`BiographyBody::text`].
    text: String,
}

impl<'de> Deserialize<'de> for BiographyBody {
    /// Reads the body from a JSON object only.
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let fields: BiographyFields =
            crate::store_support::json::from_object(deserializer, "a JSON object with text")?;
        Ok(Self { text: fields.text })
    }
}

impl BiographyBody {
    /// Checks the body ([`BiographyText::parse`]).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] as [`BiographyText::parse`] does.
    pub fn validate(&self) -> Result<BiographyText> {
        BiographyText::parse(&self.text)
    }
}

/// Parses and validates a `PUT /api/contributors/{id}/biography` body from
/// its raw bytes, sans IO, the way the route reads it: JSON into
/// [`BiographyBody`], then [`BiographyBody::validate`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's JSON
/// shape (unknown or repeated fields, wrong types, a missing field, an
/// array instead of an object) or a text outside the bounds.
pub fn parse_biography_request(body: &[u8]) -> Result<BiographyText> {
    serde_json::from_slice::<BiographyBody>(body)
        .map_err(|err| LibraryError::Invalid(format!("biography body: {err}")))?
        .validate()
}

/// `person_profiles` as the library hands it out. A row missing a field its
/// biography or picture needs loses that part.
fn profile_of(row: person_profiles::Model) -> PersonProfile {
    let biography = match (row.biography, row.language, row.biography_source) {
        (Some(text), Some(language), Some(source_name)) => Some(PersonBiography {
            language,
            text,
            source_name,
            source_url: row.biography_url,
            revision: row.biography_revision,
            licence: row.biography_licence,
        }),
        _ => None,
    };
    let picture = match (row.picture_image, row.picture_source) {
        (Some(image_url), Some(source_name)) => Some(PersonPicture {
            image_url,
            source_name,
            source_url: row.picture_url,
            credit: row.picture_credit,
            licence: row.picture_licence,
        }),
        _ => None,
    };
    PersonProfile {
        provider: row.provider,
        biography,
        picture,
    }
}

/// The people whose lookup is not recorded yet: the ones with no row at
/// all in `person_lookups`, as a subquery to exclude.
fn looked_up() -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .column(person_lookups::Column::ContributorId)
        .from(person_lookups::Entity)
        .to_owned()
}

/// Ids of the people that still exist, as a subquery: a lookup of someone
/// merged away since must not hold a place among the due ones.
fn existing() -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .column(contributors::Column::Id)
        .from(contributors::Entity)
        .to_owned()
}

/// `column` names an author, host or narrator of a held work.
fn of_held_works<C: ColumnTrait>(column: C) -> Condition {
    Condition::any()
        .add(column.in_subquery(people_of_held(PersonRole::Author, None)))
        .add(column.in_subquery(people_of_held(PersonRole::Narrator, None)))
}

/// `select` with the long text column `prose` cut to its first character,
/// for a list that reads many rows and shows none of their prose.
fn without_prose<E: EntityTrait>(select: Select<E>, prose: E::Column) -> Select<E> {
    let kept = E::Column::iter().filter(|column| column.as_str() != prose.as_str());
    let name = prose.as_str();
    select
        .select_only()
        .columns(kept)
        .column_as(Expr::cust(format!("substr({name}, 1, 1)")), name)
}

/// At most one identifier per scheme of each work, the first of every work
/// before the second of any, so a cap leaves out later identifiers rather
/// than later works.
fn interleaved(mut per_work: Vec<Vec<LookupIdentifier>>) -> Vec<LookupIdentifier> {
    for ids in &mut per_work {
        let mut kept: Vec<LookupIdentifier> = Vec::new();
        for id in ids.drain(..) {
            if !kept.iter().any(|k| k.scheme == id.scheme) {
                kept.push(id);
            }
        }
        *ids = kept;
    }
    let longest = per_work.iter().map(Vec::len).max().unwrap_or(0);
    (0..longest)
        .flat_map(|i| per_work.iter().filter_map(move |ids| ids.get(i).cloned()))
        .collect()
}

impl LibraryStore {
    /// Up to `limit` people due for a lookup at `now`: first the ones an
    /// opened page waits for, then the authors, hosts and narrators of held
    /// works never looked up, then those whose answer is older than
    /// [`PERSON_REFRESH`] or whose failure's backoff has passed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn people_due_for_lookup(
        &self,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<PersonToLookUp>> {
        let mut due: Vec<(String, u32)> = Vec::new();
        let left = |due: &Vec<(String, u32)>| {
            limit.saturating_sub(u64::try_from(due.len()).unwrap_or(u64::MAX))
        };
        let attempts = |row: person_lookups::Model| {
            (
                row.contributor_id,
                u32::try_from(row.attempts).unwrap_or(0),
            )
        };
        if left(&due) > 0 {
            due.extend(
                person_lookups::Entity::find()
                    .filter(person_lookups::Column::WantedAt.is_not_null())
                    .filter(person_lookups::Column::ContributorId.in_subquery(existing()))
                    .filter(person_lookups::Column::RetryAt.lte(stamp(now)))
                    .order_by_asc(person_lookups::Column::WantedAt)
                    .order_by_asc(person_lookups::Column::ContributorId)
                    .limit(left(&due))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(attempts),
            );
        }
        if left(&due) > 0 {
            due.extend(
                read_keyset_limit(
                    self,
                    contributors::Entity::find()
                        .filter(contributors::Column::Id.not_in_subquery(looked_up()))
                        .filter(of_held_works(contributors::Column::Id)),
                    &[contributors::Column::Id],
                    KeyOrder::Ascending,
                    left(&due),
                )
                .await?
                .into_iter()
                .map(|person| (person.id, 0)),
            );
        }
        if left(&due) > 0 {
            due.extend(
                person_lookups::Entity::find()
                    .filter(person_lookups::Column::WantedAt.is_null())
                    .filter(person_lookups::Column::RetryAt.lte(stamp(now)))
                    .filter(of_held_works(person_lookups::Column::ContributorId))
                    .order_by_asc(person_lookups::Column::RetryAt)
                    .order_by_asc(person_lookups::Column::ContributorId)
                    .limit(left(&due))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(attempts),
            );
        }
        let mut out = Vec::with_capacity(due.len());
        for (id, attempts) in due {
            if let Some(person) = self.person_to_look_up(id, attempts).await? {
                out.push(person);
            }
        }
        Ok(out)
    }

    /// What `contributor_id` is asked about by; `None` when the person
    /// merged into another since.
    async fn person_to_look_up(
        &self,
        contributor_id: String,
        attempts: u32,
    ) -> Result<Option<PersonToLookUp>> {
        let Some(person) = contributors::Entity::find_by_id(contributor_id.clone())
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
        else {
            return Ok(None);
        };
        let one = [contributor_id];
        let credited = find_chunked_paged(
            self,
            &one,
            &[
                credits::Column::TargetKind,
                credits::Column::TargetId,
                credits::Column::Role,
            ],
            |chunk| {
                credits::Entity::find()
                    .filter(credits::Column::ContributorId.is_in(chunk.iter().cloned()))
            },
        )
        .await?;
        let mut roles: Vec<PersonRole> = [PersonRole::Author, PersonRole::Narrator]
            .into_iter()
            .filter(|role| {
                credited
                    .iter()
                    .any(|c| role.credit_roles().contains(&c.role.as_str()))
            })
            .collect();
        if roles.is_empty() {
            roles.push(PersonRole::Author);
        }
        let targets = |kind: &str| -> Vec<String> {
            credited
                .iter()
                .filter(|c| c.target_kind == kind)
                .map(|c| c.target_id.clone())
                .collect()
        };
        let all: Vec<String> = self
            .works_of_targets(
                &targets("work"),
                &targets("expression"),
                &targets("edition"),
            )
            .await?
            .into_iter()
            .collect();
        let held: BTreeSet<String> = find_chunked::<works::Entity, _>(self, &all, |part| {
            works::Entity::find()
                .filter(works::Column::Id.is_in(part.to_vec()))
                .filter(works::Column::Id.in_subquery(held_works_in_scope(None)))
        })
        .await?
        .into_iter()
        .map(|work| work.id)
        .collect();
        let named_by: Vec<String> = all
            .iter()
            .filter(|w| held.contains(*w))
            .chain(all.iter().filter(|w| !held.contains(*w)))
            .take(LOOKUP_WORKS)
            .cloned()
            .collect();
        let mut identifiers = identifiers_of(self, &named_by).await?;
        let work_identifiers = interleaved(
            named_by
                .iter()
                .filter_map(|work| identifiers.remove(work))
                .collect(),
        );
        let mut spoken: BTreeMap<String, usize> = BTreeMap::new();
        for expression in find_chunked::<expressions::Entity, _>(self, &named_by, |part| {
            expressions::Entity::find().filter(expressions::Column::WorkId.is_in(part.to_vec()))
        })
        .await?
        {
            let language = expression
                .language
                .map(|language| language.trim().to_ascii_lowercase())
                .filter(|language| !language.is_empty());
            if let Some(language) = language {
                *spoken.entry(language).or_default() += 1;
            }
        }
        let mut languages: Vec<(String, usize)> = spoken.into_iter().collect();
        // Already by tag; a stable sort keeps that order among equal counts.
        languages.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let mut ids: Vec<PersonStoreId> = find_chunked_paged(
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
        .map(|id| PersonStoreId {
            scheme: id.scheme,
            value: id.value,
            marketplace: id.marketplace,
        })
        .collect();
        ids.sort();
        Ok(Some(PersonToLookUp {
            contributor_id: person.id,
            name: person.name,
            roles,
            ids,
            work_identifiers,
            languages: languages.into_iter().map(|(language, _)| language).collect(),
            attempts,
        }))
    }

    /// Asks for a lookup of `contributor_id`, whose page was opened, when
    /// one is due: the person was never looked up, or their answer or
    /// failure is old enough to ask again.
    ///
    /// # Returns
    ///
    /// Whether the person now waits for a lookup.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn want_person_lookup(
        &self,
        contributor_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let at = stamp(now);
        // Most openings find a recent answer, so nothing is written for them.
        let row = person_lookups::Entity::find_by_id(contributor_id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        if let Some(row) = row {
            if row.retry_at > at || row.wanted_at.is_some() {
                return Ok(row.retry_at <= at);
            }
        }
        let operation_id = format!("person-wanted-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            vec![
                batch::exec(
                    "INSERT OR IGNORE INTO person_lookups \
                     (contributor_id, state, attempts, retry_at, wanted_at) \
                     VALUES (?, 'queued', 0, ?, ?)",
                    vec![
                        batch::text(contributor_id),
                        batch::text(&at),
                        batch::text(&at),
                    ],
                ),
                batch::exec(
                    "UPDATE person_lookups SET wanted_at = ? \
                     WHERE contributor_id = ? AND wanted_at IS NULL AND retry_at <= ?",
                    vec![
                        batch::text(&at),
                        batch::text(contributor_id),
                        batch::text(&at),
                    ],
                ),
            ],
        ))
        .await?;
        Ok(true)
    }

    /// Records one person's lookup.
    ///
    /// Each provider that answered has its earlier row replaced (or removed
    /// when it knows nothing); a provider that failed keeps it. When none
    /// failed, rows of providers that were not asked any more go too.
    ///
    /// # Arguments
    ///
    /// * `person` - The person as [`Self::people_due_for_lookup`] gave them.
    /// * `answered` - One entry per provider that answered, with neither
    ///   biography nor picture when it does not know the person.
    /// * `failed` - Whether a provider could not answer; the person is then
    ///   asked about again after a backoff instead of [`PERSON_REFRESH`].
    /// * `now` - When the lookup finished.
    ///
    /// # Errors
    ///
    /// Returns the database error. Each provider's row is written on its
    /// own and the lookup last, so an error leaves the person due.
    pub async fn record_person_lookup(
        &self,
        person: &PersonToLookUp,
        answered: &[PersonProfile],
        failed: bool,
        now: DateTime<Utc>,
    ) -> Result<()> {
        // A biography may be as long as a batch allows, so each goes alone.
        for profile in answered {
            let operation_id = format!("person-profile-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(
                &operation_id,
                profile_statements(&person.contributor_id, profile),
            ))
            .await?;
        }
        let id = batch::text(&person.contributor_id);
        let known = answered
            .iter()
            .any(|p| p.biography.is_some() || p.picture.is_some());
        let (state, attempts, retry) = if failed {
            let attempts = person.attempts.saturating_add(1);
            ("failed", attempts, now + passage_backoff(attempts))
        } else if known {
            ("found", 0, now + PERSON_REFRESH)
        } else {
            ("none", 0, now + PERSON_REFRESH)
        };
        let attempts = batch::int(i64::from(attempts));
        let retry = batch::text(&stamp(retry));
        let mut statements = Vec::with_capacity(3);
        if !failed {
            let mut binds = vec![id.clone()];
            binds.extend(answered.iter().map(|p| batch::text(&p.provider)));
            let others = if answered.is_empty() {
                String::new()
            } else {
                format!(
                    " AND provider NOT IN ({})",
                    vec!["?"; answered.len()].join(", ")
                )
            };
            statements.push(batch::exec(
                &format!("DELETE FROM person_profiles WHERE contributor_id = ?{others}"),
                binds,
            ));
        }
        statements.push(batch::exec(
            "UPDATE person_lookups SET state = ?, attempts = ?, retry_at = ?, wanted_at = NULL \
             WHERE contributor_id = ?",
            vec![
                batch::text(state),
                attempts.clone(),
                retry.clone(),
                id.clone(),
            ],
        ));
        statements.push(batch::exec(
            "INSERT OR IGNORE INTO person_lookups (contributor_id, state, attempts, retry_at) \
             VALUES (?, ?, ?, ?)",
            vec![id, batch::text(state), attempts, retry],
        ));
        let operation_id = format!("person-lookup-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Deletes the lookups and provider answers of people that merged into
    /// another. Biographies this library wrote stay; they are found through
    /// the merge.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn prune_orphan_people(&self) -> Result<()> {
        let operation_id = format!("person-prune-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            ["person_lookups", "person_profiles"]
                .into_iter()
                .map(|table| {
                    batch::exec(
                        &format!(
                            "DELETE FROM {table} \
                             WHERE contributor_id NOT IN (SELECT id FROM contributors)"
                        ),
                        Vec::new(),
                    )
                })
                .collect(),
        ))
        .await?;
        Ok(())
    }

    /// What the providers know about `contributor_id`, by provider key.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_profiles(&self, contributor_id: &str) -> Result<Vec<PersonProfile>> {
        Ok(person_profiles::Entity::find()
            .filter(person_profiles::Column::ContributorId.eq(contributor_id))
            .order_by_asc(person_profiles::Column::Provider)
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
            .into_iter()
            .map(profile_of)
            .collect())
    }

    /// The picture address of each of `contributor_ids` that has one: a
    /// store's own first, then the first provider's by key, as the person's
    /// page chooses.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_pictures(
        &self,
        contributor_ids: &[String],
    ) -> Result<HashMap<String, String>> {
        let mut out: HashMap<String, String> = HashMap::new();
        for row in find_chunked_paged(
            self,
            contributor_ids,
            &[
                person_profiles::Column::ContributorId,
                person_profiles::Column::Provider,
            ],
            |chunk| {
                without_prose(
                    person_profiles::Entity::find(),
                    person_profiles::Column::Biography,
                )
                    .filter(person_profiles::Column::ContributorId.is_in(chunk.iter().cloned()))
                    .filter(person_profiles::Column::PictureImage.is_not_null())
            },
        )
        .await?
        {
            if let Some(image) = row.picture_image {
                out.entry(row.contributor_id).or_insert(image);
            }
        }
        // Whose id each store id is, in the order a page reads them.
        let owners: BTreeMap<(String, String, String), String> = find_chunked_paged(
            self,
            contributor_ids,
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
        .map(|id| ((id.scheme, id.marketplace, id.value), id.contributor_id))
        .collect();
        let mut values: Vec<String> = owners.keys().map(|(_, _, value)| value.clone()).collect();
        values.sort();
        values.dedup();
        let images: BTreeMap<(String, String, String), String> = find_chunked_paged(
            self,
            &values,
            &[
                store_entities::Column::Scheme,
                store_entities::Column::Marketplace,
                store_entities::Column::Value,
            ],
            |chunk| {
                without_prose(
                    store_entities::Entity::find(),
                    store_entities::Column::Description,
                )
                    .filter(
                        store_entities::Column::Kind.eq(StoreEntityKindKey::Contributor.as_str()),
                    )
                    .filter(store_entities::Column::Value.is_in(chunk.iter().cloned()))
                    .filter(store_entities::Column::Found.ne(0))
                    .filter(store_entities::Column::ImageUrl.is_not_null())
            },
        )
        .await?
        .into_iter()
        .filter_map(|row| Some(((row.scheme, row.marketplace, row.value), row.image_url?)))
        .collect();
        // The first store id wins, so walk them last to first.
        for (key, image) in images.into_iter().rev() {
            if let Some(owner) = owners.get(&key) {
                out.insert(owner.clone(), image);
            }
        }
        Ok(out)
    }

    /// The ids a biography of `survivor` may be stored under: its own
    /// first, then every id that merged into it.
    async fn biography_ids(&self, survivor: &str) -> Result<Vec<String>> {
        let mut ids = vec![survivor.to_string()];
        ids.extend(
            entity_merges::Entity::find()
                .filter(entity_merges::Column::Kind.eq("contributor"))
                .filter(entity_merges::Column::SurvivorId.eq(survivor))
                .all(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
                .into_iter()
                .map(|merge| merge.loser_id),
        );
        Ok(ids)
    }

    /// The biography this library wrote for `contributor_id`: the one under
    /// their own id, else the newest under an id that merged into it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn written_biography(
        &self,
        contributor_id: &str,
    ) -> Result<Option<WrittenBiography>> {
        let ids = self.biography_ids(contributor_id).await?;
        let mut rows = find_chunked::<person_biographies::Entity, _>(self, &ids, |part| {
            person_biographies::Entity::find()
                .filter(person_biographies::Column::ContributorId.is_in(part.to_vec()))
        })
        .await?;
        rows.sort_by(|a, b| {
            let own = |row: &person_biographies::Model| row.contributor_id == contributor_id;
            own(b)
                .cmp(&own(a))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        Ok(rows.into_iter().next().map(|row| WrittenBiography {
            updated_at: DateTime::parse_from_rfc3339(&row.updated_at)
                .map(|at| at.with_timezone(&Utc))
                .unwrap_or_default(),
            text: row.biography,
        }))
    }

    /// Writes this library's own biography of a person, or removes it, so
    /// the stores' and providers' show again. The caller checks who may.
    ///
    /// # Arguments
    ///
    /// * `contributor_id` - The person, as [`Self::resolve_contributor`]
    ///   gave it.
    /// * `text` - The biography; `None` removes it.
    /// * `now` - When it was written.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_written_biography(
        &self,
        contributor_id: &str,
        text: Option<&BiographyText>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        // One statement per id a merge left behind would grow with the
        // merges, so they go through the merge table in one.
        let mut statements = vec![
            batch::exec(
                "DELETE FROM person_biographies WHERE contributor_id = ?",
                vec![batch::text(contributor_id)],
            ),
            batch::exec(
                "DELETE FROM person_biographies WHERE contributor_id IN \
                 (SELECT loser_id FROM entity_merges \
                  WHERE kind = 'contributor' AND survivor_id = ?)",
                vec![batch::text(contributor_id)],
            ),
        ];
        if let Some(text) = text {
            statements.push(batch::exec(
                "INSERT OR IGNORE INTO person_biographies \
                 (contributor_id, biography, updated_at) VALUES (?, ?, ?)",
                vec![
                    batch::text(contributor_id),
                    batch::text(text.as_str()),
                    batch::text(&stamp(now)),
                ],
            ));
        }
        let operation_id = format!("person-biography-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }
}

/// The statements that store one provider's answer: a bare row when there
/// is none, then the update that writes its fields, so the biography is
/// bound once; or the removal of the row when it knows nothing.
fn profile_statements(contributor_id: &str, profile: &PersonProfile) -> Vec<TypedDbStatement> {
    let key = [batch::text(contributor_id), batch::text(&profile.provider)];
    if profile.biography.is_none() && profile.picture.is_none() {
        return vec![batch::exec(
            "DELETE FROM person_profiles WHERE contributor_id = ? AND provider = ?",
            key.to_vec(),
        )];
    }
    let biography = profile.biography.as_ref();
    let picture = profile.picture.as_ref();
    let mut fields = vec![
        batch::text_opt(biography.map(|b| b.text.as_str())),
        batch::text_opt(biography.map(|b| b.language.as_str())),
        batch::text_opt(biography.map(|b| b.source_name.as_str())),
        batch::text_opt(biography.and_then(|b| b.source_url.as_deref())),
        batch::text_opt(biography.and_then(|b| b.revision.as_deref())),
        batch::text_opt(biography.and_then(|b| b.licence.as_deref())),
        batch::text_opt(picture.map(|p| p.image_url.as_str())),
        batch::text_opt(picture.map(|p| p.source_name.as_str())),
        batch::text_opt(picture.and_then(|p| p.source_url.as_deref())),
        batch::text_opt(picture.and_then(|p| p.credit.as_deref())),
        batch::text_opt(picture.and_then(|p| p.licence.as_deref())),
    ];
    fields.extend(key.iter().cloned());
    vec![
        batch::exec(
            "INSERT OR IGNORE INTO person_profiles (contributor_id, provider) VALUES (?, ?)",
            key.to_vec(),
        ),
        batch::exec(
            "UPDATE person_profiles SET biography = ?, language = ?, biography_source = ?, \
             biography_url = ?, biography_revision = ?, biography_licence = ?, \
             picture_image = ?, picture_source = ?, picture_url = ?, picture_credit = ?, \
             picture_licence = ? WHERE contributor_id = ? AND provider = ?",
            fields,
        ),
    ]
}
