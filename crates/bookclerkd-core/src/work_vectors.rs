//! This node's in-memory index of the library's work vectors.
//!
//! The durable copy of every vector is the `embeddings` table. A node
//! that answers "which works are nearest to this vector" keeps the work
//! vectors of the space that serves the library
//! ([`bookclerk_discover::serving_space`]) in one flat matrix and scans
//! all of it: an exact scan of 10,000 vectors takes a few milliseconds, so
//! there is no approximate index and no engine-specific vector type.
//!
//! A search by meaning also reads the vectors of what is said in the
//! works' recordings; nothing else here does.
//!
//! The matrix is rebuilt from the table when the space's row count or its
//! newest write changed, or a transcript came or went
//! ([`WorkVectors::current`] looks at most every
//! `REVALIDATE_EVERY`, and less often where a rebuild is slow; the `discover_embed` job of this node asks for a
//! look at once when it ends). The Library's search and "more like this" in
//! `crate::library_works` read it. See `docs/internals/discovery.md`,
//! *Searching by meaning*, and `docs/internals/library-search.md`.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bookclerk_library::{LibraryStore, VectorSpace};
use bookclerk_search::MeaningMatch;
use chrono::{DateTime, Utc};
use futures::{
    future::{BoxFuture, Shared},
    FutureExt,
};
use tokio::sync::Mutex;

/// Least time between two looks at the table for a change, so a burst of
/// searches costs one small read.
const REVALIDATE_EVERY: Duration = Duration::from_secs(5);

/// How many times the length of the last rebuild passes before the table is
/// looked at again. While a library is embedded its table changes all the
/// time, and each change found reads every vector again: rebuilding then
/// takes at most about a twentieth of the node's time, however slow it is.
const REVALIDATE_REBUILDS: u32 = 20;

/// Most time between two looks at the table, however long a rebuild takes.
const REVALIDATE_AT_MOST: Duration = Duration::from_secs(60);

/// How long the matrix is used before the table is looked at again, given
/// how long its last rebuild took.
fn revalidate_after(rebuilt_in: Duration) -> Duration {
    rebuilt_in
        .saturating_mul(REVALIDATE_REBUILDS)
        .clamp(REVALIDATE_EVERY, REVALIDATE_AT_MOST)
}

/// Query vectors kept, so the pages of one search embed its text once.
const QUERY_CACHE_ENTRIES: usize = 32;

/// Maximum distinct ordered searches retained by a matrix.
const RANKING_CACHE_ENTRIES: usize = 8;

/// Maximum combined heap payload of cached queries and ordered ids per matrix.
const RANKING_CACHE_BYTES: usize = 4 * 1024 * 1024;

/// Store hit vectors kept ([`WorkVectors::cached_hits`]). A vector is a
/// few kilobytes at most, so this stays within a few megabytes.
const HIT_CACHE_ENTRIES: usize = 4096;

/// Fewest works a library's mean vector is taken of ([`WorkMatrix::mean`]).
const MEAN_LEAST_WORKS: usize = 20;

/// How many standard deviations above the library's mean similarity a
/// work must stand to be a match of a query's meaning. A model's
/// cosines sit in a narrow band, so a fixed cosine would admit everything
/// or nothing; standing within this library is what tells a match from
/// the rest. The blend with the words (`bookclerk_search::blend`) asks for
/// more where a loose likeness would be noise.
pub(crate) const MATCH_STANDING: f32 = 1.0;

/// The work vectors of one space, unit length, row by row.
#[derive(Debug)]
#[doc(hidden)]
pub struct WorkMatrix {
    /// The space the vectors belong to.
    space: VectorSpace,
    /// Numbers in each vector; 0 when the space holds none.
    dims: usize,
    /// Work id of each row.
    ids: Arc<Vec<String>>,
    /// Stamp of each row's vector as it is stored, before it was scaled.
    stamps: Arc<Vec<String>>,
    /// Row of each work id.
    rows: Arc<HashMap<String, usize>>,
    /// `ids.len() * dims` numbers; each row has length 1 (or is all zero).
    data: Arc<Vec<f32>>,
    /// The rows of works whose recordings were listened to, in row order,
    /// each with what a search by meaning scores instead of the row
    /// ([`Self::with_transcripts`]).
    heard: Vec<(usize, Vec<f32>)>,
    /// Tells these work vectors from every other set this process read.
    generation: u64,
    /// Recent ordered searches in exactly this matrix generation.
    searches: std::sync::Mutex<RankingCache>,
}

/// One cached query, including the heap allocations retained for its result.
#[derive(Debug)]
struct Ranking {
    /// Exact query embedded in this vector space.
    text: String,
    /// Results above the standing threshold in descending order.
    ids: Arc<Vec<MeaningMatch>>,
    /// Bytes of variable-sized allocations counted against the cache budget.
    bytes: usize,
}

/// Failures while waiting for the node to score a query.
#[derive(Debug, Clone, Copy)]
#[doc(hidden)]
pub enum RankError {
    /// The node closed its scoring semaphore.
    Stopping,
    /// The blocking scoring task failed.
    Failed,
}

/// One result that every concurrent reader of this query can await.
type RankFuture = Shared<BoxFuture<'static, Result<Arc<Vec<MeaningMatch>>, RankError>>>;

/// Recently read searches, ordered from oldest to most recently used.
#[derive(Debug, Default)]
struct RankingCache {
    /// At most a handful of entries, so a linear lookup avoids duplicating query keys.
    entries: VecDeque<Ranking>,
    /// Distinct computations with a node permit, shared across readers of each query.
    running: HashMap<String, RankFuture>,
    /// Total variable-sized payload owned by the retained rankings.
    bytes: usize,
}

impl RankingCache {
    /// Reuses a result and moves it to the most recently read end of the queue.
    fn get(&mut self, text: &str) -> Option<Arc<Vec<MeaningMatch>>> {
        let position = self.entries.iter().position(|entry| entry.text == text)?;
        let ranking = self.entries.remove(position)?;
        let ids = Arc::clone(&ranking.ids);
        self.entries.push_back(ranking);
        Some(ids)
    }

    /// A completed ranking or one already being computed for this query.
    fn lookup(&mut self, text: &str) -> Option<RankFuture> {
        self.get(text)
            .map(|ids| futures::future::ready(Ok(ids)).boxed().shared())
            .or_else(|| self.running.get(text).cloned())
    }

    /// Keeps this result if it fits. Large one-off searches leave the cache intact.
    fn remember(&mut self, ranking: Ranking) {
        let bytes = ranking.bytes;
        if bytes > RANKING_CACHE_BYTES {
            return;
        }
        while self.entries.len() >= RANKING_CACHE_ENTRIES
            || self.bytes + bytes > RANKING_CACHE_BYTES
        {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        self.entries.push_back(ranking);
    }
}

impl Ranking {
    /// Accounts for the stored query and ids on the scoring thread.
    fn new(text: String, ids: Arc<Vec<MeaningMatch>>) -> Self {
        let bytes = text.capacity()
            + ids.capacity() * size_of::<MeaningMatch>()
            + ids
                .iter()
                .map(|found| found.work_id.capacity())
                .sum::<usize>();
        Self { text, ids, bytes }
    }
}

/// One work and how alike it is to what was asked.
#[derive(Debug, Clone, PartialEq)]
#[doc(hidden)]
pub struct Scored {
    /// The work.
    pub work_id: String,
    /// Cosine similarity, -1 to 1.
    pub(crate) score: f32,
}

/// `vector` scaled to length 1; unchanged when it is all zero.
///
/// The numbers are first divided by the largest of them, so the sum of
/// squares neither overflows for a huge vector nor vanishes for a tiny one.
fn unit(vector: &mut [f32]) {
    let largest = vector.iter().fold(0.0_f32, |max, x| max.max(x.abs()));
    if largest <= 0.0 || !largest.is_finite() {
        return;
    }
    for x in vector.iter_mut() {
        *x /= largest;
    }
    let norm = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    for x in vector {
        *x /= norm;
    }
}

impl WorkMatrix {
    /// Builds the matrix from stored vectors (little-endian `f32` bytes).
    /// A vector whose length differs from the first one's is left out.
    fn build(space: VectorSpace, stored: Vec<(String, Vec<u8>)>) -> Self {
        /// Matrices built by this process so far.
        static BUILT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mut dims = 0;
        let mut ids: Vec<String> = Vec::with_capacity(stored.len());
        let mut stamps = Vec::with_capacity(stored.len());
        let mut rows = HashMap::with_capacity(stored.len());
        let mut data: Vec<f32> = Vec::new();
        for (work_id, bytes) in stored {
            let mut vector = bookclerk_discover::bytes_to_vector(&bytes);
            if vector.is_empty() {
                continue;
            }
            if dims == 0 {
                dims = vector.len();
                data.reserve(dims * ids.capacity());
            }
            if vector.len() != dims {
                continue;
            }
            // Stamped as stored: a row is kept at unit length, which is
            // another vector to a stamp.
            stamps.push(bookclerk_discover::vector_stamp(&vector));
            unit(&mut vector);
            rows.insert(work_id.clone(), ids.len());
            ids.push(work_id);
            data.extend(vector);
        }
        Self {
            space,
            dims,
            ids: Arc::new(ids),
            stamps: Arc::new(stamps),
            rows: Arc::new(rows),
            data: Arc::new(data),
            heard: Vec::new(),
            generation: BUILT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            searches: std::sync::Mutex::default(),
        }
    }

    /// The same work vectors with what is said in the works' recordings
    /// (`(work id, vector)`, a work once for each transcript) for searches
    /// by meaning ([`Self::matches`]); everything else reads the works'
    /// own vectors, so the generation stays.
    ///
    /// A search scores a work with a transcript by the mean of two
    /// similarities: the query's to the work's own vector and to its
    /// recordings'. That is the similarity to the mean of the two vectors as
    /// it is, not scaled back to length 1: scaled, it would stand nearer to
    /// every query and crowd out the works nobody listened to
    /// (`docs/internals/taste-evaluation.md`).
    fn with_transcripts(&self, stored: Vec<(String, Vec<u8>)>) -> Self {
        let mut sums: BTreeMap<usize, Vec<f32>> = BTreeMap::new();
        for (work_id, bytes) in stored {
            let Some(row) = self.rows.get(&work_id) else {
                continue;
            };
            let mut vector = bookclerk_discover::bytes_to_vector(&bytes);
            if vector.len() != self.dims {
                continue;
            }
            unit(&mut vector);
            match sums.entry(*row) {
                Entry::Vacant(first) => {
                    first.insert(vector);
                }
                Entry::Occupied(mut sum) => {
                    for (into, x) in sum.get_mut().iter_mut().zip(vector) {
                        *into += x;
                    }
                }
            }
        }
        let heard = sums
            .into_iter()
            .map(|(row, mut said)| {
                unit(&mut said);
                let own = self.data.iter().skip(row * self.dims);
                for (into, x) in said.iter_mut().zip(own) {
                    *into = f32::midpoint(*into, *x);
                }
                (row, said)
            })
            .collect();
        Self {
            space: self.space.clone(),
            dims: self.dims,
            ids: Arc::clone(&self.ids),
            stamps: Arc::clone(&self.stamps),
            rows: Arc::clone(&self.rows),
            data: Arc::clone(&self.data),
            heard,
            generation: self.generation,
            searches: std::sync::Mutex::default(),
        }
    }

    /// How many works have a vector.
    pub(crate) fn len(&self) -> usize {
        self.ids.len()
    }

    /// How many works a search also knows by what is said in them.
    pub fn heard_works(&self) -> usize {
        self.heard.len()
    }

    /// The space every vector is in.
    pub fn space(&self) -> &VectorSpace {
        &self.space
    }

    /// A number that tells the works' vectors apart: reading them again
    /// gives another one, and a transcript that came or went does not,
    /// since only a search reads those. It means nothing after a restart.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The works that have a vector, in no particular order.
    pub fn work_ids(&self) -> impl Iterator<Item = &str> {
        self.ids.iter().map(String::as_str)
    }

    /// The mean of the vectors of the works `counts` names: what all of
    /// those books share. With it taken out of two vectors, how alike they are says
    /// what sets both apart, not that both are books.
    ///
    /// # Returns
    ///
    /// `None` with fewer than `MEAN_LEAST_WORKS` such works, whose mean is
    /// mostly the works compared themselves.
    pub fn mean(&self, counts: impl Fn(&str) -> bool) -> Option<Vec<f32>> {
        if self.dims == 0 {
            return None;
        }
        let mut sum = vec![0.0_f64; self.dims];
        let mut works = 0_usize;
        let mut rows = 0.0_f64;
        let vectors = self.ids.iter().zip(self.data.chunks_exact(self.dims));
        for (_, row) in vectors.filter(|(id, _)| counts(id)) {
            works += 1;
            rows += 1.0;
            for (into, x) in sum.iter_mut().zip(row) {
                *into += f64::from(*x);
            }
        }
        if works < MEAN_LEAST_WORKS {
            return None;
        }
        // A mean of numbers within -1..=1.
        #[allow(clippy::cast_possible_truncation)]
        Some(sum.into_iter().map(|x| (x / rows) as f32).collect())
    }

    /// The vector of `work_id`, when it has one.
    pub fn vector_of(&self, work_id: &str) -> Option<&[f32]> {
        let row = *self.rows.get(work_id)?;
        self.data.get(row * self.dims..(row + 1) * self.dims)
    }

    /// The stamp of `work_id`'s vector as it is stored
    /// ([`bookclerk_discover::vector_stamp`]), which a taste profile
    /// records of each of its works; [`Self::vector_of`] gives the vector
    /// at unit length, which stamps differently.
    pub fn stamp_of(&self, work_id: &str) -> Option<&str> {
        let row = *self.rows.get(work_id)?;
        self.stamps.get(row).map(String::as_str)
    }

    /// Consults completed and in-flight results without taking a scoring permit.
    fn query_cache(&self) -> std::sync::MutexGuard<'_, RankingCache> {
        self.searches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Computes one missing ranking on a blocking worker. The matrix cache lock
    /// is taken only to look up or publish a result. A detached completion task
    /// publishes even if the reader that started the computation disconnects.
    async fn get_or_score(
        self: &Arc<Self>,
        text: String,
        slots: &SearchSlots,
        score: impl FnOnce(&Self) -> Vec<MeaningMatch> + Send + 'static,
    ) -> Result<Arc<Vec<MeaningMatch>>, RankError> {
        let existing = self.query_cache().lookup(&text);
        if let Some(existing) = existing {
            return existing.await;
        }
        let permit = Arc::clone(&slots.0)
            .acquire_owned()
            .await
            .map_err(|_| RankError::Stopping)?;
        let result = {
            let mut cache = self.query_cache();
            if let Some(existing) = cache.lookup(&text) {
                // Another caller claimed this query while we waited.
                drop(permit);
                existing
            } else {
                let (send, recv) = tokio::sync::oneshot::channel();
                let shared = async move { recv.await.map_err(|_| RankError::Failed)? }
                    .boxed()
                    .shared();
                cache.running.insert(text.clone(), shared.clone());
                let matrix = Arc::clone(self);
                bookclerk_config::task::spawn(async move {
                    let worker_matrix = Arc::clone(&matrix);
                    let key = text.clone();
                    let scored = bookclerk_config::task::spawn_blocking(move || {
                        let _permit = permit;
                        Ranking::new(key, Arc::new(score(&worker_matrix)))
                    })
                    .await;
                    let mut cache = matrix.query_cache();
                    cache.running.remove(&text);
                    let answer = scored
                        .map(|ranking| {
                            let ids = Arc::clone(&ranking.ids);
                            cache.remember(ranking);
                            ids
                        })
                        .map_err(|err| {
                            tracing::error!(%err, "semantic search scoring task failed");
                            RankError::Failed
                        });
                    let _ = send.send(answer);
                });
                shared
            }
        };
        result.await
    }

    /// Returns the works above the standing threshold with how far each
    /// stands out, sharing cached or concurrent rankings.
    ///
    /// # Errors
    ///
    /// Returns the [`RankError`] of a ranking that failed or of a node that
    /// is stopping.
    pub async fn matches(
        self: &Arc<Self>,
        text: String,
        query: Arc<Vec<f32>>,
        slots: &SearchSlots,
    ) -> Result<Arc<Vec<MeaningMatch>>, RankError> {
        self.get_or_score(text, slots, move |matrix| {
            standing_out(matrix.scored(&query, None, &matrix.heard), MATCH_STANDING)
        })
        .await
    }

    /// Every work's similarity to `query`, best first; ties in work id
    /// order, so two pages of one search agree.
    ///
    /// # Arguments
    ///
    /// * `query` - A vector of this space; any length other than the
    ///   matrix's gives no rows.
    /// * `except` - A work to leave out (the one "more like this" is for).
    pub fn ranked(&self, query: &[f32], except: Option<&str>) -> Vec<Scored> {
        self.scored(query, except, &[])
    }

    /// [`Self::ranked`] with `instead` in place of the rows it names, in
    /// row order.
    fn scored(
        &self,
        query: &[f32],
        except: Option<&str>,
        instead: &[(usize, Vec<f32>)],
    ) -> Vec<Scored> {
        if self.dims == 0 || query.len() != self.dims {
            return Vec::new();
        }
        let mut query = query.to_vec();
        unit(&mut query);
        let mut instead = instead.iter().peekable();
        let mut scored: Vec<Scored> = self
            .ids
            .iter()
            .zip(self.data.chunks_exact(self.dims))
            .enumerate()
            .map(|(at, (work_id, row))| {
                let other = instead.next_if(|(row, _)| *row == at);
                (work_id, other.map_or(row, |(_, vector)| vector.as_slice()))
            })
            .filter(|(work_id, _)| except != Some(work_id.as_str()))
            .map(|(work_id, row)| Scored {
                work_id: work_id.clone(),
                score: row.iter().zip(&query).map(|(a, b)| a * b).sum(),
            })
            .collect();
        scored.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.work_id.cmp(&b.work_id))
        });
        scored
    }
}

/// The leading rows of `ranked` (best first) that stand at least
/// `standing` standard deviations above the mean of all its scores, with
/// how far each does.
///
/// With fewer than three rows, or rows that are all alike, there is no
/// spread to stand out from: every row is kept, at `standing`.
pub(crate) fn standing_out(ranked: Vec<Scored>, standing: f32) -> Vec<MeaningMatch> {
    let n = ranked.iter().fold(0.0_f32, |n, _| n + 1.0);
    let mean = ranked.iter().map(|s| s.score).sum::<f32>() / n.max(1.0);
    let deviation =
        (ranked.iter().map(|s| (s.score - mean).powi(2)).sum::<f32>() / n.max(1.0)).sqrt();
    let spread = ranked.len() >= 3 && deviation > f32::EPSILON;
    ranked
        .into_iter()
        .map(|scored| MeaningMatch {
            work_id: scored.work_id,
            standing: if spread {
                (scored.score - mean) / deviation
            } else {
                standing
            },
        })
        .take_while(|found| found.standing >= standing)
        .collect()
}

/// What the matrix was built from: a change of either means a rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    /// Work vectors the space held.
    works: u64,
    /// When the newest of them was written.
    newest: Option<DateTime<Utc>>,
    /// Transcript vectors the space held and how many had been stored
    /// ([`LibraryStore::transcript_vector_coverage`]).
    transcripts: (u64, i64),
}

/// The matrix in memory and when the table was last looked at.
#[derive(Default)]
struct Held {
    /// The matrix, the stamp it was built at and the store it was read
    /// from. Holding the store keeps a request that still reads a replaced
    /// store from handing its vectors to requests on the new one.
    matrix: Option<(Arc<WorkMatrix>, Stamp, LibraryStore)>,
    /// When the table was last looked at for a change.
    looked: Option<Instant>,
    /// How long the last rebuild took, reading included; zero when it failed.
    rebuilt_in: Duration,
    /// Query vectors by `(space, text)`, oldest first.
    queries: VecDeque<(VectorSpace, String, Arc<Vec<f32>>)>,
}

/// Vectors of store search hits, by the text each was embedded from.
/// They are never stored: a store's catalog is not the library's, and a
/// hit seen again within the daemon's life is all the reuse there is.
#[derive(Default)]
struct HitCache {
    /// The space every held vector is in; a model change empties the
    /// cache.
    space: Option<VectorSpace>,
    /// Vector by embedded text.
    vectors: HashMap<String, Arc<Vec<f32>>>,
    /// The texts, oldest first.
    order: VecDeque<String>,
}

/// This node's index of work vectors. One per daemon.
#[derive(Default)]
#[doc(hidden)]
pub struct WorkVectors {
    /// The matrix; the lock is held across a rebuild, so two requests
    /// that find it stale read the table once. Shared with the task a
    /// rebuild runs in ([`Self::current`]).
    held: Arc<Mutex<Held>>,
    /// Vectors of store search hits.
    hits: Mutex<HitCache>,
    /// The taste profiles read for the subjects asked about lately.
    pub radars: crate::taste_radar::ProfileCache,
    /// The store searches whose model work is under way.
    pub search_work: SearchSlots,
    /// Blocking CPU searches allowed at once, including superseded matrices.
    pub rank_work: SearchSlots,
    /// When this daemon's last `discover_embed` turn ended in an error, in
    /// Unix seconds; 0 when the last turn did not fail. A ranking does not
    /// wait for an embedding that failed lately
    /// (`embedding::ranking_waits_for_embedding`).
    pub embed_failed_at: std::sync::atomic::AtomicI64,
    /// When the model last failed to embed store books behind a page, in
    /// Unix seconds; 0 before the first failure. It is left alone for a
    /// while after, whoever asks (`listing_vectors::embed_texts`).
    pub listings_failed_at: std::sync::atomic::AtomicI64,
    /// Set when works were added while a `discover_embed` walk was already
    /// queued, running or parked: that walk goes by work id from where it
    /// was, so works added behind it would wait for the next one. The walk
    /// looks at every work again once it ends
    /// (`embedding::embed_added_works`).
    pub embed_again: std::sync::atomic::AtomicBool,
}

/// Most store searches whose model work may be under way at once. A model
/// plugin runs its calls one after another, behind the embedding of the
/// library; a search that finds every slot taken keeps the stores' order
/// instead of joining that line.
#[doc(hidden)]
pub const SEARCH_WORK_SLOTS: usize = 2;

/// The slots store searches take while the model works for them
/// ([`SEARCH_WORK_SLOTS`]). A slot is held until the model has answered,
/// not until the search stopped waiting, so searches that gave up cannot
/// pile work onto the model.
#[doc(hidden)]
pub struct SearchSlots(pub Arc<tokio::sync::Semaphore>);

impl Default for SearchSlots {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(SEARCH_WORK_SLOTS)))
    }
}

impl WorkVectors {
    /// The matrix of `space`, rebuilt first when the table changed since
    /// it was built or it holds another space.
    ///
    /// The rebuild runs in a task of its own. Reading every vector of a
    /// large library takes longer than one request may; a request that
    /// gives up waiting must not throw the read away, or the next one
    /// would start it over and no request would ever be answered. The
    /// task finishes whoever waits, and the next question finds the
    /// matrix.
    ///
    /// # Errors
    ///
    /// Returns the library read error.
    pub async fn current(
        &self,
        library: &LibraryStore,
        space: &VectorSpace,
    ) -> bookclerk_library::Result<Arc<WorkMatrix>> {
        let read = Self::read(Arc::clone(&self.held), library.clone(), space.clone());
        // Searches wait for the lock the read holds, whoever started it.
        let read = bookclerk_config::foreground::shared(read);
        match bookclerk_config::task::spawn(read).await {
            Ok(matrix) => matrix,
            Err(stopped) if stopped.is_panic() => std::panic::resume_unwind(stopped.into_panic()),
            Err(stopped) => Err(bookclerk_library::LibraryError::Io(std::io::Error::other(
                format!("the work vector index was not read: {stopped}"),
            ))),
        }
    }

    /// [`Self::current`]'s work, on values it owns so it can outlive the
    /// request that asked.
    ///
    /// # Errors
    ///
    /// Returns the library read error.
    async fn read(
        held: Arc<Mutex<Held>>,
        library: LibraryStore,
        space: VectorSpace,
    ) -> bookclerk_library::Result<Arc<WorkMatrix>> {
        let (library, space) = (&library, &space);
        let mut held = held.lock().await;
        // A matrix read from another store, or of another space, is not
        // this question's, however fresh.
        let fits = |held: &Held| {
            held.matrix
                .as_ref()
                .filter(|(matrix, _, of)| of.same_store(library) && matrix.space.same_as(space))
                .map(|(matrix, built_at, _)| (Arc::clone(matrix), built_at.clone()))
        };
        if let (Some((matrix, _)), Some(looked)) = (fits(&held), held.looked) {
            if looked.elapsed() < revalidate_after(held.rebuilt_in) {
                return Ok(matrix);
            }
        }
        let transcripts = library.transcript_vector_coverage(space).await?;
        let stamp = library
            .work_vector_spaces()
            .await?
            .into_iter()
            .find(|coverage| coverage.space.same_as(space))
            .map_or(
                Stamp {
                    works: 0,
                    newest: None,
                    transcripts,
                },
                |coverage| Stamp {
                    works: coverage.works,
                    newest: coverage.newest,
                    transcripts,
                },
            );
        held.looked = Some(Instant::now());
        let kept = match fits(&held) {
            Some((matrix, built_at)) if built_at == stamp => return Ok(matrix),
            // Only a transcript came or went: the works' own vectors stay.
            Some((matrix, built_at))
                if (built_at.works, built_at.newest) == (stamp.works, stamp.newest) =>
            {
                Some(matrix)
            }
            Some(_) | None => None,
        };
        // Until this rebuild succeeds, the table is looked at as often as on
        // a fast host: a failed one is tried again soon.
        held.rebuilt_in = Duration::ZERO;
        let started = Instant::now();
        let stored = match &kept {
            Some(_) => Vec::new(),
            None => library.work_vectors_in(space).await?,
        };
        let said = if transcripts.0 > 0 {
            library.transcript_vectors_in(space).await?
        } else {
            Vec::new()
        };
        // Scaling and stamping every vector is work for a processor, not
        // for the threads that answer requests.
        let built = {
            let space = space.clone();
            bookclerk_config::task::spawn_blocking(move || {
                let works = kept.unwrap_or_else(|| Arc::new(WorkMatrix::build(space, stored)));
                if said.is_empty() && works.heard.is_empty() {
                    works
                } else {
                    Arc::new(works.with_transcripts(said))
                }
            })
            .await
        };
        let matrix = match built {
            Ok(matrix) => matrix,
            Err(stopped) if stopped.is_panic() => std::panic::resume_unwind(stopped.into_panic()),
            Err(stopped) => {
                return Err(bookclerk_library::LibraryError::Io(std::io::Error::other(
                    format!("the work vector index was not built: {stopped}"),
                )))
            }
        };
        held.rebuilt_in = started.elapsed();
        // The table is looked at again this long after the rebuild ended,
        // not after it began.
        held.looked = Some(Instant::now());
        tracing::debug!(
            model = %space.model,
            works = matrix.len(),
            heard = matrix.heard_works(),
            "rebuilt the work vector index"
        );
        held.matrix = Some((Arc::clone(&matrix), stamp, library.clone()));
        Ok(matrix)
    }

    /// Makes the next [`Self::current`] look at the table at once: this
    /// node just wrote vectors.
    pub async fn changed(&self) {
        self.held.lock().await.looked = None;
    }

    /// Clears the matrix, query vectors and taste profiles so tests can exercise
    /// a fresh daemon cache against the same library.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn reset(&self) {
        *self.held.lock().await = Held::default();
        self.radars.clear().await;
    }

    /// The vector an earlier page of the same search made for `text`.
    pub async fn cached_query(&self, space: &VectorSpace, text: &str) -> Option<Arc<Vec<f32>>> {
        self.held
            .lock()
            .await
            .queries
            .iter()
            .find(|(of, query, _)| of.same_as(space) && query == text)
            .map(|(_, _, vector)| Arc::clone(vector))
    }

    /// Keeps the vector of `text` for the search's later pages.
    pub async fn cache_query(&self, space: &VectorSpace, text: &str, vector: Arc<Vec<f32>>) {
        let mut held = self.held.lock().await;
        held.queries
            .retain(|(of, query, _)| !(of.same_as(space) && query == text));
        while held.queries.len() >= QUERY_CACHE_ENTRIES {
            held.queries.pop_front();
        }
        held.queries
            .push_back((space.clone(), text.to_string(), vector));
    }

    /// The vectors kept for store hits embedded from `texts` in `space`,
    /// in the order of `texts`; `None` where a text was not embedded yet
    /// or has been forgotten.
    pub async fn cached_hits(
        &self,
        space: &VectorSpace,
        texts: &[String],
    ) -> Vec<Option<Arc<Vec<f32>>>> {
        let hits = self.hits.lock().await;
        let same = hits.space.as_ref().is_some_and(|of| of.same_as(space));
        texts
            .iter()
            .map(|text| same.then(|| hits.vectors.get(text).cloned()).flatten())
            .collect()
    }

    /// Keeps the vectors of store hits, each with the text it was embedded
    /// from, forgetting the oldest beyond [`HIT_CACHE_ENTRIES`] and
    /// everything of another space.
    pub async fn cache_hits(&self, space: &VectorSpace, embedded: Vec<(String, Arc<Vec<f32>>)>) {
        let mut hits = self.hits.lock().await;
        if !hits.space.as_ref().is_some_and(|of| of.same_as(space)) {
            *hits = HitCache {
                space: Some(space.clone()),
                ..HitCache::default()
            };
        }
        for (text, vector) in embedded {
            if hits.vectors.insert(text.clone(), vector).is_none() {
                hits.order.push_back(text);
            }
        }
        while hits.order.len() > HIT_CACHE_ENTRIES {
            if let Some(oldest) = hits.order.pop_front() {
                hits.vectors.remove(&oldest);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A space named `model`.
    fn space(model: &str) -> VectorSpace {
        VectorSpace {
            model: model.into(),
            revision: "r1".into(),
            packs: String::new(),
        }
    }

    /// `(work id, vector)` as the store returns it.
    fn stored(work_id: &str, vector: &[f32]) -> (String, Vec<u8>) {
        (
            work_id.to_string(),
            bookclerk_discover::vector_to_bytes(vector),
        )
    }

    /// A work that stands out by one deviation.
    fn found(work_id: &str) -> MeaningMatch {
        MeaningMatch {
            work_id: work_id.to_string(),
            standing: 1.0,
        }
    }

    #[test]
    fn ranks_by_cosine_whatever_the_stored_length() {
        let matrix = WorkMatrix::build(
            space("m"),
            vec![
                stored("east", &[10.0, 0.0]),
                stored("north", &[0.0, 0.5]),
                stored("north-east", &[3.0, 3.0]),
                stored("short", &[1.0]),
                stored("empty", &[]),
            ],
        );
        assert_eq!(matrix.len(), 3);
        let ranked = matrix.ranked(&[2.0, 0.0], None);
        let ids: Vec<&str> = ranked.iter().map(|s| s.work_id.as_str()).collect();
        assert_eq!(ids, ["east", "north-east", "north"]);
        assert!((ranked[0].score - 1.0).abs() < 1e-6);
        assert!(ranked[2].score.abs() < 1e-6);

        // The work itself is left out of what is like it.
        let like_east = matrix.ranked(matrix.vector_of("east").unwrap(), Some("east"));
        assert_eq!(like_east.len(), 2);
        assert_eq!(like_east[0].work_id, "north-east");
        assert!(matrix.vector_of("short").is_none());

        // A vector of another length belongs to another space.
        assert!(matrix.ranked(&[1.0, 0.0, 0.0], None).is_empty());
        assert!(WorkMatrix::build(space("m"), Vec::new())
            .ranked(&[1.0], None)
            .is_empty());
    }

    #[tokio::test]
    async fn a_search_also_reads_what_is_said_in_a_book() {
        let works = WorkMatrix::build(
            space("m"),
            vec![
                stored("quiet", &[0.8, 0.6]),
                stored("told", &[0.0, 2.0]),
                stored("other", &[-1.0, 0.0]),
            ],
        );
        let heard = Arc::new(works.with_transcripts(vec![
            // Two episodes of a show, whose vectors count as one.
            stored("told", &[3.0, 0.0]),
            stored("told", &[0.5, 0.0]),
            stored("gone", &[1.0, 0.0]),
            stored("other", &[1.0]),
        ]));
        let scores = |matrix: &WorkMatrix| {
            matrix
                .scored(&[1.0, 0.0], None, &matrix.heard)
                .into_iter()
                .map(|found| (found.work_id, (found.score * 100.0).round()))
                .collect::<Vec<_>>()
        };
        let named = |rows: &[(&str, f32)]| {
            rows.iter()
                .map(|(id, score)| ((*id).to_string(), *score))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            scores(&works),
            named(&[("quiet", 80.0), ("told", 0.0), ("other", -100.0)])
        );
        // The mean of the two similarities: a book nobody listened to is
        // not put behind one that was for being short of a transcript.
        assert_eq!(
            scores(&heard),
            named(&[("quiet", 80.0), ("told", 50.0), ("other", -100.0)])
        );
        // What is alike, and every place that keeps a matrix's generation,
        // goes by the works' own vectors.
        assert_eq!(heard.ranked(&[1.0, 0.0], None)[1].score, 0.0);
        assert_eq!(heard.vector_of("told"), works.vector_of("told"));
        assert_eq!(heard.generation(), works.generation());
        // The transcripts went.
        assert_eq!(scores(&heard.with_transcripts(Vec::new())), scores(&works));
    }

    #[test]
    fn a_mean_is_of_the_works_counted_alone() {
        let east = (0..MEAN_LEAST_WORKS).map(|n| stored(&format!("e{n}"), &[2.0, 0.0]));
        let north = (0..MEAN_LEAST_WORKS).map(|n| stored(&format!("n{n}"), &[0.0, 5.0]));
        let matrix = WorkMatrix::build(space("m"), east.chain(north).collect());
        let all = matrix.mean(|_| true).unwrap();
        assert!((all[0] - 0.5).abs() < 1e-6 && (all[1] - 0.5).abs() < 1e-6);
        let some = matrix.mean(|id| id.starts_with('e')).unwrap();
        assert!((some[0] - 1.0).abs() < 1e-6 && some[1].abs() < 1e-6);
        assert!(matrix
            .mean(|id| id != "e0" && id.starts_with('e'))
            .is_none());
    }

    #[tokio::test]
    async fn repeated_query_shares_ids_only_on_the_same_matrix() {
        let slots = SearchSlots::default();
        let old = Arc::new(WorkMatrix::build(space("m"), vec![stored("a", &[1.0])]));
        let query = Arc::new(vec![1.0]);
        let first = old
            .matches("query".into(), Arc::clone(&query), &slots)
            .await
            .unwrap();
        let second = old
            .matches("different".into(), Arc::new(vec![-1.0]), &slots)
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        let repeated = old
            .matches("query".into(), Arc::clone(&query), &slots)
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&first, &repeated));
        let new = Arc::new(WorkMatrix::build(space("m"), vec![stored("b", &[1.0])]));
        assert_eq!(
            new.matches("query".into(), query, &slots)
                .await
                .unwrap()
                .as_slice(),
            [found("b")]
        );
    }

    #[tokio::test]
    async fn warm_and_identical_queries_bypass_busy_scoring_slots() {
        let matrix = Arc::new(WorkMatrix::build(space("m"), Vec::new()));
        let slots = Arc::new(SearchSlots::default());
        let warm = matrix
            .get_or_score("warm".into(), &slots, |_| vec![found("hit")])
            .await
            .unwrap();
        // Both unrelated cold queries reach their blocking computation concurrently.
        let mut cold = Vec::new();
        for key in ["cold-a", "cold-b"] {
            let node = Arc::clone(&matrix);
            let pool = Arc::clone(&slots);
            let (entered, started) = tokio::sync::oneshot::channel();
            let (release, frozen) = std::sync::mpsc::channel();
            let rank = bookclerk_config::task::spawn(async move {
                node.get_or_score(key.into(), &pool, move |_| {
                    entered.send(()).unwrap();
                    frozen.recv_timeout(Duration::from_secs(10)).unwrap();
                    vec![found(key)]
                })
                .await
                .unwrap()
            });
            tokio::time::timeout(Duration::from_secs(5), started)
                .await
                .unwrap()
                .unwrap();
            cold.push((release, rank));
        }
        assert_eq!(slots.0.available_permits(), 0);
        let hit = tokio::time::timeout(
            Duration::from_secs(1),
            matrix.get_or_score("warm".into(), &slots, |_| panic!("warm result recomputed")),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(Arc::ptr_eq(&warm, &hit));
        let same =
            matrix.get_or_score("cold-b".into(), &slots, |_| panic!("duplicate computation"));
        tokio::pin!(same);
        assert!(futures::poll!(&mut same).is_pending());
        let (release_b, task_b) = cold.pop().unwrap();
        release_b.send(()).unwrap();
        let b = task_b.await.unwrap();
        assert!(Arc::ptr_eq(&b, &same.await.unwrap()));
        let (release_a, task_a) = cold.pop().unwrap();
        release_a.send(()).unwrap();
        task_a.await.unwrap();
    }

    #[test]
    fn ranking_cache_evicts_by_recency_and_heap_payload() {
        let mut cache = RankingCache::default();
        let tiny = Arc::new(vec![found("small")]);
        for key in 0..RANKING_CACHE_ENTRIES {
            cache.remember(Ranking::new(key.to_string(), Arc::clone(&tiny)));
        }
        assert!(cache.get("0").is_some());
        cache.remember(Ranking::new("next".into(), Arc::clone(&tiny)));
        assert!(cache.get("1").is_none());
        assert!(cache.get("0").is_some());

        let half = Arc::new(vec![found(&"x".repeat(RANKING_CACHE_BYTES / 2))]);
        cache.remember(Ranking::new("first half".into(), Arc::clone(&half)));
        cache.remember(Ranking::new("second half".into(), Arc::clone(&half)));
        assert!(cache.get("first half").is_none());
        let huge = Arc::new(vec![found(&"x".repeat(RANKING_CACHE_BYTES))]);
        cache.remember(Ranking::new("too big".into(), Arc::clone(&huge)));
        assert!(cache.get("too big").is_none());
        assert!(cache.get("second half").is_some());
        assert!(cache.bytes <= RANKING_CACHE_BYTES);
    }

    #[test]
    fn a_slow_rebuild_is_repeated_less_often() {
        let every = |ms| revalidate_after(Duration::from_millis(ms));
        assert_eq!(every(0), REVALIDATE_EVERY);
        assert_eq!(every(200), REVALIDATE_EVERY);
        assert_eq!(every(1_500), Duration::from_secs(30));
        assert_eq!(every(3_600_000), REVALIDATE_AT_MOST);
    }

    #[test]
    fn huge_and_tiny_vectors_keep_their_direction() {
        let matrix = WorkMatrix::build(
            space("m"),
            vec![stored("east", &[1e20, 0.0]), stored("north", &[0.0, 1e-20])],
        );
        for query in [[1e20_f32, 0.0], [1e-20, 0.0]] {
            let ranked = matrix.ranked(&query, None);
            assert_eq!(ranked[0].work_id, "east");
            assert!((ranked[0].score - 1.0).abs() < 1e-6, "{ranked:?}");
            assert!(ranked[1].score.abs() < 1e-6, "{ranked:?}");
        }
        // Nothing to scale: all zero, or not a number.
        let mut zero = [0.0_f32, 0.0];
        unit(&mut zero);
        assert_eq!(zero, [0.0, 0.0]);
        let mut endless = [f32::INFINITY, 1.0];
        unit(&mut endless);
        assert_eq!(endless, [f32::INFINITY, 1.0]);
    }

    #[tokio::test]
    async fn a_matrix_is_only_served_to_the_store_it_was_read_from() {
        use bookclerk_library::{NewVector, VECTOR_KIND_WORK};
        // Two stores holding one work vector each, in the same space.
        let files_a = tempfile::tempdir().unwrap();
        let files_b = tempfile::tempdir().unwrap();
        let (_state_a, old) = crate::node_api::tests::test_state(&files_a).await;
        let (_state_b, new) = crate::node_api::tests::test_state(&files_b).await;
        let m = space("m");
        let vector = bookclerk_discover::vector_to_bytes(&[1.0, 0.0]);
        for (store, work) in [(&old, "in-the-old"), (&new, "in-the-new")] {
            let row = NewVector {
                target_id: work,
                vector: &vector,
                text_hash: "h",
            };
            store
                .put_vectors(VECTOR_KIND_WORK, &m, 2, &[row])
                .await
                .unwrap();
        }
        let index = WorkVectors::default();
        let ids = |matrix: &WorkMatrix| matrix.ids.to_vec();
        assert_eq!(ids(&index.current(&old, &m).await.unwrap()), ["in-the-old"]);
        // The daemon swaps stores; no revalidation is due yet.
        assert_eq!(ids(&index.current(&new, &m).await.unwrap()), ["in-the-new"]);
        // A request that began before the swap still reads the old store,
        // and what it builds is not served to the new store's requests.
        assert_eq!(ids(&index.current(&old, &m).await.unwrap()), ["in-the-old"]);
        assert_eq!(ids(&index.current(&new, &m).await.unwrap()), ["in-the-new"]);
        // A clone of a store is that store: the matrix is reused.
        let again = index.current(&new.clone(), &m).await.unwrap();
        assert!(Arc::ptr_eq(&again, &index.current(&new, &m).await.unwrap()));
    }

    /// A request that stops waiting does not stop the read: the matrix is
    /// there for the next question.
    #[tokio::test]
    async fn a_read_nobody_waits_for_still_builds_the_matrix() {
        use bookclerk_library::{NewVector, VECTOR_KIND_WORK};
        let files = tempfile::tempdir().unwrap();
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        let m = space("m");
        let vector = bookclerk_discover::vector_to_bytes(&[1.0, 0.0]);
        let row = NewVector {
            target_id: "a-work",
            vector: &vector,
            text_hash: "h",
        };
        library
            .put_vectors(VECTOR_KIND_WORK, &m, 2, &[row])
            .await
            .unwrap();
        let index = WorkVectors::default();
        // Polled once and dropped, as a request that timed out is.
        {
            let asked = index.current(&library, &m);
            tokio::pin!(asked);
            assert!(futures::poll!(asked.as_mut()).is_pending());
        }
        let built = || async {
            index
                .held
                .lock()
                .await
                .matrix
                .as_ref()
                .map(|(matrix, _, _)| matrix.ids.to_vec())
        };
        let mut waited = 0;
        while built().await.is_none() {
            waited += 1;
            assert!(waited < 500, "the read was dropped with its request");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(built().await.unwrap(), ["a-work"]);
    }

    #[tokio::test]
    async fn a_reset_forgets_the_query_vectors() {
        let index = WorkVectors::default();
        let m = space("m");
        index.cache_query(&m, "q", Arc::new(vec![1.0])).await;
        index.reset().await;
        assert!(index.cached_query(&m, "q").await.is_none());
    }

    #[test]
    fn ties_come_in_work_id_order() {
        let matrix = WorkMatrix::build(
            space("m"),
            vec![stored("b", &[1.0, 0.0]), stored("a", &[1.0, 0.0])],
        );
        let ranked = matrix.ranked(&[1.0, 0.0], None);
        assert_eq!(ranked[0].work_id, "a");
        assert_eq!(ranked[1].work_id, "b");
    }

    #[test]
    fn keeps_only_what_stands_out() {
        let scored = |scores: &[f32]| -> Vec<Scored> {
            scores
                .iter()
                .enumerate()
                .map(|(i, score)| Scored {
                    work_id: format!("w{i}"),
                    score: *score,
                })
                .collect()
        };
        // One work far above a flat rest.
        let kept = standing_out(scored(&[0.9, 0.5, 0.5, 0.5, 0.5, 0.5]), 1.0);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].work_id, "w0");
        // No spread, or too few rows to have one: everything is kept.
        assert_eq!(standing_out(scored(&[0.5, 0.5, 0.5]), 1.0).len(), 3);
        assert_eq!(standing_out(scored(&[0.9, 0.1]), 1.0).len(), 2);
        assert!(standing_out(Vec::new(), 1.0).is_empty());
    }

    #[tokio::test]
    async fn hit_vectors_are_kept_by_text_within_one_space() {
        let index = WorkVectors::default();
        let (bekko, other) = (space("bekko"), space("other"));
        let vector = Arc::new(vec![1.0_f32, 0.0]);
        index
            .cache_hits(&bekko, vec![("Dune".into(), Arc::clone(&vector))])
            .await;
        let texts = [String::from("Dune"), String::from("Emma")];
        let held = index.cached_hits(&bekko, &texts).await;
        assert_eq!(held[0].as_deref(), Some(&*vector));
        assert!(held[1].is_none());
        // Another model's question finds nothing, and its vectors replace
        // the first model's.
        assert!(index.cached_hits(&other, &texts).await[0].is_none());
        index
            .cache_hits(&other, vec![("Emma".into(), Arc::clone(&vector))])
            .await;
        assert!(index.cached_hits(&bekko, &texts).await[0].is_none());
        assert!(index.cached_hits(&other, &texts).await[1].is_some());
    }

    #[tokio::test]
    async fn the_hit_cache_forgets_the_oldest() {
        let index = WorkVectors::default();
        let bekko = space("bekko");
        let vector = Arc::new(vec![1.0_f32]);
        let embedded = (0..=HIT_CACHE_ENTRIES)
            .map(|n| (format!("text {n}"), Arc::clone(&vector)))
            .collect();
        index.cache_hits(&bekko, embedded).await;
        let texts = [String::from("text 0"), String::from("text 1")];
        let held = index.cached_hits(&bekko, &texts).await;
        assert!(held[0].is_none() && held[1].is_some());
    }

    #[tokio::test]
    async fn the_query_cache_forgets_the_oldest() {
        let index = WorkVectors::default();
        let m = space("m");
        for i in 0..=QUERY_CACHE_ENTRIES {
            index
                .cache_query(&m, &format!("q{i}"), Arc::new(vec![1.0]))
                .await;
        }
        assert!(index.cached_query(&m, "q0").await.is_none());
        assert!(index.cached_query(&m, "q1").await.is_some());
        // Another space's vector is not this one's.
        assert!(index.cached_query(&space("other"), "q1").await.is_none());
        // Storing a text again replaces its vector.
        index.cache_query(&m, "q1", Arc::new(vec![2.0])).await;
        assert_eq!(*index.cached_query(&m, "q1").await.unwrap(), vec![2.0]);
    }
}
