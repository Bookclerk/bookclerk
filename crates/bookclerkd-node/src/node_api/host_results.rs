//! What a host's scan and acquire send back over the node socket (H-4
//! step 9; decisions 4 and 6).
//!
//! | Frame | Answer |
//! |---|---|
//! | `scan.results` | `scan.accepted {batch, upserted}`, `lost`, or `error {code: "refused"}` |
//! | `scan.removed` | `scan.accepted {batch, upserted}` (holdings removed), `lost`, or `error {code: "refused"}` |
//! | `scan.pass_end` | `scan.accepted {batch: 0, upserted}` (holdings removed), `lost`, or `error {code: "refused"}` |
//! | `acquire.plan` | `acquire.targets {targets, destinations}`, `lost`, or `error` |
//! | `copy.offer` | `upload.granted {upload_id, sealed_token, expires_in_secs}`, `lost`, or `error` |
//!
//! A scan's rows are parsed as the guest's `ScanBook` and handed to
//! [`accept_scan_rows`] (a record that maps onto no row goes as a sighting,
//! so the pass still counts it listed), which checks the fence, the node's trust and
//! every row's account on each batch before it writes any row; the host
//! never writes library SQL. After its rows, each account's pass reports
//! the ids a delta pass found gone ([`accept_scan_removed`]) and how it
//! ended ([`accept_scan_pass_end`]: its sync token, and the prune after a
//! complete full pass), under the same checks. An acquire asks for its titles (the owner's
//! pending rows the job covers, with every destination deployed on this
//! node and that destination's own options, so the host names each
//! destination's files as a local acquire would, and each title's target
//! set: the destinations whose filter takes it), then offers each title's
//! copy ([`copy_offer`]), which this node takes through its own acquire;
//! the upload's token is sealed to the host's box key and bound to the
//! node, job, fence and upload, so it is never frame text.

use bookclerk_control_plane::{
    accept_scan_pass_end, accept_scan_removed, accept_scan_rows, grant_copy_offer, job_titles,
    live_remote_job, HandedPassEnd, ScanAccept, ScanSighting, UploadGrant,
};
use bookclerk_library::{AcquireTitle, JobKind, LibraryStore};
use bookclerk_node_proto::{
    seal_upload_token, AcquireTarget, Body, CallNumber, Frame, PlanDestination, TargetTitle,
    MAX_FRAME_BYTES, MAX_SCAN_BATCH_ROWS, MAX_SCAN_ROW_BYTES,
};
use zeroize::Zeroize as _;

use super::work::{error, lost, HostContext};

/// Most titles one `acquire.targets` answer carries; the host asks again
/// for the rest.
const MAX_PLAN_TARGETS: usize = 100;

/// Most titles one `acquire.plan` looks at (#689): a title another
/// account's title already acquired adds no target, so the target cap
/// alone does not bound a plan's work. A plan that stops here says where
/// to ask again (`next`).
const MAX_PLAN_TITLES_CHECKED: usize = 500;

/// One `scan.results` batch as the host sent it.
pub(super) struct ScanBatch<'a> {
    /// Plugin whose scan produced the rows.
    pub plugin_key: &'a str,
    /// The host's batch counter, echoed in the answer.
    pub batch: u64,
    /// The rows, each a `ScanBook`.
    pub rows: Vec<serde_json::Value>,
}

/// `scan.results`: validates and writes one batch of a host scan's rows.
pub(super) async fn scan_results(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    job_id: String,
    fence: i64,
    scan: ScanBatch<'_>,
) -> bookclerk_library::Result<Frame> {
    let ScanBatch {
        plugin_key,
        batch,
        rows,
    } = scan;
    if rows.len() > MAX_SCAN_BATCH_ROWS {
        return Ok(error(id, "refused", "batch_too_large"));
    }
    let mut books = Vec::with_capacity(rows.len());
    // Records that map onto no flat row (an ebook, say) were still listed,
    // so they are carried as sightings: a complete full pass must not prune
    // them.
    let mut sightings = Vec::new();
    for row in rows {
        if row.to_string().len() > MAX_SCAN_ROW_BYTES {
            return Ok(error(id, "refused", "row_too_large"));
        }
        let Ok(book) = serde_json::from_value::<bookclerk_plugin_abi::ScanBook>(row) else {
            return Ok(error(id, "refused", "invalid_row"));
        };
        let sighting = ScanSighting {
            account_id: book.account_id.clone(),
            product_id: book.product_id.clone(),
        };
        match bookclerk_source::abi::scanned_title(plugin_key, book) {
            Some(title) => books.push(title),
            None => sightings.push(sighting),
        }
    }
    Ok(
        match accept_scan_rows(
            library,
            &host.node_id,
            &job_id,
            fence,
            plugin_key,
            books,
            sightings,
        )
        .await?
        {
            ScanAccept::Accepted { upserted } => {
                tracing::info!(
                    node_id = %host.node_id,
                    job_id = %job_id,
                    fence,
                    batch,
                    upserted,
                    "wrote a host's scan results"
                );
                Frame::new(id, Body::ScanAccepted { batch, upserted })
            }
            ScanAccept::Lost => lost(id, job_id, fence),
            ScanAccept::Refused(reason) => {
                tracing::warn!(
                    node_id = %host.node_id,
                    job_id = %job_id,
                    fence,
                    batch,
                    reason,
                    "refused a host's scan results"
                );
                error(id, "refused", reason)
            }
        },
    )
}

/// One account's report after a host scan's rows: removals or its end.
pub(super) enum PassReport<'a> {
    /// `scan.removed`: product ids a delta pass found gone.
    Removed {
        /// The host's batch counter, echoed in the answer.
        batch: u64,
        /// The ids.
        product_ids: &'a [String],
    },
    /// `scan.pass_end`: how the pass ended.
    End(HandedPassEnd<'a>),
}

/// One account's report as the host sent it.
pub(super) struct ScanPass<'a> {
    /// The job's source plugin.
    pub plugin_key: &'a str,
    /// The account the report is about.
    pub account_id: &'a str,
    /// What it reports.
    pub report: PassReport<'a>,
}

/// `scan.removed` / `scan.pass_end`: applies one account's report.
pub(super) async fn scan_pass_report(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    job_id: String,
    fence: i64,
    pass: ScanPass<'_>,
) -> bookclerk_library::Result<Frame> {
    let ScanPass {
        plugin_key,
        account_id,
        report,
    } = pass;
    let (batch, accepted) = match report {
        PassReport::Removed { batch, product_ids } => (
            batch,
            accept_scan_removed(
                library,
                &host.node_id,
                &job_id,
                fence,
                plugin_key,
                account_id,
                product_ids,
            )
            .await?,
        ),
        PassReport::End(end) => (
            0,
            accept_scan_pass_end(library, &host.node_id, &job_id, fence, plugin_key, end).await?,
        ),
    };
    Ok(match accepted {
        ScanAccept::Accepted { upserted } => {
            tracing::info!(
                node_id = %host.node_id,
                job_id = %job_id,
                fence,
                batch,
                removed = upserted,
                "applied a host scan's pass report"
            );
            Frame::new(id, Body::ScanAccepted { batch, upserted })
        }
        ScanAccept::Lost => lost(id, job_id, fence),
        ScanAccept::Refused(reason) => {
            tracing::warn!(
                node_id = %host.node_id,
                job_id = %job_id,
                fence,
                batch,
                reason,
                "refused a host scan's pass report"
            );
            error(id, "refused", reason)
        }
    })
}

/// The podcast parent of `title`, when `title` is an episode whose show the
/// same store account holds here: the title an acquire names an episode's
/// folder from when episodes are saved to the parent's folder.
///
/// # Errors
///
/// Returns the store's read error.
async fn podcast_parent(
    library: &LibraryStore,
    title: &AcquireTitle,
) -> bookclerk_library::Result<Option<AcquireTitle>> {
    if !bookclerk_library::is_episode(title.content_kind) {
        return Ok(None);
    }
    let Some(show) = title.series_product_id.as_deref() else {
        return Ok(None);
    };
    Ok(library
        .acquire_titles_named(Some(&title.account_id), show)
        .await?
        .into_iter()
        .find(|parent| {
            parent.plugin_key == title.plugin_key
                && parent.account_id == title.account_id
                && bookclerk_library::is_podcast_parent(parent.content_kind)
        }))
}

/// `title` as an acquire target names it ([`TargetTitle`]).
fn target_title(title: &AcquireTitle) -> TargetTitle {
    TargetTitle {
        product_id: title.product_id.clone(),
        source: title.source.clone(),
        marketplace: title.marketplace.clone(),
        asin: title.asin.clone(),
        isbn: title.isbn.clone(),
        title: title.title.clone(),
        subtitle: title.subtitle.clone(),
        authors: title.authors.clone(),
        narrators: title.narrators.clone(),
        series: title.series.clone(),
        series_index: title.series_index.clone(),
        series_product_id: title.series_product_id.clone(),
        publisher: title.publisher.clone(),
        categories: title.categories.clone(),
        length_minutes: title.length_minutes,
        is_abridged: title.is_abridged,
        content_kind: title.content_kind.to_string(),
        purchased_at: title.purchased_at.map(|at| at.to_rfc3339()),
        published_at: title.published_at.map(|at| at.to_rfc3339()),
    }
}

/// The `<call number>` of `edition_id`, as a target carries it.
fn target_call_number(edition_id: &str) -> Option<CallNumber> {
    bookclerk_library::call_number(edition_id).and_then(|id| CallNumber::try_from(id).ok())
}

/// The titles an `acquire.plan` considers, in holding-id order (`holding`
/// reads each one's) and only those after the branch's cursor (`after`,
/// the last target it already tried this run), so titles that failed
/// earlier in the run never fill the plan's cap ahead of ones not tried
/// yet. `after` is the branch's text and is only compared.
pub(super) fn plan_order<T>(
    mut titles: Vec<T>,
    after: Option<&str>,
    holding: impl Fn(&T) -> &str,
) -> Vec<T> {
    if let Some(after) = after {
        titles.retain(|title| holding(title) > after);
    }
    titles.sort_by(|a, b| holding(a).cmp(holding(b)));
    titles
}

/// `acquire.plan`: the titles the job still needs, and how to name them.
pub(super) async fn acquire_plan(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    job_id: String,
    fence: i64,
    after: Option<&str>,
) -> bookclerk_library::Result<Frame> {
    let Some(job) = live_remote_job(library, &host.node_id, &job_id, fence).await? else {
        return Ok(lost(id, job_id, fence));
    };
    if job.kind != JobKind::Acquire {
        return Ok(error(id, "refused", "not_an_acquire"));
    }
    let destinations = match super::uploads::owner_destinations(&host.state).await {
        Ok(destinations) if !destinations.is_empty() => destinations,
        _ => return Ok(error(id, "unavailable", "no_destination")),
    };
    let download_episodes = host.state.config.read().await.library.download_episodes;
    // Read once per plan: every title of one answer is placed by the same
    // filters, and a filter that cannot be read fails the plan rather than
    // sending a title where it said not to.
    let filters = super::uploads::owner_filters(library, &destinations).await?;
    // The same scope `complete` checks before it completes the job.
    let Some(titles) = job_titles(library, &host.node_id, &job).await? else {
        return Ok(lost(id, job_id, fence));
    };
    // The plan leaves acquired titles out (below), so a destination that
    // lacks an acquired edition gets its copy from this node instead, at
    // the start of each run (#689).
    if after.is_none() {
        crate::hooks::spawn_stored_copies(host.state.clone());
    }
    let mut targets = Vec::new();
    // The last title looked at, and whether any was left unlooked at.
    let mut last_checked: Option<String> = None;
    let mut stopped_early = false;
    for (checked, title) in plan_order(titles, after, |title| title.holding_id.as_str())
        .into_iter()
        .enumerate()
    {
        if targets.len() >= MAX_PLAN_TARGETS || checked >= MAX_PLAN_TITLES_CHECKED {
            stopped_early = true;
            break;
        }
        last_checked = Some(title.holding_id.clone());
        // Only titles whose audio is not acquired on their edition, exactly
        // what `complete` waits for and what a local acquire
        // visits: an edition another account's title acquired is already
        // in the library, so no host is sent to fetch it again. A title
        // whose audio is acquired but whose companion PDF is missing is left
        // to an acquire on a node holding the library: a host would fetch
        // and upload the audio again, and a missing PDF is a soft failure
        // that never keeps a job open.
        if !crate::jobs::acquire_job_includes_title(&title, false, download_episodes) {
            continue;
        }
        let parent = podcast_parent(library, &title).await?;
        // Each title goes only to the destinations whose filter takes it,
        // as a local acquire would place it. A title none takes is still
        // handed out, with an empty list, so the host fails it like a
        // local acquire does instead of the job waiting on it.
        let facts = crate::jobs::placement_facts(library, &title).await?;
        let accepted: Vec<String> = destinations
            .iter()
            .filter(|destination| super::uploads::takes(&filters, &destination.id, &facts))
            .map(|destination| destination.id.clone())
            .collect();
        // The host names with this library's edition ids, so it plans the
        // same keys this node grants.
        targets.push(AcquireTarget {
            holding_id: title.holding_id.clone(),
            plugin_key: title.plugin_key.clone(),
            account_id: title.account_id.clone(),
            title: target_title(&title),
            call_number: target_call_number(&title.edition_id),
            parent_call_number: parent
                .as_ref()
                .and_then(|parent| target_call_number(&parent.edition_id)),
            parent: parent.as_ref().map(target_title),
            destinations: Some(accepted),
        });
    }
    let destinations = destinations
        .iter()
        .map(|destination| PlanDestination {
            id: destination.id.clone(),
            options: serde_json::to_value(&destination.options).unwrap_or_default(),
        })
        .collect();
    let mut frame = Frame::new(
        id.clone(),
        Body::AcquireTargets {
            targets,
            destinations,
            next: last_checked.filter(|_| stopped_early),
        },
    );
    // Cut the list until it fits a frame; the host asks again for the rest,
    // from the last target left in it.
    while frame.to_text().len() > MAX_FRAME_BYTES {
        let Body::AcquireTargets { targets, next, .. } = &mut frame.body else {
            break;
        };
        if targets.len() <= 1 {
            return Ok(error(id, "refused", "title_too_large"));
        }
        targets.truncate(targets.len() / 2);
        *next = targets.last().map(|target| target.holding_id.clone());
    }
    Ok(frame)
}

/// The answer to a `copy.offer`: the granted upload with its token sealed
/// to the host's box key, `lost`, or `refused`. A grant that supersedes
/// earlier uploads of the title first deletes what they received here, then
/// reserves the `offered` bytes of its files in the scratch quota; without
/// room for them the upload is aborted and refused `staging_full`.
async fn granted_frame(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    job_id: String,
    fence: i64,
    granted: UploadGrant,
    offered: u64,
) -> Frame {
    match granted {
        UploadGrant::Granted {
            upload_id,
            token,
            expires_at,
            superseded,
        } => {
            // A re-sent title replaces its earlier upload; what that one
            // had received is deleted before the new one takes files,
            // except the keys the new one claimed (it writes them again).
            for session in &superseded {
                super::uploads::discard_received(&host.state, library, session).await;
            }
            // The files' room is reserved before the branch sends a byte; the
            // superseded offer above gave its own back first.
            match super::offers::reserve_staging(&host.state, library, &upload_id, offered).await {
                Ok(None) => {}
                Ok(Some(reason)) => {
                    let _ = bookclerk_control_plane::abort_upload(library, &upload_id).await;
                    return error(id, "refused", reason);
                }
                Err(err) => {
                    tracing::warn!(upload_id, error = %err, "could not reserve an offer's scratch room");
                    let _ = bookclerk_control_plane::abort_upload(library, &upload_id).await;
                    return error(id, "unavailable", "the scratch quota could not be checked");
                }
            }
            let mut ephemeral = [0u8; 32];
            rand::Rng::fill_bytes(
                &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
                &mut ephemeral,
            );
            let sealed = seal_upload_token(
                &host.box_public_key,
                &ephemeral,
                &host.node_id,
                &job_id,
                fence,
                &upload_id,
                token.as_bytes(),
            );
            ephemeral.zeroize();
            drop(token);
            match sealed {
                Ok(sealed_token) => Frame::new(
                    id,
                    Body::UploadGranted {
                        upload_id,
                        sealed_token,
                        expires_in_secs: u64::try_from(
                            (expires_at - chrono::Utc::now()).num_seconds().max(0),
                        )
                        .unwrap_or(0),
                    },
                ),
                Err(_) => {
                    let _ = bookclerk_control_plane::abort_upload(library, &upload_id).await;
                    error(id, "unavailable", "the upload token could not be sealed")
                }
            }
        }
        UploadGrant::Lost => lost(id, job_id, fence),
        UploadGrant::Refused(reason) => {
            tracing::warn!(
                node_id = %host.node_id,
                job_id = %job_id,
                fence,
                reason,
                "refused a host's copy offer"
            );
            error(id, "refused", reason)
        }
    }
}

/// `copy.offer`: opens the upload of a copy a host offers for one title of
/// its acquire job. Only a title `acquire.plan` would hand out now is
/// granted; the files are kept aside on this node and taken through its
/// own acquire at the commit ([`super::offers`]).
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub(super) async fn copy_offer(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    job_id: String,
    fence: i64,
    holding_id: &str,
    files: &[bookclerk_node_proto::OfferedFile],
) -> bookclerk_library::Result<Frame> {
    // Nothing about the title is answered before the job and the title's
    // scope are checked, so a branch learns no other title's state.
    if let Some(refusal) = bookclerk_control_plane::copy_offer_scope(
        library,
        &host.node_id,
        &job_id,
        fence,
        holding_id,
    )
    .await?
    {
        return Ok(granted_frame(library, host, id, job_id, fence, refusal, 0).await);
    }
    if let Some(title) = library.acquire_title_of_holding(holding_id).await? {
        let download_episodes = host.state.config.read().await.library.download_episodes;
        if !crate::jobs::acquire_job_includes_title(&title, false, download_episodes) {
            if live_remote_job(library, &host.node_id, &job_id, fence)
                .await?
                .is_none()
            {
                return Ok(lost(id, job_id, fence));
            }
            // Its edition is acquired (another account's title, or a
            // copy committed since the plan): the host counts it shared.
            let reason = if title.status == bookclerk_library::AcquireStatus::Acquired {
                "edition_acquired"
            } else {
                "title_not_planned"
            };
            return Ok(error(id, "refused", reason));
        }
    }
    // The offered files are staged on this install's disk under the jobs'
    // scratch quota: a copy larger than all of it could never be taken, so
    // it is refused for good and the title fails on the host. One that only
    // does not fit now is refused `staging_full` once granted.
    let quota = host.state.config.read().await.jobs.temp_quota_bytes;
    let offered = files
        .iter()
        .try_fold(0u64, |total, file| total.checked_add(file.size));
    let Some(offered) = offered.filter(|total| *total <= quota) else {
        return Ok(error(id, "refused", "copy_too_large"));
    };
    let granted = grant_copy_offer(
        library,
        &host.node_id,
        &job_id,
        fence,
        &host.shared_node_id,
        holding_id,
        files,
    )
    .await?;
    Ok(granted_frame(library, host, id, job_id, fence, granted, offered).await)
}

#[cfg(test)]
mod tests {
    use super::plan_order;

    #[test]
    fn a_plan_moves_past_the_titles_the_branch_already_tried() {
        let titles = vec!["c", "a", "e", "b", "d"];
        assert_eq!(
            plan_order(titles.clone(), None, |t| t),
            ["a", "b", "c", "d", "e"]
        );
        assert_eq!(
            plan_order(titles.clone(), Some("b"), |t| t),
            ["c", "d", "e"]
        );
        assert!(plan_order(titles, Some("e"), |t| t).is_empty());
    }
}
