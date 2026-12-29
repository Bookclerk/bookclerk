//! Durable job-queue methods on [`LibraryStore`].

use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    sea_query::{Expr, Query},
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, StreamTrait,
};
use uuid::Uuid;

use super::{now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::entities::{edition_acquisitions, job_temp_paths, jobs};
use crate::error::{LibraryError, Result};
use crate::models::{
    job_backoff_run_after, AcquireStatus, EnqueueJobSpec, EnqueueOutcome, JobClaimCursor,
    JobClaimPage, JobFence, JobKind, JobPayload, JobRecord, JobResourceClass, JobState,
    JobTempPath, JobTrigger, JOB_PAYLOAD_VERSION,
};
use crate::store_support::{bump_on, exec_bumped_via, sea_probe, Bump, LiveTopic};

/// What [`LibraryStore::sweep_job_leases`] did and found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseSweep {
    /// Jobs moved out of `running` because their lease had run out.
    pub reclaimed: u32,
    /// When the earliest lease still held runs out unless its worker renews
    /// it; `None` when no job is running.
    pub next_expiry: Option<chrono::DateTime<Utc>>,
    /// Ids of the reclaimed jobs that had no try left, so they failed.
    pub failed: Vec<String>,
}

impl LibraryStore {
    /// When the next waiting job of `resource_class` comes due: the
    /// earliest `run_after` of a pending job that is not due yet.
    ///
    /// A job worker that found nothing to claim sleeps until then (or a
    /// commit signal, or its backstop) instead of polling. One index seek
    /// on `idx_jobs_claim`.
    ///
    /// # Arguments
    ///
    /// * `resource_class` - The worker's class.
    /// * `after` - When the claim that found nothing started. A job that came
    ///   due while that claim was in flight is still answered (and is
    ///   claimable at once); one already due before it, which the claim
    ///   passed over, is not, so it cannot spin the worker.
    ///
    /// # Returns
    ///
    /// `None` when no pending job of the class comes due after `after`.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn next_job_due(
        &self,
        resource_class: JobResourceClass,
        after: chrono::DateTime<Utc>,
    ) -> Result<Option<chrono::DateTime<Utc>>> {
        use crate::column_read::SelectColumnExt as _;
        let now_s = after.to_rfc3339();
        let next: Option<String> = jobs::Entity::find()
            .filter(jobs::Column::ResourceClass.eq(resource_class.as_str()))
            .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
            .filter(jobs::Column::RunAfter.gt(now_s))
            .order_by_asc(jobs::Column::RunAfter)
            .limit(1)
            .into_column::<String, _>(jobs::Column::RunAfter)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(next.as_deref().map(parse_dt))
    }

    /// Admit a job in one transaction, coalescing onto an active dedup key.
    ///
    /// # Arguments
    ///
    /// * `spec` - Kind, payload, priority, attempt cap, and pending cap.
    ///
    /// # Returns
    ///
    /// [`EnqueueOutcome::Created`], [`EnqueueOutcome::Duplicate`], or
    /// [`EnqueueOutcome::QueueFull`].
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the database write fails.
    pub async fn enqueue_job(&self, spec: EnqueueJobSpec) -> Result<EnqueueOutcome> {
        if let Some(atomic) = &self.atomic {
            return atomic.enqueue_job(spec).await;
        }
        // In-process fallback for a store opened without an atomic backend
        // (local tools and tests). Hosts attach the database plugin's named
        // atomic operation above; an external adapter refuses this `begin()`.
        // It runs `READ COMMITTED` on PostgreSQL, so reads after the named
        // lock it takes see what committed while it waited.
        let txn = bookclerk_db_exec::begin_for_locks(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        match enqueue_job_on(&txn, self.leftover_in_process(), spec).await {
            Ok(outcome) => {
                txn.commit().await.map_err(LibraryError::Orm)?;
                Ok(outcome)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Claims the next ready job that carries no routing requirements.
    ///
    /// This is the routed claim without a node: it pages through
    /// [`Self::list_job_claim_candidates`] and claims the first job with no
    /// requirements and no pinned node through [`Self::claim_job_by_id`],
    /// so a job resumed after a suspension does not spend an attempt and
    /// its `resume_pending` flag is cleared, exactly as on the daemon's
    /// routed path (#800). Jobs with requirements are left for the routed
    /// claim, which checks the node and takes the job's semaphores.
    ///
    /// A claim that loses its compare-and-swap to another claimer moves on
    /// to the next candidate; a lost reply leaves the job `running` under
    /// `owner` until its lease expires.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or the claim write fails.
    pub async fn claim_next_job(
        &self,
        resource_class: JobResourceClass,
        owner: &str,
        lease_secs: u64,
    ) -> Result<Option<JobRecord>> {
        let mut after: Option<JobClaimCursor> = None;
        loop {
            let page = self
                .list_job_claim_candidates(resource_class, after.as_ref(), UNROUTED_CLAIM_PAGE)
                .await?;
            for job in page.jobs {
                if !job.payload.requires.is_empty() || job.payload.node_id.is_some() {
                    continue;
                }
                if let Some(claimed) = self
                    .claim_job_by_id(&job.id, job.lease_generation, owner, lease_secs)
                    .await?
                {
                    return Ok(Some(claimed));
                }
            }
            match page.next {
                Some(next) => after = Some(next),
                None => return Ok(None),
            }
        }
    }

    /// One page of ready pending jobs of `resource_class`, best first, for a
    /// routed claim.
    ///
    /// Pages are keyset-ordered by `priority DESC, created_at ASC, id ASC`:
    /// pass `None` for the first page and the previous page's
    /// [`JobClaimPage::next`] for the following one, until it is `None`. A
    /// caller that skips every job of a page (for example jobs another node
    /// must run) can therefore still reach the runnable rows behind them.
    ///
    /// Each returned row is readable and not cancel-requested. On the way,
    /// pending rows with an unknown class or an unreadable command become
    /// `invalid_job`, and cancel-requested pending rows become `cancelled`,
    /// exactly as [`Self::claim_next_job`] does. Every write is a CAS on
    /// `state = 'pending'`, so a concurrent claimer is never overwritten.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or write fails.
    pub async fn list_job_claim_candidates(
        &self,
        resource_class: JobResourceClass,
        after: Option<&JobClaimCursor>,
        limit: u64,
    ) -> Result<JobClaimPage> {
        let now_s = Utc::now().to_rfc3339();
        if after.is_none() {
            sanitize_unreadable_pending_on(&self.db, Some(self), &now_s).await?;
        }
        let limit = limit.max(1);
        // Read in pages of at most one reply's rows, each starting after
        // the last row of the one before.
        // A page refused as over a negotiated limit is read again at half
        // the rows from the same cursor, and later pages keep the smaller
        // size, so one large row cannot stall the claim.
        let mut page = super::keyset::result_page(self);
        let mut rows: Vec<jobs::Model> = Vec::new();
        let mut cursor = after.cloned();
        loop {
            let read = u64::try_from(rows.len()).unwrap_or(u64::MAX);
            let mut take = page.min(limit.saturating_sub(read));
            let query = claim_candidates_query(resource_class, &now_s, cursor.as_ref());
            let batch = Box::pin(super::keyset::read_result_page(self, query, &mut take)).await?;
            page = page.min(take);
            let short = u64::try_from(batch.len()).unwrap_or(u64::MAX) < take;
            cursor = batch.last().map(claim_cursor_of);
            rows.extend(batch);
            if short || cursor.is_none() || u64::try_from(rows.len()).unwrap_or(u64::MAX) >= limit {
                break;
            }
        }
        let next = if u64::try_from(rows.len()).unwrap_or(u64::MAX) >= limit {
            rows.last().map(claim_cursor_of)
        } else {
            None
        };
        let mut out = Vec::with_capacity(rows.len());
        for model in rows {
            if model.cancel_requested != 0 {
                self.mark_job_cancelled_cas(
                    &model.id,
                    None,
                    "cancelled",
                    "cancelled by operator",
                    None,
                )
                .await?;
                continue;
            }
            let id = model.id.clone();
            match try_map_job(model) {
                Ok(job) => out.push(job),
                Err(reason) => {
                    mark_pending_job_invalid_on(&self.db, Some(self), &id, &reason, &now_s).await?
                }
            }
        }
        Ok(JobClaimPage { jobs: out, next })
    }

    /// Claims the pending job `job_id` for `owner` with a single CAS, but
    /// only while its lease generation is still `expected_generation`.
    ///
    /// The update matches `state = 'pending'` and `expected_generation`, the
    /// lease generation of the record the caller routed on, so of several
    /// concurrent claimers on any number of connections exactly one moves the
    /// row to `running` (and bumps the generation that fences every later
    /// write). A successful claim therefore always runs at
    /// `expected_generation + 1`, which lets the caller name the claim's
    /// generation (in its permit holders, say) before claiming. A row whose
    /// payload was rewritten after the caller read it
    /// ([`Self::rewrite_pending_job_payload`] bumps the generation) is not
    /// claimed, so a job never runs on requirements its claimer did not
    /// check. No transaction is needed: a pending → running move does not
    /// change the admission count.
    ///
    /// # Arguments
    ///
    /// * `job_id` - The job to claim.
    /// * `expected_generation` - `lease_generation` of the record the caller
    ///   evaluated; a successful claim runs at `expected_generation + 1`.
    /// * `owner` - Worker lease owner written on the row.
    /// * `lease_secs` - Lease length.
    ///
    /// # Returns
    ///
    /// The claimed record, or `None` when the row is missing, not pending,
    /// not yet due, cancel-requested, unreadable, moved past
    /// `expected_generation`, or another claimer won.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or write fails.
    pub async fn claim_job_by_id(
        &self,
        job_id: &str,
        expected_generation: i64,
        owner: &str,
        lease_secs: u64,
    ) -> Result<Option<JobRecord>> {
        let Some(model) = jobs::Entity::find_by_id(job_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let now = Utc::now();
        let now_s = now.to_rfc3339();
        if model.state != JobState::Pending.as_str()
            || model.lease_generation != expected_generation
            || parse_dt(&model.run_after) > now
        {
            return Ok(None);
        }
        let lease_expires =
            (now + Duration::seconds(i64::try_from(lease_secs).unwrap_or(60))).to_rfc3339();
        claim_candidate_on(&self.db, Some(self), model, owner, &lease_expires, &now_s).await
    }

    /// One page of pending jobs in id order, for maintenance passes.
    ///
    /// Pass `None` for the first page and the returned cursor for the next,
    /// until it is `None`. Unlike the claim pages this ignores `run_after`
    /// and the resource class; unreadable rows are skipped (the claim paths
    /// mark them `invalid_job`).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_pending_jobs_page(
        &self,
        after_id: Option<&str>,
        limit: u64,
    ) -> Result<(Vec<JobRecord>, Option<String>)> {
        let limit = limit.max(1);
        let mut query =
            jobs::Entity::find().filter(jobs::Column::State.eq(JobState::Pending.as_str()));
        if let Some(after) = after_id {
            query = query.filter(jobs::Column::Id.gt(after.to_string()));
        }
        let rows = super::keyset::read_keyset_limit(
            self,
            query,
            &[jobs::Column::Id],
            super::keyset::KeyOrder::Ascending,
            limit,
        )
        .await?;
        let next = if u64::try_from(rows.len()).unwrap_or(u64::MAX) >= limit {
            rows.last().map(|row| row.id.clone())
        } else {
            None
        };
        Ok((
            rows.into_iter()
                .filter_map(|row| try_map_job(row).ok())
                .collect(),
            next,
        ))
    }

    /// Makes parked paced acquires that may download on an account ready
    /// to run now, after its pace was relaxed or its pause cleared.
    ///
    /// A paced acquire parked by the pace ([`Self::defer_job`]) waits until
    /// the moment its account was due to download again. When a person or
    /// the operator loosens the limit, the job must look again rather than
    /// sleep out the old deadline. Every pending paced acquire that names
    /// `account_id`, or names no account, and whose `run_after` is later
    /// than now is moved to now; on its next claim it checks the pace and
    /// parks again if it still has to wait. Each write is a compare-and-swap
    /// on `state = 'pending'` and the generation it read, which it bumps, so
    /// a job claimed meanwhile is left alone.
    ///
    /// # Returns
    ///
    /// How many jobs were woken.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or write fails.
    pub async fn wake_paced_acquires(&self, account_id: &str) -> Result<u32> {
        let now = Utc::now();
        let mut woken = 0u32;
        let mut after: Option<String> = None;
        // Pages of 64, or of the database's result cap when it is smaller.
        let page_rows = match self.db_capabilities().max_result_rows {
            0 => 64,
            rows => u64::from(rows).clamp(1, 64),
        };
        loop {
            let (page, next) = self
                .list_pending_jobs_page(after.as_deref(), page_rows)
                .await?;
            for job in page {
                let names_account = job
                    .payload
                    .account
                    .as_deref()
                    .is_none_or(|named| named == account_id);
                if job.kind != JobKind::Acquire
                    || !job.payload.paced
                    || !names_account
                    || job.run_after <= now
                {
                    continue;
                }
                let res = self
                    .exec_bumped(
                        jobs::Entity::update_many()
                            .col_expr(
                                jobs::Column::RunAfter,
                                sea_orm::sea_query::Expr::value(now.to_rfc3339()),
                            )
                            .col_expr(
                                jobs::Column::LeaseGeneration,
                                sea_orm::sea_query::Expr::value(job.lease_generation + 1),
                            )
                            .col_expr(
                                jobs::Column::UpdatedAt,
                                sea_orm::sea_query::Expr::value(now_str()),
                            )
                            .filter(jobs::Column::Id.eq(&job.id))
                            .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
                            .filter(jobs::Column::LeaseGeneration.eq(job.lease_generation)),
                        LiveTopic::Jobs,
                        Bump::Always,
                    )
                    .await?;
                if res == 1 {
                    woken += 1;
                }
            }
            match next {
                Some(next) => after = Some(next),
                None => return Ok(woken),
            }
        }
    }

    /// Brings a pending job's `run_after` forward to `run_after` when it
    /// is due later than that; a job due sooner, or one no longer pending,
    /// is left alone.
    ///
    /// A compare-and-swap on `state = 'pending'` and the generation it read,
    /// which it bumps, so a job claimed meanwhile is never rescheduled.
    ///
    /// # Returns
    ///
    /// `true` when this write moved the job forward.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read or the write fails.
    pub async fn advance_pending_job(&self, id: &str, run_after: DateTime<Utc>) -> Result<bool> {
        let Some(job) = self.get_job(id).await? else {
            return Ok(false);
        };
        if job.state != JobState::Pending || job.run_after <= run_after {
            return Ok(false);
        }
        let res = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::RunAfter,
                        sea_orm::sea_query::Expr::value(run_after.to_rfc3339()),
                    )
                    .col_expr(
                        jobs::Column::LeaseGeneration,
                        sea_orm::sea_query::Expr::value(job.lease_generation + 1),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_str()),
                    )
                    .filter(jobs::Column::Id.eq(id))
                    .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
                    .filter(jobs::Column::LeaseGeneration.eq(job.lease_generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Replaces the payload of a pending job read at `lease_generation`.
    ///
    /// A compare-and-swap on `state = 'pending'` and the generation, which it
    /// also bumps: a claimer that read the row before this write loses its
    /// own CAS (and re-reads), so a concurrent claim is never overwritten and
    /// never runs on the replaced payload.
    ///
    /// # Returns
    ///
    /// `true` when this write won; `false` when the row moved on.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails, or
    /// [`LibraryError::Other`] when the payload cannot be serialized.
    pub async fn rewrite_pending_job_payload(
        &self,
        job_id: &str,
        lease_generation: i64,
        payload: &JobPayload,
    ) -> Result<bool> {
        let payload_json = serde_json::to_string(payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        let res = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::Payload,
                        sea_orm::sea_query::Expr::value(payload_json),
                    )
                    .col_expr(
                        jobs::Column::LeaseGeneration,
                        sea_orm::sea_query::Expr::value(lease_generation + 1),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_str()),
                    )
                    .filter(jobs::Column::Id.eq(job_id))
                    .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
                    .filter(jobs::Column::LeaseGeneration.eq(lease_generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Fails a pending job read at `lease_generation`, terminally.
    ///
    /// A compare-and-swap on `state = 'pending'` and the generation, so a job
    /// a worker claimed meanwhile is left alone. The row leaves the pending
    /// count and frees its dedup key.
    ///
    /// # Returns
    ///
    /// `true` when this write won; `false` when the row moved on.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn fail_pending_job(
        &self,
        job_id: &str,
        lease_generation: i64,
        error_kind: &str,
        error_message: &str,
    ) -> Result<bool> {
        let now = now_str();
        let res = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::State,
                        sea_orm::sea_query::Expr::value(JobState::Failed.as_str()),
                    )
                    .col_expr(
                        jobs::Column::ErrorKind,
                        sea_orm::sea_query::Expr::value(Some(error_kind.to_string())),
                    )
                    .col_expr(
                        jobs::Column::ErrorMessage,
                        sea_orm::sea_query::Expr::value(Some(error_message.to_string())),
                    )
                    .col_expr(
                        jobs::Column::LeaseGeneration,
                        sea_orm::sea_query::Expr::value(lease_generation + 1),
                    )
                    .col_expr(
                        jobs::Column::FinishedAt,
                        sea_orm::sea_query::Expr::value(Some(now.clone())),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .filter(jobs::Column::Id.eq(job_id))
                    .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
                    .filter(jobs::Column::LeaseGeneration.eq(lease_generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Returns a job claimed under `fence` to `pending` without spending an
    /// attempt, as if the claim had not happened.
    ///
    /// Used when the claim is refused at handoff (the node is no longer
    /// trusted with the job), and when a branch gives a claim back unrun.
    /// Whether the claim resumed a suspended job is read from the row
    /// ([`JobPayload::resumed_generation`], recorded by the claim), never
    /// taken from the claimant: a resumed claim did not raise the attempt
    /// count, so the one-shot resume flag is set again; otherwise the count
    /// the claim added is taken back. `keep_spent` keeps the attempt spent
    /// and the job resumable even for a claim that was not a resume (a
    /// checkpointed job given back resumes from its checkpoint). The lease
    /// generation stays bumped, so the released claimer's fence can never
    /// write to the row again.
    ///
    /// # Returns
    ///
    /// `true` when the row was released; `false` when `fence` no longer owns
    /// the running generation.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or write fails, or
    /// [`LibraryError::Other`] when the stored payload is not valid JSON.
    pub async fn release_job_claim(&self, fence: &JobFence, keep_spent: bool) -> Result<bool> {
        let Some(model) = jobs::Entity::find_by_id(&fence.job_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if model.state != JobState::Running.as_str()
            || model.lease_owner.as_deref() != Some(fence.owner.as_str())
            || model.lease_generation != fence.generation
        {
            return Ok(false);
        }
        let mut update = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::State,
                sea_orm::sea_query::Expr::value(JobState::Pending.as_str()),
            )
            .col_expr(
                jobs::Column::LeaseOwner,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::LeaseExpiresAt,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now_str()),
            );
        let mut payload: JobPayload = serde_json::from_str(&model.payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        let resumed = payload.resumed_generation == Some(fence.generation);
        if resumed || keep_spent {
            payload.resume_pending = true;
            let payload_json = serde_json::to_string(&payload)
                .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
            update = update.col_expr(
                jobs::Column::Payload,
                sea_orm::sea_query::Expr::value(payload_json),
            );
        } else {
            update = update.col_expr(
                jobs::Column::AttemptCount,
                sea_orm::sea_query::Expr::value((model.attempt_count - 1).max(0)),
            );
        }
        let res = self
            .exec_bumped(
                update
                    .filter(jobs::Column::Id.eq(&fence.job_id))
                    .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                    .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
                    .filter(jobs::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Refresh the lease when `fence` still owns the running generation.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn heartbeat_job(
        &self,
        fence: &JobFence,
        lease_secs: u64,
        progress: Option<&str>,
    ) -> Result<bool> {
        let now = Utc::now();
        let mut update = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::LeaseExpiresAt,
                sea_orm::sea_query::Expr::value(Some(
                    (now + Duration::seconds(i64::try_from(lease_secs).unwrap_or(60))).to_rfc3339(),
                )),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now.to_rfc3339()),
            )
            .filter(jobs::Column::Id.eq(&fence.job_id))
            .filter(jobs::Column::State.eq(JobState::Running.as_str()))
            .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
            .filter(jobs::Column::LeaseGeneration.eq(fence.generation));
        if let Some(progress) = progress {
            update = update.col_expr(
                jobs::Column::Progress,
                sea_orm::sea_query::Expr::value(Some(progress.to_string())),
            );
        }
        let res = self
            .exec_bumped(update, LiveTopic::Jobs, Bump::Always)
            .await?;
        Ok(res == 1)
    }

    /// Persist progress when `fence` still owns the running generation.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn set_job_progress(&self, fence: &JobFence, progress: &str) -> Result<bool> {
        let res = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::Progress,
                        sea_orm::sea_query::Expr::value(Some(progress.to_string())),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_str()),
                    )
                    .filter(jobs::Column::Id.eq(&fence.job_id))
                    .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                    .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
                    .filter(jobs::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Mark a running job succeeded when `fence` still owns the generation.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn complete_job(&self, fence: &JobFence, progress: Option<&str>) -> Result<bool> {
        self.complete_job_where(fence, progress, false).await
    }

    /// [`Self::complete_job`], but only while the fence's lease has not run
    /// out and the job's cancel has not been requested, both checked in the
    /// same statement, so a lease that lapsed or a cancel that landed while
    /// the caller decided never ends as a success.
    ///
    /// # Returns
    ///
    /// Whether the job was marked succeeded; `false` when the fence no
    /// longer owns it, its lease ran out, or its cancel was requested.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn complete_live_job_unless_cancelled(
        &self,
        fence: &JobFence,
        progress: Option<&str>,
    ) -> Result<bool> {
        self.complete_job_where(fence, progress, true).await
    }

    /// Marks a running job succeeded under `fence`, and with `live_only`
    /// only while its lease has not run out and its cancel is not
    /// requested.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    async fn complete_job_where(
        &self,
        fence: &JobFence,
        progress: Option<&str>,
        live_only: bool,
    ) -> Result<bool> {
        let now = now_str();
        let mut update = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::State,
                sea_orm::sea_query::Expr::value(JobState::Succeeded.as_str()),
            )
            .col_expr(
                jobs::Column::LeaseOwner,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::LeaseExpiresAt,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::FinishedAt,
                sea_orm::sea_query::Expr::value(Some(now.clone())),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(jobs::Column::Id.eq(&fence.job_id))
            .filter(jobs::Column::State.eq(JobState::Running.as_str()))
            .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
            .filter(jobs::Column::LeaseGeneration.eq(fence.generation));
        if live_only {
            // Compared as the reclaim and the job-secret handoff compare it.
            update = update
                .filter(jobs::Column::LeaseExpiresAt.gt(Utc::now().to_rfc3339()))
                .filter(jobs::Column::CancelRequested.eq(0i64));
        }
        if let Some(progress) = progress {
            update = update.col_expr(
                jobs::Column::Progress,
                sea_orm::sea_query::Expr::value(Some(progress.to_string())),
            );
        }
        let res = self
            .exec_bumped(update, LiveTopic::Jobs, Bump::Always)
            .await?;
        Ok(res == 1)
    }

    /// Park a running job as `pending` with a checkpoint, to be claimed again after `wake_at`.
    ///
    /// The CAS matches [`Self::complete_job`]: `state=running` and the caller's fence. On success the
    /// lease is cleared so another replica can claim the next attempt. `payload.checkpoint` is
    /// replaced with `checkpoint` (other payload fields are preserved).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read or update fails, or [`LibraryError::Other`]
    /// when the stored payload is not valid JSON.
    pub async fn suspend_job(
        &self,
        fence: &JobFence,
        checkpoint: &bookclerk_plugin_abi::JobCheckpoint,
        wake_at: chrono::DateTime<Utc>,
    ) -> Result<bool> {
        let Some(model) = jobs::Entity::find_by_id(&fence.job_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if model.state != JobState::Running.as_str()
            || model.lease_owner.as_deref() != Some(fence.owner.as_str())
            || model.lease_generation != fence.generation
        {
            return Ok(false);
        }
        let mut payload: JobPayload = serde_json::from_str(&model.payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        if checkpoint.json.len() > bookclerk_plugin_abi::MAX_CHECKPOINT_BYTES as usize {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "checkpoint of {} bytes exceeds {}",
                checkpoint.json.len(),
                bookclerk_plugin_abi::MAX_CHECKPOINT_BYTES
            )));
        }
        payload.checkpoint = Some(checkpoint.clone());
        payload.resume_pending = true;
        payload.invocation_sequence =
            Some(payload.invocation_sequence.unwrap_or(1).saturating_add(1));
        let payload_json = serde_json::to_string(&payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        let now = now_str();
        let res = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::State,
                        sea_orm::sea_query::Expr::value(JobState::Pending.as_str()),
                    )
                    .col_expr(
                        jobs::Column::Payload,
                        sea_orm::sea_query::Expr::value(payload_json),
                    )
                    .col_expr(
                        jobs::Column::RunAfter,
                        sea_orm::sea_query::Expr::value(wake_at.to_rfc3339()),
                    )
                    .col_expr(
                        jobs::Column::LeaseOwner,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        jobs::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        jobs::Column::Progress,
                        sea_orm::sea_query::Expr::value(Some("suspended".to_string())),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .filter(jobs::Column::Id.eq(&fence.job_id))
                    .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                    .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
                    .filter(jobs::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Parks a running job as `pending` until `wake_at` without spending an
    /// attempt, with `progress` saying why it waits.
    ///
    /// For a job that cannot go on yet and has nothing to resume from, such
    /// as an acquire waiting for its store account's download pace
    /// (`crate::pacing`). Unlike [`Self::suspend_job`] it drops any stored
    /// checkpoint, so the next claim starts fresh. The CAS matches
    /// [`Self::complete_job`]: `state=running` and the caller's fence.
    ///
    /// # Returns
    ///
    /// `true` when the row was parked; `false` when `fence` no longer owns
    /// the running generation.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read or update fails, or
    /// [`LibraryError::Other`] when the stored payload is not valid JSON.
    pub async fn defer_job(
        &self,
        fence: &JobFence,
        wake_at: chrono::DateTime<Utc>,
        progress: &str,
    ) -> Result<bool> {
        let Some(model) = jobs::Entity::find_by_id(&fence.job_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if model.state != JobState::Running.as_str()
            || model.lease_owner.as_deref() != Some(fence.owner.as_str())
            || model.lease_generation != fence.generation
        {
            return Ok(false);
        }
        let mut payload: JobPayload = serde_json::from_str(&model.payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        payload.checkpoint = None;
        payload.resume_pending = true;
        let payload_json = serde_json::to_string(&payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        let res = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::State,
                        sea_orm::sea_query::Expr::value(JobState::Pending.as_str()),
                    )
                    .col_expr(
                        jobs::Column::Payload,
                        sea_orm::sea_query::Expr::value(payload_json),
                    )
                    .col_expr(
                        jobs::Column::RunAfter,
                        sea_orm::sea_query::Expr::value(wake_at.to_rfc3339()),
                    )
                    .col_expr(
                        jobs::Column::LeaseOwner,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        jobs::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        jobs::Column::Progress,
                        sea_orm::sea_query::Expr::value(Some(progress.to_string())),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_str()),
                    )
                    .filter(jobs::Column::Id.eq(&fence.job_id))
                    .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                    .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
                    .filter(jobs::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Replaces `payload.checkpoint` while `fence` still owns the running job.
    ///
    /// Unlike [`Self::suspend_job`], the row stays `running` and `resume_pending`
    /// is left unchanged. A stale fence updates zero rows. Reclaim keeps the
    /// payload, so the next claim observes the checkpoint.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] on database failure, or [`LibraryError::Other`]
    /// when the checkpoint exceeds [`bookclerk_plugin_abi::MAX_CHECKPOINT_BYTES`].
    pub async fn checkpoint_running_job(
        &self,
        fence: &JobFence,
        checkpoint: &bookclerk_plugin_abi::JobCheckpoint,
    ) -> Result<bool> {
        let Some(model) = jobs::Entity::find_by_id(&fence.job_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if model.state != JobState::Running.as_str()
            || model.lease_owner.as_deref() != Some(fence.owner.as_str())
            || model.lease_generation != fence.generation
        {
            return Ok(false);
        }
        if checkpoint.json.len() > bookclerk_plugin_abi::MAX_CHECKPOINT_BYTES as usize {
            return Err(LibraryError::Other(anyhow::anyhow!(
                "checkpoint of {} bytes exceeds {}",
                checkpoint.json.len(),
                bookclerk_plugin_abi::MAX_CHECKPOINT_BYTES
            )));
        }
        let mut payload: JobPayload = serde_json::from_str(&model.payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        payload.checkpoint = Some(checkpoint.clone());
        let payload_json = serde_json::to_string(&payload)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?;
        let res = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::Payload,
                        sea_orm::sea_query::Expr::value(payload_json),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_str()),
                    )
                    .filter(jobs::Column::Id.eq(&fence.job_id))
                    .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                    .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
                    .filter(jobs::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Fail a running job when `fence` still owns the generation.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn fail_job(
        &self,
        fence: &JobFence,
        error_kind: &str,
        error_message: &str,
    ) -> Result<bool> {
        self.fail_job_with(fence, error_kind, error_message, true)
            .await
    }

    /// Fail a running job for good when `fence` still owns the generation:
    /// like [`Self::fail_job`], but the job does not go back to `pending`
    /// whatever attempts it has left. For an outcome another try cannot
    /// change (an interlibrary request its branch no longer lists).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn fail_job_without_retry(
        &self,
        fence: &JobFence,
        error_kind: &str,
        error_message: &str,
    ) -> Result<bool> {
        self.fail_job_with(fence, error_kind, error_message, false)
            .await
    }

    /// [`Self::fail_job`], retrying only when `retryable` is set.
    async fn fail_job_with(
        &self,
        fence: &JobFence,
        error_kind: &str,
        error_message: &str,
        retryable: bool,
    ) -> Result<bool> {
        let Some(model) = jobs::Entity::find_by_id(&fence.job_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if model.state != JobState::Running.as_str()
            || model.lease_owner.as_deref() != Some(fence.owner.as_str())
            || model.lease_generation != fence.generation
        {
            return Ok(false);
        }
        if model.cancel_requested != 0 {
            return self
                .mark_job_cancelled_cas(
                    &fence.job_id,
                    Some(fence),
                    "cancelled",
                    "cancelled by operator",
                    None,
                )
                .await
                .map(|_| true);
        }
        let now = Utc::now();
        let retry = retryable && model.attempt_count < model.max_attempts;
        let attempt_count = model.attempt_count;
        let next_state = if retry {
            JobState::Pending.as_str()
        } else {
            JobState::Failed.as_str()
        };
        let run_after = if retry {
            job_backoff_run_after(attempt_count, now).to_rfc3339()
        } else {
            model.run_after.clone()
        };
        let finished = if retry { None } else { Some(now.to_rfc3339()) };
        let retry_payload = if retry {
            let mut payload: JobPayload = serde_json::from_str(&model.payload).unwrap_or_default();
            if payload.resume_pending {
                payload.resume_pending = false;
                Some(
                    serde_json::to_string(&payload).map_err(|err| {
                        LibraryError::Other(anyhow::anyhow!("job payload: {err}"))
                    })?,
                )
            } else {
                None
            }
        } else {
            None
        };
        let mut update = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::State,
                sea_orm::sea_query::Expr::value(next_state),
            )
            .col_expr(
                jobs::Column::ErrorKind,
                sea_orm::sea_query::Expr::value(Some(error_kind.to_string())),
            )
            .col_expr(
                jobs::Column::ErrorMessage,
                sea_orm::sea_query::Expr::value(Some(error_message.to_string())),
            )
            .col_expr(
                jobs::Column::LeaseOwner,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::LeaseExpiresAt,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::RunAfter,
                sea_orm::sea_query::Expr::value(run_after),
            )
            .col_expr(
                jobs::Column::FinishedAt,
                sea_orm::sea_query::Expr::value(finished),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now.to_rfc3339()),
            );
        if let Some(payload_json) = retry_payload {
            update = update.col_expr(
                jobs::Column::Payload,
                sea_orm::sea_query::Expr::value(payload_json),
            );
        }
        let res = self
            .exec_bumped(
                update
                    .filter(jobs::Column::Id.eq(&fence.job_id))
                    .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                    .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
                    .filter(jobs::Column::LeaseGeneration.eq(fence.generation)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(res == 1)
    }

    /// Cancel a pending job immediately, or flag a running job for cooperative stop.
    ///
    /// Pending and running are handled atomically against claim: a CAS miss
    /// (the worker claimed, or the job left `running`) retries until the row
    /// is terminal, cancelled, or flagged `cancel_requested`.
    ///
    /// # Returns
    ///
    /// The updated record, or `None` when the id is unknown.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn request_job_cancel(&self, id: &str) -> Result<Option<JobRecord>> {
        for _ in 0..16 {
            let Some(model) = jobs::Entity::find_by_id(id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                return Ok(None);
            };
            let state = JobState::parse(&model.state).unwrap_or(JobState::Failed);
            if state.is_terminal() {
                return match try_map_job(model) {
                    Ok(job) => Ok(Some(job)),
                    Err(reason) => {
                        self.mark_invalid_job(id, &reason).await?;
                        self.get_job(id).await
                    }
                };
            }
            if state == JobState::Pending {
                if self
                    .mark_job_cancelled_cas(id, None, "cancelled", "cancelled by operator", None)
                    .await?
                {
                    return self.get_job(id).await;
                }
                continue;
            }
            let res = self
                .exec_bumped(
                    jobs::Entity::update_many()
                        .col_expr(
                            jobs::Column::CancelRequested,
                            sea_orm::sea_query::Expr::value(1i64),
                        )
                        .col_expr(
                            jobs::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now_str()),
                        )
                        .filter(jobs::Column::Id.eq(id))
                        .filter(jobs::Column::State.eq(JobState::Running.as_str())),
                    LiveTopic::Jobs,
                    Bump::Always,
                )
                .await?;
            if res == 1 {
                return self.get_job(id).await;
            }
        }
        self.get_job(id).await
    }

    /// True when a running worker should abort after the current step.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn job_cancel_requested(&self, id: &str) -> Result<bool> {
        let Some(model) = jobs::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        Ok(model.cancel_requested != 0)
    }

    /// Reclaim expired running leases with a conditional `running` update.
    ///
    /// # Returns
    ///
    /// Number of rows moved out of `running`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the update fails.
    pub async fn reclaim_expired_leases(&self) -> Result<u32> {
        Ok(self.sweep_job_leases().await?.reclaimed)
    }

    /// [`Self::reclaim_expired_leases`], also answering when the next lease
    /// runs out.
    ///
    /// The sweep reads every running job anyway, so the answer costs no
    /// further read. An idle worker sleeps no longer than until then, so a
    /// crashed node's job is picked up as its lease ends.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read or an update fails.
    pub async fn sweep_job_leases(&self) -> Result<LeaseSweep> {
        let now = Utc::now();
        let now_s = now.to_rfc3339();
        let running = jobs::Entity::find()
            .filter(jobs::Column::State.eq(JobState::Running.as_str()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let mut n = 0u32;
        let mut next_expiry: Option<chrono::DateTime<Utc>> = None;
        let mut failed = Vec::new();
        for model in running {
            let expires = model.lease_expires_at.as_deref().map(parse_dt);
            if let Some(live) = expires.filter(|at| *at > now) {
                next_expiry = Some(next_expiry.map_or(live, |next| next.min(live)));
                continue;
            }
            if model.cancel_requested != 0 {
                if self
                    .mark_job_cancelled_cas(
                        &model.id,
                        Some(&JobFence {
                            job_id: model.id.clone(),
                            owner: model.lease_owner.clone().unwrap_or_default(),
                            generation: model.lease_generation,
                        }),
                        "cancelled",
                        "cancelled by operator",
                        Some(&now_s),
                    )
                    .await?
                {
                    n += 1;
                }
                continue;
            }
            let terminal = model.attempt_count >= model.max_attempts;
            let next_state = if terminal {
                JobState::Failed.as_str()
            } else {
                JobState::Pending.as_str()
            };
            let finished = if terminal { Some(now_s.clone()) } else { None };
            let res = self
                .exec_bumped(
                    jobs::Entity::update_many()
                        .col_expr(
                            jobs::Column::State,
                            sea_orm::sea_query::Expr::value(next_state),
                        )
                        .col_expr(
                            jobs::Column::LeaseOwner,
                            sea_orm::sea_query::Expr::value(Option::<String>::None),
                        )
                        .col_expr(
                            jobs::Column::LeaseExpiresAt,
                            sea_orm::sea_query::Expr::value(Option::<String>::None),
                        )
                        .col_expr(
                            jobs::Column::ErrorKind,
                            sea_orm::sea_query::Expr::value(Some("lease_expired".to_string())),
                        )
                        .col_expr(
                            jobs::Column::ErrorMessage,
                            sea_orm::sea_query::Expr::value(Some(
                                "worker lease expired; reclaiming after restart".to_string(),
                            )),
                        )
                        .col_expr(
                            jobs::Column::RunAfter,
                            sea_orm::sea_query::Expr::value(now_s.clone()),
                        )
                        .col_expr(
                            jobs::Column::FinishedAt,
                            sea_orm::sea_query::Expr::value(finished),
                        )
                        .col_expr(
                            jobs::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now_s.clone()),
                        )
                        .filter(jobs::Column::Id.eq(&model.id))
                        .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                        .filter(jobs::Column::LeaseGeneration.eq(model.lease_generation))
                        .filter(
                            Condition::any()
                                .add(jobs::Column::LeaseExpiresAt.is_null())
                                .add(jobs::Column::LeaseExpiresAt.lte(now_s.clone())),
                        ),
                    LiveTopic::Jobs,
                    Bump::Always,
                )
                .await?;
            if res == 1 {
                n += 1;
                if terminal {
                    failed.push(model.id);
                }
            }
        }
        Ok(LeaseSweep {
            reclaimed: n,
            next_expiry,
            failed,
        })
    }

    /// Load one job by id, rejecting unreadable rows as `invalid_job`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn get_job(&self, id: &str) -> Result<Option<JobRecord>> {
        let Some(model) = jobs::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        match try_map_job(model) {
            Ok(job) => Ok(Some(job)),
            Err(reason) => {
                self.mark_invalid_job(id, &reason).await?;
                let model = jobs::Entity::find_by_id(id)
                    .one(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?;
                Ok(model.and_then(|m| try_map_job(m).ok()))
            }
        }
    }

    /// List recent jobs, newest first, capped at `limit` (minimum 1).
    ///
    /// A peer writer on the same SQLite file (TRUNCATE journal) can make this
    /// read return `SQLITE_BUSY`. The read is repeated until the lock clears
    /// or the attempt budget is spent. `limit` is unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails for a reason other
    /// than file-lock contention, and [`LibraryError::Unavailable`] when the
    /// lock is still held after the retries.
    pub async fn list_jobs(&self, limit: u64) -> Result<Vec<JobRecord>> {
        let rows = self.list_job_rows_through_lock(None, limit).await?;
        self.readable_jobs(rows).await
    }

    /// List the newest jobs in any of `states`, newest first, capped at
    /// `limit` (minimum 1), read as [`Self::list_jobs`] reads them.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::list_jobs`].
    pub async fn list_jobs_in(&self, states: &[JobState], limit: u64) -> Result<Vec<JobRecord>> {
        let rows = self.list_job_rows_through_lock(Some(states), limit).await?;
        self.readable_jobs(rows).await
    }

    /// Maps job rows, marking one whose stored command cannot be read as
    /// [`JobKind::Invalid`].
    pub(super) async fn readable_jobs(&self, rows: Vec<jobs::Model>) -> Result<Vec<JobRecord>> {
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id = row.id.clone();
            match try_map_job(row) {
                Ok(job) => out.push(job),
                Err(reason) => {
                    self.mark_invalid_job(&id, &reason).await?;
                    if let Some(job) = self.get_job(&id).await? {
                        out.push(job);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Loads job rows, only those in `states` when set, waiting out
    /// `SQLITE_BUSY` / `SQLITE_LOCKED` from a peer writer.
    async fn list_job_rows_through_lock(
        &self,
        states: Option<&[JobState]>,
        limit: u64,
    ) -> Result<Vec<jobs::Model>> {
        super::lock_retry::retry_read_lock(|| async {
            let mut select = jobs::Entity::find();
            if let Some(states) = states {
                select = select
                    .filter(jobs::Column::State.is_in(states.iter().map(|state| state.as_str())));
            }
            super::keyset::read_keyset_limit(
                self,
                select,
                &[jobs::Column::CreatedAt, jobs::Column::Id],
                super::keyset::KeyOrder::Descending,
                limit.max(1),
            )
            .await
        })
        .await
    }

    /// Delete terminal jobs older than `retention_days`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn prune_terminal_jobs(&self, retention_days: u64) -> Result<u64> {
        let cutoff =
            (Utc::now() - Duration::days(i64::try_from(retention_days).unwrap_or(7))).to_rfc3339();
        // A pinned fetch can stay on an offline node's queue beyond its
        // parent's retention date. Keep its original budget and spent slots
        // until every child is terminal. Missing or malformed legacy payloads
        // contribute an empty string, so they cannot mask unrelated parents.
        let active_fetch_parents = Query::select()
            .expr(Expr::cust(
                "CASE WHEN json_valid(payload) = 1 THEN \
                 IFNULL(json_extract(payload, '$.storefront_allowance.fetch_id'), '') \
                 ELSE '' END",
            ))
            .from(jobs::Entity)
            .and_where(jobs::Column::Kind.eq(JobKind::DiscoverCandidates.as_str()))
            .and_where(
                jobs::Column::State.is_in([JobState::Pending.as_str(), JobState::Running.as_str()]),
            )
            .to_owned();
        let terminal_before = || {
            Condition::all()
                .add(jobs::Column::State.is_in([
                    JobState::Succeeded.as_str(),
                    JobState::Failed.as_str(),
                    JobState::Cancelled.as_str(),
                ]))
                .add(jobs::Column::FinishedAt.lte(cutoff.clone()))
                .add(jobs::Column::Id.not_in_subquery(active_fetch_parents.clone()))
        };
        let probe = jobs::Entity::find().filter(terminal_before());
        let res = self
            .exec_bumped(
                jobs::Entity::delete_many().filter(terminal_before()),
                LiveTopic::Jobs,
                Bump::IfAny(sea_probe(&probe)?),
            )
            .await?;
        Ok(res)
    }

    /// Reserve `reserved_bytes` against the job temp quota and register `path`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails, or
    /// [`LibraryError::Other`] when the quota would be exceeded.
    pub async fn reserve_job_temp_path(
        &self,
        job_id: &str,
        path: &str,
        reserved_bytes: u64,
        quota_bytes: u64,
    ) -> Result<()> {
        if let Some(atomic) = &self.atomic {
            return atomic
                .reserve_job_temp_path(job_id, path, reserved_bytes, quota_bytes)
                .await;
        }
        // In-process fallback for a store opened without an atomic backend
        // (local tools and tests). Hosts attach the database plugin's named
        // atomic operation above; an external adapter refuses this `begin()`.
        // It runs `READ COMMITTED` on PostgreSQL, so reads after the named
        // lock it takes see what committed while it waited.
        let txn = bookclerk_db_exec::begin_for_locks(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        match reserve_job_temp_path_on(
            &txn,
            self.leftover_in_process(),
            job_id,
            path,
            reserved_bytes,
            quota_bytes,
        )
        .await
        {
            Ok(()) => {
                txn.commit().await.map_err(LibraryError::Orm)?;
                Ok(())
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Register a scratch path with a zero-byte reservation (legacy helper).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the insert fails.
    pub async fn register_job_temp_path(&self, job_id: &str, path: &str) -> Result<()> {
        self.reserve_job_temp_path(job_id, path, 0, u64::MAX).await
    }

    /// List scratch paths registered for `job_id`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_job_temp_paths(&self, job_id: &str) -> Result<Vec<JobTempPath>> {
        Ok(job_temp_paths::Entity::find()
            .filter(job_temp_paths::Column::JobId.eq(job_id))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_temp_path)
            .collect())
    }

    /// List every registered scratch path (used by the startup sweeper).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn list_all_job_temp_paths(&self) -> Result<Vec<JobTempPath>> {
        Ok(job_temp_paths::Entity::find()
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(map_temp_path)
            .collect())
    }

    /// Drop one scratch-path row after that path is gone from disk.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the delete fails.
    pub async fn unregister_job_temp_path(&self, job_id: &str, path: &str) -> Result<()> {
        job_temp_paths::Entity::delete_many()
            .filter(job_temp_paths::Column::JobId.eq(job_id))
            .filter(job_temp_paths::Column::Path.eq(path))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Sum of reserved scratch bytes across all jobs.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn reserved_temp_bytes(&self) -> Result<u64> {
        let rows = job_temp_paths::Entity::find()
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(rows
            .into_iter()
            .map(|r| u64::try_from(r.reserved_bytes).unwrap_or(0))
            .fold(0u64, u64::saturating_add))
    }

    /// True when any acquire job is currently running.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn has_running_acquire_job(&self) -> Result<bool> {
        let n = jobs::Entity::find()
            .filter(jobs::Column::Kind.eq(JobKind::Acquire.as_str()))
            .filter(jobs::Column::State.eq(JobState::Running.as_str()))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(n > 0)
    }

    /// Edition acquire states left `queued` / `downloading` with no running
    /// acquire job.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    async fn orphaned_acquisitions(&self) -> Result<Vec<edition_acquisitions::Model>> {
        if self.has_running_acquire_job().await? {
            return Ok(Vec::new());
        }
        edition_acquisitions::Entity::find()
            .filter(edition_acquisitions::Column::Status.is_in([
                AcquireStatus::Queued.as_str(),
                AcquireStatus::Downloading.as_str(),
            ]))
            .order_by_asc(edition_acquisitions::Column::EditionId)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Mark orphaned `queued` / `downloading` edition acquire states as
    /// `error` after a crash.
    ///
    /// The state is written as the holding that queued it, with its event;
    /// a state whose holding is gone (its account was revoked since) or
    /// sells another edition now is written on its own, with no title for
    /// an event to name.
    ///
    /// # Returns
    ///
    /// Number of edition states updated.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a status write fails.
    pub async fn reconcile_orphaned_acquire_rows(&self) -> Result<u32> {
        const REASON: &str = "orphaned_after_restart";
        let orphans = self.orphaned_acquisitions().await?;
        let mut n = 0u32;
        for orphan in orphans {
            let title = self
                .title_of_holding(&orphan.holding_id)
                .await?
                .filter(|title| title.edition_id == orphan.edition_id);
            let written = match &title {
                Some(title) => {
                    self.write_title_acquire_status(
                        title,
                        AcquireStatus::Error,
                        orphan.storage_key.as_deref(),
                        Some(REASON),
                    )
                    .await
                }
                None => Err(LibraryError::not_found(
                    crate::error::EntityKind::Book,
                    orphan.holding_id.as_str(),
                )),
            };
            match written {
                Ok(()) => {}
                Err(LibraryError::NotFound(_)) => {
                    // One statement fenced on the row as it was read: it
                    // applies only while the row still names the gone
                    // holding in the orphaned state, so an acquire that
                    // took the edition since (through another holding,
                    // under the row's lock) keeps its state. The fence is
                    // on the row's own columns, which PostgreSQL re-checks
                    // against the latest committed row before updating.
                    let applied = edition_acquisitions::Entity::update_many()
                        .col_expr(
                            edition_acquisitions::Column::Status,
                            Expr::value(AcquireStatus::Error.as_str()),
                        )
                        .col_expr(
                            edition_acquisitions::Column::ErrorMessage,
                            Expr::value(REASON),
                        )
                        .col_expr(
                            edition_acquisitions::Column::UpdatedAt,
                            Expr::value(now_str()),
                        )
                        .filter(edition_acquisitions::Column::EditionId.eq(&orphan.edition_id))
                        .filter(edition_acquisitions::Column::HoldingId.eq(&orphan.holding_id))
                        .filter(edition_acquisitions::Column::Status.eq(&orphan.status))
                        .filter(edition_acquisitions::Column::UpdatedAt.eq(&orphan.updated_at))
                        .exec(&self.db)
                        .await
                        .map_err(LibraryError::Orm)?
                        .rows_affected
                        > 0;
                    if !applied {
                        continue;
                    }
                    bump_on(&self.db, LiveTopic::Library).await?;
                }
                Err(err) => return Err(err),
            }
            n = n.saturating_add(1);
        }
        Ok(n)
    }

    /// Count pending + running jobs (admission cap).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn count_active_jobs(&self) -> Result<i64> {
        count_active_jobs_on(&self.db).await
    }

    /// How many jobs of `kind` are waiting or running.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn count_active_jobs_of(&self, kind: JobKind) -> Result<u64> {
        jobs::Entity::find()
            .filter(jobs::Column::Kind.eq(kind.as_str()))
            .filter(
                jobs::Column::State.is_in([JobState::Pending.as_str(), JobState::Running.as_str()]),
            )
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Whether every job of `ids` is still waiting to start, so each will
    /// read whatever has changed by now.
    ///
    /// # Arguments
    ///
    /// * `ids` - Ids of the jobs, without duplicates.
    ///
    /// # Returns
    ///
    /// `false` also when a job no longer exists, and for no `ids`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn jobs_still_pending(&self, ids: &[String]) -> Result<bool> {
        if ids.is_empty() {
            return Ok(false);
        }
        let mut pending = 0u64;
        for chunk in ids.chunks(crate::store_support::paging::in_chunk(self, 2)) {
            pending = pending.saturating_add(
                jobs::Entity::find()
                    .filter(jobs::Column::Id.is_in(chunk.iter().cloned()))
                    .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
                    .filter(jobs::Column::CancelRequested.eq(0))
                    .count(&self.db)
                    .await
                    .map_err(LibraryError::Orm)?,
            );
        }
        Ok(usize::try_from(pending).is_ok_and(|n| n == ids.len()))
    }

    /// Whether a job of `resource_class` that is claimed before job `id`
    /// waits for a worker now. The job's stored priority counts, so one
    /// raised while it runs ([`Self::raise_job_priority`]) keeps its worker.
    ///
    /// A long job nobody waits for asks this between two steps, to give its
    /// worker up when something else could use it.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn job_waits_above(
        &self,
        resource_class: JobResourceClass,
        id: &str,
    ) -> Result<bool> {
        use crate::column_read::SelectColumnExt as _;
        let Some(job) = self.get_job(id).await? else {
            return Ok(false);
        };
        let found: Option<String> = jobs::Entity::find()
            .filter(jobs::Column::ResourceClass.eq(resource_class.as_str()))
            .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
            .filter(jobs::Column::RunAfter.lte(now_str()))
            .filter(jobs::Column::Priority.gt(job.priority))
            .limit(1)
            .into_column::<String, _>(jobs::Column::Id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(found.is_some())
    }

    /// Raises a waiting or running job to `priority`, for a request someone
    /// waits on that folded into it. A job already as high is unchanged.
    ///
    /// The lease generation stays, so a running job keeps its fence.
    ///
    /// # Returns
    ///
    /// `true` when the job was raised.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub async fn raise_job_priority(&self, id: &str, priority: i64) -> Result<bool> {
        let raised = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::Priority,
                        sea_orm::sea_query::Expr::value(priority),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now_str()),
                    )
                    .filter(jobs::Column::Id.eq(id))
                    .filter(
                        jobs::Column::State
                            .is_in([JobState::Pending.as_str(), JobState::Running.as_str()]),
                    )
                    .filter(jobs::Column::Priority.lt(priority)),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(raised == 1)
    }

    /// True when a job with `dedup_key` was admitted at or after `since`
    /// and is waiting, running or has succeeded.
    ///
    /// Such a job started after `since`, so it read whatever had changed by
    /// then. A retrying event consumer uses this to skip work an earlier
    /// attempt already queued instead of admitting it again.
    ///
    /// # Arguments
    ///
    /// * `dedup_key` - The [`JobKind::dedup_key`] of the job.
    /// * `since` - The moment the job must have been admitted after.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn job_admitted_since(
        &self,
        dedup_key: &str,
        since: chrono::DateTime<Utc>,
    ) -> Result<bool> {
        let newest = jobs::Entity::find()
            .filter(jobs::Column::DedupKey.eq(dedup_key))
            .filter(jobs::Column::State.is_in([
                JobState::Pending.as_str(),
                JobState::Running.as_str(),
                JobState::Succeeded.as_str(),
            ]))
            .order_by_desc(jobs::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(newest.is_some_and(|m| parse_dt(&m.created_at) >= since))
    }

    /// True when a job with `dedup_key` was admitted at or after `since`,
    /// whatever became of it (waiting, running, succeeded, failed or
    /// cancelled).
    ///
    /// A periodic job uses this to admit at most one run per interval, so
    /// a run that failed or was cancelled does not let another start
    /// before the interval is up.
    ///
    /// # Arguments
    ///
    /// * `dedup_key` - The [`JobKind::dedup_key`] of the job.
    /// * `since` - The moment the job must have been admitted after.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn job_admitted_in_any_state_since(
        &self,
        dedup_key: &str,
        since: chrono::DateTime<Utc>,
    ) -> Result<bool> {
        let newest = jobs::Entity::find()
            .filter(jobs::Column::DedupKey.eq(dedup_key))
            .order_by_desc(jobs::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(newest.is_some_and(|m| parse_dt(&m.created_at) >= since))
    }

    /// True when a job with `dedup_key` is waiting or running.
    ///
    /// A Discover page read uses this to say its shelves are being rebuilt
    /// while an event-queued fetch or ranking has not finished.
    ///
    /// # Arguments
    ///
    /// * `dedup_key` - The [`JobKind::dedup_key`] of the job.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn job_is_active(&self, dedup_key: &str) -> Result<bool> {
        let active = jobs::Entity::find()
            .filter(jobs::Column::DedupKey.eq(dedup_key))
            .filter(
                jobs::Column::State.is_in([JobState::Pending.as_str(), JobState::Running.as_str()]),
            )
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(active.is_some())
    }

    /// Rewrite an unreadable command row so it cannot be executed.
    async fn mark_invalid_job(&self, id: &str, reason: &str) -> Result<()> {
        let now = now_str();
        let _ = self
            .exec_bumped(
                jobs::Entity::update_many()
                    .col_expr(
                        jobs::Column::Kind,
                        sea_orm::sea_query::Expr::value(JobKind::Invalid.as_str()),
                    )
                    .col_expr(
                        jobs::Column::ResourceClass,
                        sea_orm::sea_query::Expr::value(JobResourceClass::Network.as_str()),
                    )
                    .col_expr(
                        jobs::Column::Payload,
                        sea_orm::sea_query::Expr::value(invalid_job_payload_json()),
                    )
                    .col_expr(
                        jobs::Column::State,
                        sea_orm::sea_query::Expr::value(JobState::Failed.as_str()),
                    )
                    .col_expr(
                        jobs::Column::ErrorKind,
                        sea_orm::sea_query::Expr::value(Some("invalid_job".to_string())),
                    )
                    .col_expr(
                        jobs::Column::ErrorMessage,
                        sea_orm::sea_query::Expr::value(Some(reason.to_string())),
                    )
                    .col_expr(
                        jobs::Column::LeaseOwner,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        jobs::Column::LeaseExpiresAt,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .col_expr(
                        jobs::Column::FinishedAt,
                        sea_orm::sea_query::Expr::value(Some(now.clone())),
                    )
                    .col_expr(
                        jobs::Column::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .filter(jobs::Column::Id.eq(id))
                    .filter(
                        jobs::Column::State
                            .is_in([JobState::Pending.as_str(), JobState::Running.as_str()]),
                    ),
                LiveTopic::Jobs,
                Bump::Always,
            )
            .await?;
        Ok(())
    }

    /// Cancel when the row is still pending, or still the fenced running attempt.
    ///
    /// When `expired_before` is set, a running cancel also requires
    /// `lease_expires_at` to be null or `<= expired_before` so a live heartbeat
    /// cannot be cancelled by a stale reclaim.
    async fn mark_job_cancelled_cas(
        &self,
        id: &str,
        fence: Option<&JobFence>,
        error_kind: &str,
        error_message: &str,
        expired_before: Option<&str>,
    ) -> Result<bool> {
        let now = now_str();
        let mut update = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::State,
                sea_orm::sea_query::Expr::value(JobState::Cancelled.as_str()),
            )
            .col_expr(
                jobs::Column::CancelRequested,
                sea_orm::sea_query::Expr::value(1i64),
            )
            .col_expr(
                jobs::Column::ErrorKind,
                sea_orm::sea_query::Expr::value(Some(error_kind.to_string())),
            )
            .col_expr(
                jobs::Column::ErrorMessage,
                sea_orm::sea_query::Expr::value(Some(error_message.to_string())),
            )
            .col_expr(
                jobs::Column::LeaseOwner,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::LeaseExpiresAt,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                jobs::Column::FinishedAt,
                sea_orm::sea_query::Expr::value(Some(now.clone())),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(jobs::Column::Id.eq(id));
        update = if let Some(fence) = fence {
            let mut running = update
                .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                .filter(jobs::Column::LeaseOwner.eq(&fence.owner))
                .filter(jobs::Column::LeaseGeneration.eq(fence.generation));
            if let Some(expired_before) = expired_before {
                running = running.filter(
                    Condition::any()
                        .add(jobs::Column::LeaseExpiresAt.is_null())
                        .add(jobs::Column::LeaseExpiresAt.lte(expired_before.to_string())),
                );
            }
            running
        } else {
            update.filter(jobs::Column::State.eq(JobState::Pending.as_str()))
        };
        let res = self
            .exec_bumped(update, LiveTopic::Jobs, Bump::Always)
            .await?;
        Ok(res == 1)
    }
}

/// Serializes admission and quota updates for the current transaction.
///
/// Takes the named [`crate::sql_plan::JOB_QUEUE_LOCK`] transaction lock so
/// `COUNT` then `INSERT` is safe on every engine (`READ COMMITTED`
/// PostgreSQL included); the named-atomic plans name the same lock.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when the lock statement fails.
pub(crate) async fn lock_job_queue<C>(db: &C, in_process: bool) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    crate::sql_plan::lock_in_process(db, in_process, &[crate::sql_plan::job_queue_lock()]).await
}

/// Transactional admission used by the local path and guest atomic execute.
pub(crate) async fn enqueue_job_on<C>(
    db: &C,
    in_process: bool,
    spec: EnqueueJobSpec,
) -> Result<EnqueueOutcome>
where
    C: ConnectionTrait + StreamTrait,
{
    lock_job_queue(db, in_process).await?;
    if spec.kind == JobKind::Invalid {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "cannot enqueue an invalid job kind"
        )));
    }
    if spec.payload.v != JOB_PAYLOAD_VERSION {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "unsupported job payload version {}",
            spec.payload.v
        )));
    }
    let dedup_key = spec.kind.dedup_key(&spec.payload);
    // A key admitted once counts an ended job too (`dedup_admits_once`).
    if crate::models::dedup_admits_once(&dedup_key) {
        if let Some(ended) = jobs::Entity::find()
            .filter(jobs::Column::DedupKey.eq(&dedup_key))
            .order_by_asc(jobs::Column::CreatedAt)
            .one(db)
            .await
            .map_err(LibraryError::Orm)?
        {
            return Ok(EnqueueOutcome::Duplicate {
                existing_id: ended.id,
            });
        }
    }
    if let Some(existing) = find_active_job_by_dedup_on(db, &dedup_key).await? {
        return Ok(EnqueueOutcome::Duplicate {
            existing_id: existing.id,
        });
    }
    let active = count_active_jobs_on(db).await?;
    if active >= spec.max_pending.max(0) {
        return Ok(EnqueueOutcome::QueueFull);
    }
    let now = Utc::now();
    let run_after = spec.run_after.unwrap_or(now);
    let id = format!("{}-{}", spec.kind.as_str(), Uuid::new_v4());
    let payload = serde_json::to_string(&spec.payload)
        .unwrap_or_else(|_| serde_json::json!({"v": JOB_PAYLOAD_VERSION}).to_string());
    let now_s = now.to_rfc3339();
    let am = jobs::ActiveModel {
        id: Set(id.clone()),
        kind: Set(spec.kind.as_str().to_string()),
        state: Set(JobState::Pending.as_str().to_string()),
        priority: Set(spec.priority),
        resource_class: Set(spec.kind.resource_class().as_str().to_string()),
        payload: Set(payload),
        progress: Set(None),
        attempt_count: Set(0),
        max_attempts: Set(spec.max_attempts.max(1)),
        run_after: Set(run_after.to_rfc3339()),
        lease_owner: Set(None),
        lease_expires_at: Set(None),
        dedup_key: Set(dedup_key.clone()),
        error_kind: Set(None),
        error_message: Set(None),
        cancel_requested: Set(0),
        created_at: Set(now_s.clone()),
        updated_at: Set(now_s),
        started_at: Set(None),
        finished_at: Set(None),
        lease_generation: Set(0),
        trace_parent: Set(crate::store::current_trace_parent()),
    };
    match am.insert(db).await {
        Ok(_) => {
            // Inside the caller's local transaction, so it commits with the row.
            bump_on(db, LiveTopic::Jobs).await?;
            Ok(EnqueueOutcome::Created { id })
        }
        Err(err) if is_unique_violation(&err) => {
            if let Some(existing) = find_active_job_by_dedup_on(db, &dedup_key).await? {
                return Ok(EnqueueOutcome::Duplicate {
                    existing_id: existing.id,
                });
            }
            Err(LibraryError::Orm(err))
        }
        Err(err) => Err(LibraryError::Orm(err)),
    }
}

/// Rows read per page by the unrouted claim.
const UNROUTED_CLAIM_PAGE: u64 = 8;

/// Ready pending rows of `resource_class` after `after`, in claim order
/// (`priority DESC, created_at ASC, id ASC`).
fn claim_candidates_query(
    resource_class: JobResourceClass,
    now_s: &str,
    after: Option<&JobClaimCursor>,
) -> sea_orm::Select<jobs::Entity> {
    let mut query = jobs::Entity::find()
        .filter(jobs::Column::ResourceClass.eq(resource_class.as_str()))
        .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
        .filter(jobs::Column::RunAfter.lte(now_s.to_string()));
    if let Some(cursor) = after {
        query = query.filter(
            Condition::any()
                .add(jobs::Column::Priority.lt(cursor.priority))
                .add(
                    Condition::all()
                        .add(jobs::Column::Priority.eq(cursor.priority))
                        .add(jobs::Column::CreatedAt.gt(cursor.created_at.clone())),
                )
                .add(
                    Condition::all()
                        .add(jobs::Column::Priority.eq(cursor.priority))
                        .add(jobs::Column::CreatedAt.eq(cursor.created_at.clone()))
                        .add(jobs::Column::Id.gt(cursor.id.clone())),
                ),
        );
    }
    query
        .order_by_desc(jobs::Column::Priority)
        .order_by_asc(jobs::Column::CreatedAt)
        .order_by_asc(jobs::Column::Id)
}

/// The keyset cursor positioned on `model`.
fn claim_cursor_of(model: &jobs::Model) -> JobClaimCursor {
    JobClaimCursor {
        priority: model.priority,
        created_at: model.created_at.clone(),
        id: model.id.clone(),
    }
}

/// Claims one pending row by compare-and-swap on its lease generation.
///
/// A cancel-requested row is moved to `cancelled` and an unreadable one to
/// `invalid_job` instead; both return `None`, as does a lost CAS.
async fn claim_candidate_on<C: ConnectionTrait>(
    db: &C,
    store: Option<&LibraryStore>,
    model: jobs::Model,
    owner: &str,
    lease_expires: &str,
    now_s: &str,
) -> Result<Option<JobRecord>> {
    if model.cancel_requested != 0 {
        let cancel = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::State,
                sea_orm::sea_query::Expr::value(JobState::Cancelled.as_str()),
            )
            .col_expr(
                jobs::Column::CancelRequested,
                sea_orm::sea_query::Expr::value(1i64),
            )
            .col_expr(
                jobs::Column::FinishedAt,
                sea_orm::sea_query::Expr::value(Some(now_s.to_string())),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now_s.to_string()),
            )
            .filter(jobs::Column::Id.eq(&model.id))
            .filter(jobs::Column::State.eq(JobState::Pending.as_str()));
        exec_bumped_via(db, store, cancel, LiveTopic::Jobs, Bump::Always).await?;
        return Ok(None);
    }
    if let Err(reason) = try_map_job(model.clone()) {
        mark_pending_job_invalid_on(db, store, &model.id, &reason, now_s).await?;
        return Ok(None);
    }
    let mut payload: JobPayload = serde_json::from_str(&model.payload).unwrap_or_default();
    let resuming = payload.resume_pending;
    let attempt = if resuming {
        model.attempt_count.max(1)
    } else {
        model.attempt_count + 1
    };
    let generation = model.lease_generation + 1;
    let payload_json = if resuming {
        payload.resume_pending = false;
        // The release of this claim reads it back
        // ([`LibraryStore::release_job_claim`]).
        payload.resumed_generation = Some(generation);
        Some(
            serde_json::to_string(&payload)
                .map_err(|err| LibraryError::Other(anyhow::anyhow!("job payload: {err}")))?,
        )
    } else {
        None
    };
    let started = model
        .started_at
        .clone()
        .unwrap_or_else(|| now_s.to_string());
    let written_payload = payload_json;
    let claim = JobClaimWrite {
        job_id: &model.id,
        expected_generation: model.lease_generation,
        attempt,
        owner,
        lease_expires,
        generation,
        started: &started,
        now: now_s,
        payload: written_payload.as_deref(),
    };
    let res = match store {
        Some(store) => claim.run(store).await?,
        None => {
            let payload_json = written_payload.clone();
            let mut update = jobs::Entity::update_many()
                .col_expr(
                    jobs::Column::State,
                    sea_orm::sea_query::Expr::value(JobState::Running.as_str()),
                )
                .col_expr(
                    jobs::Column::AttemptCount,
                    sea_orm::sea_query::Expr::value(attempt),
                )
                .col_expr(
                    jobs::Column::LeaseOwner,
                    sea_orm::sea_query::Expr::value(Some(owner.to_string())),
                )
                .col_expr(
                    jobs::Column::LeaseExpiresAt,
                    sea_orm::sea_query::Expr::value(Some(lease_expires.to_string())),
                )
                .col_expr(
                    jobs::Column::LeaseGeneration,
                    sea_orm::sea_query::Expr::value(generation),
                )
                .col_expr(
                    jobs::Column::StartedAt,
                    sea_orm::sea_query::Expr::value(Some(started.clone())),
                )
                .col_expr(
                    jobs::Column::UpdatedAt,
                    sea_orm::sea_query::Expr::value(now_s.to_string()),
                )
                .col_expr(
                    jobs::Column::ErrorKind,
                    sea_orm::sea_query::Expr::value(Option::<String>::None),
                )
                .col_expr(
                    jobs::Column::ErrorMessage,
                    sea_orm::sea_query::Expr::value(Option::<String>::None),
                );
            if let Some(payload_json) = &payload_json {
                update = update.col_expr(
                    jobs::Column::Payload,
                    sea_orm::sea_query::Expr::value(payload_json.clone()),
                );
            }
            let update = update
                .filter(jobs::Column::Id.eq(&model.id))
                .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
                .filter(jobs::Column::LeaseGeneration.eq(model.lease_generation));
            exec_bumped_via(db, None, update, LiveTopic::Jobs, Bump::Always).await?
        }
    };
    if res != 1 {
        return Ok(None);
    }
    // The record this claim wrote, built from the row it matched and the
    // columns it set rather than read back: a later read could already see
    // another writer's change (a cancel, a lease reclaim) and hand this
    // claimer a record it does not own.
    let mut claimed = model;
    claimed.state = JobState::Running.as_str().to_string();
    claimed.attempt_count = attempt;
    claimed.lease_owner = Some(owner.to_string());
    claimed.lease_expires_at = Some(lease_expires.to_string());
    claimed.lease_generation = generation;
    claimed.started_at = Some(started);
    claimed.updated_at = now_s.to_string();
    claimed.error_kind = None;
    claimed.error_message = None;
    if let Some(payload_json) = written_payload {
        claimed.payload = payload_json;
    }
    try_map_job(claimed)
        .map(Some)
        .map_err(|reason| LibraryError::Other(anyhow::anyhow!("claimed unreadable job: {reason}")))
}

/// The columns one job claim writes, run as a skip-locked claim.
struct JobClaimWrite<'a> {
    /// The job being claimed.
    job_id: &'a str,
    /// The lease generation the claimer read; the claim fails when the
    /// row moved on since (a fence against a stale candidate).
    expected_generation: i64,
    /// The attempt count after this claim.
    attempt: i64,
    /// The lease owner (worker id).
    owner: &'a str,
    /// RFC 3339 lease expiry.
    lease_expires: &'a str,
    /// The lease generation after this claim (`expected_generation + 1`).
    generation: i64,
    /// RFC 3339 first start, kept across attempts.
    started: &'a str,
    /// RFC 3339 claim time; also the row's change stamp.
    now: &'a str,
    /// The rewritten payload of a resumed job, when it changes.
    payload: Option<&'a str>,
}

impl JobClaimWrite<'_> {
    /// Claims the job in one batch: an `UPDATE … WHERE id IN (SELECT id
    /// FROM jobs WHERE id = ? AND state = 'pending' AND lease_generation =
    /// ?)` marked as a skip-locked claim, then the live counter bump keyed
    /// to the row's new change stamp.
    ///
    /// Choosing the row and claiming it stay one statement. On PostgreSQL
    /// the subquery passes over a row another transaction holds (`FOR
    /// UPDATE SKIP LOCKED`), so a losing claimer answers "not claimed" at
    /// once instead of waiting for the winner to commit, and a claimer that
    /// claimed nothing takes no counter lock either. SQLite runs the same
    /// statement under its writer lock. Either way the generation guard
    /// fences a stale candidate exactly as the compare-and-swap did.
    ///
    /// # Returns
    ///
    /// The rows claimed: `1`, or `0` when the job was not pending at the
    /// read generation or another claimer holds it.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the batch fails.
    async fn run(&self, store: &LibraryStore) -> Result<u64> {
        use crate::store_support::batch::{exec, int, request, rows_affected, text};
        let mut sets = String::from(
            "state = 'running', attempt_count = ?, lease_owner = ?, lease_expires_at = ?, \
             lease_generation = ?, started_at = ?, updated_at = ?, error_kind = NULL, \
             error_message = NULL",
        );
        let mut params = vec![
            int(self.attempt),
            text(self.owner),
            text(self.lease_expires),
            int(self.generation),
            text(self.started),
            text(self.now),
        ];
        if let Some(payload) = self.payload {
            sets.push_str(", payload = ?");
            params.push(text(payload));
        }
        params.push(text(self.job_id));
        params.push(int(self.expected_generation));
        let claim = exec(
            &format!(
                "UPDATE jobs SET {sets} WHERE id IN (\
                    SELECT id FROM jobs WHERE id = ? AND state = 'pending' \
                    AND lease_generation = ?\
                 )"
            ),
            params,
        );
        let statements = vec![
            claim,
            crate::store_support::bump_if_stamped(LiveTopic::Jobs, self.now)?,
        ];
        let reply = store
            .execute_host_batch_with(
                request(&format!("jobs.claim:{}", Uuid::new_v4()), statements),
                crate::sql_plan::TxnConcurrency {
                    locks: Vec::new(),
                    skip_locked_statements: vec![0],
                },
                8,
            )
            .await?;
        Ok(rows_affected(&reply, 0))
    }
}

/// Transactional quota reservation for one scratch path.
pub(crate) async fn reserve_job_temp_path_on<C>(
    db: &C,
    in_process: bool,
    job_id: &str,
    path: &str,
    reserved_bytes: u64,
    quota_bytes: u64,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    lock_job_queue(db, in_process).await?;
    let rows = job_temp_paths::Entity::find()
        .all(db)
        .await
        .map_err(LibraryError::Orm)?;
    let existing = rows.iter().find(|r| r.job_id == job_id && r.path == path);
    let already = existing
        .map(|r| u64::try_from(r.reserved_bytes).unwrap_or(0))
        .unwrap_or(0);
    let used: u64 = rows
        .iter()
        .map(|r| u64::try_from(r.reserved_bytes).unwrap_or(0))
        .fold(0u64, u64::saturating_add);
    let next_used = used.saturating_sub(already).saturating_add(reserved_bytes);
    if next_used > quota_bytes {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "acquire scratch quota exceeded ({next_used} > {quota_bytes} bytes)"
        )));
    }
    if let Some(existing) = existing {
        let mut am: job_temp_paths::ActiveModel = existing.clone().into();
        am.reserved_bytes = Set(i64::try_from(reserved_bytes).unwrap_or(i64::MAX));
        am.update(db).await.map_err(LibraryError::Orm)?;
        return Ok(());
    }
    let am = job_temp_paths::ActiveModel {
        id: NotSet,
        job_id: Set(job_id.to_string()),
        path: Set(path.to_string()),
        created_at: Set(now_str()),
        reserved_bytes: Set(i64::try_from(reserved_bytes).unwrap_or(i64::MAX)),
    };
    am.insert(db).await.map_err(LibraryError::Orm)?;
    Ok(())
}

/// Loads the oldest pending/running row with `dedup_key`, if any.
async fn find_active_job_by_dedup_on<C: ConnectionTrait>(
    db: &C,
    dedup_key: &str,
) -> Result<Option<JobRecord>> {
    let Some(model) = jobs::Entity::find()
        .filter(jobs::Column::DedupKey.eq(dedup_key))
        .filter(jobs::Column::State.is_in([JobState::Pending.as_str(), JobState::Running.as_str()]))
        .order_by_asc(jobs::Column::CreatedAt)
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    Ok(Some(try_map_job(model).map_err(|reason| {
        LibraryError::Other(anyhow::anyhow!("unreadable active job: {reason}"))
    })?))
}

/// Counts pending + running jobs.
async fn count_active_jobs_on<C: ConnectionTrait>(db: &C) -> Result<i64> {
    let n = jobs::Entity::find()
        .filter(jobs::Column::State.is_in([JobState::Pending.as_str(), JobState::Running.as_str()]))
        .count(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok(i64::try_from(n).unwrap_or(i64::MAX))
}

/// True when `err` is a unique-index conflict (SQLite or Postgres).
fn is_unique_violation(err: &sea_orm::DbErr) -> bool {
    let s = err.to_string();
    s.contains("UNIQUE") || s.contains("unique") || s.contains("23505")
}

/// Rewrites pending rows with an unknown `resource_class` so they cannot
/// occupy the admission cap forever (class-specific claim never sees them).
async fn sanitize_unreadable_pending_on<C: ConnectionTrait>(
    db: &C,
    store: Option<&LibraryStore>,
    now_s: &str,
) -> Result<()> {
    let suspects = jobs::Entity::find()
        .filter(jobs::Column::State.eq(JobState::Pending.as_str()))
        .filter(jobs::Column::ResourceClass.is_not_in(JobResourceClass::ALL.iter().copied()))
        .limit(32)
        .all(db)
        .await
        .map_err(LibraryError::Orm)?;
    for model in suspects {
        mark_pending_job_invalid_on(
            db,
            store,
            &model.id,
            &format!("unknown job resource class `{}`", model.resource_class),
            now_s,
        )
        .await?;
    }
    Ok(())
}

/// Marks one pending row `invalid_job` so it cannot be claimed.
async fn mark_pending_job_invalid_on<C: ConnectionTrait>(
    db: &C,
    store: Option<&LibraryStore>,
    id: &str,
    reason: &str,
    now_s: &str,
) -> Result<()> {
    let mark = jobs::Entity::update_many()
        .col_expr(
            jobs::Column::Kind,
            sea_orm::sea_query::Expr::value(JobKind::Invalid.as_str()),
        )
        .col_expr(
            jobs::Column::ResourceClass,
            sea_orm::sea_query::Expr::value(JobResourceClass::Network.as_str()),
        )
        .col_expr(
            jobs::Column::Payload,
            sea_orm::sea_query::Expr::value(invalid_job_payload_json()),
        )
        .col_expr(
            jobs::Column::State,
            sea_orm::sea_query::Expr::value(JobState::Failed.as_str()),
        )
        .col_expr(
            jobs::Column::ErrorKind,
            sea_orm::sea_query::Expr::value(Some("invalid_job".to_string())),
        )
        .col_expr(
            jobs::Column::ErrorMessage,
            sea_orm::sea_query::Expr::value(Some(reason.to_string())),
        )
        .col_expr(
            jobs::Column::FinishedAt,
            sea_orm::sea_query::Expr::value(Some(now_s.to_string())),
        )
        .col_expr(
            jobs::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now_s.to_string()),
        )
        .filter(jobs::Column::Id.eq(id))
        .filter(jobs::Column::State.eq(JobState::Pending.as_str()));
    exec_bumped_via(db, store, mark, LiveTopic::Jobs, Bump::Always).await?;
    Ok(())
}

/// Valid placeholder envelope written onto `invalid_job` rows.
fn invalid_job_payload_json() -> String {
    serde_json::to_string(&JobPayload::default())
        .unwrap_or_else(|_| format!(r#"{{"v":{JOB_PAYLOAD_VERSION}}}"#))
}

/// Maps a `jobs` row to [`JobRecord`], failing closed on unknown commands.
fn try_map_job(m: jobs::Model) -> std::result::Result<JobRecord, String> {
    let kind = JobKind::parse(&m.kind).ok_or_else(|| format!("unknown job kind `{}`", m.kind))?;
    let state =
        JobState::parse(&m.state).ok_or_else(|| format!("unknown job state `{}`", m.state))?;
    let resource_class = JobResourceClass::parse(&m.resource_class)
        .ok_or_else(|| format!("unknown job resource class `{}`", m.resource_class))?;
    let payload: JobPayload = serde_json::from_str(&m.payload)
        .map_err(|err| format!("malformed job payload JSON: {err}"))?;
    if payload.v != JOB_PAYLOAD_VERSION {
        return Err(format!(
            "unsupported job payload version {} (expected {JOB_PAYLOAD_VERSION})",
            payload.v
        ));
    }
    if JobTrigger::parse(payload.trigger.as_str()).is_none() {
        return Err(format!(
            "unknown job trigger `{}`",
            payload.trigger.as_str()
        ));
    }
    Ok(JobRecord {
        id: m.id,
        kind,
        state,
        priority: m.priority,
        resource_class,
        payload,
        progress: m.progress,
        attempt_count: m.attempt_count,
        max_attempts: m.max_attempts,
        run_after: parse_dt(&m.run_after),
        lease_owner: m.lease_owner,
        lease_expires_at: parse_dt_opt(m.lease_expires_at.as_deref()),
        dedup_key: m.dedup_key,
        error_kind: m.error_kind,
        error_message: m.error_message,
        cancel_requested: m.cancel_requested != 0,
        created_at: parse_dt(&m.created_at),
        updated_at: parse_dt(&m.updated_at),
        started_at: parse_dt_opt(m.started_at.as_deref()),
        finished_at: parse_dt_opt(m.finished_at.as_deref()),
        lease_generation: m.lease_generation,
        trace_parent: bookclerk_config::trace_context::TraceParent::from_stored(&m.trace_parent),
    })
}

/// Maps a `job_temp_paths` row to [`JobTempPath`].
fn map_temp_path(m: job_temp_paths::Model) -> JobTempPath {
    JobTempPath {
        id: m.id,
        job_id: m.job_id,
        path: m.path,
        created_at: parse_dt(&m.created_at),
        reserved_bytes: u64::try_from(m.reserved_bytes).unwrap_or(0),
    }
}
