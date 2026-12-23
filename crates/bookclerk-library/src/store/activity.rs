//! The jobs the Activity page lists, and the books they are about.
//!
//! A job names its book the way it was asked for: a store's product id, an
//! ASIN, an ISBN, a holding or an edition. The page shows a whole list of
//! jobs, so their ids are resolved together, in a fixed number of chunked
//! reads rather than one lookup per job.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bookclerk_storefront::AccountMatch;
use chrono::{DateTime, Utc};
use sea_orm::sea_query::{Alias, Expr};
use sea_orm::{
    ColumnTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect,
};

use super::acquire_title::case_variants;
use super::library_model::{find_chunked, find_chunked_paged, read_in_chunks};
use super::LibraryStore;
use crate::entities::{edition_acquisitions, edition_identifiers, editions, holdings, jobs, store_listings, works};
use crate::error::{LibraryError, Result};
use crate::models::{AcquireStatus, JobKind, JobRecord, JobState};

/// Most waiting and running jobs listed; the queue's own limit is lower by
/// default.
const ACTIVE_JOBS: u64 = 500;

/// Most kinds of failed work (one per dedup key) looked through for what
/// still needs someone.
const FAILED_WORK: u64 = 200;

/// One job as the Activity page lists it.
#[derive(Debug, Clone)]
pub struct ActivityJob {
    /// The queued command and its state.
    pub job: JobRecord,
    /// The library's book it is about, when it names exactly one.
    pub book: Option<JobBook>,
    /// True for a failed job when the same work was asked for again later or
    /// its book was downloaded since, so nobody has to act on it any more.
    pub superseded: bool,
}

/// When the newest job of one dedup key was created.
#[derive(Debug, FromQueryResult)]
struct NewestOfKey {
    /// The jobs' shared `dedup_key`.
    dedup_key: String,
    /// `created_at` of the newest, as stored.
    newest: String,
}

/// The dedup keys a later run of `job`'s work may carry.
///
/// A download is the same work whether the library paced it or someone asked
/// for it by hand, and a scan or download whether the plan named the account
/// by its exact id or a person by its name.
fn repeat_keys(job: &JobRecord) -> BTreeSet<String> {
    let mut keys = BTreeSet::from([job.dedup_key.clone()]);
    if !matches!(job.kind, JobKind::Acquire | JobKind::Scan) {
        return keys;
    }
    let paces: &[bool] = if job.kind == JobKind::Acquire {
        &[false, true]
    } else {
        &[job.payload.paced]
    };
    for paced in paces {
        for account_match in [AccountMatch::ExactId, AccountMatch::IdOrLabel] {
            let mut again = job.payload.clone();
            again.paced = *paced;
            again.account_match = account_match;
            keys.insert(job.kind.dedup_key(&again));
        }
    }
    keys
}

/// True for the plain download of a book: no repeat of a stored one, no
/// companion PDF, no converted copy.
fn is_plain_download(job: &JobRecord) -> bool {
    job.kind == JobKind::Acquire
        && !job.payload.force
        && !job.payload.pdf_only
        && job.payload.convert.is_none()
}

/// The editions that job title ids name, by the id as the jobs hold it.
type EditionsOfTitles = BTreeMap<String, BTreeSet<String>>;

/// What decides whether a failed job was made up for since.
struct Repeats {
    /// When the newest job of each dedup key was created.
    newest_of_key: HashMap<String, DateTime<Utc>>,
    /// The editions the library has stored.
    acquired: BTreeSet<String>,
    /// When a plain download of each edition was last asked for, among the
    /// jobs listed.
    asked: HashMap<String, DateTime<Utc>>,
}

impl Repeats {
    /// True when `job` failed and nobody has to act on it any more: the same
    /// work was asked for again later, or its book has been downloaded since.
    fn supersede(&self, job: &JobRecord, editions_of: &EditionsOfTitles) -> bool {
        if job.state != JobState::Failed {
            return false;
        }
        let later = |newest: Option<&DateTime<Utc>>| newest.is_some_and(|at| *at > job.created_at);
        if repeat_keys(job)
            .iter()
            .any(|key| later(self.newest_of_key.get(key)))
        {
            return true;
        }
        let title = job.payload.title.as_ref();
        is_plain_download(job)
            && title
                .and_then(|title| editions_of.get(title))
                .is_some_and(|editions| {
                    editions.iter().any(|edition| {
                        self.acquired.contains(edition) || later(self.asked.get(edition))
                    })
                })
    }
}

/// The library's book a job is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobBook {
    /// `works.id`: what the book's page is opened with.
    pub work_id: String,
    /// The work's title.
    pub title: String,
}

/// The ids asked for, by the ASCII-lowercased spelling stored ids are
/// compared under.
struct AskedIds {
    /// Lowercased spelling to every asked-for id written that way.
    by_folded: HashMap<String, BTreeSet<String>>,
    /// Every spelling an exact, indexed comparison tries.
    variants: Vec<String>,
}

impl AskedIds {
    /// Folds `ids`; blank ones are dropped.
    fn new(ids: &BTreeSet<String>) -> Self {
        let mut by_folded: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut variants = BTreeSet::new();
        for id in ids {
            let stored = bookclerk_resolve::stored_product_id(id);
            if stored.is_empty() {
                continue;
            }
            variants.extend(case_variants(&stored));
            by_folded
                .entry(stored.to_ascii_lowercase())
                .or_default()
                .insert(id.clone());
        }
        Self {
            by_folded,
            variants: variants.into_iter().collect(),
        }
    }

    /// The asked-for ids a stored value answers.
    fn asked(&self, stored: &str) -> impl Iterator<Item = &String> {
        self.by_folded
            .get(&stored.to_ascii_lowercase())
            .into_iter()
            .flatten()
    }
}

impl LibraryStore {
    /// The jobs the Activity page shows, newest first: the `newest` jobs,
    /// every older one still waiting or running, and older failures nothing
    /// has repeated since. Frequent upkeep jobs therefore never push a
    /// failed download off the page.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::list_jobs`], or the read error of a
    /// later lookup.
    pub async fn activity_jobs(&self, newest: u64) -> Result<Vec<ActivityJob>> {
        let recent = self.list_jobs(newest).await?;
        let active = self
            .list_jobs_in(&[JobState::Pending, JobState::Running], ACTIVE_JOBS)
            .await?;
        let failed = self.newest_failures().await?;

        let recent_ids: BTreeSet<String> = recent.iter().map(|job| job.id.clone()).collect();
        // A job read twice may have moved on between the reads: the later
        // read is kept.
        let mut by_id: HashMap<String, JobRecord> = HashMap::new();
        for job in recent.into_iter().chain(active).chain(failed) {
            by_id.insert(job.id.clone(), job);
        }
        let mut jobs: Vec<JobRecord> = by_id.into_values().collect();
        jobs.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));

        let mut rows = self.activity_rows(jobs).await?;
        rows.retain(|row| !row.superseded || recent_ids.contains(&row.job.id));
        Ok(rows)
    }

    /// The failed jobs whose work nothing has made up for since, newest
    /// first.
    ///
    /// # Errors
    ///
    /// Returns the read errors of [`Self::activity_jobs`].
    pub async fn open_failures(&self) -> Result<Vec<ActivityJob>> {
        let failed = self.newest_failures().await?;
        if failed.is_empty() {
            return Ok(Vec::new());
        }
        // A download asked for again under another of the book's ids counts,
        // and is among the active ones or has ended as stored or failed.
        let active = self
            .list_jobs_in(&[JobState::Pending, JobState::Running], ACTIVE_JOBS)
            .await?;
        let mut jobs: Vec<JobRecord> = failed.into_iter().chain(active).collect();
        jobs.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        let mut rows = self.activity_rows(jobs).await?;
        rows.retain(|row| row.job.state == JobState::Failed && !row.superseded);
        Ok(rows)
    }

    /// The newest failed job of each kind of work that failed, at most
    /// [`FAILED_WORK`]: one that fails every few minutes takes one place.
    async fn newest_failures(&self) -> Result<Vec<JobRecord>> {
        let newest = Alias::new("newest");
        let work = jobs::Entity::find()
            .select_only()
            .column(jobs::Column::DedupKey)
            .column_as(jobs::Column::CreatedAt.max(), "newest")
            .filter(jobs::Column::State.eq(JobState::Failed.as_str()))
            .group_by(jobs::Column::DedupKey)
            .order_by_desc(Expr::col(newest))
            .limit(FAILED_WORK)
            .into_model::<NewestOfKey>()
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let newest_of: HashMap<String, String> = work
            .into_iter()
            .map(|row| (row.dedup_key, row.newest))
            .collect();
        let keys: Vec<String> = newest_of.keys().cloned().collect();
        let rows = find_chunked::<jobs::Entity, _>(self, &keys, |part| {
            let times = part.iter().filter_map(|key| newest_of.get(key).cloned());
            jobs::Entity::find()
                .filter(jobs::Column::State.eq(JobState::Failed.as_str()))
                .filter(jobs::Column::DedupKey.is_in(part.to_vec()))
                .filter(jobs::Column::CreatedAt.is_in(times))
        })
        .await?;
        self.readable_jobs(rows).await
    }

    /// `jobs` with the books they are about, in the order given.
    async fn activity_rows(&self, jobs: Vec<JobRecord>) -> Result<Vec<ActivityJob>> {
        let titles = jobs.iter().filter_map(|job| job.payload.title.clone());
        let editions_of = self.editions_of_job_titles(&titles.collect()).await?;
        let by_title = self.books_of_editions(&editions_of).await?;
        let works = jobs
            .iter()
            .filter_map(|job| Some(job.payload.branch_request.as_ref()?.work_id.clone()));
        let by_work = self.job_books_by_work(&works.collect()).await?;

        let mut asked: HashMap<String, DateTime<Utc>> = HashMap::new();
        let mut failed_editions = BTreeSet::new();
        for job in jobs.iter().filter(|job| is_plain_download(job)) {
            let title = job.payload.title.as_ref();
            for edition in title.and_then(|id| editions_of.get(id)).into_iter().flatten() {
                let newest = asked.entry(edition.clone()).or_insert(job.created_at);
                *newest = (*newest).max(job.created_at);
                if job.state == JobState::Failed {
                    failed_editions.insert(edition.clone());
                }
            }
        }
        let repeats = Repeats {
            newest_of_key: self.newest_of_keys(&jobs).await?,
            acquired: self.stored_editions(failed_editions).await?,
            asked,
        };
        Ok(jobs
            .into_iter()
            .map(|job| {
                let asked = job.payload.branch_request.as_ref();
                let book = match (asked, job.payload.title.as_ref()) {
                    (Some(asked), _) => by_work.get(&asked.work_id),
                    (None, Some(title)) => by_title.get(title),
                    (None, None) => None,
                };
                ActivityJob {
                    book: book.cloned(),
                    superseded: repeats.supersede(&job, &editions_of),
                    job,
                }
            })
            .collect())
    }

    /// Those of `editions` whose audio the library has stored.
    async fn stored_editions(&self, editions: BTreeSet<String>) -> Result<BTreeSet<String>> {
        let editions: Vec<String> = editions.into_iter().collect();
        Ok(
            find_chunked::<edition_acquisitions::Entity, _>(self, &editions, |part| {
                edition_acquisitions::Entity::find()
                    .filter(edition_acquisitions::Column::EditionId.is_in(part.to_vec()))
                    .filter(
                        edition_acquisitions::Column::Status
                            .eq(AcquireStatus::Acquired.as_str()),
                    )
            })
            .await?
            .into_iter()
            .map(|row| row.edition_id)
            .collect(),
        )
    }

    /// When the newest job of each failed job's work was created.
    async fn newest_of_keys(&self, jobs: &[JobRecord]) -> Result<HashMap<String, DateTime<Utc>>> {
        let keys: BTreeSet<String> = jobs
            .iter()
            .filter(|job| job.state == JobState::Failed)
            .flat_map(repeat_keys)
            .collect();
        let keys: Vec<String> = keys.into_iter().collect();
        let query = |part: &[String]| {
            jobs::Entity::find()
                .select_only()
                .column(jobs::Column::DedupKey)
                .column_as(jobs::Column::CreatedAt.max(), "newest")
                .filter(jobs::Column::DedupKey.is_in(part.to_vec()))
                .group_by(jobs::Column::DedupKey)
        };
        let fits = |part: &[String]| {
            crate::store_support::sea_exec(&query(part))
                .map(|stmt| self.admits_read(&stmt))
                .unwrap_or(true)
        };
        let rows = read_in_chunks(&keys, self.wide_lookup_chunk(), fits, |part| {
            query(part).into_model::<NewestOfKey>().all(&self.db)
        })
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.dedup_key, super::parse_dt(&row.newest)))
            .collect())
    }

    /// The books that job title ids name.
    ///
    /// An id matches, ignoring ASCII case, a store's product id, an ASIN or
    /// ISBN of an edition, a holding id, or an edition id: everything a job
    /// payload's `title` may hold.
    ///
    /// # Arguments
    ///
    /// * `ids` - The ids as the jobs hold them.
    ///
    /// # Returns
    ///
    /// Asked-for id to its book. An id that matches nothing, or books of
    /// more than one work, is left out: the caller shows the id instead of
    /// a guess.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::LibraryError::Orm`] when a read fails.
    pub async fn books_of_job_titles(
        &self,
        ids: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, JobBook>> {
        let editions_of = self.editions_of_job_titles(ids).await?;
        self.books_of_editions(&editions_of).await
    }

    /// Every edition each of the job title ids `ids` names.
    async fn editions_of_job_titles(&self, ids: &BTreeSet<String>) -> Result<EditionsOfTitles> {
        let asked = AskedIds::new(ids);
        if asked.variants.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut editions_of = EditionsOfTitles::new();
        let mut name = |id: &String, edition: &str| {
            editions_of
                .entry(id.clone())
                .or_default()
                .insert(edition.to_string());
        };

        let identifiers = find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            &asked.variants,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Marketplace,
                edition_identifiers::Column::Value,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::Scheme.is_in(["asin", "isbn"]))
                    .filter(edition_identifiers::Column::Value.is_in(part.to_vec()))
            },
        )
        .await?;
        for row in &identifiers {
            for id in asked.asked(&row.value) {
                name(id, &row.edition_id);
            }
        }
        let listings = find_chunked_paged::<store_listings::Entity, _>(
            self,
            &asked.variants,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.to_vec()))
            },
        )
        .await?;
        for row in &listings {
            for id in asked.asked(&row.product_id) {
                name(id, &row.edition_id);
            }
        }
        for row in find_chunked::<editions::Entity, _>(self, &asked.variants, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.to_vec()))
        })
        .await?
        {
            for id in asked.asked(&row.id) {
                name(id, &row.id);
            }
        }
        let held = find_chunked::<holdings::Entity, _>(self, &asked.variants, |part| {
            super::holdings::find_holdings().filter(holdings::Column::Id.is_in(part.to_vec()))
        })
        .await?;
        let held_listings: BTreeSet<String> = held.iter().map(|h| h.listing_id.clone()).collect();
        let held_listings: Vec<String> = held_listings.into_iter().collect();
        let edition_of_listing: HashMap<String, String> =
            find_chunked::<store_listings::Entity, _>(self, &held_listings, |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(part.to_vec()))
            })
            .await?
            .into_iter()
            .map(|listing| (listing.id, listing.edition_id))
            .collect();
        for row in &held {
            if let Some(edition) = edition_of_listing.get(&row.listing_id) {
                for id in asked.asked(&row.id) {
                    name(id, edition);
                }
            }
        }

        Ok(editions_of)
    }

    /// The one book behind each id's editions; an id naming several is left
    /// out.
    async fn books_of_editions(
        &self,
        editions_of: &EditionsOfTitles,
    ) -> Result<BTreeMap<String, JobBook>> {
        let work_of_edition = self
            .works_of_editions(editions_of.values().flatten().cloned().collect())
            .await?;
        let mut work_of_id = BTreeMap::new();
        for (id, editions) in editions_of {
            let mut named: BTreeSet<&String> = editions
                .iter()
                .filter_map(|edition| work_of_edition.get(edition))
                .collect();
            if let (Some(work), true) = (named.pop_first(), named.is_empty()) {
                work_of_id.insert(id.clone(), work.clone());
            }
        }
        let books = self
            .job_books_by_work(&work_of_id.values().cloned().collect())
            .await?;
        Ok(work_of_id
            .into_iter()
            .filter_map(|(id, work)| Some((id, books.get(&work)?.clone())))
            .collect())
    }

    /// The works `work_ids` as jobs show them.
    ///
    /// # Returns
    ///
    /// Work id to its book; a work that no longer exists is left out.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::LibraryError::Orm`] when a read fails.
    pub async fn job_books_by_work(
        &self,
        work_ids: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, JobBook>> {
        let work_ids: Vec<String> = work_ids.iter().cloned().collect();
        Ok(
            find_chunked::<works::Entity, _>(self, &work_ids, |part| {
                works::Entity::find().filter(works::Column::Id.is_in(part.to_vec()))
            })
            .await?
            .into_iter()
            .map(|work| {
                let book = JobBook {
                    work_id: work.id.clone(),
                    title: work.title,
                };
                (work.id, book)
            })
            .collect(),
        )
    }
}
