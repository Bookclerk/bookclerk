//! Versioned job command transport (in-process now, workerd RPC later).
//!
//! Durable **commands** live in `jobs`. Domain events such as `book.acquired`
//! stay on a separate notification path and must not become job kinds.

use std::sync::Arc;

use bookclerk_library::JobKind;

use crate::api::AppState;
use crate::jobs::{run_acquire, run_integration_scan, run_listen_sync, run_scan};
pub use bookclerkd_core::job_handler::{JobCommand, JobExecCtx, JobTransport};

/// In-process adapter used by `bookclerkd` today.
pub struct InProcessJobTransport {
    /// Shared daemon state (config, library, integrations).
    state: Arc<AppState>,
}

impl InProcessJobTransport {
    /// Builds an adapter over `state`.
    #[must_use]
    pub fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }
}

impl JobTransport for InProcessJobTransport {
    async fn execute(&self, cmd: JobCommand, ctx: JobExecCtx) -> anyhow::Result<String> {
        if ctx.is_cancelled() {
            anyhow::bail!("cancelled");
        }
        // A job a library handed this host would run here against
        // this install's own library and plugins; refuse it.
        if ctx.host.is_some() || ctx.host_bindings.is_some() {
            anyhow::bail!("a job handed by a library does not run in process");
        }
        tracing::trace!(
            version = cmd.version,
            kind = cmd.kind.as_str(),
            "dispatch job command"
        );
        match cmd.kind {
            JobKind::Scan => {
                run_scan(
                    &self.state,
                    cmd.payload.account.as_deref(),
                    cmd.payload.account_match,
                    cmd.payload.plugin_instance_id.as_deref(),
                    Some(&ctx),
                )
                .await
            }
            JobKind::Acquire if cmd.payload.convert.is_some() => {
                let copy = cmd
                    .payload
                    .convert
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("convert job carries no copy"))?;
                crate::jobs::run_convert(
                    &self.state,
                    cmd.payload.title.as_deref(),
                    cmd.payload.account.as_deref(),
                    copy,
                    cmd.payload.force,
                    Some(&ctx),
                )
                .await
            }
            JobKind::Acquire if cmd.payload.copies_only => {
                crate::jobs::run_fill(
                    &self.state,
                    &crate::jobs::FillScope {
                        title: cmd.payload.title.as_deref(),
                        account: cmd.payload.account.as_deref(),
                        plugin_instance_id: cmd.payload.plugin_instance_id.as_deref(),
                    },
                    Some(&ctx),
                )
                .await
            }
            JobKind::Acquire => {
                run_acquire(
                    &self.state,
                    cmd.payload.title.as_deref(),
                    cmd.payload.account.as_deref(),
                    cmd.payload.plugin_instance_id.as_deref(),
                    crate::jobs::AcquireMode {
                        force: cmd.payload.force,
                        pdf_only: cmd.payload.pdf_only,
                        paced: cmd.payload.paced,
                        copies_only: false,
                    },
                    Some(&ctx),
                )
                .await
            }
            JobKind::ListenSync => run_listen_sync(&self.state, Some(&ctx)).await,
            JobKind::IntegrationScan => {
                let id =
                    cmd.payload.integration_id.as_deref().ok_or_else(|| {
                        anyhow::anyhow!("integration_scan missing integration_id")
                    })?;
                run_integration_scan(&self.state, id, cmd.payload.force, Some(&ctx)).await
            }
            JobKind::PluginCopy => {
                crate::jobs::run_plugin_copy(
                    &self.state,
                    cmd.payload.plugin_id.as_deref(),
                    cmd.payload.source_key.as_deref(),
                    cmd.payload.dest_key.as_deref(),
                    Some(&ctx),
                )
                .await
            }
            JobKind::PluginScheduled => {
                crate::jobs::run_plugin_scheduled(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::DiscoverCandidates => {
                crate::discover_jobs::run_discover_candidates(&self.state, &cmd.payload, Some(&ctx))
                    .await
            }
            JobKind::DiscoverFeed => {
                crate::discover_jobs::run_discover_feed(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::DiscoverRequestQueue => {
                crate::request_queue_job::run_discover_request_queue(&self.state, Some(&ctx)).await
            }
            JobKind::IntakeDrain => {
                crate::wish_intake::run_intake_drain(&self.state, Some(&ctx)).await
            }
            JobKind::CatalogFill => {
                crate::catalog_fill::run_catalog_fill(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::ShowRefresh => {
                crate::shows::run_show_refresh(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::FollowCheck => crate::follows::run_follow_check(&self.state, Some(&ctx)).await,
            JobKind::DiscoverEmbed => {
                crate::embedding::run_discover_embed(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::CacheSweep => {
                crate::cache_jobs::run_cache_sweep(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::SearchIndexRebuild => {
                crate::search_index::run_search_index_rebuild(&self.state, &cmd.payload, Some(&ctx))
                    .await
            }
            JobKind::LibraryIndexRebuild => {
                crate::library_index::run_library_index_rebuild(&self.state, Some(&ctx)).await
            }
            JobKind::IngestBatch => {
                crate::uploads::run_ingest_batch(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::NotifySend => {
                crate::notify_jobs::run_notify_send(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::ChapterAlign => {
                crate::chapter_align::run_chapter_align(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::FileProbe => crate::file_probes::run_file_probe(&self.state, Some(&ctx)).await,
            JobKind::FileFingerprint => {
                crate::file_fingerprints::run_file_fingerprint(&self.state, Some(&ctx)).await
            }
            JobKind::Transcribe => {
                crate::transcribe::run_transcribe(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::EditionMatch => {
                crate::edition_match::run_edition_match(&self.state, &cmd.payload, Some(&ctx)).await
            }
            JobKind::EditionLookup => {
                crate::edition_lookup::run_edition_lookup(&self.state, Some(&ctx)).await
            }
            JobKind::PassageLookup => {
                crate::passage_lookup::run_passage_lookup(&self.state, Some(&ctx)).await
            }
            JobKind::PersonLookup => {
                crate::person_lookup::run_person_lookup(&self.state, Some(&ctx)).await
            }
            JobKind::PersonalSync => {
                crate::store_sync::run_personal_sync(&self.state, &cmd.payload, Some(&ctx)).await
            }
            // Only its branch takes a request, over `requests.claim`; no
            // claim path of this library hands it to a worker.
            JobKind::BranchRequest => {
                anyhow::bail!("a branch_request job runs on its branch, never in process")
            }
            JobKind::Invalid => anyhow::bail!("invalid_job"),
        }
    }
}
