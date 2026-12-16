//! Store personal-state sync of one store account
//! (`docs/adr/store-personal-state.md`): reads the linked patron's titles
//! here, asks the store for its side, merges field by field against the
//! last agreed baseline, writes what the store won, sends what Bookclerk
//! won, and records the new baselines.
//!
//! It runs on the node that runs the account's storefront, after a scan of
//! the account and from the daemon's `personal_sync` job.

use std::collections::HashMap;

use bookclerk_library::{
    plan_title, LibraryStore, PersonalBaseline, PersonalSyncRun, PersonalSyncTarget, PersonalTitle,
    PulledFields, SourceScope, TitlePlan,
};
use bookclerk_plugin_abi::{
    PersonalStateChange, PersonalStateEntry, PersonalWriteStatus, MAX_PERSONAL_STATE_BATCH,
};

use crate::{ContentSource, PersonalStateQuery, Result, SourceError};

/// Most pages one read of one batch of titles follows, so a store whose
/// cursors never end cannot hold the sync.
const MAX_READ_PAGES: usize = 20;

/// What one sync run of one account did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonalSyncSummary {
    /// Titles the account holds.
    pub titles: usize,
    /// Titles where a store value was written here.
    pub pulled: usize,
    /// Titles sent to the store.
    pub pushed: usize,
    /// Titles the store applied.
    pub applied: usize,
    /// Titles the store refused (its value comes back on the next pull).
    pub refused: usize,
    /// Titles whose write failed (retried on the next run).
    pub failed: usize,
    /// Why nothing ran, when nothing did.
    pub skipped: Option<&'static str>,
}

/// Syncs `account_id`'s patron state with the store.
///
/// Does nothing for a store that declares no personal-state fields, an
/// account whose sync is off, or one with no single linked patron. A
/// failure is recorded on the account's sync row as well as returned.
///
/// # Arguments
///
/// * `library` - The library.
/// * `source` - The account's storefront.
/// * `scope` - The storefront's scope over the library.
/// * `account_id` - The store account.
/// * `work_id` - Sync only this work's titles (after a patron edited it or
///   opened it to play); `None` syncs every title the account holds.
///
/// # Errors
///
/// Returns the store's error (for example
/// [`SourceError::RateLimited`]) or the database error.
pub async fn sync_personal_state(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    work_id: Option<&str>,
) -> Result<PersonalSyncSummary> {
    let support = source.personal_state_support();
    if !support.any() {
        return Ok(PersonalSyncSummary {
            skipped: Some("store syncs no personal state"),
            ..PersonalSyncSummary::default()
        });
    }
    let plugin_key = source.plugin_key();
    let target = library
        .personal_sync_target(plugin_key, account_id)
        .await
        .map_err(library_error)?;
    let (user_id, sync_token) = match target {
        PersonalSyncTarget::Ready {
            user_id,
            sync_token,
        } => (user_id, sync_token),
        PersonalSyncTarget::Disabled => return Ok(skipped("sync is off for the account")),
        PersonalSyncTarget::NoPatron => return Ok(skipped("no patron is linked to the account")),
        PersonalSyncTarget::SharedAccount => {
            return Ok(skipped("more than one patron is linked to the account"))
        }
    };
    let mut run = PersonalSyncRun::default();
    let result = sync_account(
        library,
        source,
        scope,
        account_id,
        user_id,
        work_id,
        sync_token.unwrap_or_default(),
        &mut run,
    )
    .await;
    if let Err(err) = &result {
        run.error = Some(err.to_string());
    }
    library
        .finish_personal_sync(plugin_key, account_id, &run)
        .await
        .map_err(library_error)?;
    result
}

/// A summary for a run that did not start.
fn skipped(why: &'static str) -> PersonalSyncSummary {
    PersonalSyncSummary {
        skipped: Some(why),
        ..PersonalSyncSummary::default()
    }
}

/// Wraps a library error as a storefront one.
fn library_error(err: bookclerk_library::LibraryError) -> SourceError {
    SourceError::Library(Box::new(err))
}

/// The run itself; `run` collects what to record on the sync row.
#[allow(clippy::too_many_arguments)] // One run's inputs, passed once.
async fn sync_account(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    user_id: i64,
    work_id: Option<&str>,
    sync_token: String,
    run: &mut PersonalSyncRun,
) -> Result<PersonalSyncSummary> {
    let support = source.personal_state_support();
    let plugin_key = source.plugin_key();
    let titles = library
        .personal_sync_titles(plugin_key, account_id, user_id, work_id)
        .await
        .map_err(library_error)?;
    let mut summary = PersonalSyncSummary {
        titles: titles.len(),
        ..PersonalSyncSummary::default()
    };
    let remote = read_remote(
        source,
        scope,
        account_id,
        &titles,
        sync_token,
        support.reads.clone(),
        run,
    )
    .await?;
    run.pulled = true;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let mut plans: Vec<(&PersonalTitle, TitlePlan)> = Vec::with_capacity(titles.len());
    for title in &titles {
        let plan = plan_title(
            &title.product_id,
            &title.local,
            remote.get(&title.product_id),
            title.baseline.as_ref(),
            support.reads.clone(),
            support.writes.clone(),
            now_ms,
        );
        plans.push((title, plan));
    }
    let mut baselines: Vec<(String, PersonalBaseline)> = Vec::new();
    for (title, plan) in &mut plans {
        if !plan.pull.is_empty() {
            let written = library
                .apply_personal_pull(user_id, title, &plan.pull)
                .await
                .map_err(library_error)?;
            // A field the patron changed while the store was read keeps
            // its old baseline, so the next run merges it again.
            keep_unwritten(plan, title.baseline.as_ref(), written);
            summary.pulled += 1;
        }
        if title.baseline.as_ref() != Some(&plan.baseline) {
            baselines.push((title.product_id.clone(), plan.baseline.clone()));
        }
    }
    library
        .record_personal_baselines(plugin_key, account_id, &baselines)
        .await
        .map_err(library_error)?;

    let pushes: Vec<(&TitlePlan, PersonalStateChange)> = plans
        .iter()
        .filter_map(|(_, plan)| plan.push.clone().map(|change| (plan, change)))
        .collect();
    summary.pushed = pushes.len();
    let mut pushed: Vec<(String, PersonalBaseline)> = Vec::new();
    for part in pushes.chunks(MAX_PERSONAL_STATE_BATCH) {
        let changes: Vec<PersonalStateChange> =
            part.iter().map(|(_, change)| change.clone()).collect();
        let outcomes = source
            .write_personal_state(scope, account_id, &changes)
            .await?;
        let by_product: HashMap<&str, PersonalWriteStatus> = outcomes
            .iter()
            .map(|outcome| (outcome.product_id.as_str(), outcome.status))
            .collect();
        for (plan, change) in part {
            let product_id = change.entry.product_id.as_str();
            match by_product.get(product_id) {
                // Applied: both sides now hold Bookclerk's values. Refused:
                // the store keeps its own, and recording Bookclerk's values
                // as agreed lets the next pull bring the store's back
                // instead of pushing the same refused change forever.
                Some(PersonalWriteStatus::Applied) => {
                    summary.applied += 1;
                    pushed.push((product_id.to_owned(), plan.pushed.clone()));
                }
                Some(PersonalWriteStatus::Refused) => {
                    summary.refused += 1;
                    pushed.push((product_id.to_owned(), plan.pushed.clone()));
                }
                Some(PersonalWriteStatus::Failed | PersonalWriteStatus::Unknown) | None => {
                    summary.failed += 1;
                }
            }
        }
    }
    library
        .record_personal_baselines(plugin_key, account_id, &pushed)
        .await
        .map_err(library_error)?;
    run.pushed = true;
    Ok(summary)
}

/// Puts back the old baseline of each field `plan` pulled but the store
/// did not write, in both the post-pull and the post-push baselines.
fn keep_unwritten(plan: &mut TitlePlan, old: Option<&PersonalBaseline>, written: PulledFields) {
    let pull = &plan.pull;
    let old = old.cloned().unwrap_or_default();
    if pull.position.is_some() && !written.position {
        plan.baseline.position.clone_from(&old.position);
        plan.pushed.position.clone_from(&old.position);
    }
    if pull.finished.is_some() && !written.finished {
        plan.baseline.finished.clone_from(&old.finished);
        plan.pushed.finished.clone_from(&old.finished);
    }
    if pull.ratings.is_some() && !written.ratings {
        plan.baseline.ratings.clone_from(&old.ratings);
        plan.pushed.ratings.clone_from(&old.ratings);
    }
    if pull.review.is_some() && !written.review {
        plan.baseline.review.clone_from(&old.review);
        plan.pushed.review.clone_from(&old.review);
    }
}

/// The store's entries for `titles`, by product id, read in batches.
async fn read_remote(
    source: &dyn ContentSource,
    scope: &SourceScope,
    account_id: &str,
    titles: &[PersonalTitle],
    sync_token: String,
    fields: bookclerk_plugin_abi::PersonalFields,
    run: &mut PersonalSyncRun,
) -> Result<HashMap<String, PersonalStateEntry>> {
    let mut remote: HashMap<String, PersonalStateEntry> = HashMap::new();
    let reads_any = fields.position || fields.finished || fields.ratings || fields.review;
    if !reads_any {
        return Ok(remote);
    }
    for part in titles.chunks(MAX_PERSONAL_STATE_BATCH) {
        let mut query = PersonalStateQuery {
            product_ids: part.iter().map(|t| t.product_id.clone()).collect(),
            sync_token: sync_token.clone(),
            cursor: String::new(),
            fields: fields.clone(),
        };
        for _ in 0..MAX_READ_PAGES {
            let Some(page) = source
                .read_personal_state(scope, account_id, &query)
                .await?
            else {
                return Ok(remote);
            };
            if !page.sync_token.is_empty() {
                run.sync_token = Some(page.sync_token.clone());
            }
            for entry in page.entries {
                remote.insert(entry.product_id.clone(), entry);
            }
            if page.next_cursor.is_empty() {
                break;
            }
            query.cursor = page.next_cursor;
        }
    }
    Ok(remote)
}

#[cfg(test)]
#[path = "personal_sync_tests.rs"]
mod tests;
