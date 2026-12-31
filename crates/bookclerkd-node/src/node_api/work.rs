//! Work frames on the branch-node socket (H-4 design, sections 3 and 5).
//!
//! Each request frame maps onto the library's remote-work calls
//! (`bookclerk_control_plane::claim_remote_job` and friends), which
//! run the existing routed claim, fenced heartbeat, and fenced
//! finalization as a `Claimant::Remote`:
//!
//! | Frame | Answer |
//! |---|---|
//! | `heartbeat` | `ok`, after `record_node_heartbeat` |
//! | `claim {item: job, filter}` | `work {job, fence, sealed_secrets, plugin_keys}` or `none` |
//! | `renew` | `renewed {cancel}` or `lost` |
//! | `complete` / `fail` | `ok` or `lost` |
//! | `release` | `ok` or `lost` (the job returns to pending unspent) |
//! | `secret.update` | `ok`, or `error {code: "refused"}` |
//! | `deployments.list` | `deployments {items}` |
//! | `instance.config` | `instance_config {config, sealed_secrets}`, or `error {code: "not_found"}` |
//! | `observation` | `ok`, or `error {code: "refused"}` |
//! | `scan.results` / `acquire.plan` / `copy.offer` | see `super::host_results` |
//! | `scan.request` / `job.status` | see `super::host_requests` |
//!
//! A claim's `filter` is the host's own narrowing (the kinds it runs and
//! the plugins its operator consented to); the owner applies it before
//! permits and the CAS, so a job the host would refuse is never claimed.
//! The reads a host makes after a wake are scoped to the deployments that
//! target it; an instance's secrets go only to a node trusted with every
//! job (instance secrets are the library operator's), sealed to its box
//! key and bound to the instance and document revision.
//!
//! A job's secrets are unsealed only after the handoff trust re-check and
//! are sealed at once to the node's enrolled X25519 key, bound to the node,
//! the job, and its fence ([`bookclerk_node_proto::seal_secrets`]). A token
//! the host writes back arrives sealed to this connection's owner box key
//! (sent in `welcome`), so no secret is ever frame text in either
//! direction, even where the WebSocket library traces frames. The
//! plaintext lives in zeroizing buffers and is never logged: log lines name
//! jobs and fences only. A connection keeps no work state; every frame is
//! checked against the database, so a host can resume on any shared node.

use std::time::Duration;

use bookclerk_config::task::boxed;
use bookclerk_control_plane::{
    claim_remote_job, finish_remote_job, record_node_heartbeat, record_remote_observation,
    release_remote_job, remote_deployments_for_node, remote_instance_for_node, renew_remote_job,
    resolve_instance_bindings, write_back_job_secret, BudgetShare, DeploymentStatus,
    JobClaimFilter, JobSecretRef, NodeHeartbeat, NodeTrust, PluginVersion, RemoteClaim,
    RemoteClaimSettings, RemoteFinish, RemoteJobClaim, RemoteObservation, RemoteOutcome,
    RemoteRenew, WriteBack, SECRETS_UNAVAILABLE,
};
use bookclerk_library::{JobResourceClass, LibraryStore};
use bookclerk_node_proto::{
    open_secret_update, seal_instance_secrets, seal_secrets, AccountPermissionGrant, Body,
    BranchOrigin, ClaimFilter, Frame, HeldFence, RemoteArtifact, RemoteDeployment, RemoteVersion,
    ScanImport, ScanToken, SecretEntry, SecretRef, SecretValue, WorkJob, ACCOUNT_PERMISSION_NEEDED,
    ITEM_JOB, MAX_FRAME_BYTES, MAX_SCAN_SYNC_TOKEN_BYTES, MAX_SCAN_TOKENS, REFRESH_KEPT_ELSEWHERE,
    STORE_SIGN_IN_REFUSED,
};
use bookclerkd_core::job_alerts::{alert_failed_job, JobFailure};
use zeroize::{Zeroize as _, Zeroizing};

/// Seconds a host waits before claiming again after `none`.
pub(crate) const RETRY_AFTER_SECS: u64 = 5;

/// Bounds on the heartbeat interval a host may promise.
const HEARTBEAT_INTERVAL_SECS: std::ops::RangeInclusive<u64> = 5..=300;

/// Fences one hello may resume; any beyond are answered lost.
const MAX_RESUME_FENCES: usize = 256;

/// Longest progress, detail, or error text recorded from a host.
const MAX_TEXT_BYTES: usize = 4 * 1024;

/// Most job kinds and plugin keys one claim filter may name.
const MAX_FILTER_ENTRIES: usize = 256;

/// One authenticated host connection's fixed facts.
#[doc(hidden)]
pub struct HostContext {
    /// Authenticated node id.
    pub node_id: String,
    /// Incarnation from the hello.
    pub incarnation: String,
    /// The node's enrolled X25519 box key.
    pub box_public_key: Vec<u8>,
    /// This connection's owner box secret; its public key went out in
    /// `welcome`, and token write-backs are sealed to it.
    pub owner_box_secret: Zeroizing<[u8; 32]>,
    /// Lease and semaphore settings of this shared node.
    pub settings: RemoteClaimSettings,
    /// This shared node's id: uploads granted on this connection are
    /// received here.
    pub shared_node_id: String,
    /// The daemon, for this node's output destinations and settings.
    pub state: std::sync::Arc<crate::api::AppState>,
    /// This connection's session serial: a work frame that changes what
    /// the node holds here is refused unless this is still the node's live
    /// connection (see [`super::ws::is_live_session`]).
    pub serial: u64,
}

/// An `error` answer.
pub(super) fn error(id: String, code: &str, message: &str) -> Frame {
    Frame::new(
        id,
        Body::Error {
            code: code.into(),
            message: message.into(),
        },
    )
}

/// A `lost` answer for a job fence.
pub(super) fn lost(id: String, job_id: String, fence: i64) -> Frame {
    Frame::new(
        id,
        Body::Lost {
            item: ITEM_JOB.into(),
            job_id,
            fence,
        },
    )
}

/// Text from a host, cut to [`MAX_TEXT_BYTES`] on a character boundary.
fn bounded(text: &str) -> &str {
    if text.len() <= MAX_TEXT_BYTES {
        return text;
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The answer to one request frame; `error {code: "unsupported"}` for a
/// frame this owner does not serve.
#[doc(hidden)]
pub async fn answer(library: &LibraryStore, host: &HostContext, frame: Frame) -> Frame {
    let id = frame.id;
    let result = match frame.body {
        Body::Heartbeat {
            started_at,
            interval_secs,
            cpu_millicores,
            memory_bytes,
            cpu_used_millicores,
            memory_available_bytes,
            files_dir_free_bytes,
            public_origin,
            budget_cpu_millicores,
            budget_memory_bytes,
        } => {
            let heartbeat = NodeHeartbeat {
                incarnation: host.incarnation.clone(),
                started_at: bounded(&started_at).to_string(),
                interval: Duration::from_secs(interval_secs.clamp(
                    *HEARTBEAT_INTERVAL_SECS.start(),
                    *HEARTBEAT_INTERVAL_SECS.end(),
                )),
                cpu_millicores: cpu_millicores.max(0),
                memory_bytes: memory_bytes.map(|v| v.max(0)),
                cpu_used_millicores: cpu_used_millicores.map(|v| v.max(0)),
                memory_available_bytes: memory_available_bytes.map(|v| v.max(0)),
                files_dir_free_bytes: files_dir_free_bytes.map(|v| v.max(0)),
                // A branch keeps no image cache of its own.
                cache: None,
                // An address that is not a plain http(s) origin is not kept:
                // the branch counts as local until it reports a good one.
                public_origin: public_origin
                    .as_deref()
                    .and_then(BranchOrigin::parse)
                    .map(BranchOrigin::into_string),
                // The branch's own budget for this library; memory alone,
                // with no CPU named, bounds nothing.
                budget_share: budget_cpu_millicores.map(|cpu| BudgetShare {
                    cpu_millicores: cpu.max(0),
                    memory_bytes: budget_memory_bytes.map(|v| v.max(0)),
                }),
                gpu_model: None,
            };
            boxed(|| record_node_heartbeat(library, &host.node_id, &heartbeat))
                .await
                .map(|_| Frame::new(id.clone(), Body::Accepted {}))
        }
        Body::Claim {
            item,
            class,
            filter,
        } => {
            if item != ITEM_JOB {
                return error(id, "unsupported", "only job claims are served");
            }
            let class = match class.as_deref() {
                None => JobResourceClass::Network,
                Some(raw) => match JobResourceClass::parse(raw) {
                    Some(class) => class,
                    None => return error(id, "invalid", "unknown resource class"),
                },
            };
            let filter = match filter.map(claim_filter).transpose() {
                Ok(filter) => filter,
                Err(()) => return error(id, "invalid", "claim filter is too large"),
            };
            boxed(|| claim(library, host, id.clone(), class, filter.as_ref())).await
        }
        Body::Release {
            job_id,
            fence,
            reason,
        } => {
            tracing::info!(
                node_id = %host.node_id,
                job_id = %job_id,
                fence,
                reason = bounded(&reason),
                "branch node gives a job back"
            );
            boxed(|| finish_release(library, host, id.clone(), job_id, fence)).await
        }
        Body::DeploymentsList { after } => {
            boxed(|| deployments(library, host, id.clone(), after.as_deref())).await
        }
        Body::InstanceConfigGet { instance_id } => {
            boxed(|| instance_config(library, host, id.clone(), &instance_id)).await
        }
        Body::Observation {
            deployment_id,
            status,
            detail,
            applied_config_revision,
        } => {
            let status = match DeploymentStatus::parse(&status) {
                Ok(status) => status,
                Err(_) => return error(id, "invalid", "unknown observation status"),
            };
            match record_remote_observation(
                library,
                &host.node_id,
                &host.incarnation,
                &RemoteObservation {
                    deployment_id: &deployment_id,
                    status,
                    detail: bounded(&detail),
                    applied_config_revision,
                },
            )
            .await
            {
                Ok(true) => Ok(Frame::new(id.clone(), Body::Accepted {})),
                Ok(false) => Ok(error(id.clone(), "refused", "not_your_deployment")),
                Err(err) => Err(err),
            }
        }
        Body::Renew {
            item,
            job_id,
            fence,
            progress,
        } => {
            if item != ITEM_JOB {
                return error(id, "unsupported", "only job leases are served");
            }
            let progress = progress.as_deref().map(bounded);
            match boxed(|| {
                renew_remote_job(
                    library,
                    &host.node_id,
                    &job_id,
                    fence,
                    host.settings,
                    progress,
                )
            })
            .await
            {
                Ok(RemoteRenew::Renewed { cancel }) => Ok(Frame::new(
                    id.clone(),
                    Body::Renewed {
                        lease_secs: host.settings.lease_secs,
                        cancel,
                    },
                )),
                Ok(RemoteRenew::Lost) => {
                    // No upload under a lost fence can commit; drop what
                    // they received.
                    boxed(|| {
                        super::uploads::discard_job_uploads(
                            &host.state,
                            library,
                            &host.node_id,
                            &job_id,
                            fence,
                        )
                    })
                    .await;
                    Ok(lost(id.clone(), job_id, fence))
                }
                Err(err) => Err(err),
            }
        }
        Body::Complete {
            job_id,
            fence,
            detail,
        } => {
            let download_episodes = host.state.config.read().await.library.download_episodes;
            let outcome = RemoteOutcome::Complete {
                detail: detail.as_deref().map(bounded),
                download_episodes,
            };
            boxed(|| finish(library, host, id.clone(), job_id, fence, outcome)).await
        }
        Body::Fail {
            job_id,
            fence,
            error_kind,
            message,
            account_permission,
        } => {
            // The handed accounts are read before the job ends (finishing
            // it drops their hand-off rows), and their keepers are asked
            // only once the library has accepted the failure: a lost
            // fence leaves no refresh request behind.
            let needed = account_permission.filter(|_| error_kind == ACCOUNT_PERMISSION_NEEDED);
            let handed = if error_kind == REFRESH_KEPT_ELSEWHERE || needed.is_some() {
                boxed(|| handed_accounts(library, host, &job_id, fence)).await
            } else {
                Vec::new()
            };
            let failure = if error_kind == STORE_SIGN_IN_REFUSED {
                JobFailure::SignInRefused
            } else {
                JobFailure::Other
            };
            let failed_job = job_id.clone();
            let outcome = RemoteOutcome::Fail {
                kind: bounded(&error_kind),
                message: bounded(&message),
            };
            let reply = boxed(|| finish(library, host, id.clone(), job_id, fence, outcome)).await;
            if let Ok(Frame {
                body: Body::Accepted {},
                ..
            }) = &reply
            {
                boxed(|| alert_failed_job(&host.state, library, &failed_job, failure)).await;
                if let Some(needed) = needed {
                    boxed(|| ask_account_permission(library, &handed, &needed)).await;
                } else {
                    boxed(|| ask_keepers_for(library, &host.state, &host.node_id, &handed)).await;
                }
            }
            reply
        }
        Body::SecretUpdate {
            job_id,
            fence,
            secret_ref,
            sealed_value,
        } => {
            let Ok(value) = open_secret_update(
                &host.owner_box_secret,
                &host.node_id,
                &job_id,
                fence,
                &secret_ref,
                &sealed_value,
            ) else {
                tracing::warn!(
                    node_id = %host.node_id,
                    job_id = %job_id,
                    fence,
                    "host token write-back does not open for this connection"
                );
                return error(id, "refused", "sealed_value_invalid");
            };
            let secret_ref = JobSecretRef {
                kind: secret_ref.kind,
                provider: secret_ref.provider,
                account_id: secret_ref.account_id,
                name: secret_ref.name,
            };
            // A single-keeper account a branch keeps for this library (and
            // has pushed a sign-in for) takes only that branch's pushes
            // (`accounts.update`): a job's write-back would overwrite them
            // with an older login.
            // Held through the write, so a keeper's first push (which takes
            // the account over) can't land between the check and the write.
            let _serialized =
                if secret_ref.kind == bookclerk_library::secrets::secret_kind::SOURCE_AUTH {
                    Some(super::host_accounts::ACCOUNTS_GATE.lock().await)
                } else {
                    None
                };
            if secret_ref.kind == bookclerk_library::secrets::secret_kind::SOURCE_AUTH {
                match boxed(|| {
                    bookclerk_control_plane::confirmed_keeping_branch(
                        library,
                        &secret_ref.provider,
                        &secret_ref.account_id,
                    )
                })
                .await
                {
                    Ok(None) => {}
                    Ok(Some(_)) => {
                        let shareable =
                            boxed(|| super::branch::shareable_plugin_keys(&host.state, library))
                                .await;
                        if !shareable.contains(&secret_ref.provider) {
                            return error(id, "refused", "kept_by_branch");
                        }
                    }
                    Err(err) => {
                        tracing::warn!(node_id = %host.node_id, error = %err, "could not read who keeps a written-back account");
                        return error(id, "unavailable", "try again");
                    }
                }
            }
            match boxed(|| {
                write_back_job_secret(
                    library,
                    &host.node_id,
                    &job_id,
                    fence,
                    &secret_ref,
                    value.expose(),
                )
            })
            .await
            {
                Ok(WriteBack::Written) => {
                    tracing::info!(
                        node_id = %host.node_id,
                        job_id = %job_id,
                        fence,
                        kind = %secret_ref.kind,
                        account_id = %secret_ref.account_id,
                        "host wrote back a refreshed store token"
                    );
                    Ok(Frame::new(id.clone(), Body::Accepted {}))
                }
                Ok(WriteBack::Refused(reason)) => {
                    tracing::warn!(
                        node_id = %host.node_id,
                        job_id = %job_id,
                        fence,
                        reason,
                        "host token write-back refused"
                    );
                    Ok(error(id.clone(), "refused", reason))
                }
                Err(err) => Err(err),
            }
        }
        Body::ScanResults {
            job_id,
            fence,
            plugin_key,
            batch,
            books,
        } => {
            boxed(|| {
                super::host_results::scan_results(
                    library,
                    host,
                    id.clone(),
                    job_id,
                    fence,
                    super::host_results::ScanBatch {
                        plugin_key: &plugin_key,
                        batch,
                        rows: books,
                    },
                )
            })
            .await
        }
        Body::ScanRemoved {
            job_id,
            fence,
            plugin_key,
            account_id,
            batch,
            product_ids,
        } => {
            boxed(|| {
                super::host_results::scan_pass_report(
                    library,
                    host,
                    id.clone(),
                    job_id,
                    fence,
                    super::host_results::ScanPass {
                        plugin_key: &plugin_key,
                        account_id: &account_id,
                        report: super::host_results::PassReport::Removed {
                            batch,
                            product_ids: &product_ids,
                        },
                    },
                )
            })
            .await
        }
        Body::ScanPassEnd {
            job_id,
            fence,
            plugin_key,
            account_id,
            sync_token,
            complete,
            full,
        } => {
            boxed(|| {
                super::host_results::scan_pass_report(
                    library,
                    host,
                    id.clone(),
                    job_id,
                    fence,
                    super::host_results::ScanPass {
                        plugin_key: &plugin_key,
                        account_id: &account_id,
                        report: super::host_results::PassReport::End(
                            bookclerk_control_plane::HandedPassEnd {
                                account_id: &account_id,
                                sync_token: &sync_token,
                                complete,
                                full,
                            },
                        ),
                    },
                )
            })
            .await
        }
        Body::ScanRequest {
            account,
            plugin_instance_id,
        } => {
            boxed(|| {
                super::host_requests::scan_request(
                    library,
                    host,
                    id.clone(),
                    account,
                    plugin_instance_id,
                )
            })
            .await
        }
        Body::JobStatus { job_ids } => {
            boxed(|| super::host_requests::job_status(library, host, id.clone(), job_ids)).await
        }
        Body::AcquirePlan {
            job_id,
            fence,
            after,
        } => {
            boxed(|| {
                super::host_results::acquire_plan(
                    library,
                    host,
                    id.clone(),
                    job_id,
                    fence,
                    after.as_deref(),
                )
            })
            .await
        }
        Body::CopyOffer {
            job_id,
            fence,
            holding_id,
            files,
        } => {
            boxed(|| {
                super::host_results::copy_offer(
                    library,
                    host,
                    id.clone(),
                    job_id,
                    fence,
                    &holding_id,
                    &files,
                )
            })
            .await
        }
        Body::CatalogBegin {
            share_books,
            include_branches,
        } => {
            boxed(|| {
                super::host_catalog::begin(library, host, id.clone(), share_books, include_branches)
            })
            .await
        }
        Body::CatalogSync {
            fence,
            batch,
            cursor,
            done,
            titles,
        } => {
            boxed(|| {
                super::host_catalog::sync(
                    library,
                    host,
                    id.clone(),
                    super::host_catalog::CatalogBatch {
                        fence,
                        batch,
                        cursor,
                        done,
                        titles,
                    },
                )
            })
            .await
        }
        Body::CatalogOffer {
            fence,
            store,
            product_id,
            marketplace,
            digest,
            files,
        } => {
            let listing = bookclerk_node_proto::CatalogRef {
                store,
                product_id,
                marketplace,
            };
            boxed(|| {
                super::host_catalog::offer(
                    library,
                    host,
                    id.clone(),
                    fence,
                    &listing,
                    &digest,
                    &files,
                )
            })
            .await
        }
        Body::AccountsAdd { sealed } => {
            boxed(|| super::host_accounts::add(library, host, id.clone(), &sealed)).await
        }
        Body::AccountsRemove {
            plugin_key,
            account_id,
        } => {
            boxed(|| {
                super::host_accounts::remove(library, host, id.clone(), &plugin_key, &account_id)
            })
            .await
        }
        Body::AccountsUpdate {
            sealed,
            revision,
            keeps_own,
        } => {
            boxed(|| {
                super::host_accounts::update(
                    library,
                    host,
                    id.clone(),
                    &sealed,
                    revision,
                    keeps_own,
                )
            })
            .await
        }
        Body::AccountsRefreshRequests {} => {
            boxed(|| super::host_accounts::refresh_requests(library, host, id.clone())).await
        }
        Body::CatalogQuestions {} => {
            boxed(|| super::host_lookup::questions(library, host, id.clone())).await
        }
        Body::CatalogFound { answers, missing } => {
            boxed(|| super::host_lookup::found(library, host, id.clone(), &answers, &missing)).await
        }
        Body::RequestsClaim {} => {
            boxed(|| super::host_interlibrary::claim(library, host, id.clone())).await
        }
        Body::RequestFinish {
            job,
            generation,
            outcome,
        } => {
            boxed(|| {
                super::host_interlibrary::finish(
                    library,
                    host,
                    id.clone(),
                    job,
                    generation,
                    outcome,
                )
            })
            .await
        }
        Body::WindowBooks { after } => {
            boxed(|| super::host_window::books(library, host, id.clone(), after)).await
        }
        Body::PersonPush { records } => {
            boxed(|| super::host_person::push(library, host, id.clone(), &records)).await
        }
        Body::PersonPull { after } => {
            boxed(|| super::host_person::pull(library, host, id.clone(), after)).await
        }
        Body::DiscoverFeed { cards } => {
            boxed(|| super::host_linked_feed::feed(library, host, id.clone(), &cards)).await
        }
        Body::CopyGrant {
            store,
            marketplace,
            product_id,
            languages,
        } => {
            boxed(|| {
                super::copies::grant(
                    library,
                    host,
                    id.clone(),
                    bookclerk_control_plane::CopyListing {
                        store: &store,
                        marketplace: &marketplace,
                        product_id: &product_id,
                        languages: &languages,
                    },
                )
            })
            .await
        }
        _ => {
            return error(
                id,
                "unsupported",
                "this owner does not serve that frame type",
            )
        }
    };
    result.unwrap_or_else(|err| {
        tracing::warn!(node_id = %host.node_id, error = %err, "host work frame failed");
        error(
            id,
            "unavailable",
            "the owner could not serve this request now",
        )
    })
}

/// The library filter for a host's `claim.filter`, or `Err` when it names
/// too many entries.
fn claim_filter(filter: ClaimFilter) -> Result<JobClaimFilter, ()> {
    if filter.kinds.len() > MAX_FILTER_ENTRIES || filter.plugins.len() > MAX_FILTER_ENTRIES {
        return Err(());
    }
    Ok(JobClaimFilter {
        kinds: filter.kinds.into_iter().collect(),
        plugin_keys: filter.plugins.into_iter().collect(),
        scope: filter.scope,
    })
}

/// For a scan job, this owner's library import settings: the host scans
/// with them, since the owner writes every row it returns.
async fn scan_import(host: &HostContext, kind: bookclerk_library::JobKind) -> Option<ScanImport> {
    if kind != bookclerk_library::JobKind::Scan {
        return None;
    }
    let cfg = host.state.config.read().await;
    Some(ScanImport {
        import_episodes: cfg.library.import_episodes,
        import_plus_titles: cfg.library.import_plus_titles,
    })
}

/// For a scan job, the sync token this owner holds for each store account
/// whose credentials go with it (see
/// [`bookclerk_control_plane::handed_sync_token`]); accounts
/// without one are left out, so the host runs a full pass for them.
///
/// # Errors
///
/// Returns an error when a read fails.
async fn scan_tokens(
    library: &LibraryStore,
    kind: bookclerk_library::JobKind,
    source_plugin_key: Option<&str>,
    secrets: &[bookclerk_control_plane::JobSecret],
) -> bookclerk_library::Result<Vec<ScanToken>> {
    let (bookclerk_library::JobKind::Scan, Some(plugin_key)) = (kind, source_plugin_key) else {
        return Ok(Vec::new());
    };
    let accounts: std::collections::BTreeSet<&str> = secrets
        .iter()
        .map(|secret| &secret.secret_ref)
        .filter(|r| {
            r.kind == bookclerk_library::secrets::secret_kind::SOURCE_AUTH
                && r.provider == plugin_key
                && !r.account_id.is_empty()
        })
        .map(|r| r.account_id.as_str())
        .collect();
    let mut tokens = Vec::new();
    for account_id in accounts.into_iter().take(MAX_SCAN_TOKENS) {
        let sync_token =
            bookclerk_control_plane::handed_sync_token(library, plugin_key, account_id).await?;
        if !sync_token.is_empty() && sync_token.len() <= MAX_SCAN_SYNC_TOKEN_BYTES {
            tokens.push(ScanToken {
                account_id: account_id.to_string(),
                sync_token,
            });
        }
    }
    Ok(tokens)
}

/// The store accounts among `refs` whose sign-in a branch other than
/// `node_id` keeps for this library ([`WorkJob::refresh_kept_elsewhere`]):
/// a single-keeper storefront's account whose keeping branch has pushed a
/// sign-in here. A write-back of such an account is refused
/// (`kept_by_branch`), so the host's guest is told not to refresh it at all.
/// An unreadable keeper is logged and leaves the account unflagged.
#[doc(hidden)]
pub async fn kept_elsewhere<'a>(
    library: &LibraryStore,
    state: &std::sync::Arc<crate::api::AppState>,
    node_id: &str,
    refs: impl IntoIterator<Item = &'a JobSecretRef>,
) -> Vec<JobSecretRef> {
    let accounts: std::collections::BTreeSet<&JobSecretRef> = refs
        .into_iter()
        .filter(|r| {
            r.kind == bookclerk_library::secrets::secret_kind::SOURCE_AUTH
                && !r.account_id.is_empty()
        })
        .collect();
    if accounts.is_empty() {
        return Vec::new();
    }
    let shareable = super::branch::shareable_plugin_keys(state, library).await;
    let mut kept: Vec<JobSecretRef> = Vec::new();
    for secret_ref in accounts {
        if shareable.contains(&secret_ref.provider)
            || kept
                .iter()
                .any(|k| k.provider == secret_ref.provider && k.account_id == secret_ref.account_id)
        {
            continue;
        }
        match bookclerk_control_plane::confirmed_keeping_branch(
            library,
            &secret_ref.provider,
            &secret_ref.account_id,
        )
        .await
        {
            Ok(Some(keeper)) if keeper != node_id => kept.push(secret_ref.clone()),
            Ok(_) => {}
            Err(err) => tracing::warn!(
                node_id,
                error = %err,
                "could not read who keeps a handed account"
            ),
        }
    }
    kept
}

/// `claim`: the next trusted job, its fence, and its sealed secrets.
async fn claim(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    class: JobResourceClass,
    filter: Option<&JobClaimFilter>,
) -> bookclerk_library::Result<Frame> {
    let none = || {
        Frame::new(
            id.clone(),
            Body::NoWork {
                retry_after_secs: RETRY_AFTER_SECS,
            },
        )
    };
    let RemoteJobClaim {
        job,
        secrets,
        plugin_keys,
        source_plugin_key,
        resumed,
        for_node_owner,
    } = match claim_remote_job(library, &host.node_id, class, host.settings, filter).await? {
        RemoteClaim::Claimed(claim) => *claim,
        RemoteClaim::Nothing => return Ok(none()),
        RemoteClaim::Failed { job_id } => {
            alert_failed_job(&host.state, library, &job_id, JobFailure::Other).await;
            return Ok(none());
        }
    };
    let fence = job.lease_generation;
    let sealed = if secrets.is_empty() {
        Ok(None)
    } else {
        let entries: Vec<SecretEntry> = secrets
            .iter()
            .map(|secret| SecretEntry {
                secret_ref: SecretRef {
                    kind: secret.secret_ref.kind.clone(),
                    provider: secret.secret_ref.provider.clone(),
                    account_id: secret.secret_ref.account_id.clone(),
                    name: secret.secret_ref.name.clone(),
                },
                value: SecretValue::new(secret.value.to_vec()),
            })
            .collect();
        let mut ephemeral = [0u8; 32];
        rand::Rng::fill_bytes(
            &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
            &mut ephemeral,
        );
        let sealed = seal_secrets(
            &host.box_public_key,
            &ephemeral,
            &host.node_id,
            &job.id,
            fence,
            &entries,
        );
        ephemeral.zeroize();
        sealed.map(Some)
    };
    let scan_tokens =
        scan_tokens(library, job.kind, source_plugin_key.as_deref(), &secrets).await?;
    let refresh_kept_elsewhere: Vec<String> = kept_elsewhere(
        library,
        &host.state,
        &host.node_id,
        secrets.iter().map(|secret| &secret.secret_ref),
    )
    .await
    .into_iter()
    .map(|secret_ref| secret_ref.account_id)
    .collect();
    let account_permissions =
        account_permissions(library, secrets.iter().map(|secret| &secret.secret_ref)).await;
    drop(secrets);
    let scan_import = scan_import(host, job.kind).await;
    let work = sealed.ok().map(|sealed_secrets| {
        Frame::new(
            id.clone(),
            Body::Work {
                item: ITEM_JOB.into(),
                job: WorkJob {
                    id: job.id.clone(),
                    kind: job.kind.as_str().into(),
                    payload: serde_json::to_value(&job.payload).unwrap_or_default(),
                    attempt: job.attempt_count,
                    scan_import,
                    for_node_owner,
                    scan_tokens,
                    refresh_kept_elsewhere,
                    account_permissions,
                    trace_parent: job.trace_parent.as_ref().map(ToString::to_string),
                },
                fence,
                lease_secs: host.settings.lease_secs,
                sealed_secrets,
                plugin_keys: plugin_keys.clone(),
                source_plugin_key: source_plugin_key.clone(),
                resumed,
            },
        )
    });
    match work {
        Some(work) if work.to_text().len() <= MAX_FRAME_BYTES => {
            tracing::info!(
                node_id = %host.node_id,
                job_id = %job.id,
                fence,
                kind = job.kind.as_str(),
                "job handed to branch node"
            );
            Ok(work)
        }
        _ => {
            // The bundle could not be sealed to this node's key, or does
            // not fit a frame: give the attempt back as a failure so the
            // job retries where it can run.
            tracing::warn!(
                node_id = %host.node_id,
                job_id = %job.id,
                fence,
                "job secrets could not be sealed for branch node"
            );
            finish_remote_job(
                library,
                &host.node_id,
                &job.id,
                fence,
                host.settings.limits,
                RemoteOutcome::Fail {
                    kind: SECRETS_UNAVAILABLE,
                    message: "the job's secrets could not be sealed for a branch node",
                },
            )
            .await?;
            alert_failed_job(&host.state, library, &job.id, JobFailure::Other).await;
            Ok(none())
        }
    }
}

/// The accounts handed with a job whose guest refused an expired sign-in
/// a branch keeps ([`REFRESH_KEPT_ELSEWHERE`]), read before the job ends
/// so their keepers can be asked to refresh once the failure is accepted
/// ([`ask_keepers_for`]). An unreadable hand-off is logged and asks no one;
/// the keeper refreshes ahead of expiry on its own anyway.
async fn handed_accounts(
    library: &LibraryStore,
    host: &HostContext,
    job_id: &str,
    fence: i64,
) -> Vec<JobSecretRef> {
    match bookclerk_control_plane::handed_secret_refs(library, &host.node_id, job_id, fence).await {
        Ok(handed) => handed,
        Err(err) => {
            tracing::warn!(node_id = %host.node_id, job_id, error = %err, "could not read the accounts handed with a job");
            Vec::new()
        }
    }
}

/// The store accounts among `refs`, each once.
fn store_accounts<'a>(
    refs: impl IntoIterator<Item = &'a JobSecretRef>,
) -> std::collections::BTreeSet<(&'a str, &'a str)> {
    refs.into_iter()
        .filter(|r| {
            r.kind == bookclerk_library::secrets::secret_kind::SOURCE_AUTH
                && !r.account_id.is_empty()
        })
        .map(|r| (r.provider.as_str(), r.account_id.as_str()))
        .collect()
}

/// The outside services the owner of each account among `refs` allows
/// ([`WorkJob::account_permissions`]). A failed read is logged and leaves
/// the account out.
#[doc(hidden)]
pub async fn account_permissions<'a>(
    library: &LibraryStore,
    refs: impl IntoIterator<Item = &'a JobSecretRef>,
) -> Vec<AccountPermissionGrant> {
    let mut grants = Vec::new();
    for (plugin_key, account_id) in store_accounts(refs) {
        match library
            .allowed_account_permissions(plugin_key, account_id)
            .await
        {
            Ok(allowed) => {
                grants.extend(allowed.into_iter().map(|allowed| AccountPermissionGrant {
                    account_id: account_id.to_owned(),
                    permission: allowed.permission.as_str().to_owned(),
                    service: allowed.service.as_str().to_owned(),
                }));
            }
            Err(err) => tracing::warn!(
                account_id,
                error = %err,
                "could not read what the account's owner allows"
            ),
        }
    }
    grants
}

/// Asks an account's owner about the outside service a host's guest needed,
/// when the account is among `handed` and `needed` is well formed. A failure
/// is logged: the next download that needs the service asks again.
#[doc(hidden)]
pub async fn ask_account_permission(
    library: &LibraryStore,
    handed: &[JobSecretRef],
    needed: &AccountPermissionGrant,
) {
    let Some(about) =
        bookclerk_plugin_abi::AccountPermission::parse(&needed.permission, &needed.service)
    else {
        tracing::warn!(
            "a host needed an outside service it did not name properly; nobody is asked"
        );
        return;
    };
    let account = store_accounts(handed)
        .into_iter()
        .find(|(_, account_id)| *account_id == needed.account_id);
    let Some((plugin_key, account_id)) = account else {
        tracing::warn!("a host needed an outside service for an account it was not handed");
        return;
    };
    if let Err(err) = library
        .ask_account_permission(plugin_key, account_id, &about)
        .await
    {
        tracing::warn!(
            account_id,
            error = %err,
            "could not ask the account's owner about an outside service"
        );
    }
}

/// Asks the keeping branch of each account among `handed` that a branch
/// other than `node_id` keeps ([`kept_elsewhere`]) to refresh it now
/// ([`bookclerk_control_plane::request_keeper_refresh`]). Failures
/// are logged; the keeper refreshes ahead of expiry on its own anyway.
#[doc(hidden)]
pub async fn ask_keepers_for(
    library: &LibraryStore,
    state: &std::sync::Arc<crate::api::AppState>,
    node_id: &str,
    handed: &[JobSecretRef],
) {
    for secret_ref in kept_elsewhere(library, state, node_id, handed).await {
        let asked = bookclerk_control_plane::request_keeper_refresh(
            library,
            &secret_ref.provider,
            &secret_ref.account_id,
        )
        .await;
        tracing::info!(
            node_id,
            account_id = %secret_ref.account_id,
            asked = ?asked,
            "a host refused a sign-in a branch keeps; asked that branch to refresh it"
        );
    }
}

/// `complete` / `fail`.
async fn finish(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    job_id: String,
    fence: i64,
    outcome: RemoteOutcome<'_>,
) -> bookclerk_library::Result<Frame> {
    // A failed run commits none of its open uploads, so they are aborted
    // and what they received is deleted before the job ends: until then
    // its permits are held, so no other acquire of the account can be
    // writing the same titles while the files go.
    let discarded = matches!(outcome, RemoteOutcome::Fail { .. });
    if discarded {
        super::uploads::discard_job_uploads(&host.state, library, &host.node_id, &job_id, fence)
            .await;
    }
    let finished = finish_remote_job(
        library,
        &host.node_id,
        &job_id,
        fence,
        host.settings.limits,
        outcome,
    )
    .await?;
    Ok(match finished {
        RemoteFinish::Done | RemoteFinish::Lost => {
            // The job ended (or the fence is gone) without these
            // uploads committing; what they received is deleted.
            if !discarded {
                super::uploads::discard_job_uploads(
                    &host.state,
                    library,
                    &host.node_id,
                    &job_id,
                    fence,
                )
                .await;
            }
            if finished == RemoteFinish::Done {
                Frame::new(id, Body::Accepted {})
            } else {
                lost(id, job_id, fence)
            }
        }
        RemoteFinish::Refused(reason) => error(id, "refused", reason),
    })
}

/// `release`: the job goes back to pending unspent; a resumed claim (as
/// this library recorded it when it handed the claim out, not as the
/// branch says) is resumable again.
///
/// A released run (a consent revoke, a host shutting down) commits none of
/// its open uploads, so they are aborted and what they had received is
/// deleted, as for `fail`: before the job goes back and its permits are
/// given back, so a replacement run cannot be writing the same titles
/// while the files go.
async fn finish_release(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    job_id: String,
    fence: i64,
) -> bookclerk_library::Result<Frame> {
    super::uploads::discard_job_uploads(&host.state, library, &host.node_id, &job_id, fence).await;
    let released =
        release_remote_job(library, &host.node_id, &job_id, fence, host.settings.limits).await?;
    Ok(match released {
        RemoteFinish::Done => Frame::new(id, Body::Accepted {}),
        RemoteFinish::Lost => lost(id, job_id, fence),
        RemoteFinish::Refused(reason) => error(id, "refused", reason),
    })
}

/// A version as a host receives it.
fn remote_version(version: &PluginVersion) -> RemoteVersion {
    RemoteVersion {
        version: version.version.clone(),
        manifest_id: version.manifest_id.clone(),
        manifest_toml: version.manifest_toml.clone(),
        settings: serde_json::to_value(&version.settings).unwrap_or_default(),
        artifacts: version
            .artifacts
            .iter()
            .map(|artifact| RemoteArtifact {
                target: artifact.target.clone(),
                url: artifact.url.clone(),
                format: artifact.format.clone(),
                archive_root: artifact.archive_root.clone(),
                archive_sha256: artifact.archive_sha256.clone(),
                payload_root_sha256: artifact.payload_root_sha256.clone(),
                executable: artifact.executable.clone(),
            })
            .collect(),
        grant_json: version.grant_json.clone(),
        publisher_verified: version.publisher_verified,
    }
}

/// `deployments.list`: one page of the deployments that target this host,
/// after `after` ([`deployments_page`]).
async fn deployments(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    after: Option<&str>,
) -> bookclerk_library::Result<Frame> {
    let items = remote_deployments_for_node(library, &host.node_id)
        .await?
        .into_iter()
        .map(|entry| RemoteDeployment {
            deployment_id: entry.deployment.deployment_id,
            instance_id: entry.deployment.plugin_instance_id.as_str().to_string(),
            plugin_key: entry.plugin_key,
            desired: entry.deployment.desired.as_str().to_string(),
            revision: entry.deployment.revision,
            default_instance: entry.default_instance,
            version: entry.version.as_ref().map(remote_version),
        })
        .collect();
    let page = deployments_page(&id, items, after);
    for deployment_id in &page.oversized {
        tracing::warn!(
            node_id = %host.node_id,
            deployment_id = %deployment_id,
            "a deployment does not fit a frame on its own; it is left out of the branch's list"
        );
    }
    Ok(page.frame)
}

/// Bytes of a frame kept free of [`RemoteDeployment`] entries for the
/// envelope (`v`, the frame id, `type`, the brackets and `next`).
const DEPLOYMENT_PAGE_MARGIN: usize = 4096;

/// One `deployments` page and what it had to leave out.
#[derive(Debug)]
pub(crate) struct DeploymentsPage {
    /// The answer frame.
    pub frame: Frame,
    /// Deployment ids passed over because their entry alone does not fit
    /// a frame. Nothing of theirs runs on the branch, which is the fail
    /// closed answer; the library logs them.
    pub oversized: Vec<String>,
}

/// Packs the `items` after `after` (in deployment-id order) into one
/// `deployments` frame of at most [`MAX_FRAME_BYTES`], so a branch with
/// many deployments, or large manifests, pages through the list instead of
/// being refused it whole. `next` names the last entry the page passed
/// (included or [oversized](DeploymentsPage::oversized)) while more remain,
/// so every page moves the cursor forward.
///
/// # Arguments
///
/// * `id` - The request's frame id, answered.
/// * `items` - Every deployment that targets the branch.
/// * `after` - The branch's cursor (the previous page's `next`); untrusted,
///   only compared.
///
/// # Returns
///
/// The page, or `error {code: "too_large"}` should the packed page still
/// not fit (the margin makes that unreachable for well-formed ids).
pub(crate) fn deployments_page(
    id: &str,
    mut items: Vec<RemoteDeployment>,
    after: Option<&str>,
) -> DeploymentsPage {
    let budget = MAX_FRAME_BYTES.saturating_sub(DEPLOYMENT_PAGE_MARGIN);
    items.sort_by(|a, b| a.deployment_id.cmp(&b.deployment_id));
    let mut page = Vec::new();
    let mut oversized = Vec::new();
    let mut used = 0usize;
    let mut passed: Option<String> = None;
    let mut next = None;
    for item in items
        .into_iter()
        .filter(|item| after.is_none_or(|after| item.deployment_id.as_str() > after))
    {
        // The entry's own JSON plus the comma that separates it.
        let size =
            serde_json::to_string(&item).map_or(usize::MAX, |text| text.len().saturating_add(1));
        if size > budget {
            passed = Some(item.deployment_id.clone());
            oversized.push(item.deployment_id);
            continue;
        }
        if used.saturating_add(size) > budget {
            next = passed;
            break;
        }
        used += size;
        passed = Some(item.deployment_id.clone());
        page.push(item);
    }
    let frame = Frame::new(id.to_string(), Body::Deployments { items: page, next });
    if frame.to_text().len() > MAX_FRAME_BYTES {
        return DeploymentsPage {
            frame: error(
                id.to_string(),
                "too_large",
                "the deployment page does not fit a frame",
            ),
            oversized,
        };
    }
    DeploymentsPage { frame, oversized }
}

/// True when `now` is the same version, under the same grant, as `then`.
fn same_version(now: Option<&PluginVersion>, then: Option<&PluginVersion>) -> bool {
    match (now, then) {
        (Some(now), Some(then)) => now.version == then.version && now.grant_json == then.grant_json,
        _ => false,
    }
}

/// `instance.config`: `CONFIG` and, for a node trusted with every job,
/// `SECRETS` sealed to its box key.
async fn instance_config(
    library: &LibraryStore,
    host: &HostContext,
    id: String,
    instance_id: &str,
) -> bookclerk_library::Result<Frame> {
    let not_found = || error(id.clone(), "not_found", "no such instance is deployed here");
    let Some(instance) = remote_instance_for_node(library, &host.node_id, instance_id).await?
    else {
        return Ok(not_found());
    };
    let Some(version) = instance.version.as_ref() else {
        return Ok(error(
            id,
            "not_installed",
            "the instance's plugin has no active version",
        ));
    };
    let Ok(grant) = bookclerk_plugin_host::version_grant(version) else {
        return Ok(error(
            id,
            "not_approved",
            "the instance's version is not approved",
        ));
    };
    let flags = bookclerk_plugin_host::binding_grant_flags(&grant);
    let resolved = match resolve_instance_bindings(
        library,
        &instance.deployment.plugin_instance_id,
        &flags,
        &version.settings,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err(err) => {
            tracing::warn!(
                node_id = %host.node_id,
                instance_id,
                error = %err,
                "instance bindings could not be resolved for a host"
            );
            return Ok(error(
                id,
                "unresolved",
                "the instance's settings cannot be resolved",
            ));
        }
    };
    let revision = resolved.config_revision;
    let config = resolved.config.json_value().unwrap_or_default();
    let mut secrets = resolved.secrets;
    let has_secrets = !secrets.payload.is_empty()
        && secrets
            .json_value()
            .ok()
            .and_then(|value| value.as_object().map(|object| !object.is_empty()))
            .unwrap_or(true);
    // The node's trust, the deployment or its active version (and so the
    // grant the bindings were resolved under) may have changed while the
    // bindings were read: re-read them right before sealing, as the job
    // secret handoff does, so a node revoked meanwhile, or a grant that no
    // longer allows secrets, gets none.
    let current = match remote_instance_for_node(library, &host.node_id, instance_id).await {
        Ok(current) => current,
        Err(err) => {
            secrets.payload.zeroize();
            return Err(err);
        }
    };
    let Some(current) = current.filter(|current| {
        current.deployment.deployment_id == instance.deployment.deployment_id
            && same_version(current.version.as_ref(), Some(version))
    }) else {
        secrets.payload.zeroize();
        return Ok(not_found());
    };
    let trusted = instance.trust == NodeTrust::All && current.trust == NodeTrust::All;
    let sealed = if has_secrets && trusted {
        let mut ephemeral = [0u8; 32];
        rand::Rng::fill_bytes(
            &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
            &mut ephemeral,
        );
        let sealed = seal_instance_secrets(
            &host.box_public_key,
            &ephemeral,
            &host.node_id,
            instance_id,
            revision,
            &secrets.payload,
        );
        ephemeral.zeroize();
        match sealed {
            Ok(sealed) => Some(sealed),
            Err(_) => {
                secrets.payload.zeroize();
                return Ok(error(
                    id,
                    "unavailable",
                    "secrets could not be sealed for this node",
                ));
            }
        }
    } else {
        None
    };
    secrets.payload.zeroize();
    let frame = Frame::new(
        id.clone(),
        Body::InstanceConfig {
            instance_id: instance_id.to_string(),
            revision,
            config,
            sealed_secrets: sealed,
            secrets_withheld: has_secrets && !trusted,
        },
    );
    if frame.to_text().len() > MAX_FRAME_BYTES {
        return Ok(error(
            id,
            "too_large",
            "the instance config does not fit a frame",
        ));
    }
    tracing::info!(
        node_id = %host.node_id,
        instance_id,
        revision,
        secrets = has_secrets && trusted,
        "instance config handed to branch node"
    );
    Ok(frame)
}

/// Gives back a job claimed for a `work` answer that will not reach the
/// host (its connection was superseded or is closing), so the job is
/// claimable again at once instead of after its lease expires. Does
/// nothing for any other answer.
pub(crate) async fn release_unsent(library: &LibraryStore, host: &HostContext, answer: &Frame) {
    let Body::Work { job, fence, .. } = &answer.body else {
        return;
    };
    match release_remote_job(
        library,
        &host.node_id,
        &job.id,
        *fence,
        host.settings.limits,
    )
    .await
    {
        Ok(finish) => tracing::info!(
            node_id = %host.node_id,
            job_id = %job.id,
            fence,
            released = matches!(finish, RemoteFinish::Done),
            "job claimed on a closing host connection was given back"
        ),
        Err(err) => tracing::warn!(
            node_id = %host.node_id,
            job_id = %job.id,
            fence,
            error = %err,
            "job claimed on a closing host connection could not be given back; its lease will expire"
        ),
    }
}

/// Renews each fence a reconnecting host still holds.
///
/// Only job fences are served; any other kind is lost, as is every fence
/// beyond [`MAX_RESUME_FENCES`]. A fence that expired and was reclaimed
/// while the host was away, or that the node is no longer trusted with, is
/// lost, and every later frame under it is refused the same way. A fence
/// whose renewal failed with an error (a transient database fault) is
/// listed as unchecked, not lost: the host keeps the work and its next
/// `renew` decides, while the lease is still the one it held.
#[doc(hidden)]
pub async fn resume(library: &LibraryStore, host: &HostContext, held: Vec<HeldFence>) -> Body {
    let mut renewed = Vec::new();
    let mut lost = Vec::new();
    let mut unchecked = Vec::new();
    for (index, fence) in held.into_iter().enumerate() {
        if index >= MAX_RESUME_FENCES || fence.kind != ITEM_JOB {
            lost.push(fence);
            continue;
        }
        match renew_remote_job(
            library,
            &host.node_id,
            &fence.id,
            fence.fence,
            host.settings,
            None,
        )
        .await
        {
            Ok(RemoteRenew::Renewed { .. }) => renewed.push(fence),
            Ok(RemoteRenew::Lost) => lost.push(fence),
            Err(err) => {
                tracing::warn!(
                    node_id = %host.node_id,
                    job_id = %fence.id,
                    fence = fence.fence,
                    error = %err,
                    "host lease could not be checked on resume"
                );
                unchecked.push(fence);
            }
        }
    }
    tracing::info!(
        node_id = %host.node_id,
        renewed = renewed.len(),
        lost = lost.len(),
        unchecked = unchecked.len(),
        "branch node resumed its leases"
    );
    Body::Resumed {
        lease_secs: (!renewed.is_empty()).then_some(host.settings.lease_secs),
        renewed,
        lost,
        unchecked,
    }
}

#[cfg(test)]
#[path = "work_tests.rs"]
mod tests;
