//! Text vectors on this node: the embedder Discover uses, and the job that
//! embeds the library after a model lands or changes.
//!
//! The daemon loads no model. `ModelEmbedder` runs the model the library
//! chose for text embeddings in its plugin, through the node's model
//! router, and the hash stand-in takes its place while no plugin serves
//! one here (`node_embedder`).
//!
//! Vectors of two models, or of two revisions of one, are never compared.
//! A ranking reads the space [`bookclerk_discover::serving_space`] picks,
//! so the vectors a library had keep serving while a `discover_embed` job
//! ([`run_discover_embed`]) embeds every work with the new model; when it
//! is done, every subject's feed is ranked again. See
//! `docs/internals/discovery.md`, *Embeddings*.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use async_trait::async_trait;
use bookclerk_config::foreground;
use bookclerk_discover::{DiscoverError, Embedder, VectorSource};
use bookclerk_integrations::{AiRouter, AI_RUN_TIMEOUT};
use bookclerk_library::{
    DiscoverSubject, EnqueueJobSpec, JobKind, JobPayload, JobTrigger, LibraryStore, VectorSpace,
};
use bookclerk_plugin_abi::ai::embedding_vectors;
use bookclerk_plugin_abi::{
    AiEmbedText, AiInput, AiRunParams, AiTask, AiTextEmbeddingsInput, AiTextRole,
    MAX_AI_EMBED_TEXT_BYTES,
};
use chrono::Utc;

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// Texts sent to the model in one run. Small, so one run stays far inside
/// the router's deadline on the slowest first-party model and a cancelled
/// job stops soon.
const MODEL_BATCH_TEXTS: usize = 16;

/// Texts in one background request on a small server. The model runs a
/// request to its end, so page loads and searches wait for at most this
/// many texts (about a tenth of a second of one core).
const SMALL_HOST_BATCH_TEXTS: usize = 4;

/// The longest a background batch waits for page loads to finish, and how
/// long the embedding then runs before it waits again.
const BATCH_WAIT: Duration = Duration::from_secs(1);

/// How long a `discover_embed` job embeds before it lets a waiting ranking
/// run and looks for cancellation.
const EMBED_SLICE: Duration = Duration::from_secs(10);

/// How long a `discover_embed` job embeds before it gives the job worker
/// up to whatever else waits ([`EmbedTurn`]). The first embedding of a
/// large library takes many minutes; fetches, rankings, listening syncs
/// and scans queued meanwhile would otherwise wait for all of it.
const EMBED_TURN: Duration = Duration::from_secs(60);

/// How long a parked `discover_embed` job stays unclaimable, so the worker
/// takes a waiting job first. The embedding is the older job and would be
/// claimed again at once otherwise.
const EMBED_TURN_PAUSE: chrono::Duration = chrono::Duration::seconds(2);

/// Version of [`EmbedTurn`] as a job checkpoint.
const EMBED_TURN_VERSION: u32 = 1;

/// How long after a start, or a change of the served models, a library in
/// which every work has a vector is looked through for changed works.
const SETTLED_LOOK_DELAY: Duration = Duration::from_secs(10 * 60);

/// Where a `discover_embed` job that gave its worker up goes on: its
/// checkpoint while it is parked.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct EmbedTurn {
    /// The model whose vectors the walk was writing.
    model: String,
    /// That model's revision.
    revision: String,
    /// Id of the last work looked at
    /// ([`bookclerk_discover::EmbedPass::resume`]).
    after: String,
    /// Vectors written by the turns before.
    written: usize,
    /// Space serving at sweep start. An older checkpoint lacks it and causes
    /// a conservative feed refresh when the walk completes.
    #[serde(default)]
    served_before: Option<(String, String)>,
}

impl EmbedTurn {
    /// The turn `ctx` carries from a parked job, when it is of `space`:
    /// a walk begun with another model or revision starts over.
    fn of(ctx: Option<&JobExecCtx>, space: &VectorSpace) -> Option<Self> {
        let checkpoint = ctx?.checkpoint.as_ref()?;
        if checkpoint.schema_version != EMBED_TURN_VERSION {
            return None;
        }
        serde_json::from_str::<Self>(&checkpoint.json)
            .ok()
            .filter(|turn| turn.model == space.model && turn.revision == space.revision)
    }

    /// The turn as a job checkpoint.
    ///
    /// # Errors
    ///
    /// Returns the encoder's error.
    fn checkpoint(&self) -> serde_json::Result<bookclerk_plugin_abi::JobCheckpoint> {
        Ok(bookclerk_plugin_abi::JobCheckpoint {
            schema_version: EMBED_TURN_VERSION,
            json: serde_json::to_string(self)?,
        })
    }
}

/// Saves a completed slice under the current claim's fence. After the worker's
/// turn ends, a waiting job gets the worker and the checkpoint in one commit.
/// An unclaimed synchronous invocation just continues the walk.
///
/// # Errors
///
/// Returns a store or encoding error, or an error when the claim lost its fence.
async fn checkpoint_embed_turn(
    library: &LibraryStore,
    ctx: Option<&JobExecCtx>,
    turn: &EmbedTurn,
    turn_expired: bool,
) -> anyhow::Result<Option<String>> {
    let Some(ctx) = ctx else { return Ok(None) };
    let checkpoint = turn.checkpoint()?;
    if turn_expired && library.count_active_jobs().await? > 1 {
        let wake = Utc::now() + EMBED_TURN_PAUSE;
        anyhow::ensure!(
            library.suspend_job(&ctx.fence, &checkpoint, wake).await?,
            "embedding job lost its fence"
        );
        return Ok(Some(format!(
            "{}{} (embedded {} so far, other jobs take a turn)",
            crate::jobs::JOB_SUSPENDED_DETAIL_PREFIX,
            wake.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            turn.written
        )));
    }
    anyhow::ensure!(
        library
            .checkpoint_running_job(&ctx.fence, &checkpoint)
            .await?,
        "embedding job lost its fence"
    );
    Ok(None)
}

/// Least time between two `discover_embed` jobs a ranking admits for a
/// model that already serves, so works whose text changed are embedded
/// again without a job per ranking.
const EMBED_RECHECK_INTERVAL: chrono::Duration = chrono::Duration::hours(1);

/// Unix seconds of the last `discover_embed` job this daemon admitted from
/// a ranking (0: never).
static LAST_EMBED_RECHECK: AtomicI64 = AtomicI64::new(0);

/// The model the library chose for text embeddings, run in its plugin.
pub struct ModelEmbedder {
    /// The node's model router.
    router: Arc<AiRouter>,
    /// The model's full name, `@<plugin id>/<model id>`.
    name: String,
    /// The space of its vectors: the name, and the revision it listed.
    space: VectorSpace,
    /// Numbers in each vector.
    dimensions: usize,
    /// Most tokens of one text the model reads, when it lists a limit.
    max_tokens: Option<u32>,
}

impl ModelEmbedder {
    /// The model `@library/text-embeddings` names on this node now.
    ///
    /// # Arguments
    ///
    /// * `router` - The node's model router.
    ///
    /// # Returns
    ///
    /// The embedder, or `None` when no plugin deployed here serves a text
    /// embedding model (none is installed yet, or the plugin is off).
    pub async fn current(router: &Arc<AiRouter>) -> Option<Self> {
        let routed = router.model_for(AiTask::TextEmbeddings).await?;
        let dimensions = routed
            .model
            .dimensions
            .and_then(|dimensions| usize::try_from(dimensions).ok())
            .filter(|dimensions| *dimensions > 0)?;
        let name = routed.name();
        Some(Self {
            router: Arc::clone(router),
            space: VectorSpace {
                model: name.clone(),
                revision: routed.model.revision.clone(),
                packs: routed.model.languages.join(","),
            },
            name,
            dimensions,
            max_tokens: routed.model.max_tokens,
        })
    }
}

/// `text` as the model takes it: never empty, and cut at a character
/// boundary to the most bytes one text may have.
fn model_text(text: &str) -> String {
    let limit = usize::try_from(MAX_AI_EMBED_TEXT_BYTES).unwrap_or(usize::MAX);
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = text[..end].trim();
    if cut.is_empty() {
        String::from("untitled")
    } else {
        cut.to_string()
    }
}

#[async_trait]
impl Embedder for ModelEmbedder {
    fn space(&self) -> &VectorSpace {
        &self.space
    }

    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn max_batch(&self) -> usize {
        if foreground::is_small_host() {
            SMALL_HOST_BATCH_TEXTS
        } else {
            MODEL_BATCH_TEXTS
        }
    }

    async fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>, DiscoverError> {
        foreground::give_way(BATCH_WAIT).await;
        self.run(texts, AiTextRole::Document, AI_RUN_TIMEOUT).await
    }
}

impl ModelEmbedder {
    /// Runs the model on `texts`, each marked as `role`.
    ///
    /// # Errors
    ///
    /// Fails when the model cannot be reached, misses `deadline`, or now
    /// answers with another revision than this embedder's space.
    async fn run(
        &self,
        texts: &[String],
        role: AiTextRole,
        deadline: Duration,
    ) -> Result<Vec<Vec<f32>>, DiscoverError> {
        let params = AiRunParams {
            model: self.name.clone(),
            input: AiInput {
                text_embeddings: AiTextEmbeddingsInput {
                    texts: texts
                        .iter()
                        .map(|text| AiEmbedText {
                            text: model_text(text),
                            role,
                        })
                        .collect(),
                },
                speech_to_text: Default::default(),
            },
        };
        let reply = self
            .router
            .run(None, params, deadline)
            .await
            .map_err(|err| DiscoverError::Embed(format!("`{}`: {err}", self.name)))?;
        let output = reply.output.text_embeddings;
        // The router checked the reply against the model's listing; a
        // model that reloaded since this embedder was made answers with
        // another revision, and its vectors belong to another space.
        if output.revision != self.space.revision {
            return Err(DiscoverError::Embed(format!(
                "`{}` changed while it was embedding",
                self.name
            )));
        }
        Ok(embedding_vectors(&output))
    }

    /// The vectors of `texts`, each embedded as a document, a batch at a
    /// time. A book's text ([`bookclerk_discover::embed_text`]) gets the
    /// vector of its text and its kind together, as a stored one does.
    ///
    /// # Errors
    ///
    /// Fails as [`Self::run`] does; `deadline` bounds each batch.
    pub(crate) async fn embed_documents(
        &self,
        texts: &[String],
        deadline: Duration,
    ) -> Result<Vec<Vec<f32>>, DiscoverError> {
        // A book's genre line is embedded beside its text.
        let plan = bookclerk_discover::KindPlan::of(texts);
        let mut vectors = Vec::with_capacity(plan.texts().len());
        let most = self.max_batch();
        for batch in plan.texts().chunks(most) {
            foreground::give_way(BATCH_WAIT).await;
            vectors.extend(self.run(batch, AiTextRole::Document, deadline).await?);
        }
        plan.vectors(vectors).ok_or_else(|| {
            DiscoverError::Embed(format!(
                "`{}` returned another number of vectors",
                self.name
            ))
        })
    }

    /// Most tokens of one text the model reads, when it lists a limit;
    /// what follows them in a text takes no part in its vector.
    #[must_use]
    pub fn max_tokens(&self) -> Option<u32> {
        self.max_tokens
    }

    /// The space of this model's vectors.
    pub(crate) fn vector_space(&self) -> &VectorSpace {
        &self.space
    }

    /// The vector of a search query: `text` embedded as a query, which
    /// the model places near the documents that answer it.
    ///
    /// # Errors
    ///
    /// Fails as [`Self::run`] does, or when the model answers without a
    /// vector.
    pub(crate) async fn embed_query(
        &self,
        text: &str,
        deadline: Duration,
    ) -> Result<Vec<f32>, DiscoverError> {
        self.run(&[text.to_string()], AiTextRole::Query, deadline)
            .await?
            .into_iter()
            .next()
            .filter(|vector| !vector.is_empty())
            .ok_or_else(|| DiscoverError::Embed(format!("`{}` returned no vector", self.name)))
    }
}

/// The embedder this node makes vectors with: the library's text embedding
/// model when a plugin serves one here, else the hash stand-in.
///
/// # Arguments
///
/// * `state` - The daemon.
pub(crate) async fn node_embedder(state: &AppState) -> Box<dyn Embedder> {
    let router = Arc::clone(&state.deployment_runtime().ai);
    match ModelEmbedder::current(&router).await {
        Some(model) => Box::new(model),
        None => bookclerk_discover::open_embedder(),
    }
}

/// Where a ranking on this node gets its vectors.
///
/// The space is the one that serves the library now. Texts with no stored
/// vector are embedded by `node` when it makes vectors of that space, by
/// the stand-in when the stand-in serves, and by nothing otherwise (this
/// node cannot make the serving model's vectors: it ranks what is stored).
///
/// # Arguments
///
/// * `library` - The library.
/// * `node` - This node's embedder ([`node_embedder`]).
///
/// # Errors
///
/// Returns the library read error.
pub(crate) async fn vector_source(
    library: &LibraryStore,
    node: Box<dyn Embedder>,
) -> anyhow::Result<VectorSource> {
    let serving = bookclerk_discover::serving_space(library, node.space()).await?;
    let embedder = if serving.same_as(node.space()) {
        Some(node)
    } else if bookclerk_discover::is_stand_in(&serving) {
        Some(bookclerk_discover::open_embedder())
    } else {
        None
    };
    Ok(VectorSource::new(serving, embedder))
}

/// This node's id.
///
/// # Errors
///
/// Fails when the node identity cannot be read or created.
pub(crate) async fn this_node(state: &AppState) -> anyhow::Result<String> {
    let files_dir = state.config.read().await.paths().files_dir.clone();
    Ok(
        bookclerk_control_plane::load_or_create_node_identity(&files_dir)
            .context("node identity")?
            .node_id,
    )
}

/// Admits a `discover_embed` job pinned to this node.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `trigger` - What asked for it.
///
/// # Errors
///
/// Returns the node identity or admission error.
pub(crate) async fn enqueue_discover_embed(
    state: &AppState,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let node_id = this_node(state).await?;
    enqueue_discover_embed_on(state, trigger, node_id).await
}

/// Admits a `discover_embed` job pinned to `node_id`.
///
/// # Errors
///
/// Returns the admission error.
async fn enqueue_discover_embed_on(
    state: &AppState,
    trigger: JobTrigger,
    node_id: String,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::DiscoverEmbed,
            payload: JobPayload {
                trigger,
                node_id: Some(node_id),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Most works without a vector of this node's model for which a ranking
/// waits for the embedding ([`ranking_waits_for_embedding`]) instead of
/// ranking on the stand-in: a few minutes of embedding on a small machine.
pub(crate) const RANKING_WAIT_MAX_MISSING: u64 = 256;

/// Pause before asking again for a ranking whose place a running one took
/// ([`rerank_every_feed`]): longer than a ranking that waits needs to end.
const RERANK_RETRY: Duration = Duration::from_millis(500);

/// Most times a ranking is asked for again so. A ranking that runs longer
/// than this is a real one, which stores shelves itself.
const RERANK_TRIES: usize = 10;

/// How long after a failed embedding turn rankings stop waiting for the
/// embedding and rank on what serves, as they did before waiting existed.
const EMBED_FAILURE_HOLD: chrono::Duration = chrono::Duration::hours(1);

/// Whether a subject's ranking should wait for the `discover_embed` job
/// rather than rank on the stand-in's vectors, and so leave its stored
/// shelves (or the page's placeholders) as they are.
///
/// A ranking on the stand-in scores no similarity truly and is replaced
/// as soon as the embedding ends, so the shelves are poor for a minute and
/// then reshuffle (the hosted demo's first shelves did both: a session's
/// first fetch adds store works the baked vectors do not cover). It waits
/// when this node serves a model that already covers some of the library,
/// at most [`RANKING_WAIT_MAX_MISSING`] works lack its vector, too many for
/// the model's space to serve on its own (`library_meaning::nearly_covering`),
/// and the embedding is queued or running. A new library, or one that a new
/// model has hardly started on, ranks on the stand-in as before. So does a
/// ranking within [`EMBED_FAILURE_HOLD`] of a failed embedding turn: it
/// does not wait on a job that may keep failing. The embedding job ranks
/// every stored feed again when it ends, also when it fails, and with them
/// every subject whose first ranking waited, as far as the job queue has
/// room ([`rerank_every_feed`]).
///
/// # Errors
///
/// Returns the library read error or the node identity error.
pub(crate) async fn ranking_waits_for_embedding(
    state: &AppState,
    library: &LibraryStore,
) -> anyhow::Result<bool> {
    let node = node_embedder(state).await;
    let current = node.space().clone();
    if bookclerk_discover::is_stand_in(&current) || embed_failed_lately(state, Utc::now()) {
        return Ok(false);
    }
    let works = library.count_works().await?;
    let covered = library
        .work_vector_spaces()
        .await?
        .into_iter()
        .filter(|coverage| coverage.space.same_as(&current))
        .map(|coverage| coverage.works)
        .max()
        .unwrap_or(0);
    let missing = works.saturating_sub(covered);
    if covered == 0 || missing == 0 || missing > RANKING_WAIT_MAX_MISSING {
        return Ok(false);
    }
    if crate::library_meaning::nearly_covering(library, &current)
        .await?
        .is_some_and(|space| space.same_as(&current))
    {
        // The ranking reads the model's vectors already.
        return Ok(false);
    }
    Ok(matches!(
        enqueue_discover_embed(state, JobTrigger::Scheduler).await?,
        AdmitJob::Created(_) | AdmitJob::Duplicate(_)
    ))
}

/// Whether a ranking that found `current` already serving should admit a
/// `discover_embed` job anyway, claiming the slot when it should: at most
/// one an [`EMBED_RECHECK_INTERVAL`] on this daemon.
fn recheck_due(now: chrono::DateTime<Utc>) -> bool {
    let now_secs = now.timestamp();
    let last = LAST_EMBED_RECHECK.load(Ordering::Relaxed);
    now_secs.saturating_sub(last) >= EMBED_RECHECK_INTERVAL.num_seconds()
        && LAST_EMBED_RECHECK
            .compare_exchange(last, now_secs, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
}

/// Called by a ranking: queues the embedding of the library when this
/// node's model does not serve yet, or has not looked for changed works
/// for a while. Does nothing on a node without a model.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `current` - The space of this node's embedder.
/// * `serving` - The space the ranking reads.
pub(crate) async fn embed_if_needed(
    state: &AppState,
    current: &VectorSpace,
    serving: &VectorSpace,
) {
    if bookclerk_discover::is_stand_in(current) {
        return;
    }
    if serving.same_as(current) && !recheck_due(Utc::now()) {
        return;
    }
    if let Err(err) = enqueue_discover_embed(state, JobTrigger::Scheduler).await {
        tracing::warn!(error = %err, "could not queue the embedding of the library");
    }
}

/// Called when an intake added works to the library outside a scan (a
/// catalog fill): queues the embedding of the library when this node has
/// a model, so the new works get vectors now rather than at the next
/// model change or hourly recheck. Without it a large fill left so many
/// works without a vector that the model's space no longer covered
/// nearly all of them, and the radar and search by meaning answered
/// "embedding" until the daemon restarted. A job already queued, running
/// or parked takes this one's place, and is asked to walk the library
/// once more when it ends ([`WorkVectors::embed_again`]): it goes by work
/// id from where it was, and would pass over new works behind it. A
/// node without a model asks every other live node instead
/// ([`embed_on_other_nodes`]), since the one that serves the model may
/// not be the one that filled.
///
/// [`WorkVectors::embed_again`]: crate::work_vectors::WorkVectors::embed_again
///
/// # Arguments
///
/// * `state` - The daemon.
pub(crate) async fn embed_added_works(state: &AppState) {
    let router = Arc::clone(&state.deployment_runtime().ai);
    if ModelEmbedder::current(&router).await.is_none() {
        embed_on_other_nodes(state).await;
        return;
    }
    let admitted = enqueue_discover_embed(state, JobTrigger::Scheduler).await;
    walk_again_if_queued(state, admitted);
}

/// After a `discover_embed` job was asked for: when one already queued,
/// running or parked took its place, asks that one to walk the library
/// once more when it ends ([`WorkVectors::embed_again`]), and logs a
/// job that could not be queued.
///
/// [`WorkVectors::embed_again`]: crate::work_vectors::WorkVectors::embed_again
fn walk_again_if_queued(state: &AppState, admitted: anyhow::Result<AdmitJob>) {
    match admitted {
        Ok(AdmitJob::Created(_)) => {}
        Ok(AdmitJob::Duplicate(_)) => {
            state
                .work_vectors
                .embed_again
                .store(true, Ordering::Release);
        }
        // The next fill that pools books asks again, and a ranking's
        // hourly recheck ([`embed_if_needed`]) catches up besides.
        Ok(AdmitJob::QueueFull) => {
            tracing::warn!("job queue full: the embedding waits for a later fill or recheck");
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not queue the embedding of the library");
        }
    }
}

/// Queues a `discover_embed` job for every other live node, for works a
/// node without a model added: a node that has no model writes nothing
/// and ends at once, and the one that serves the model embeds them now
/// rather than at its hourly recheck.
async fn embed_on_other_nodes(state: &AppState) {
    let here = match this_node(state).await {
        Ok(node) => node,
        Err(err) => {
            tracing::warn!(error = %err, "could not queue the embedding of the added works");
            return;
        }
    };
    let library = state.library_snapshot().await;
    let nodes = match bookclerk_control_plane::list_node_statuses(&library).await {
        Ok(nodes) => nodes,
        Err(err) => {
            tracing::warn!(error = %err, "could not list the nodes to embed the added works on");
            return;
        }
    };
    let now_ms = Utc::now().timestamp_millis();
    for node in nodes {
        if node.node_id == here || !node.is_live(now_ms) {
            continue;
        }
        if let Err(err) =
            enqueue_discover_embed_on(state, JobTrigger::Scheduler, node.node_id.clone()).await
        {
            tracing::warn!(node = %node.node_id, error = %err, "could not queue the embedding of the added works");
        }
    }
}

/// Runs a `discover_embed` job: embeds every work whose vector is missing
/// or stale with this node's model, then ranks every stored feed again,
/// and every subject still without one, when the vectors rankings read
/// changed.
///
/// The embedding runs in slices of [`EMBED_SLICE`] under the Discover
/// gate, so a ranking waits a slice at most, and the job stops between
/// slices when it is cancelled. After [`EMBED_TURN`] it parks itself when
/// another job waits and goes on from where it was once that job had its
/// turn ([`EmbedTurn`]). Vectors written before a failure or a
/// cancellation stay, and the next job goes on from them.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `payload` - The job's payload, naming its node.
/// * `ctx` - The claim, for cancellation.
///
/// # Returns
///
/// A one-line summary for the job row.
///
/// # Errors
///
/// Fails when the job names another node (or none), when it is cancelled,
/// on a library error, or when the model fails.
#[doc(hidden)]
pub async fn run_discover_embed(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let turn = run_embed_turn(
        state,
        payload,
        ctx,
        EMBED_SLICE,
        EMBED_TURN,
        bookclerk_discover::serving_space,
    )
    .await;
    embed_turn_ended(state, turn.is_err(), Utc::now()).await;
    turn
}

/// Records how an embedding turn ended. After a failure, rankings stop
/// waiting for the embedding for [`EMBED_FAILURE_HOLD`], and the feeds
/// whose rankings waited for it are ranked now, on what serves.
async fn embed_turn_ended(state: &AppState, failed: bool, now: chrono::DateTime<Utc>) {
    let failed_at = if failed { now.timestamp() } else { 0 };
    state
        .work_vectors
        .embed_failed_at
        .store(failed_at, Ordering::Relaxed);
    if failed {
        let library = state.library_snapshot().await;
        rerank_every_feed(state, &library).await;
    }
}

/// Whether this daemon's embedding failed within [`EMBED_FAILURE_HOLD`]
/// of `now`.
fn embed_failed_lately(state: &AppState, now: chrono::DateTime<Utc>) -> bool {
    let failed_at = state.work_vectors.embed_failed_at.load(Ordering::Relaxed);
    failed_at != 0 && now.timestamp().saturating_sub(failed_at) < EMBED_FAILURE_HOLD.num_seconds()
}

/// Runs slices with fenced progress until completion or a waiting
/// job takes the worker.
///
/// # Errors
///
/// Returns routing, model, store, cancellation or checkpoint errors.
async fn run_embed_turn(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
    slice: Duration,
    turn_duration: Duration,
    serving_space: impl AsyncFn(&LibraryStore, &VectorSpace) -> Result<VectorSpace, DiscoverError>,
) -> anyhow::Result<String> {
    let node = this_node(state).await?;
    match payload.node_id.as_deref() {
        Some(pinned) if pinned == node => {}
        Some(pinned) => anyhow::bail!("discover_embed for node {pinned} claimed on {node}"),
        None => anyhow::bail!("discover_embed names no node"),
    }
    let library = state.library_snapshot().await;
    let mut embedder = node_embedder(state).await;
    let space = embedder.space().clone();
    if bookclerk_discover::is_stand_in(&space) {
        // The model went away between the admission and now; rankings
        // make the stand-in's vectors themselves.
        return Ok(String::from("no text embedding model on this node"));
    }
    let (mut resume, mut written, served_before) = if let Some(earlier) = EmbedTurn::of(ctx, &space)
    {
        (Some(earlier.after), earlier.written, earlier.served_before)
    } else {
        let previous = serving_space(&library, &space).await?;
        (None, 0, Some((previous.model, previous.revision)))
    };
    if resume.is_none() {
        // A walk from the first work sees every work added before now.
        state
            .work_vectors
            .embed_again
            .store(false, Ordering::Release);
    }
    let turn_ends = Instant::now() + turn_duration;
    // Whether this run has walked again for works still without a vector.
    let mut walked_for_missing = false;
    let (serving, pruned, reranked) = 'walks: loop {
        loop {
            if job_cancelled(ctx, &library).await {
                anyhow::bail!("cancelled");
            }
            let pass = {
                let _gate = state
                    .discover_gate
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| anyhow::anyhow!("discover gate closed"))?;
                bookclerk_discover::embed_dirty_works_from(
                    &library,
                    embedder.as_mut(),
                    Some(Instant::now() + slice),
                    resume.as_deref(),
                )
                .await?
            };
            written = written.saturating_add(pass.written);
            if pass.finished {
                // Works added while the walk was under way may sit behind it.
                if state.work_vectors.embed_again.swap(false, Ordering::AcqRel) {
                    resume = None;
                    continue;
                }
                break;
            }
            let turn = EmbedTurn {
                model: space.model.clone(),
                revision: space.revision.clone(),
                after: pass.resume.context("embedding slice did not advance")?,
                written,
                served_before: served_before.clone(),
            };
            if let Some(parked) =
                checkpoint_embed_turn(&library, ctx, &turn, Instant::now() >= turn_ends).await?
            {
                state.work_vectors.changed().await;
                return Ok(parked);
            }
            resume = Some(turn.after);
        }
        let serving = serving_space(&library, &space).await?;
        // Searches on this node read the new vectors at once.
        state.work_vectors.changed().await;
        warm_work_vectors(state).await;
        let pruned = bookclerk_discover::prune_vectors(&library, &serving)
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "could not prune unused vectors");
                0
            });
        // Rankings read other vectors now: a work's changed, or the model
        // took over from what served before.
        let changed = served_before.as_ref().is_none_or(|(model, revision)| {
            *model != serving.model || *revision != serving.revision
        });
        let reranked = if written > 0 || changed {
            rerank_every_feed(state, &library).await
        } else {
            0
        };
        // Works added while the job ended (it still counted as running, so
        // their fill only asked it to walk again) are embedded by one more
        // walk before it ends.
        if state.work_vectors.embed_again.swap(false, Ordering::AcqRel) {
            resume = None;
            continue 'walks;
        }
        // Works another node added, or added before a restart, ask no flag
        // of this one: the library itself says whether some still have no
        // vector of this space, once a run.
        if !walked_for_missing && works_without_vector(&library, &space).await? > 0 {
            walked_for_missing = true;
            resume = None;
            continue 'walks;
        }
        break 'walks (serving, pruned, reranked);
    };
    tracing::info!(
        model = %space.model,
        revision = %space.revision,
        written,
        serving = serving.same_as(&space),
        "embedded the library"
    );
    Ok(format!(
        "model={} written={written} serving={} pruned={pruned} reranked={reranked}",
        space.model,
        serving.same_as(&space),
    ))
}

/// How many of the library's works have no vector of `space`.
///
/// # Errors
///
/// Returns the library read error.
async fn works_without_vector(library: &LibraryStore, space: &VectorSpace) -> anyhow::Result<u64> {
    let works = library.count_works().await?;
    let covered = library
        .work_vector_spaces()
        .await?
        .into_iter()
        .filter(|coverage| coverage.space.same_as(space))
        .map(|coverage| coverage.works)
        .max()
        .unwrap_or(0);
    Ok(works.saturating_sub(covered))
}

/// Queues a ranking for every subject that has a stored feed or stored
/// candidates, and answers how many were queued.
///
/// A subject with candidates and no feed is one whose first ranking waited
/// for the embedding ([`ranking_waits_for_embedding`]): nothing else ranks
/// it until someone reads its page. Those go first; one that a full queue
/// leaves out is ranked at that next read.
///
/// The ranking that waited may still be on its way out, and while it counts
/// as running it takes the new one's place without ranking anything. Such a
/// subject is asked for again, for at most [`RERANK_TRIES`] times
/// [`RERANK_RETRY`].
///
/// # Arguments
///
/// * `state` - The daemon, for job admission.
/// * `library` - The library whose subjects are ranked.
async fn rerank_every_feed(state: &AppState, library: &LibraryStore) -> usize {
    let ranked = match library.list_discover_feed_subjects().await {
        Ok(subjects) => subjects,
        Err(err) => {
            tracing::warn!(error = %err, "could not list the discover feeds to rank again");
            return 0;
        }
    };
    let mut subjects = match library.list_discover_fetched_subjects().await {
        Ok(fetched) => {
            let ranked: std::collections::HashSet<String> =
                ranked.iter().map(DiscoverSubject::key).collect();
            fetched
                .into_iter()
                .filter(|subject| !ranked.contains(&subject.key()))
                .collect()
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not list the discover subjects still to be ranked");
            Vec::new()
        }
    };
    let without_feed = subjects.len();
    subjects.extend(ranked);
    let mut queued = 0;
    let mut running = Vec::new();
    for (index, subject) in subjects.iter().enumerate() {
        match crate::discover_jobs::enqueue_discover_feed(
            state,
            subject,
            JobTrigger::Scheduler,
            Duration::ZERO,
        )
        .await
        {
            Ok(admitted @ (AdmitJob::Created(_) | AdmitJob::Duplicate(_))) => {
                queued += 1;
                if index < without_feed && already_started(library, &admitted).await {
                    running.push(subject);
                }
            }
            Ok(AdmitJob::QueueFull) => {
                tracing::warn!(
                    queued,
                    subjects = subjects.len(),
                    "the job queue is full; the remaining discover rankings were not queued"
                );
                break;
            }
            Err(err) => {
                tracing::warn!(subject = %subject.key(), error = %err, "could not queue the discover ranking");
            }
        }
    }
    for _ in 0..RERANK_TRIES {
        if running.is_empty() {
            break;
        }
        tokio::time::sleep(RERANK_RETRY).await;
        let mut still_running = Vec::new();
        for subject in running {
            match crate::discover_jobs::enqueue_discover_feed(
                state,
                subject,
                JobTrigger::Scheduler,
                Duration::ZERO,
            )
            .await
            {
                Ok(admitted) => {
                    if already_started(library, &admitted).await {
                        still_running.push(subject);
                    }
                }
                Err(err) => {
                    tracing::warn!(subject = %subject.key(), error = %err, "could not queue the discover ranking");
                }
            }
        }
        running = still_running;
    }
    queued
}

/// Whether the job that took an admission's place had already started, so
/// it may have looked at the vectors before they were all there. A read
/// that fails counts as not started: the subject is then ranked at its
/// next page read.
async fn already_started(library: &LibraryStore, admitted: &AdmitJob) -> bool {
    crate::jobs::starts_too_soon(library, admitted)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(error = %err, "could not read the discover ranking's state");
            false
        })
}

/// Starts the task that queues a `discover_embed` job at start and when
/// the models served on this node change: a model was installed, which is
/// when the library can first be embedded with it.
///
/// When every work already has a vector of the model, the job could only
/// find works that changed while the daemon was away, and it reads the
/// whole library to do so. That look waits [`SETTLED_LOOK_DELAY`], so it
/// does not compete with the first pages after a start.
///
/// # Arguments
///
/// * `state` - The daemon.
#[doc(hidden)]
pub fn spawn_model_watcher(state: Arc<AppState>) {
    spawn_model_watcher_with(state, SETTLED_LOOK_DELAY);
}

/// [`spawn_model_watcher`] with its own wait before a library whose works
/// all have a vector is looked through.
fn spawn_model_watcher_with(state: Arc<AppState>, settled_look_delay: Duration) {
    let mut changes = state.deployment_runtime().ai.changes();
    // Look once at start as well: a model that was already on disk may
    // have been listed before this task subscribed, and nothing would
    // report it again.
    changes.mark_changed();
    bookclerk_config::task::spawn_service("embedding.model_watcher", async move {
        let mut look_at: Option<Instant> = None;
        loop {
            let settled = tokio::select! {
                changed = changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    false
                }
                () = until(look_at) => true,
            };
            look_at = None;
            let router = Arc::clone(&state.deployment_runtime().ai);
            let Some(embedder) = ModelEmbedder::current(&router).await else {
                continue;
            };
            if !settled && every_work_has_a_vector(&state, embedder.space()).await {
                look_at = Some(Instant::now() + settled_look_delay);
                warm_work_vectors(&state).await;
                continue;
            }
            // A job parked before a restart was asked nothing of the
            // works added since it parked: it walks again when it ends.
            let admitted = enqueue_discover_embed(&state, JobTrigger::Scheduler).await;
            walk_again_if_queued(&state, admitted);
            warm_work_vectors(&state).await;
        }
    });
}

/// Waits until `at`, or for ever when there is no such time.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

/// Whether no work of the library lacks a vector of `space`. A failed read
/// answers no, so the caller embeds at once as if works were missing.
async fn every_work_has_a_vector(state: &AppState, space: &VectorSpace) -> bool {
    let library = state.library_snapshot().await;
    match works_without_vector(&library, space).await {
        Ok(missing) => missing == 0,
        Err(err) => {
            tracing::warn!(error = %err, "could not count the works without a vector");
            false
        }
    }
}

/// Reads the work vector index into memory before anyone asks for it:
/// on a large library the first read takes longer than a request waits,
/// so the first radar or search by meaning after a start would time out.
/// Does nothing while only the stand-in can be read.
///
/// # Arguments
///
/// * `state` - The daemon.
pub(crate) async fn warm_work_vectors(state: &AppState) {
    /// What the reads are logged under.
    const ROUTE: &str = "work vector index";
    let library = state.library_snapshot().await;
    let Ok(standing) = crate::library_meaning::Standing::read(state, &library, ROUTE).await else {
        return;
    };
    if bookclerk_discover::is_stand_in(&standing.reading) {
        return;
    }
    if let Err(err) = state
        .work_vectors
        .current(&library, &standing.reading)
        .await
    {
        tracing::warn!(error = %err, "could not read the work vector index");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::AtomicUsize;

    use bookclerk_integrations::{Integration, IntegrationContext, IntegrationHealth};
    use bookclerk_library::{DiscoverSubject, JobState, NewBook, SeedScope, VECTOR_KIND_WORK};
    use bookclerk_plugin_abi::ai::pack_embedding_vectors;
    use bookclerk_plugin_abi::{
        AiModel, AiModelList, AiOutput, AiRunOk, AiTextEmbeddingsOutput, DomainEvent, EventResult,
        PluginError,
    };

    use super::*;

    /// A model plugin serving one three-number text embedding model, whose
    /// revision the test can change.
    pub(crate) struct FakeModel {
        /// The revision it lists and answers with.
        revision: std::sync::Mutex<String>,
        /// Texts embedded so far.
        texts: AtomicUsize,
        /// The revision it answers with when it differs from the listing.
        answers_as: std::sync::Mutex<Option<String>>,
    }

    impl FakeModel {
        /// A model at revision `r1`.
        pub(crate) fn new() -> Arc<Self> {
            Arc::new(Self {
                revision: std::sync::Mutex::new("r1".into()),
                texts: AtomicUsize::new(0),
                answers_as: std::sync::Mutex::new(None),
            })
        }

        /// Texts it has embedded so far.
        pub(crate) fn texts_embedded(&self) -> usize {
            self.texts.load(Ordering::SeqCst)
        }

        /// Answers as `revision` while listing another, which callers
        /// refuse as a failed run.
        pub(crate) fn answer_as(&self, revision: &str) {
            *self.answers_as.lock().unwrap() = Some(revision.into());
        }

        /// The revision it lists.
        fn revision(&self) -> String {
            self.revision.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl Integration for FakeModel {
        fn id(&self) -> &str {
            "embedder"
        }

        async fn start(&self, _ctx: IntegrationContext) -> bookclerk_integrations::Result<()> {
            Ok(())
        }

        async fn deliver_domain_event(
            &self,
            _event: DomainEvent,
        ) -> bookclerk_integrations::Result<EventResult> {
            Ok(EventResult::Ack)
        }

        async fn health(&self) -> bookclerk_integrations::Result<IntegrationHealth> {
            Ok(IntegrationHealth {
                id: "embedder".into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }

        fn supports_ai(&self) -> bool {
            true
        }

        async fn ai_models(&self) -> Result<AiModelList, PluginError> {
            Ok(AiModelList {
                models: vec![AiModel {
                    model_id: "tiny".into(),
                    task: AiTask::TextEmbeddings,
                    revision: self.revision(),
                    dimensions: Some(3),
                    max_tokens: Some(512),
                    languages: vec!["en".into(), "de".into()],
                    max_audio_ms: None,
                    word_times: false,
                }],
            })
        }

        async fn ai_run(&self, params: AiRunParams) -> Result<AiRunOk, PluginError> {
            let texts = &params.input.text_embeddings.texts;
            assert!(texts.len() <= MODEL_BATCH_TEXTS, "batches stay small");
            assert!(texts.iter().all(|text| !text.text.is_empty()));
            self.texts.fetch_add(texts.len(), Ordering::SeqCst);
            let vectors: Vec<Vec<f32>> = texts
                .iter()
                .map(|text| {
                    if text.text.contains("Starship") {
                        // A third subject, for tastes with three leanings.
                        return vec![0.0, 0.0, 1.0];
                    }
                    let dragons = if text.text.contains("Dragon") {
                        1.0
                    } else {
                        0.0
                    };
                    vec![dragons, 1.0 - dragons, 0.5]
                })
                .collect();
            let revision = self
                .answers_as
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| self.revision());
            Ok(AiRunOk {
                output: AiOutput {
                    text_embeddings: AiTextEmbeddingsOutput {
                        dimensions: 3,
                        vectors: pack_embedding_vectors(&vectors),
                        revision,
                        fallbacks: Vec::new(),
                    },
                    speech_to_text: Default::default(),
                },
                model: None,
            })
        }
    }

    /// A daemon over a library of `titles`, with `model` deployed when given.
    pub(crate) async fn daemon(
        files: &tempfile::TempDir,
        titles: &[&str],
        model: Option<&Arc<FakeModel>>,
    ) -> (Arc<AppState>, LibraryStore) {
        let (state, library) = crate::node_api::tests::test_state(files).await;
        library
            .upsert_account("libro", "acct", "us", None, true, "libro")
            .await
            .unwrap();
        for (n, title) in titles.iter().enumerate() {
            let id = format!("B{n:06}");
            let mut book = NewBook::minimal(&id, "acct", "us", *title);
            book.source = "libro".into();
            book.plugin_key = "libro".into();
            library.upsert_book(&book).await.unwrap();
        }
        if let Some(model) = model {
            state
                .integrations
                .write()
                .await
                .register(Arc::clone(model) as Arc<dyn Integration>);
        }
        (state, library)
    }

    /// The payload of a `discover_embed` job for this node.
    pub(crate) async fn payload(state: &AppState) -> JobPayload {
        JobPayload {
            node_id: Some(this_node(state).await.unwrap()),
            ..JobPayload::default()
        }
    }

    /// Pending jobs of `kind`.
    async fn pending(library: &LibraryStore, kind: JobKind) -> usize {
        library
            .list_jobs(100)
            .await
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == kind && job.state == JobState::Pending)
            .count()
    }

    #[test]
    fn a_text_is_cut_at_a_character_and_never_empty() {
        assert_eq!(model_text("  Dune  "), "Dune");
        assert_eq!(model_text("   "), "untitled");
        let limit = usize::try_from(MAX_AI_EMBED_TEXT_BYTES).unwrap();
        let long = "é".repeat(limit);
        let cut = model_text(&long);
        assert!(cut.len() <= limit);
        assert!(cut.chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_recheck_is_claimed_once_an_interval() {
        // Far in the future, so no other test's real-time claim interferes.
        let t = Utc::now() + chrono::Duration::days(3650);
        assert!(recheck_due(t));
        assert!(!recheck_due(t + chrono::Duration::minutes(5)));
        assert!(recheck_due(t + EMBED_RECHECK_INTERVAL));
    }

    #[tokio::test]
    async fn a_node_without_a_model_uses_the_stand_in() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = daemon(&files, &["Dune"], None).await;
        let node = node_embedder(&state).await;
        assert!(bookclerk_discover::is_stand_in(node.space()));
        let source = vector_source(&library, node).await.unwrap();
        assert!(bookclerk_discover::is_stand_in(&source.space));
        let summary = run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        assert_eq!(summary, "no text embedding model on this node");
    }

    #[tokio::test]
    async fn the_job_embeds_the_library_and_the_model_takes_over() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let titles: Vec<String> = (0..40).map(|n| format!("A Dragon Tale {n}")).collect();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let (state, library) = daemon(&files, &titles, Some(&model)).await;
        library
            .put_discover_feed(&DiscoverSubject::Operator, "{}", SeedScope::Own, None)
            .await
            .unwrap();

        // Before the job: the model is this node's, the stand-in serves,
        // and a ranking queues the embedding.
        let node = node_embedder(&state).await;
        let space = node.space().clone();
        assert_eq!(space.model, "@embedder/tiny");
        assert_eq!(space.revision, "r1");
        assert_eq!(space.packs, "en,de");
        let source = vector_source(&library, node).await.unwrap();
        assert!(bookclerk_discover::is_stand_in(&source.space));
        embed_if_needed(&state, &space, &source.space).await;
        embed_if_needed(&state, &space, &source.space).await;
        assert_eq!(pending(&library, JobKind::DiscoverEmbed).await, 1);

        let summary = run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        assert!(summary.contains("written=40"), "{summary}");
        assert!(summary.contains("serving=true"), "{summary}");
        assert!(summary.contains("reranked=1"), "{summary}");
        assert_eq!(model.texts.load(Ordering::SeqCst), 40);
        assert_eq!(pending(&library, JobKind::DiscoverFeed).await, 1);
        let ids: Vec<String> = library
            .list_works_page(None, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|work| work.id)
            .collect();
        let stored = library
            .vectors(VECTOR_KIND_WORK, &space, &ids)
            .await
            .unwrap();
        assert_eq!(stored.len(), 40);

        // The model serves now, and this node embeds candidates with it.
        let source = vector_source(&library, node_embedder(&state).await)
            .await
            .unwrap();
        assert!(source.space.same_as(&space));
        assert!(source.embedder.is_some());

        // Nothing changed: a second job embeds nothing and ranks nothing.
        let summary = run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        assert!(summary.contains("written=0"), "{summary}");
        assert!(summary.contains("reranked=0"), "{summary}");
        assert_eq!(model.texts.load(Ordering::SeqCst), 40);
    }

    /// A ranking waits for the embedding when a few new works lack the
    /// model's vector, and ranks on the stand-in when the model has not
    /// started on the library or nearly covers it already.
    #[tokio::test]
    async fn a_ranking_waits_for_an_embedding_that_is_nearly_done() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let titles: Vec<String> = (0..10).map(|n| format!("A Dragon Tale {n}")).collect();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let (state, library) = daemon(&files, &titles, Some(&model)).await;
        // Nothing embedded with the model yet: rank on the stand-in.
        assert!(!ranking_waits_for_embedding(&state, &library).await.unwrap());
        run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        // Every work embedded: nothing to wait for.
        assert!(!ranking_waits_for_embedding(&state, &library).await.unwrap());

        // Three new works: 10 of 13 is too few for the model to serve, so
        // the ranking waits and the embedding is queued.
        for n in 10..13 {
            let id = format!("B{n:06}");
            let mut book = NewBook::minimal(&id, "acct", "us", format!("Sea Song {n}"));
            book.source = "libro".into();
            book.plugin_key = "libro".into();
            library.upsert_book(&book).await.unwrap();
        }
        assert!(ranking_waits_for_embedding(&state, &library).await.unwrap());
        assert_eq!(pending(&library, JobKind::DiscoverEmbed).await, 1);
        // An embedding that just failed is not waited for; one that failed
        // longer ago than the hold is again.
        embed_turn_ended(&state, true, Utc::now()).await;
        assert!(!ranking_waits_for_embedding(&state, &library).await.unwrap());
        embed_turn_ended(&state, true, Utc::now() - EMBED_FAILURE_HOLD).await;
        assert!(ranking_waits_for_embedding(&state, &library).await.unwrap());
        // A person whose first ranking is the one that waits has candidates
        // and no feed: the embedding queues that ranking when it is done.
        let newcomer = DiscoverSubject::User(7);
        library
            .mark_discover_fetch(&newcomer, Utc::now())
            .await
            .unwrap();
        assert!(library
            .get_discover_feed(&newcomer)
            .await
            .unwrap()
            .is_none());
        assert_eq!(pending(&library, JobKind::DiscoverFeed).await, 0);
        run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        assert_eq!(pending(&library, JobKind::DiscoverFeed).await, 1);
        assert!(!ranking_waits_for_embedding(&state, &library).await.unwrap());
        // The ranking that waited has decided so and not ended yet when the
        // embedding asks for a new one: it is asked for again once it has.
        let AdmitJob::Duplicate(id) = crate::discover_jobs::enqueue_discover_feed(
            &state,
            &newcomer,
            JobTrigger::Scheduler,
            Duration::ZERO,
        )
        .await
        .unwrap() else {
            panic!("the newcomer's ranking is queued");
        };
        let job = library.get_job(&id).await.unwrap().unwrap();
        let job = library
            .claim_job_by_id(&id, job.lease_generation, "worker", 300)
            .await
            .unwrap()
            .unwrap();
        let fence = job.fence().unwrap();
        let (queued, ()) = tokio::join!(rerank_every_feed(&state, &library), async {
            tokio::time::sleep(RERANK_RETRY / 2).await;
            library.complete_job(&fence, Some("waits")).await.unwrap();
        });
        assert_eq!(queued, 1);
        assert_eq!(pending(&library, JobKind::DiscoverFeed).await, 1);

        // No model on the node: the stand-in serves, nothing waits.
        let files = tempfile::tempdir().unwrap();
        let (state, library) = daemon(&files, &["Dune"], None).await;
        assert!(!ranking_waits_for_embedding(&state, &library).await.unwrap());
    }

    /// A second worker restores a committed checkpoint after the first claim
    /// released its lease. The new claim retains the first page's write count.
    #[tokio::test]
    async fn a_reclaimed_embedding_finishes_the_tail_and_preserves_progress() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let page = usize::try_from(bookclerk_discover::EMBED_PAGE_WORKS).unwrap();
        let names: Vec<_> = (0..=2 * page).map(|i| format!("Volume {i}")).collect();
        let titles: Vec<_> = names.iter().map(String::as_str).collect();
        let (state, library) = daemon(&files, &titles, Some(&model)).await;
        let AdmitJob::Created(id) = enqueue_discover_embed(&state, JobTrigger::Api)
            .await
            .unwrap()
        else {
            panic!("expected a fresh embedding job");
        };
        crate::discover_jobs::enqueue_discover_feed(
            &state,
            &DiscoverSubject::Operator,
            JobTrigger::Scheduler,
            Duration::ZERO,
        )
        .await
        .unwrap();
        // The coverage lookup reads count_works and work_vector_spaces. Only
        // the first and final claims perform it, irrespective of sweep length.
        let coverage_lookups = AtomicUsize::new(0);
        for (ordinal, owner) in ["first", "replacement", "last"].into_iter().enumerate() {
            let pending = library.get_job(&id).await.unwrap().unwrap();
            assert_eq!(pending.state, JobState::Pending);
            if let Ok(wait) = (pending.run_after - Utc::now()).to_std() {
                tokio::time::sleep(wait).await;
            }
            let job = library
                .claim_job_by_id(&id, pending.lease_generation, owner, 300)
                .await
                .unwrap()
                .unwrap();
            let ctx = JobExecCtx {
                fence: job.fence().unwrap(),
                cancel: Arc::default(),
                attempt_count: job.attempt_count,
                dedup_key: job.dedup_key,
                lease_expires_at: job.lease_expires_at,
                checkpoint: job.payload.checkpoint.clone(),
                invocation_sequence: job.payload.invocation_sequence.unwrap_or(1),
                host: None,
                host_bindings: None,
            };
            let detail = run_embed_turn(
                &state,
                &job.payload,
                Some(&ctx),
                Duration::ZERO,
                Duration::ZERO,
                async |library, space| {
                    coverage_lookups.fetch_add(1, Ordering::SeqCst);
                    bookclerk_discover::serving_space(library, space).await
                },
            )
            .await
            .unwrap();
            assert_eq!(
                coverage_lookups.swap(0, Ordering::SeqCst),
                usize::from(ordinal != 1)
            );
            if ordinal < 2 {
                assert!(detail.starts_with(crate::jobs::JOB_SUSPENDED_DETAIL_PREFIX));
                assert_eq!(model.texts.load(Ordering::SeqCst), page * (ordinal + 1));
            } else {
                assert_eq!(ctx.invocation_sequence, 3);
                assert!(
                    detail.contains(&format!("written={}", titles.len())),
                    "{detail}"
                );
                assert_eq!(model.texts.load(Ordering::SeqCst), titles.len());
            }
        }
    }

    #[tokio::test]
    async fn a_new_revision_serves_only_once_every_work_has_its_vector() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) =
            daemon(&files, &["A Dragon Tale", "Quiet Rivers"], Some(&model)).await;
        run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        let old = node_embedder(&state).await.space().clone();

        // The plugin reloads the model at another revision.
        *model.revision.lock().unwrap() = "r2".into();
        state.deployment_runtime().ai.forget_listings().await;
        let node = node_embedder(&state).await;
        let new = node.space().clone();
        assert_eq!(new.revision, "r2");
        assert!(!new.same_as(&old));
        // The old revision's vectors keep serving, and this node, which
        // cannot make them any more, embeds no candidate.
        let source = vector_source(&library, node).await.unwrap();
        assert!(source.space.same_as(&old));
        assert!(source.embedder.is_none());

        let summary = run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        assert!(summary.contains("written=2"), "{summary}");
        assert!(summary.contains("serving=true"), "{summary}");
        let source = vector_source(&library, node_embedder(&state).await)
            .await
            .unwrap();
        assert!(source.space.same_as(&new));
        // The old revision's vectors are young, so they stay for now.
        let spaces = library.work_vector_spaces().await.unwrap();
        assert!(spaces.iter().any(|cover| cover.space.same_as(&old)));
    }

    #[tokio::test]
    async fn vectors_of_a_revision_the_model_did_not_list_are_refused() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = daemon(&files, &["Dune"], Some(&model)).await;
        let mut embedder = ModelEmbedder::current(&state.deployment_runtime().ai)
            .await
            .unwrap();
        // The model changes under an embedder made before.
        *model.revision.lock().unwrap() = "r2".into();
        state.deployment_runtime().ai.forget_listings().await;
        let err = embedder.embed(&[String::from("Dune")]).await.unwrap_err();
        assert!(err.to_string().contains("changed while it was embedding"));
        assert!(library.work_vector_spaces().await.unwrap().is_empty());
    }

    /// Works a catalog fill added queue the embedding at once on a node
    /// with a model, one job however many fills ask; a node without a
    /// model queues none.
    #[tokio::test]
    async fn added_works_queue_the_embedding_only_with_a_model() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = daemon(&files, &["Dune"], None).await;
        embed_added_works(&state).await;
        assert_eq!(pending(&library, JobKind::DiscoverEmbed).await, 0);

        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = daemon(&files, &["Dune"], Some(&model)).await;
        let before = pending(&library, JobKind::DiscoverEmbed).await;
        embed_added_works(&state).await;
        embed_added_works(&state).await;
        assert_eq!(
            pending(&library, JobKind::DiscoverEmbed).await,
            before.max(1),
            "one waiting job covers every fill"
        );
    }

    /// A walk that goes on from a checkpoint passes over works behind it;
    /// a fill that found it already queued has it look at every work again
    /// once it ends.
    #[tokio::test]
    async fn works_added_behind_a_parked_walk_are_embedded_before_it_ends() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = daemon(&files, &["Dune", "Quiet Rivers"], Some(&model)).await;
        let space = node_embedder(&state).await.space().clone();
        let AdmitJob::Created(id) = enqueue_discover_embed(&state, JobTrigger::Api)
            .await
            .unwrap()
        else {
            panic!("expected a fresh embedding job");
        };
        let pending = library.get_job(&id).await.unwrap().unwrap();
        let job = library
            .claim_job_by_id(&id, pending.lease_generation, "worker", 300)
            .await
            .unwrap()
            .unwrap();
        // Parked past every work, as if both were added behind it.
        let parked = EmbedTurn {
            model: space.model.clone(),
            revision: space.revision.clone(),
            after: String::from("\u{10ffff}"),
            written: 0,
            served_before: Some((space.model.clone(), space.revision.clone())),
        };
        let ctx = JobExecCtx {
            fence: job.fence().unwrap(),
            cancel: Arc::default(),
            attempt_count: job.attempt_count,
            dedup_key: job.dedup_key.clone(),
            lease_expires_at: job.lease_expires_at,
            checkpoint: Some(parked.checkpoint().unwrap()),
            invocation_sequence: 2,
            host: None,
            host_bindings: None,
        };
        let walk = || {
            run_embed_turn(
                &state,
                &job.payload,
                Some(&ctx),
                EMBED_SLICE,
                EMBED_TURN,
                bookclerk_discover::serving_space,
            )
        };
        // Asked by no fill (another node's, or one before a restart), the
        // walk still sees the works behind it lack a vector and walks
        // again before it ends.
        let detail = walk().await.unwrap();
        assert!(detail.contains("written=2"), "{detail}");

        // A fill finds the job already there and asks it to walk again;
        // the walk does, and clears the ask.
        assert!(matches!(
            enqueue_discover_embed(&state, JobTrigger::Scheduler).await,
            Ok(AdmitJob::Duplicate(_))
        ));
        embed_added_works(&state).await;
        assert!(state.work_vectors.embed_again.load(Ordering::Acquire));
        let detail = walk().await.unwrap();
        assert!(detail.contains("written=0"), "{detail}");
        assert!(!state.work_vectors.embed_again.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn the_job_runs_only_on_the_node_it_names() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, _library) = daemon(&files, &["Dune"], Some(&model)).await;
        let other = JobPayload {
            node_id: Some("another-node".into()),
            ..JobPayload::default()
        };
        assert!(run_discover_embed(&state, &other, None).await.is_err());
        assert!(run_discover_embed(&state, &JobPayload::default(), None)
            .await
            .is_err());
        assert_eq!(model.texts.load(Ordering::SeqCst), 0);
    }

    /// An embedding that has had its turn parks itself with its place
    /// when another job waits, and stays put when none does; a walk begun
    /// with another model starts over.
    #[tokio::test]
    async fn a_long_embedding_gives_waiting_jobs_a_turn() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = daemon(&files, &["Dune"], Some(&model)).await;
        let space = node_embedder(&state).await.space().clone();
        enqueue_discover_embed(&state, JobTrigger::Scheduler)
            .await
            .unwrap();
        let node = this_node(&state).await.unwrap();
        let claim = || async {
            let request = bookclerk_control_plane::JobClaimRequest {
                resource_class: bookclerk_library::JobResourceClass::Network,
                node_id: &node,
                claimant: bookclerk_control_plane::Claimant::Local,
                owner: "worker",
                lease_secs: 60,
                limits: bookclerk_control_plane::JobClaimLimits {
                    class: 1,
                    plugin_instance: 1,
                },
                filter: None,
                node_bound: None,
            };
            bookclerk_control_plane::claim_routed_job(&library, &request)
                .await
                .unwrap()
        };
        let claimed = claim().await.expect("the embedding is claimed");
        let (job, permits) = (claimed.job, claimed.permits);
        assert_eq!(job.kind, JobKind::DiscoverEmbed);
        let ctx_of = |job: &bookclerk_library::JobRecord| JobExecCtx {
            fence: job.fence().unwrap(),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            attempt_count: job.attempt_count,
            dedup_key: job.dedup_key.clone(),
            lease_expires_at: job.lease_expires_at,
            checkpoint: job.payload.checkpoint.clone(),
            invocation_sequence: 1,
            host: None,
            host_bindings: None,
        };
        let ctx = ctx_of(&job);
        assert_eq!(EmbedTurn::of(Some(&ctx), &space), None, "a first turn");
        let turn = EmbedTurn {
            model: space.model.clone(),
            revision: space.revision.clone(),
            after: "work-0128".into(),
            written: 128,
            served_before: None,
        };
        // Nothing else waits: it goes on.
        assert_eq!(
            checkpoint_embed_turn(&library, Some(&ctx), &turn, true)
                .await
                .unwrap(),
            None
        );
        let running = library.get_job(&job.id).await.unwrap().unwrap();
        assert_eq!(running.state, JobState::Running);
        assert_eq!(
            running.payload.checkpoint.unwrap(),
            turn.checkpoint().unwrap()
        );
        assert_eq!(
            checkpoint_embed_turn(&library, None, &turn, true)
                .await
                .unwrap(),
            None
        );

        // A ranking waits: the embedding parks itself.
        crate::discover_jobs::enqueue_discover_feed(
            &state,
            &DiscoverSubject::Operator,
            JobTrigger::Scheduler,
            Duration::ZERO,
        )
        .await
        .unwrap();
        let parked = checkpoint_embed_turn(&library, Some(&ctx), &turn, true)
            .await
            .unwrap()
            .expect("parked");
        assert!(parked.starts_with(crate::jobs::JOB_SUSPENDED_DETAIL_PREFIX));
        let row = library.get_job(&job.id).await.unwrap().unwrap();
        assert_eq!(row.state, JobState::Pending);
        let stale = checkpoint_embed_turn(&library, Some(&ctx), &turn, false)
            .await
            .unwrap_err();
        assert!(stale.to_string().contains("lost its fence"), "{stale}");
        // The worker frees the job's permits, and the waiting job is the
        // one claimed next.
        bookclerk_control_plane::release_permits(&library, &permits)
            .await
            .unwrap();
        let next = claim().await.expect("the ranking is claimed");
        assert_eq!(next.job.kind, JobKind::DiscoverFeed);
        // The parked job carries where it was, for the same model only.
        let mut resumed = ctx_of(&job);
        resumed.checkpoint.clone_from(&row.payload.checkpoint);
        assert_eq!(EmbedTurn::of(Some(&resumed), &space), Some(turn));
        let mut other = space.clone();
        other.revision = "r2".into();
        assert_eq!(EmbedTurn::of(Some(&resumed), &other), None);
    }

    #[tokio::test]
    async fn a_model_that_lands_queues_the_embedding() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = daemon(&files, &["Dune"], Some(&model)).await;
        spawn_model_watcher(Arc::clone(&state));
        state.deployment_runtime().ai.forget_listings().await;
        wait_for_embed_job(&library).await;
    }

    #[tokio::test]
    async fn a_model_already_there_at_start_queues_the_embedding() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = daemon(&files, &["Dune"], Some(&model)).await;
        // Listed, and its change reported, before anything watches.
        state.deployment_runtime().ai.forget_listings().await;
        spawn_model_watcher(Arc::clone(&state));
        wait_for_embed_job(&library).await;
    }

    #[tokio::test]
    async fn an_embedded_library_is_looked_through_only_after_the_start() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = daemon(&files, &["Dune"], Some(&model)).await;
        run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        spawn_model_watcher_with(Arc::clone(&state), Duration::from_secs(3600));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            pending(&library, JobKind::DiscoverEmbed).await,
            0,
            "nothing lacks a vector, so the start is left alone"
        );
        spawn_model_watcher_with(Arc::clone(&state), Duration::from_millis(50));
        wait_for_embed_job(&library).await;
    }

    /// Waits until one `discover_embed` job is pending; panics when none
    /// comes.
    async fn wait_for_embed_job(library: &LibraryStore) {
        for _ in 0..200 {
            if pending(library, JobKind::DiscoverEmbed).await == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no discover_embed job was queued");
    }
}
