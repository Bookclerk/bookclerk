//! Metadata enrichment over the library model's editions (book model step
//! 6, PR 4d).
//!
//! An enricher (a metadata provider, or the Audible catalog match) fills
//! what a held edition lacks: its work's description, subjects and cover,
//! its expression's language and its own cover. The edition records who
//! filled it (`enrich_source`, `enrich_confidence`, `enrich_updated_at`), so
//! the next run skips it.

use std::collections::{HashMap, HashSet};

use bookclerk_resolve as resolve;
use sea_orm::{
    sea_query::Expr, ActiveValue::Set, ColumnTrait, Condition, EntityTrait, QueryFilter,
};
use sea_orm::{QueryOrder, QuerySelect};

use super::chapters::edition_field_event;
use super::taste_inputs::{taste_input_bump_when, TasteInputKey};
use super::work_texts::WorkTexts;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{
    contributors, credits, edition_enrich_attempts, edition_identifiers, editions, expressions, holdings, store_listings,
    works,
};
use crate::error::{LibraryError, Result};
use crate::store::library_model::{find_chunked, find_chunked_paged};
use crate::store_support::{batch, bump_if_any, sea_exec, LiveTopic};
use crate::WorkEnrichment;

/// One held edition, with what an enricher needs to look it up and the
/// fields it may fill.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EnrichCandidate {
    /// `editions.id`.
    pub edition_id: String,
    /// The edition's work (`works.id`), when its expression still names one.
    pub work_id: Option<String>,
    /// The edition's display title.
    pub title: String,
    /// The edition's subtitle, else a listing's.
    pub subtitle: Option<String>,
    /// The authors as the first listing of the edition that names any prints
    /// them, else the credited ones (an upload's listing names none).
    pub authors: Option<String>,
    /// The credited authors one by one, when `authors` holds those. Empty
    /// for authors a listing prints, whose commas may mean anything.
    pub credited_authors: Vec<String>,
    /// The narrators as the first listing of the edition that names any
    /// prints them, else the credited ones.
    pub narrators: Option<String>,
    /// The edition's running time in whole minutes, else a listing's.
    pub duration_minutes: Option<i64>,
    /// The marketplace of the edition's first listing (lower case, such as
    /// `us`), which scopes an ASIN found for it.
    pub marketplace: String,
    /// The edition's ISBN (the smallest when it has several).
    pub isbn: Option<String>,
    /// The edition's ASIN (the smallest when it has several), which a
    /// store listing or an earlier catalog match recorded.
    pub asin: Option<String>,
    /// The work's description, else a listing's.
    pub description: Option<String>,
    /// The work's subjects.
    pub subjects: Option<String>,
    /// The edition's cover, else a listing's.
    pub cover_url: Option<String>,
    /// The expression's language, else a listing's.
    pub language: Option<String>,
    /// Who already filled the edition (`editions.enrich_source`).
    pub enrich_source: Option<String>,
    /// Whether an import listing sells it: a patron uploaded it or a drop
    /// folder brought it in. That listing may be outside word.
    pub imported: bool,
    /// Whether the library vouched for the work when these values were read;
    /// see [`EditionEnrichment::work_vouched`].
    pub work_vouched: bool,
}

impl EnrichCandidate {
    /// Whose word a search for this edition follows: outside word unless
    /// the library vouched for the work, since only then do its values come
    /// from the library's listings alone.
    #[must_use]
    pub fn led_by(&self) -> resolve::Reporter {
        if self.work_vouched {
            resolve::Reporter::Library
        } else {
            resolve::Reporter::Outside
        }
    }
}

/// The plugin key of the listings uploads and drop folders record.
const IMPORT_PLUGIN_KEY: &str = "core.import";

/// Credited names by target kind, target id and role.
type CreditedNames = HashMap<(String, String, String), Vec<String>>;

/// One page of [`LibraryStore::enrich_candidates_page`].
#[derive(Debug, Clone, PartialEq)]
pub struct EnrichCandidatePage {
    /// The page's held editions, in edition id order.
    pub candidates: Vec<EnrichCandidate>,
    /// The cursor of the next page; `None` once the walk is done.
    pub next: Option<String>,
}

/// An ASIN a catalog match found for an edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionAsin {
    /// The ASIN as the catalog printed it (normalised when stored).
    pub value: String,
    /// The marketplace the ASIN is sold in (such as `us`).
    pub marketplace: String,
}

/// What an enricher fills on one edition; `None` fields are left alone.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EditionEnrichment {
    /// An ASIN to record as the edition's identifier. An ASIN another
    /// edition already holds stays there.
    pub asin: Option<EditionAsin>,
    /// Description for the work, when it has none.
    pub description: Option<String>,
    /// Subjects for the work, when it has none.
    pub subjects: Option<String>,
    /// Category labels for the work, when it has none.
    pub categories: Option<String>,
    /// Cover for the edition (and the work), when it has none.
    pub cover_url: Option<String>,
    /// Language for the expression, when it has none.
    pub language: Option<String>,
    /// Who filled it, recorded as `editions.enrich_source`.
    pub source: String,
    /// How sure the enricher was, from 0.0 to 1.0.
    pub confidence: f64,
    /// Whether the library vouched for the work when the search began
    /// ([`EnrichCandidate::work_vouched`]). A search led by outside word
    /// fills nothing once the library vouches for the work. `None` for
    /// values no candidate led to.
    pub work_vouched: Option<bool>,
}

/// How a gap-fill attempt that left an edition's gaps open ended
/// (`edition_enrich_attempts.outcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnrichAttemptOutcome {
    /// A record filled some of the gaps, and others stay open.
    Partial,
    /// No record matched or filled a gap.
    Unmatched,
}

impl EnrichAttemptOutcome {
    /// Every outcome, in the order the table's check lists them.
    pub const ALL: [Self; 2] = [Self::Partial, Self::Unmatched];

    /// The stored spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Partial => "partial",
            Self::Unmatched => "unmatched",
        }
    }
}

/// `value` unless it is missing or blank.
fn present(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// `offered` when `stored` is missing or blank, else `None`.
fn lacking(stored: Option<&str>, offered: Option<&String>) -> Option<String> {
    offered
        .filter(|_| stored.is_none_or(|v| v.trim().is_empty()))
        .cloned()
}

impl LibraryStore {
    /// One page of the held editions an enricher walks, in edition id order.
    ///
    /// # Arguments
    ///
    /// * `after` - The previous page's [`EnrichCandidatePage::next`]; `None`
    ///   for the first page.
    /// * `limit` - Most editions the page reads (1 to 200, and at most the
    ///   database's `maxResultRows`).
    ///
    /// # Returns
    ///
    /// The page's editions that a holding still holds, and the cursor of
    /// the next page. An edition nobody holds is left out, so a page can be
    /// short or empty while more follow: walk until `next` is `None`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn enrich_candidates_page(
        &self,
        after: Option<&str>,
        limit: u64,
    ) -> Result<EnrichCandidatePage> {
        let want = match self.db_capabilities().max_result_rows {
            0 => limit.clamp(1, 200),
            rows => limit.clamp(1, 200).min(u64::from(rows).max(1)),
        };
        let mut query = editions::Entity::find()
            .order_by_asc(editions::Column::Id)
            .limit(want);
        if let Some(after) = after {
            query = query.filter(editions::Column::Id.gt(after));
        }
        let page = query.all(self.db()).await.map_err(LibraryError::Orm)?;
        let full = u64::try_from(page.len()).unwrap_or(u64::MAX) >= want;
        let next = page.last().filter(|_| full).map(|e| e.id.clone());
        let candidates = self.enrich_candidates_among(page).await?;
        Ok(EnrichCandidatePage { candidates, next })
    }

    /// The held editions among `edition_ids`, as an enricher sees them, in
    /// edition id order. An edition that is gone or that nobody holds is
    /// left out.
    ///
    /// # Arguments
    ///
    /// * `edition_ids` - The editions to read (`editions.id`).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn enrich_candidates_of(
        &self,
        edition_ids: &[String],
    ) -> Result<Vec<EnrichCandidate>> {
        let mut page = find_chunked::<editions::Entity, _>(self, edition_ids, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.to_vec()))
        })
        .await?;
        page.sort_by(|a, b| a.id.cmp(&b.id));
        self.enrich_candidates_among(page).await
    }

    /// The editions of `page` that a holding still holds, with what an
    /// enricher needs, in the order given.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn enrich_candidates_among(
        &self,
        page: Vec<editions::Model>,
    ) -> Result<Vec<EnrichCandidate>> {
        if page.is_empty() {
            return Ok(Vec::new());
        }

        let edition_ids: Vec<String> = page.iter().map(|e| e.id.clone()).collect();
        // An edition may have more listings than one read returns.
        let mut listings = find_chunked_paged::<store_listings::Entity, _>(
            self,
            &edition_ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.to_vec()))
            },
        )
        .await?;
        listings.sort_by(|a, b| a.id.cmp(&b.id));
        let listing_ids: Vec<String> = listings.iter().map(|l| l.id.clone()).collect();
        // A listing may have more holdings than one read returns.
        let held: HashSet<String> = find_chunked_paged::<holdings::Entity, _>(
            self,
            &listing_ids,
            &[holdings::Column::Id],
            |part| {
                super::holdings::find_holdings()
                    .filter(holdings::Column::ListingId.is_in(part.to_vec()))
            },
        )
        .await?
        .into_iter()
        .map(|h| h.listing_id)
        .collect();
        let mut by_edition: HashMap<&str, Vec<&store_listings::Model>> = HashMap::new();
        for listing in &listings {
            by_edition
                .entry(listing.edition_id.as_str())
                .or_default()
                .push(listing);
        }
        let held_editions: Vec<&editions::Model> = page
            .iter()
            .filter(|e| {
                by_edition
                    .get(e.id.as_str())
                    .is_some_and(|ls| ls.iter().any(|l| held.contains(&l.id)))
            })
            .collect();

        let expression_ids: Vec<String> = held_editions
            .iter()
            .map(|e| e.expression_id.clone())
            .collect();
        let expressions: HashMap<String, expressions::Model> =
            find_chunked::<expressions::Entity, _>(self, &expression_ids, |part| {
                expressions::Entity::find().filter(expressions::Column::Id.is_in(part.to_vec()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id.clone(), x))
            .collect();
        let work_ids: Vec<String> = expressions.values().map(|x| x.work_id.clone()).collect();
        let mut work_rows = find_chunked::<works::Entity, _>(self, &work_ids, |part| {
            works::Entity::find().filter(works::Column::Id.is_in(part.to_vec()))
        })
        .await?;
        self.complete_work_texts(&mut work_rows).await?;
        let works: HashMap<String, works::Model> =
            work_rows.into_iter().map(|w| (w.id.clone(), w)).collect();
        let held_ids: Vec<String> = held_editions.iter().map(|e| e.id.clone()).collect();
        // The smallest ISBN and ASIN of each edition, keyed by scheme.
        let mut smallest: HashMap<(String, String), String> = HashMap::new();
        for identifier in find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            &held_ids,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Value,
                edition_identifiers::Column::Marketplace,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.to_vec()))
                    .filter(edition_identifiers::Column::Scheme.is_in(["isbn", "asin"]))
            },
        )
        .await?
        {
            let entry = smallest
                .entry((identifier.edition_id, identifier.scheme))
                .or_insert_with(|| identifier.value.clone());
            if identifier.value < *entry {
                *entry = identifier.value;
            }
        }
        let identifier = |edition_id: &str, scheme: &str| {
            smallest
                .get(&(edition_id.to_string(), scheme.to_string()))
                .cloned()
        };

        // An upload's listing prints no names; its credits hold them.
        let mut credited = Vec::new();
        for edition in &held_editions {
            let listings = by_edition
                .get(edition.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or_default();
            let printed = |field: fn(&store_listings::Model) -> Option<String>| {
                listings.iter().any(|l| present(field(l)).is_some())
            };
            if printed(|l| l.authors.clone()) && printed(|l| l.narrators.clone()) {
                continue;
            }
            credited.extend([edition.id.clone(), edition.expression_id.clone()]);
            credited.extend(
                expressions
                    .get(&edition.expression_id)
                    .map(|x| x.work_id.clone()),
            );
        }
        let names = self.credited_names(credited).await?;

        let candidates = held_editions
            .into_iter()
            .filter_map(|edition| {
                let mut listings = by_edition
                    .get(edition.id.as_str())
                    .cloned()
                    .unwrap_or_default();
                let imported = listings.iter().any(|l| l.plugin_key == IMPORT_PLUGIN_KEY);
                // What an enricher finds is written as the library's word,
                // so outside word never leads the search for a work the
                // library vouches for.
                let settled = expressions
                    .get(&edition.expression_id)
                    .and_then(|x| works.get(&x.work_id))
                    .is_some_and(|w| w.vouched != 0);
                if settled {
                    listings.retain(|l| l.vouched != 0);
                    if listings.is_empty() {
                        return None;
                    }
                }
                let from_listing = |field: fn(&store_listings::Model) -> Option<String>| {
                    listings.iter().find_map(|l| present(field(l)))
                };
                let expression = expressions.get(&edition.expression_id);
                let work = expression.and_then(|x| works.get(&x.work_id));
                // The names credited in a role, from the first level that
                // credits any.
                let credited = |role: resolve::CreditRole| {
                    [
                        (resolve::Level::Work, work.map(|w| &w.id)),
                        (resolve::Level::Expression, Some(&edition.expression_id)),
                        (resolve::Level::Edition, Some(&edition.id)),
                    ]
                    .into_iter()
                    .find_map(|(level, id)| {
                        names
                            .get(&(level.as_str().into(), id?.clone(), role.as_str().into()))
                            .cloned()
                    })
                };
                let printed_authors = from_listing(|l| l.authors.clone());
                let credited_authors = match printed_authors {
                    Some(_) => Vec::new(),
                    None => credited(resolve::CreditRole::Author).unwrap_or_default(),
                };
                Some(EnrichCandidate {
                    edition_id: edition.id.clone(),
                    work_id: work.map(|w| w.id.clone()),
                    title: edition.title.clone(),
                    subtitle: present(edition.subtitle.clone())
                        .or_else(|| from_listing(|l| l.subtitle.clone())),
                    authors: printed_authors.or_else(|| {
                        (!credited_authors.is_empty()).then(|| credited_authors.join(", "))
                    }),
                    credited_authors,
                    narrators: from_listing(|l| l.narrators.clone())
                        .or_else(|| {
                            credited(resolve::CreditRole::Narrator).map(|names| names.join(", "))
                        }),
                    duration_minutes: edition
                        .duration_minutes
                        .or_else(|| listings.iter().find_map(|l| l.length_minutes)),
                    marketplace: listings
                        .first()
                        .map(|l| l.marketplace.clone())
                        .unwrap_or_default(),
                    isbn: identifier(&edition.id, "isbn"),
                    asin: identifier(&edition.id, "asin"),
                    description: present(work.and_then(|w| w.description.clone()))
                        .or_else(|| from_listing(|l| l.description.clone())),
                    subjects: present(work.and_then(|w| w.subjects.clone())),
                    cover_url: present(edition.cover_url.clone())
                        .or_else(|| from_listing(|l| l.cover_url.clone())),
                    language: present(expression.and_then(|x| x.language.clone()))
                        .or_else(|| from_listing(|l| l.language.clone())),
                    enrich_source: edition.enrich_source.clone(),
                    imported,
                    work_vouched: settled,
                })
            })
            .collect();
        Ok(candidates)
    }

    /// The names of the authors and narrators credited on `targets` (works,
    /// expressions and editions), in billing order.
    ///
    /// # Returns
    ///
    /// The names by target kind, target id and role, as `credits` spells
    /// them; a target without a credit in a role has no entry.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn credited_names(&self, mut targets: Vec<String>) -> Result<CreditedNames> {
        targets.sort();
        targets.dedup();
        let roles = [
            resolve::CreditRole::Author.as_str(),
            resolve::CreditRole::Narrator.as_str(),
        ];
        let mut rows = find_chunked_paged::<credits::Entity, _>(
            self,
            &targets,
            &[
                credits::Column::TargetId,
                credits::Column::TargetKind,
                credits::Column::ContributorId,
                credits::Column::Role,
            ],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::TargetId.is_in(part.to_vec()))
                    .filter(credits::Column::Role.is_in(roles))
            },
        )
        .await?;
        rows.sort_by_key(|row| row.position);
        let mut people: Vec<String> = rows.iter().map(|row| row.contributor_id.clone()).collect();
        people.sort();
        people.dedup();
        let people: HashMap<String, String> =
            find_chunked::<contributors::Entity, _>(self, &people, |part| {
                contributors::Entity::find().filter(contributors::Column::Id.is_in(part.to_vec()))
            })
            .await?
            .into_iter()
            .map(|person| (person.id, person.name))
            .collect();
        let mut names = CreditedNames::new();
        for row in rows {
            if let Some(name) = people.get(&row.contributor_id) {
                names
                    .entry((row.target_kind, row.target_id, row.role))
                    .or_default()
                    .push(name.clone());
            }
        }
        Ok(names)
    }

    /// Fills what edition `edition_id` lacks from `fill` and records who
    /// filled it.
    ///
    /// The work takes the description, subjects and cover it lacks (a work
    /// another edition already described keeps its own values), the
    /// expression the language it lacks, and the edition the cover it
    /// lacks. The edition's provenance is written last, so a write
    /// that fails before it leaves the edition unmarked and the next run
    /// tries again.
    ///
    /// Nothing is written, and the edition stays unmarked, when the library
    /// came to vouch for the work since the search began
    /// ([`EditionEnrichment::work_vouched`]).
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition filled.
    /// * `fill` - The values offered and who offers them.
    ///
    /// # Returns
    ///
    /// Whether the edition is marked filled; `false` when the vouching
    /// changed.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the edition is gone, or
    /// [`LibraryError::Orm`] when a read or write fails.
    pub async fn enrich_edition(&self, edition_id: &str, fill: &EditionEnrichment) -> Result<bool> {
        let Some(edition) = editions::Entity::find_by_id(edition_id.to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Err(LibraryError::not_found(
                crate::EntityKind::Edition,
                edition_id,
            ));
        };
        let expression = expressions::Entity::find_by_id(edition.expression_id.clone())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        let vouched = match &expression {
            Some(expression) => self.work_vouched(&expression.work_id).await?,
            None => false,
        };
        if fill.work_vouched.is_some_and(|then| then != vouched) {
            return Ok(false);
        }
        if let Some(expression) = &expression {
            // Not every fill publishes an event, so the work's taste row
            // is refreshed after the writes below. The mark, written first,
            // has the heartbeat refresh it when that refresh fails: a fill
            // that closed every gap is not tried again. The writes below
            // commit one by one, so the last of them marks the work again
            // with a new token: a refresh that read the first mark before
            // they all committed leaves that one.
            self.mark_taste_row(&expression.work_id).await?;
            // What the work lacks is decided again on every write attempt,
            // so a value another writer stored meanwhile is kept.
            self.update_work_texts(&expression.work_id, |work| {
                if (work.vouched != 0) != vouched {
                    return None;
                }
                let work_fill = WorkEnrichment {
                    description: lacking(work.description.as_deref(), fill.description.as_ref()),
                    subjects: lacking(work.subjects.as_deref(), fill.subjects.as_ref()),
                    categories: lacking(work.categories.as_deref(), fill.categories.as_ref()),
                    cover_url: lacking(work.cover_url.as_deref(), fill.cover_url.as_ref()),
                };
                (!work_fill.is_empty()).then(|| WorkTexts {
                    description: work_fill.description.or_else(|| work.description.clone()),
                    subjects: work_fill.subjects.or_else(|| work.subjects.clone()),
                    categories: work_fill.categories.or_else(|| work.categories.clone()),
                    cover_url: work_fill.cover_url.or_else(|| work.cover_url.clone()),
                })
            })
            .await?;
            if self.work_vouched(&expression.work_id).await? != vouched {
                return Ok(false);
            }
            if let Some(language) = lacking(expression.language.as_deref(), fill.language.as_ref())
                .filter(|language| !language.trim().is_empty())
            {
                // Every write below checks the vouching in its own statement:
                // the library may confirm the work between any two of them.
                if !self
                    .fill_expression_language(edition_id, expression, language, vouched)
                    .await?
                {
                    return self.unfilled(edition_id).await;
                }
            }
        }

        if let Some(asin) = &fill.asin {
            let work_id = expression.as_ref().map(|x| x.work_id.as_str());
            self.add_edition_asin(edition_id, asin, work_id, vouched)
                .await?;
        }

        let cover = lacking(edition.cover_url.as_deref(), fill.cover_url.as_ref());
        let prior_cover = edition.cover_url.clone();
        let mut am: editions::ActiveModel = edition.into();
        am.enrich_source = Set(Some(fill.source.clone()));
        am.enrich_confidence = Set(Some(fill.confidence));
        let now = now_str();
        am.enrich_updated_at = Set(Some(now.clone()));
        am.updated_at = Set(now.clone());
        let still_vouched = expression.as_ref().map(|expression| {
            editions::Column::ExpressionId.in_subquery(
                QuerySelect::query(
                    &mut expressions::Entity::find()
                        .select_only()
                        .column(expressions::Column::Id)
                        .filter(
                            expressions::Column::WorkId
                                .in_subquery(work_while_vouched(&expression.work_id, vouched)),
                        ),
                )
                .take(),
            )
        });
        let Some(cover) = cover else {
            let marked = editions::Entity::update_many()
                .set(am)
                .filter(editions::Column::Id.eq(edition_id))
                .filter(Condition::all().add_option(still_vouched))
                .exec(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            if marked.rows_affected == 0 {
                return self.unfilled(edition_id).await;
            }
            self.bump_taste_inputs(TasteInputKey::Catalog).await?;
            // A fill of subjects, categories or language alone still
            // changes what a taste reads.
            if let Some(expression) = &expression {
                self.mark_taste_row(&expression.work_id).await?;
                self.refresh_taste_work_rows(std::slice::from_ref(&expression.work_id))
                    .await?;
            }
            return Ok(true);
        };
        // Keep a cover another writer supplied after the read. Publish this
        // write and its browse revision in one transaction on every adapter.
        let old_cover_matches = match prior_cover {
            Some(value) => editions::Column::CoverUrl.eq(value),
            None => editions::Column::CoverUrl.is_null(),
        };
        let retain_or_fill = Expr::case(old_cover_matches, cover.clone())
            .finally(Expr::col(editions::Column::CoverUrl));
        let update = editions::Entity::update_many()
            .set(am)
            .col_expr(editions::Column::CoverUrl, retain_or_fill.into())
            .filter(editions::Column::Id.eq(edition_id))
            .filter(Condition::all().add_option(still_vouched));
        let probe = batch::query(
            "SELECT 1 FROM editions WHERE id = ? AND enrich_updated_at = ? AND cover_url = ?",
            vec![
                batch::text(edition_id),
                batch::text(&now),
                batch::text(&cover),
            ],
            1,
        );
        let mut statements = vec![sea_exec(&update)?, bump_if_any(LiveTopic::Library, probe)];
        // Even if a concurrent cover wins, the provenance and other metadata
        // still changed. Mark the catalog taste input in the same transaction.
        statements.extend(taste_input_bump_when(
            TasteInputKey::Catalog,
            "EXISTS (SELECT 1 FROM editions WHERE id = ? AND enrich_updated_at = ?)",
            vec![batch::text(edition_id), batch::text(&now)],
        ));
        if let Some(expression) = &expression {
            statements.extend(super::taste_rows::taste_mark_of_work(
                &expression.work_id,
                &super::taste_rows::mark_time(),
            ));
        }
        let reply = self
            .execute_host_batch(batch::request(
                &format!("enrich-edition-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, 0) == 0 {
            return self.unfilled(edition_id).await;
        }
        // Not every fill publishes an event, so refresh the work's stored
        // taste title here. It moves the held counter only when
        // the fill changed something a taste reads.
        if let Some(expression) = &expression {
            self.refresh_taste_work_rows(std::slice::from_ref(&expression.work_id))
                .await?;
        }
        Ok(true)
    }

    /// What a fill whose write changed no row answers: nothing went wrong
    /// when the edition is still there, since its work's vouching changed
    /// meanwhile and the next run looks it up again.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::NotFound`] when the edition is gone, or
    /// [`LibraryError::Orm`] when the read fails.
    async fn unfilled(&self, edition_id: &str) -> Result<bool> {
        editions::Entity::find_by_id(edition_id.to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|_| false)
            .ok_or_else(|| LibraryError::not_found(crate::EntityKind::Edition, edition_id))
    }

    /// Fills the expression's missing language and tells the index of a
    /// held work in the same transaction. The listing stays as the store
    /// reported it. A concurrent fill or confirmation wins without an event
    /// from this attempt.
    ///
    /// # Returns
    ///
    /// Whether the expression took the language.
    ///
    /// # Errors
    ///
    /// Returns the database error when the batch fails.
    async fn fill_expression_language(
        &self,
        edition_id: &str,
        expression: &expressions::Model,
        language: String,
        vouched: bool,
    ) -> Result<bool> {
        let now = now_str();
        let unchanged = match &expression.language {
            Some(value) => expressions::Column::Language.eq(value.as_str()),
            None => expressions::Column::Language.is_null(),
        };
        let update = expressions::Entity::update_many()
            .col_expr(expressions::Column::Language, Expr::value(language))
            .col_expr(expressions::Column::UpdatedAt, Expr::value(now.clone()))
            .filter(expressions::Column::Id.eq(expression.id.as_str()))
            .filter(unchanged)
            .filter(expressions::Column::WorkId.in_subquery(work_while_vouched(
                &expression.work_id, vouched,
            )));
        // A show and all its episodes share one search document. A holding
        // on any of them keeps it live, even after this episode was removed.
        let event = edition_field_event(
            edition_id,
            "language",
            "language",
            &now,
            "EXISTS (SELECT 1 FROM expressions changed \
             JOIN works base ON base.id = changed.work_id \
             JOIN works w ON w.id = COALESCE(base.parent_work_id, base.id) \
                          OR w.parent_work_id = COALESCE(base.parent_work_id, base.id) \
             JOIN expressions x ON x.work_id = w.id \
             JOIN editions e ON e.expression_id = x.id \
             JOIN store_listings l ON l.edition_id = e.id \
             JOIN holdings h ON h.listing_id = l.id \
             WHERE changed.id = ? AND changed.updated_at = ?)",
            &[batch::text(&expression.id), batch::text(&now)],
        );
        let reply = self.execute_host_batch(batch::request(
            &format!("enrich-language-{}", uuid::Uuid::new_v4()),
            vec![sea_exec(&update)?, event],
        )).await?;
        Ok(batch::rows_affected(&reply, 0) != 0)
    }

    /// Whether the library's vouching for `candidate`'s work changed since
    /// it was read, so that a search it led says nothing of the work now.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn superseded(&self, candidate: &EnrichCandidate) -> Result<bool> {
        Ok(match &candidate.work_id {
            Some(work_id) => self.work_vouched(work_id).await? != candidate.work_vouched,
            None => false,
        })
    }

    /// Whether the library vouches for `work_id` now; `false` when it is
    /// gone.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn work_vouched(&self, work_id: &str) -> Result<bool> {
        Ok(works::Entity::find_by_id(work_id.to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_some_and(|work| work.vouched != 0))
    }

    /// Marks `work_id` for a taste row refresh in a batch of its own, with
    /// a new token ([`super::taste_rows::taste_mark_of_work`]).
    ///
    /// # Errors
    ///
    /// Returns the batch error.
    async fn mark_taste_row(&self, work_id: &str) -> Result<()> {
        let mark = super::taste_rows::taste_mark_of_work(work_id, &super::taste_rows::mark_time());
        self.execute_host_batch(batch::request(
            &format!("enrich-mark-{}", uuid::Uuid::new_v4()),
            mark.to_vec(),
        ))
        .await?;
        Ok(())
    }

    /// The editions among `edition_ids` that `enricher` tried at or after
    /// `since` without filling every gap
    /// ([`LibraryStore::record_enrich_attempt`]).
    ///
    /// # Arguments
    ///
    /// * `enricher` - Which enricher asked (such as `metadata`).
    /// * `edition_ids` - The editions to check.
    /// * `since` - Attempts before this time no longer count.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn enrich_attempted_since(
        &self,
        enricher: &str,
        edition_ids: &[String],
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<HashSet<String>> {
        let rows = find_chunked::<edition_enrich_attempts::Entity, _>(self, edition_ids, |part| {
            edition_enrich_attempts::Entity::find()
                .filter(edition_enrich_attempts::Column::Enricher.eq(enricher))
                .filter(edition_enrich_attempts::Column::EditionId.is_in(part.iter().cloned()))
        })
        .await?;
        Ok(rows
            .into_iter()
            .filter(|row| parse_dt(&row.attempted_at) >= since)
            .map(|row| row.edition_id)
            .collect())
    }

    /// Records that `enricher` tried `edition_id` now and left gaps open,
    /// replacing its earlier attempt.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition asked about.
    /// * `enricher` - Which enricher asked (such as `metadata`).
    /// * `outcome` - How the attempt ended.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails (an edition that
    /// is gone fails its foreign key).
    pub async fn record_enrich_attempt(
        &self,
        edition_id: &str,
        enricher: &str,
        outcome: EnrichAttemptOutcome,
    ) -> Result<()> {
        use sea_orm::sea_query::OnConflict;
        let am = edition_enrich_attempts::ActiveModel {
            edition_id: Set(edition_id.to_string()),
            enricher: Set(enricher.to_string()),
            outcome: Set(outcome.as_str().to_string()),
            attempted_at: Set(now_str()),
        };
        edition_enrich_attempts::Entity::insert(am)
            .on_conflict(
                OnConflict::columns([
                    edition_enrich_attempts::Column::EditionId,
                    edition_enrich_attempts::Column::Enricher,
                ])
                .update_columns([
                    edition_enrich_attempts::Column::Outcome,
                    edition_enrich_attempts::Column::AttemptedAt,
                ])
                .to_owned(),
            )
            .exec_without_returning(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Records `asin` as an identifier of edition `edition_id`; an ASIN
    /// another edition already holds in that marketplace stays there. It is
    /// vouched for when the edition's work is (`vouched`), and not recorded
    /// when the library's vouching for `work_id` is no longer that.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    async fn add_edition_asin(
        &self,
        edition_id: &str,
        asin: &EditionAsin,
        work_id: Option<&str>,
        vouched: bool,
    ) -> Result<()> {
        let Some(key) = bookclerk_resolve::IdentifierKey::new(
            bookclerk_resolve::IdentifierScheme::Asin,
            &asin.value,
            Some(&asin.marketplace),
            &asin.marketplace,
        ) else {
            return Ok(());
        };
        let mut binds = vec![
            batch::text(edition_id),
            batch::text(key.scheme.as_str()),
            batch::text(&key.value),
            batch::text(&key.marketplace),
            batch::text(key.strength().as_str()),
            batch::text_opt(key.strong_key().as_deref()),
            batch::int(i64::from(vouched)),
            batch::text(&now_str()),
        ];
        let still_vouched = match work_id {
            Some(work_id) => {
                binds.extend([batch::text(work_id), batch::int(i64::from(vouched))]);
                " WHERE EXISTS (SELECT 1 FROM works WHERE id = ? AND vouched = ?)"
            }
            None => "",
        };
        // The first edition to hold a strong identifier keeps it: either
        // conflict (the same row, or the strong key on another edition)
        // leaves the table as it is.
        let insert = batch::exec(
            &format!(
                "INSERT OR IGNORE INTO edition_identifiers \
                 (edition_id, scheme, value, marketplace, strength, strong_key, vouched, \
                  created_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?{still_vouched}"
            ),
            binds,
        );
        self.execute_host_batch(batch::request(
            &format!("enrich-asin-{}", uuid::Uuid::new_v4()),
            vec![insert],
        ))
        .await?;
        Ok(())
    }
}

/// Selects the id of `work_id` while the library's vouching for it is still
/// `vouched`, for the filter of a write that depends on it.
fn work_while_vouched(work_id: &str, vouched: bool) -> sea_orm::sea_query::SelectStatement {
    QuerySelect::query(
        &mut works::Entity::find()
            .select_only()
            .column(works::Column::Id)
            .filter(works::Column::Id.eq(work_id))
            .filter(works::Column::Vouched.eq(i64::from(vouched))),
    )
    .take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewBook;
    use crate::test_support::Profile;

    /// Walks every page of candidates with a one-edition page.
    async fn walk(store: &LibraryStore) -> Vec<EnrichCandidate> {
        let mut out = Vec::new();
        let mut after = None;
        loop {
            let page = store
                .enrich_candidates_page(after.as_deref(), 1)
                .await
                .unwrap();
            out.extend(page.candidates);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        out
    }

    #[tokio::test]
    async fn metadata_fill_reports_an_edition_removed_after_the_initial_read() {
        use sea_orm::ConnectionTrait;

        for profile in Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            store
                .upsert_account("audible", "acct", "us", None, true, "audible")
                .await
                .unwrap();
            store
                .upsert_book(&NewBook::minimal("GONE", "acct", "us", "Gone"))
                .await
                .unwrap();
            let edition = walk(store).await.remove(0).edition_id;
            // Filling the language occurs after loading the edition, before
            // writing provenance. Delete it at this precise point in the call.
            kit.connection()
                .execute_unprepared(
                    "CREATE TRIGGER remove_edition AFTER UPDATE OF language ON expressions \
                     BEGIN DELETE FROM editions WHERE expression_id = NEW.id; END",
                )
                .await
                .unwrap();
            let subject = crate::DiscoverSubject::Operator;
            let before = store.taste_input_fence(&subject).await.unwrap();
            let err = store
                .enrich_edition(
                    &edition,
                    &EditionEnrichment {
                        language: Some("en".into()),
                        source: "test".into(),
                        ..Default::default()
                    },
                )
                .await
                .unwrap_err();
            assert!(matches!(err, LibraryError::NotFound(missing)
                if missing.entity == crate::EntityKind::Edition && missing.id.as_deref() == Some(&edition)));
            assert_eq!(
                store.taste_input_fence(&subject).await.unwrap().catalog,
                before.catalog
            );
        }
    }

    /// The library confirms the work between two writes of a fill: what
    /// comes after stays unwritten and the edition is looked up again.
    #[tokio::test]
    async fn a_work_confirmed_during_a_fill_takes_no_more_of_it() {
        use sea_orm::ConnectionTrait;

        for profile in Profile::ALL {
            for cover_url in [None, Some("https://img.example/other.jpg".to_string())] {
                let kit = crate::test_support::sqlite::memory(profile).await;
                let store = kit.store();
                store
                    .upsert_account("audible", "acct", "us", None, true, "audible")
                    .await
                    .unwrap();
                store
                    .upsert_book(&NewBook::minimal("HELD", "acct", "us", "Held"))
                    .await
                    .unwrap();
                let edition = walk(store).await.remove(0).edition_id;
                for setup in [
                    "UPDATE works SET vouched = 0",
                    "CREATE TRIGGER confirm_work AFTER UPDATE OF language ON expressions \
                     BEGIN UPDATE works SET vouched = 1 WHERE id = NEW.work_id; END",
                ] {
                    kit.connection().execute_unprepared(setup).await.unwrap();
                }
                store
                    .enrich_edition(
                        &edition,
                        &EditionEnrichment {
                            language: Some("en".into()),
                            cover_url,
                            source: "test".into(),
                            work_vouched: Some(false),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
                let row = editions::Entity::find_by_id(edition)
                    .one(store.db())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(row.enrich_source, None, "{profile:?}");
                assert_eq!(row.cover_url, None, "{profile:?}");
            }
        }
    }

    #[tokio::test]
    async fn held_editions_are_walked_and_filled_under_every_profile() {
        for profile in Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            for account in ["acct", "other", "gone"] {
                store
                    .upsert_account("libro", account, "us", None, true, "libro")
                    .await
                    .unwrap();
            }
            for account in ["acct", "other"] {
                let mut book = NewBook::minimal("9780441172719", account, "us", "Dune");
                book.plugin_key = "libro".into();
                book.source = "libro".into();
                book.asin = None;
                book.isbn = Some("9780441172719".into());
                book.authors = Some("Frank Herbert".into());
                store.upsert_book(&book).await.unwrap();
            }
            let mut unheld = NewBook::minimal("9780553293357", "gone", "us", "Foundation");
            unheld.plugin_key = "libro".into();
            unheld.source = "libro".into();
            unheld.asin = None;
            store.upsert_book(&unheld).await.unwrap();
            store.revoke_credentials("libro", "gone").await.unwrap();

            let candidates = walk(store).await;
            assert_eq!(candidates.len(), 1, "{name}: only the held edition");
            let dune = &candidates[0];
            assert_eq!(dune.title, "Dune", "{name}");
            assert_eq!(dune.isbn.as_deref(), Some("9780441172719"), "{name}");
            assert_eq!(dune.authors.as_deref(), Some("Frank Herbert"), "{name}");
            assert!(dune.work_id.is_some(), "{name}");
            assert_eq!(dune.description, None, "{name}");
            assert_eq!(dune.enrich_source, None, "{name}");

            let subject = crate::DiscoverSubject::Operator;
            let before_fill = store.taste_input_fence(&subject).await.unwrap();
            let before_cover = store.browse_revision().await.unwrap();
            store
                .enrich_edition(
                    &dune.edition_id,
                    &EditionEnrichment {
                        description: Some("Spice".into()),
                        subjects: Some("Fiction".into()),
                        cover_url: Some("https://img.example/dune.jpg".into()),
                        language: Some("en".into()),
                        source: "metadata:openlibrary".into(),
                        confidence: 0.7,
                        ..EditionEnrichment::default()
                    },
                )
                .await
                .unwrap();
            let after_cover = store.browse_revision().await.unwrap();
            let after_fill = store.taste_input_fence(&subject).await.unwrap();
            assert_eq!(after_fill.catalog, before_fill.catalog + 1, "{name}");
            assert_eq!(
                after_cover,
                before_cover + 2,
                "{name}: work and edition covers publish separately"
            );
            let filled = walk(store).await.remove(0);
            assert_eq!(filled.description.as_deref(), Some("Spice"), "{name}");
            assert_eq!(filled.subjects.as_deref(), Some("Fiction"), "{name}");
            assert_eq!(
                filled.cover_url.as_deref(),
                Some("https://img.example/dune.jpg"),
                "{name}"
            );
            assert_eq!(filled.language.as_deref(), Some("en"), "{name}");
            assert_eq!(
                filled.enrich_source.as_deref(),
                Some("metadata:openlibrary"),
                "{name}"
            );

            // A later enricher only takes what is still missing.
            store
                .enrich_edition(
                    &dune.edition_id,
                    &EditionEnrichment {
                        description: Some("Other".into()),
                        language: Some("fr".into()),
                        source: "audible".into(),
                        confidence: 0.9,
                        ..EditionEnrichment::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(
                store.taste_input_fence(&subject).await.unwrap().catalog,
                after_fill.catalog + 1,
                "{name}: a metadata-only fill still invalidates tastes"
            );
            assert_eq!(
                store.browse_revision().await.unwrap(),
                after_cover,
                "{name}: provenance alone leaves the cover current"
            );
            let again = walk(store).await.remove(0);
            assert_eq!(again.description.as_deref(), Some("Spice"), "{name}");
            assert_eq!(again.language.as_deref(), Some("en"), "{name}");
            assert_eq!(again.enrich_source.as_deref(), Some("audible"), "{name}");

            assert!(matches!(
                store
                    .enrich_edition("no-such-edition", &EditionEnrichment::default())
                    .await,
                Err(LibraryError::NotFound { .. })
            ));
        }
    }

    #[tokio::test]
    async fn a_matched_asin_is_recorded_once_under_every_profile() {
        for profile in Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            store
                .upsert_account("libro", "acct", "us", None, true, "libro")
                .await
                .unwrap();
            for (product, title) in [("9780441172719", "Dune"), ("9780553293357", "Foundation")] {
                let mut book = NewBook::minimal(product, "acct", "us", title);
                book.plugin_key = "libro".into();
                book.source = "libro".into();
                book.asin = None;
                book.narrators = Some("Scott Brick".into());
                book.length_minutes = Some(1260);
                store.upsert_book(&book).await.unwrap();
            }
            let candidates = walk(store).await;
            assert_eq!(candidates.len(), 2, "{name}");
            let first = &candidates[0];
            assert_eq!(first.asin, None, "{name}");
            assert_eq!(first.marketplace, "us", "{name}");
            assert_eq!(first.narrators.as_deref(), Some("Scott Brick"), "{name}");
            assert_eq!(first.duration_minutes, Some(1260), "{name}");

            let fill = EditionEnrichment {
                asin: Some(EditionAsin {
                    value: "b00test01".into(),
                    marketplace: "us".into(),
                }),
                categories: Some("Science Fiction".into()),
                source: "audible".into(),
                confidence: 0.95,
                ..EditionEnrichment::default()
            };
            store
                .enrich_edition(&first.edition_id, &fill)
                .await
                .unwrap();
            // Recording it again, or on another edition, changes nothing.
            store
                .enrich_edition(&first.edition_id, &fill)
                .await
                .unwrap();
            store
                .enrich_edition(&candidates[1].edition_id, &fill)
                .await
                .unwrap();

            let after = walk(store).await;
            assert_eq!(after[0].asin.as_deref(), Some("B00TEST01"), "{name}");
            assert_eq!(after[1].asin, None, "{name}: the first edition keeps it");
            let work_id = after[0].work_id.clone().unwrap();
            let work = works::Entity::find_by_id(work_id)
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                work.categories.as_deref(),
                Some("Science Fiction"),
                "{name}"
            );
            assert_eq!(
                store
                    .held_titles_of_edition(&after[0].edition_id)
                    .await
                    .unwrap()
                    .len(),
                1,
                "{name}"
            );
        }
    }

    #[test]
    fn blank_values_count_as_missing() {
        assert_eq!(present(Some("  ".into())), None);
        assert_eq!(present(Some("x".into())), Some("x".into()));
        let offered = Some("new".to_string());
        assert_eq!(lacking(Some(" "), offered.as_ref()), offered);
        assert_eq!(lacking(None, offered.as_ref()), offered);
        assert_eq!(lacking(Some("old"), offered.as_ref()), None);
    }
}
