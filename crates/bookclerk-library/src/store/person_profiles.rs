//! Biographies and pictures of authors and narrators: what the metadata
//! providers' `person` answered (`person_profiles`), when each person is
//! looked up with each provider again (`person_lookups`) and what this library wrote itself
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
    /// PluginKeys of the providers they are due with; never empty.
    pub due_with: Vec<String>,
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

/// The people `provider` was asked about, or is wanted for: the ones with a
/// row of it in `person_lookups`, as a subquery to exclude.
fn looked_up(provider: &str) -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .column(person_lookups::Column::ContributorId)
        .from(person_lookups::Entity)
        .and_where(person_lookups::Column::Provider.eq(provider))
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
        .add(column.in_subquery(people_of_held(PersonRole::Author, None, None)))
        .add(column.in_subquery(people_of_held(PersonRole::Narrator, None, None)))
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

/// The people found due so far, each once, in the order they are asked
/// about.
struct DuePeople {
    /// Their ids (`contributors.id`).
    ids: Vec<String>,
    /// Most people to find.
    limit: u64,
}

impl DuePeople {
    /// Nobody yet, of at most `limit`.
    fn new(limit: u64) -> Self {
        Self {
            ids: Vec::new(),
            limit,
        }
    }

    /// How many people were found.
    fn taken(&self) -> u64 {
        u64::try_from(self.ids.len()).unwrap_or(u64::MAX)
    }

    /// How many more people may be found.
    fn left(&self) -> u64 {
        self.limit.saturating_sub(self.taken())
    }

    /// How many `person_lookups` rows hold that many more people: each
    /// person has one per provider, and some may have been found already.
    fn rows(&self, providers: &[String]) -> u64 {
        self.left()
            .saturating_add(self.taken())
            .saturating_mul(u64::try_from(providers.len()).unwrap_or(u64::MAX))
    }

    /// Adds the people of `ids` not found before, up to the limit.
    fn extend(&mut self, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            if self.left() == 0 {
                break;
            }
            if !self.ids.contains(&id) {
                self.ids.push(id);
            }
        }
    }
}

impl LibraryStore {
    /// Up to `limit` people due for a lookup with any of `providers` at
    /// `now`: first the ones an opened page waits for, then the authors,
    /// hosts and narrators of held works a provider was never asked about,
    /// then those whose answer is older than [`PERSON_REFRESH`] or whose
    /// failure's backoff has passed. Nobody is due without a provider.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn people_due_for_lookup(
        &self,
        providers: &[String],
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<PersonToLookUp>> {
        let mut due = DuePeople::new(limit);
        if !providers.is_empty() && due.left() > 0 {
            due.extend(
                person_lookups::Entity::find()
                    .filter(person_lookups::Column::Provider.is_in(providers))
                    .filter(person_lookups::Column::WantedAt.is_not_null())
                    .filter(person_lookups::Column::ContributorId.in_subquery(existing()))
                    .filter(person_lookups::Column::RetryAt.lte(stamp(now)))
                    .order_by_asc(person_lookups::Column::WantedAt)
                    .order_by_asc(person_lookups::Column::ContributorId)
                    .limit(due.rows(providers))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(|row| row.contributor_id),
            );
        }
        for provider in providers {
            if due.left() == 0 {
                break;
            }
            // Room for the people another provider already made due.
            let rows = due.left().saturating_add(due.taken());
            due.extend(
                read_keyset_limit(
                    self,
                    contributors::Entity::find()
                        .filter(contributors::Column::Id.not_in_subquery(looked_up(provider)))
                        .filter(of_held_works(contributors::Column::Id)),
                    &[contributors::Column::Id],
                    KeyOrder::Ascending,
                    rows,
                )
                .await?
                .into_iter()
                .map(|person| person.id),
            );
        }
        if !providers.is_empty() && due.left() > 0 {
            due.extend(
                person_lookups::Entity::find()
                    .filter(person_lookups::Column::Provider.is_in(providers))
                    .filter(person_lookups::Column::WantedAt.is_null())
                    .filter(person_lookups::Column::RetryAt.lte(stamp(now)))
                    .filter(of_held_works(person_lookups::Column::ContributorId))
                    .order_by_asc(person_lookups::Column::RetryAt)
                    .order_by_asc(person_lookups::Column::ContributorId)
                    .limit(due.rows(providers))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(|row| row.contributor_id),
            );
        }
        let mut out = Vec::with_capacity(due.ids.len());
        for id in due.ids {
            let due_with = self.providers_due(&id, providers, now).await?;
            if let Some(person) = self.person_to_look_up(id, due_with).await? {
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
        due_with: Vec<String>,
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
                .filter(works::Column::Id.in_subquery(held_works_in_scope(None, None)))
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
            due_with,
        }))
    }

    /// Asks for a lookup of `contributor_id`, whose page was opened, when
    /// one is due: a provider was never asked about the person, or its
    /// answer or failure is old enough to ask again.
    ///
    /// # Arguments
    ///
    /// * `contributor_id` - The person.
    /// * `providers` - PluginKeys of the providers that can be asked.
    /// * `now` - When the page was opened.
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
        providers: &[String],
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let at = stamp(now);
        // Most openings find a recent answer, so nothing is written for them.
        let rows = self.person_lookup_rows(contributor_id).await?;
        let due: Vec<&String> = providers
            .iter()
            .filter(|provider| rows.get(*provider).is_none_or(|row| row.retry_at <= at))
            .collect();
        let unmarked: Vec<&String> = due
            .iter()
            .copied()
            .filter(|provider| {
                rows.get(*provider)
                    .is_none_or(|row| row.wanted_at.is_none())
            })
            .collect();
        if unmarked.is_empty() {
            return Ok(!due.is_empty());
        }
        let statements = unmarked
            .into_iter()
            .flat_map(|provider| {
                [
                    batch::exec(
                        "INSERT OR IGNORE INTO person_lookups \
                         (contributor_id, provider, state, attempts, retry_at, wanted_at) \
                         VALUES (?, ?, 'queued', 0, ?, ?)",
                        vec![
                            batch::text(contributor_id),
                            batch::text(provider),
                            batch::text(&at),
                            batch::text(&at),
                        ],
                    ),
                    batch::exec(
                        "UPDATE person_lookups SET wanted_at = ? \
                         WHERE contributor_id = ? AND provider = ? \
                         AND wanted_at IS NULL AND retry_at <= ?",
                        vec![
                            batch::text(&at),
                            batch::text(contributor_id),
                            batch::text(provider),
                            batch::text(&at),
                        ],
                    ),
                ]
            })
            .collect();
        let operation_id = format!("person-wanted-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(true)
    }

    /// The ones of `providers` that `contributor_id` is due with at `now`.
    async fn providers_due(
        &self,
        contributor_id: &str,
        providers: &[String],
        now: DateTime<Utc>,
    ) -> Result<Vec<String>> {
        let at = stamp(now);
        let rows = self.person_lookup_rows(contributor_id).await?;
        Ok(providers
            .iter()
            .filter(|provider| rows.get(*provider).is_none_or(|row| row.retry_at <= at))
            .cloned()
            .collect())
    }

    /// The `person_lookups` rows of `contributor_id`, by provider.
    async fn person_lookup_rows(
        &self,
        contributor_id: &str,
    ) -> Result<HashMap<String, person_lookups::Model>> {
        Ok(person_lookups::Entity::find()
            .filter(person_lookups::Column::ContributorId.eq(contributor_id))
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
            .into_iter()
            .map(|row| (row.provider.clone(), row))
            .collect())
    }

    /// Records one person's lookup, each provider on its own.
    ///
    /// A provider that answered has its earlier row replaced (or removed
    /// when it knows nothing) and is asked again after [`PERSON_REFRESH`];
    /// one that failed keeps it and is asked again after a backoff. Nothing
    /// changes for a provider named in neither list, such as one that runs
    /// on another node.
    ///
    /// # Arguments
    ///
    /// * `contributor_id` - The person.
    /// * `answered` - One entry per provider that answered, with neither
    ///   biography nor picture when it does not know the person.
    /// * `failed` - PluginKeys of the providers that could not answer.
    /// * `now` - When the lookup finished.
    ///
    /// # Errors
    ///
    /// Returns the database error. Each provider's answer is written on its
    /// own and the lookup last, so an error leaves the person due.
    pub async fn record_person_lookup(
        &self,
        contributor_id: &str,
        answered: &[PersonProfile],
        failed: &[String],
        now: DateTime<Utc>,
    ) -> Result<()> {
        // A biography may be as long as a batch allows, so each goes alone.
        for profile in answered {
            let operation_id = format!("person-profile-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(
                &operation_id,
                profile_statements(contributor_id, profile),
            ))
            .await?;
        }
        let earlier = if failed.is_empty() {
            HashMap::new()
        } else {
            self.person_lookup_rows(contributor_id).await?
        };
        let answers = answered.iter().map(|profile| {
            let known = profile.biography.is_some() || profile.picture.is_some();
            let state = if known { "found" } else { "none" };
            (&profile.provider, state, 0, now + PERSON_REFRESH)
        });
        let failures = failed.iter().map(|provider| {
            let attempts = earlier
                .get(provider)
                .and_then(|row| u32::try_from(row.attempts).ok())
                .unwrap_or(0)
                .saturating_add(1);
            (provider, "failed", attempts, now + passage_backoff(attempts))
        });
        let statements: Vec<TypedDbStatement> = answers
            .chain(failures)
            .flat_map(|(provider, state, attempts, retry)| {
                let key = [batch::text(contributor_id), batch::text(provider)];
                let row = [
                    batch::text(state),
                    batch::int(i64::from(attempts)),
                    batch::text(&stamp(retry)),
                ];
                [
                    batch::exec(
                        "UPDATE person_lookups \
                         SET state = ?, attempts = ?, retry_at = ?, wanted_at = NULL \
                         WHERE contributor_id = ? AND provider = ?",
                        row.iter().chain(&key).cloned().collect(),
                    ),
                    batch::exec(
                        "INSERT OR IGNORE INTO person_lookups \
                         (contributor_id, provider, state, attempts, retry_at) \
                         VALUES (?, ?, ?, ?, ?)",
                        key.iter().chain(&row).cloned().collect(),
                    ),
                ]
            })
            .collect();
        if statements.is_empty() {
            return Ok(());
        }
        let operation_id = format!("person-lookup-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Deletes the lookups and provider answers of people that merged into
    /// another, and the ones of other providers than `deployed` that no node
    /// refreshed for a whole [`PERSON_REFRESH`] after they came due: such a
    /// provider was turned off. Biographies this library wrote stay; they
    /// are found through the merge.
    ///
    /// # Arguments
    ///
    /// * `deployed` - PluginKeys of this node's providers. Their answers stay
    ///   however old they are, since this node is about to ask again.
    /// * `now` - The time ages are judged against.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn prune_person_lookups(
        &self,
        deployed: &[String],
        now: DateTime<Utc>,
    ) -> Result<()> {
        let cutoff = batch::text(&stamp(now - PERSON_REFRESH));
        let mut statements: Vec<TypedDbStatement> = ["person_lookups", "person_profiles"]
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
            .collect();
        let others = if deployed.is_empty() {
            String::new()
        } else {
            format!(
                " AND provider NOT IN ({})",
                vec!["?"; deployed.len()].join(", ")
            )
        };
        let mut binds = vec![cutoff.clone(), cutoff];
        binds.extend(deployed.iter().map(|provider| batch::text(provider)));
        // The answers first: which ones go is read from the lookups.
        statements.push(batch::exec(
            &format!(
                "DELETE FROM person_profiles WHERE EXISTS (SELECT 1 FROM person_lookups l \
                 WHERE l.contributor_id = person_profiles.contributor_id \
                 AND l.provider = person_profiles.provider \
                 AND l.retry_at < ? AND (l.wanted_at IS NULL OR l.wanted_at < ?)){others}"
            ),
            binds.clone(),
        ));
        statements.push(batch::exec(
            &format!(
                "DELETE FROM person_lookups \
                 WHERE retry_at < ? AND (wanted_at IS NULL OR wanted_at < ?){others}"
            ),
            binds,
        ));
        let operation_id = format!("person-prune-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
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
