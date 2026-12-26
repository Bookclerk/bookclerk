//! Text vectors for taste matching, stored as f32 LE blobs in the library
//! database.
//!
//! The host loads no model. An [`Embedder`] turns texts into vectors: the
//! daemon's is the model the library chose for text embeddings, run in its
//! plugin, and [`HashEmbedder`] is the stand-in used while no plugin serves
//! one. Every vector is stored with the [`VectorSpace`] that made it, and
//! vectors of two spaces are never compared (`docs/adr/ai-models.md`).
//!
//! Works are embedded by [`embed_dirty_works`]. Everything else a ranking
//! compares (storefront candidates, wishlist entries) is embedded by its
//! text ([`text_vectors`]): one vector per text and space, shared by
//! everyone who ranks that text. [`serving_space`] picks the space a
//! ranking reads, so a library that changed its model keeps ranking with
//! the old vectors until the new model has embedded every work.

use std::collections::HashMap;
use std::time::Instant;

use async_trait::async_trait;
use bookclerk_library::{
    LibraryStore, NewVector, SpaceCoverage, VectorSpace, WorkRecord, VECTOR_KIND_NARRATIVE,
    VECTOR_KIND_TEXT, VECTOR_KIND_WORK,
};
use sha2::{Digest, Sha256};

use crate::error::{DiscoverError, Result};

/// Model id stored beside hash vectors. They are never compared with a
/// model's vectors.
pub const MODEL_LOCAL_HASH_V1: &str = "local-hash-v1";

/// Numbers in one hash vector.
pub const LOCAL_HASH_DIMENSIONS: usize = 384;

/// What parts a book's text from its kind: the genre line that is also
/// embedded on its own ([`KindPlan`]). A control character no store sends
/// in a title or a synopsis; the model is never shown it.
pub const KIND_MARK: char = '\u{1e}';

/// How much a book's kind counts in its vector beside its text: as much.
/// On thirty books with real store records, half as much put 28 nearest
/// their own genre and twice as much let a store's first label (a space
/// novel filed under thrillers) decide.
const KIND_WEIGHT: f32 = 1.0;

/// How much a work's plot summary counts in its vector against its own
/// text, both at length 1 (`with_narrative`). Half: the summary says
/// what happens in the book, which a store's blurb mostly does too, so it
/// sharpens the vector without drowning the genres and the blurb. Not yet
/// measured on the taste evaluation (`docs/internals/taste-evaluation.md`).
pub const NARRATIVE_WEIGHT: f32 = 0.5;

/// Version of how a book's vector is made: which fields its text holds,
/// in what order, how much of the description, and how the model's
/// answers for the text and for the kind are put together. A vector is
/// comparable only with vectors made the same way, so a taste profile
/// records this beside its model and revision
/// (`ProfileSpace`). Raise it with any change to
/// [`embed_text`], [`KindPlan`] or the kind's weight.
///
/// Format 3 left authors and series out of a book that has genres or a
/// description. Format 4 embeds the whole description, in pieces
/// (`CHUNK_MARK`), where format 3 kept its first 1,200 characters.
pub const EMBED_TEXT_FORMAT: u32 = 4;

/// What parts the pieces of a book's text ([`embed_text`]): each piece is
/// embedded on its own and the book's text vector is their mean
/// ([`KindPlan`]). Like [`KIND_MARK`], a control character no store sends
/// and the model is never shown.
pub(crate) const CHUNK_MARK: char = '\u{1f}';

/// Most characters of a description in one piece of a book's text. A
/// model reads at most 512 tokens of a text, about 2,000 characters of
/// English, and each piece also carries the book's title and genre line,
/// so a piece of this length is read whole.
const EMBED_CHUNK_CHARS: usize = 1600;

/// Most pieces a description is embedded in. Store descriptions run to a
/// few thousand characters; this bounds what one malformed record (a
/// whole book pasted as its synopsis) costs to embed, at 25,600
/// characters.
const EMBED_MAX_CHUNKS: usize = 16;

/// How long a text vector may go unused before it is pruned.
pub const TEXT_VECTOR_MAX_AGE: chrono::Duration = chrono::Duration::days(14);

/// How stale a text vector's last use may get before a ranking that reads
/// it writes the use down again.
const TEXT_VECTOR_TOUCH_AFTER: chrono::Duration = chrono::Duration::days(1);

/// How long the vectors of a space the library left are kept after their
/// last write, so a node still on that space does not lose its work.
pub const OLD_SPACE_MAX_AGE: chrono::Duration = chrono::Duration::days(1);

/// The stand-in's vector space.
#[must_use]
pub fn stand_in_space() -> VectorSpace {
    VectorSpace {
        model: String::from(MODEL_LOCAL_HASH_V1),
        revision: String::new(),
        packs: String::new(),
    }
}

/// Whether `space` is the stand-in's: hash vectors that carry no meaning.
#[must_use]
pub fn is_stand_in(space: &VectorSpace) -> bool {
    space.model == MODEL_LOCAL_HASH_V1
}

/// Produce dense vectors for recommendation / similarity search.
#[async_trait]
pub trait Embedder: Send {
    /// The space of the vectors this embedder makes.
    fn space(&self) -> &VectorSpace;
    /// Length of each embedding vector produced by this backend.
    fn dimensions(&self) -> usize;
    /// Most texts one [`Self::embed`] call takes.
    fn max_batch(&self) -> usize {
        usize::try_from(EMBED_PAGE_WORKS).unwrap_or(usize::MAX)
    }
    /// Embeds each input text into a dense float vector of [`Self::dimensions`] length.
    ///
    /// # Errors
    ///
    /// Returns an error when the model cannot be reached or fails, or when
    /// it now makes vectors of another space than [`Self::space`].
    async fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

/// Deterministic offline embedder for discovery similarity.
///
/// It carries no meaning: two texts score alike only when they share
/// words. It keeps the whole pipeline (hash → store → cosine) working while
/// no plugin serves text embeddings.
#[derive(Debug)]
pub struct HashEmbedder {
    /// Embedding length after clamp to `8..=384`.
    dims: usize,
    /// The stand-in's space.
    space: VectorSpace,
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self::new(LOCAL_HASH_DIMENSIONS)
    }
}

impl HashEmbedder {
    /// Creates a hash embedder with the given vector length (clamped to 8..=384).
    ///
    /// # Arguments
    ///
    /// * `dims` - Desired embedding length before clamping.
    ///
    /// # Returns
    ///
    /// Embedder that maps text to deterministic unit vectors of length `dims`.
    #[must_use]
    pub fn new(dims: usize) -> Self {
        Self {
            dims: dims.clamp(8, 384),
            space: stand_in_space(),
        }
    }
}

#[async_trait]
impl Embedder for HashEmbedder {
    fn space(&self) -> &VectorSpace {
        &self.space
    }

    fn dimensions(&self) -> usize {
        self.dims
    }

    async fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|t| hash_embed(t, self.dims)).collect())
    }
}

/// Deterministic token-hash vector (SHA-256 bucket + sign), then L2-normalized.
fn hash_embed(text: &str, dims: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dims];
    for (i, tok) in text.to_lowercase().split_whitespace().enumerate() {
        let mut hasher = Sha256::new();
        hasher.update(tok.as_bytes());
        let digest = hasher.finalize();
        let idx = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]) as usize % dims;
        let sign = if digest[4] & 1 == 0 { 1.0 } else { -1.0 };
        out[idx] += sign * (1.0 + (i % 7) as f32 * 0.1);
    }
    l2_normalize(&mut out);
    out
}

/// What is known of a book when its text is embedded. Works and storefront
/// candidates are embedded from the same fields in the same order, so a
/// candidate is compared with works on equal terms.
#[derive(Debug, Clone, Copy, Default)]
pub struct EmbedFields<'a> {
    /// Display title.
    pub title: &'a str,
    /// Authors, as one comma-separated line.
    pub authors: Option<&'a str>,
    /// Series names, as one comma-separated line.
    pub series: Option<&'a str>,
    /// Genres, categories or subjects, as one line.
    pub genres: Option<&'a str>,
    /// Synopsis, embedded whole in pieces of at most 1,600 characters
    /// (up to 16 of them).
    pub description: Option<&'a str>,
}

/// The text embedded for a book: each known field on its own line.
///
/// A description longer than a model reads is cut at sentence ends into
/// pieces (`description_chunks`), and each piece is embedded after the
/// title and genre line, parted by `CHUNK_MARK`; the book's text vector
/// is the pieces' mean ([`KindPlan`]). So the end of a long synopsis
/// counts as much as its start, where a model would otherwise stop at its
/// token limit.
///
/// A book's vector says what kind of book it is, not who made it: names
/// are scored on their own (liked authors and narrators, series
/// completion), so they are left out of the text and do not count twice.
/// Authors and series are left out whenever the book has genres or a
/// description. A book with neither keeps them, so it is not embedded
/// from its title alone. Measured on two models, taking names
/// out changed ranking quality by under 0.005 of NDCG and put fewer books
/// by the seeds' authors among the ten best
/// (`docs/internals/taste-evaluation.md`).
///
/// Narrators are always left out: who reads a book says little about what
/// it is.
#[must_use]
pub fn embed_text(fields: &EmbedFields<'_>) -> String {
    // The marks that part a text are never part of a field, so a store
    // that sends one cannot cut a book's text where it is not cut.
    let unmarked = |field: &str| {
        field
            .replace([KIND_MARK, CHUNK_MARK], " ")
            .trim()
            .to_string()
    };
    let present = |field: Option<&str>| field.map(unmarked).filter(|text| !text.is_empty());
    let description = fields
        .description
        .map(plain_description)
        .filter(|text| !text.is_empty());
    let mut parts = vec![unmarked(fields.title)];
    if present(fields.genres).is_none() && description.is_none() {
        parts.extend(present(fields.authors));
        parts.extend(present(fields.series));
    }
    parts.extend(present(fields.genres));
    let head = parts.join("\n");
    let text = match description {
        Some(description) => description_chunks(&description)
            .into_iter()
            .map(|chunk| format!("{head}\n{chunk}"))
            .collect::<Vec<_>>()
            .join(&CHUNK_MARK.to_string()),
        None => head,
    };
    match present(fields.genres) {
        Some(kind) => format!("{text}{KIND_MARK}{kind}"),
        None => text,
    }
}

/// A description in pieces of at most [`EMBED_CHUNK_CHARS`] characters,
/// at most [`EMBED_MAX_CHUNKS`] of them.
///
/// Sentences (ending in `.`, `!` or `?` and a space) are kept together
/// while they fit; a sentence longer than a piece is cut at a space
/// where it has one, else at the length. Whatever follows the last piece
/// is left out.
pub(crate) fn description_chunks(description: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    for sentence in sentences(description) {
        let mut rest = sentence;
        loop {
            let length = rest.chars().count();
            let joined = if current.is_empty() {
                length
            } else {
                current_chars + 1 + length
            };
            if joined <= EMBED_CHUNK_CHARS {
                if !current.is_empty() {
                    current.push(' ');
                }
                current.push_str(rest);
                current_chars = joined;
                break;
            }
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
                current_chars = 0;
                continue;
            }
            // A sentence longer than a piece: cut it, at a space if it has
            // one in the piece's second half.
            let end = rest
                .char_indices()
                .nth(EMBED_CHUNK_CHARS)
                .map_or(rest.len(), |(at, _)| at);
            let cut = rest[..end]
                .rfind(' ')
                .filter(|at| rest[..*at].chars().count() >= EMBED_CHUNK_CHARS / 2)
                .unwrap_or(end);
            chunks.push(rest[..cut].trim_end().to_string());
            rest = rest[cut..].trim_start();
            if rest.is_empty() || chunks.len() >= EMBED_MAX_CHUNKS {
                break;
            }
        }
        if chunks.len() >= EMBED_MAX_CHUNKS {
            break;
        }
    }
    if !current.is_empty() && chunks.len() < EMBED_MAX_CHUNKS {
        chunks.push(current);
    }
    chunks.truncate(EMBED_MAX_CHUNKS);
    chunks
}

/// The sentences of `text`, white space already made single spaces
/// ([`plain_description`]): each ends at `.`, `!` or `?` followed by a
/// space.
fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    let mut ends: Vec<usize> = text
        .match_indices(['.', '!', '?'])
        .filter_map(|(at, mark)| {
            let after = at + mark.len();
            text[after..].starts_with(' ').then_some(after)
        })
        .collect();
    ends.push(text.len());
    ends.into_iter().filter_map(move |end| {
        let sentence = text[start..end].trim();
        start = end;
        (!sentence.is_empty()).then_some(sentence)
    })
}

/// Splits a book's text ([`embed_text`]) from the kind that follows its
/// [`KIND_MARK`]: the genre line, when the book has one.
#[must_use]
pub fn text_and_kind(text: &str) -> (&str, Option<&str>) {
    match text.split_once(KIND_MARK) {
        Some((text, kind)) if !kind.trim().is_empty() => (text, Some(kind)),
        Some((text, _)) => (text, None),
        None => (text, None),
    }
}

/// What a model is asked for to embed a batch of book texts, and how its
/// answers become the books' vectors.
///
/// A model reads a synopsis for what happens in it and tells a thriller
/// from a family saga poorly: on a library of thirty books with real
/// store records, 21 sat nearest their own genre. So a book's genre line
/// is also embedded alone, and the book's vector is the two together,
/// each at length 1. The same thirty books then sit
/// 29 nearest their own genre, and a search still finds a book by what
/// its synopsis says.
///
/// A text in pieces (`CHUNK_MARK`) has each piece embedded, and its
/// text vector is the pieces' vectors at length 1 each, added and made
/// length 1, before the kind is added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindPlan {
    /// What the model embeds: each book's pieces of text without its
    /// kind, then each distinct kind once.
    texts: Vec<String>,
    /// Where in `texts` each book's pieces are.
    pieces: Vec<std::ops::Range<usize>>,
    /// Which distinct kind (counted from the first after all pieces) each
    /// book has, when it has one.
    kinds: Vec<Option<usize>>,
}

impl KindPlan {
    /// Plans the embedding of `books`, each an [`embed_text`] (any other
    /// text is embedded as it is).
    #[must_use]
    pub fn of(books: &[String]) -> Self {
        let mut texts: Vec<String> = Vec::with_capacity(books.len());
        let mut pieces = Vec::with_capacity(books.len());
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut kinds = Vec::with_capacity(books.len());
        let mut distinct: Vec<&str> = Vec::new();
        for book in books {
            let (text, kind) = text_and_kind(book);
            let first = texts.len();
            texts.extend(text.split(CHUNK_MARK).map(str::to_string));
            pieces.push(first..texts.len());
            kinds.push(kind.map(|kind| {
                *seen.entry(kind).or_insert_with(|| {
                    distinct.push(kind);
                    distinct.len() - 1
                })
            }));
        }
        texts.extend(distinct.into_iter().map(str::to_string));
        Self {
            texts,
            pieces,
            kinds,
        }
    }

    /// The texts to embed, as documents, in this order.
    #[must_use]
    pub fn texts(&self) -> &[String] {
        &self.texts
    }

    /// The books' vectors from the model's answers to [`Self::texts`].
    ///
    /// # Returns
    ///
    /// One vector per book, in the books' order; `None` when `vectors`
    /// is not one per text.
    #[must_use]
    pub fn vectors(&self, vectors: Vec<Vec<f32>>) -> Option<Vec<Vec<f32>>> {
        if vectors.len() != self.texts.len() {
            return None;
        }
        let first_kind = self.pieces.last().map_or(0, |last| last.end);
        let kinds = vectors.get(first_kind..)?;
        Some(
            self.pieces
                .iter()
                .zip(&self.kinds)
                .map(|(range, kind)| {
                    let text = mean_of(vectors.get(range.clone()).unwrap_or_default());
                    match kind.and_then(|at| kinds.get(at)) {
                        Some(kind) => with_kind(text, kind),
                        None => text,
                    }
                })
                .collect(),
        )
    }
}

/// The vector of a text in pieces: each piece's vector at length 1,
/// added and made length 1. One piece's vector is kept as it is; a piece
/// of no length, or of another length than the first, is left out.
fn mean_of(pieces: &[Vec<f32>]) -> Vec<f32> {
    let norm = |vector: &[f32]| vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    match pieces {
        [] => Vec::new(),
        [one] => one.clone(),
        [first, ..] => {
            let mut sum = vec![0.0f32; first.len()];
            for piece in pieces {
                let length = norm(piece);
                if piece.len() != sum.len() || length <= f32::EPSILON {
                    continue;
                }
                for (into, x) in sum.iter_mut().zip(piece) {
                    *into += x / length;
                }
            }
            l2_normalize(&mut sum);
            sum
        }
    }
}

/// A book's vector from its text's and its kind's: the two added at
/// length 1 each (the kind times [`KIND_WEIGHT`]) and made length 1.
///
/// A vector of another length, or of no length, leaves the text's as it
/// is.
fn with_kind(text: Vec<f32>, kind: &[f32]) -> Vec<f32> {
    added(text, kind, KIND_WEIGHT)
}

/// A work's vector from its text's and its plot summary's narrative
/// vector: the two added at length 1 each (the summary times
/// [`NARRATIVE_WEIGHT`]) and made length 1.
///
/// A narrative vector of another length, or of no length, leaves the
/// text's as it is.
#[must_use]
pub fn with_narrative(text: Vec<f32>, narrative: &[f32]) -> Vec<f32> {
    added(text, narrative, NARRATIVE_WEIGHT)
}

/// `base` and `other` added at length 1 each (`other` times `weight`) and
/// made length 1; `base` as it is when `other` is of another length or
/// either is of no length.
fn added(mut base: Vec<f32>, other: &[f32], weight: f32) -> Vec<f32> {
    let norm = |vector: &[f32]| vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    let (of_base, of_other) = (norm(&base), norm(other));
    if other.len() != base.len() || of_base <= f32::EPSILON || of_other <= f32::EPSILON {
        return base;
    }
    for (into, x) in base.iter_mut().zip(other) {
        *into = *into / of_base + weight * x / of_other;
    }
    l2_normalize(&mut base);
    base
}

/// A description as the model reads it: markup dropped (everything
/// between `<` and `>`), the common entities decoded, and runs of white
/// space and control characters made one space. Stores send descriptions
/// as HTML, and the tags would otherwise fill the pieces a description is
/// cut into; a control character could be taken for a mark that parts a
/// text.
pub(crate) fn plain_description(description: &str) -> String {
    let mut text = String::with_capacity(description.len());
    let mut in_tag = false;
    for c in description.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag && c.is_control() => text.push(' '),
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a wish knows of the book it is for, from the store it was made
/// at: what a work that only a wish names is embedded from, since the
/// work itself then carries a title and an author and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WishText {
    /// Series name, when the store names one.
    pub series: Option<String>,
    /// Genres or categories, as one line.
    pub genres: Option<String>,
    /// Synopsis; may contain HTML.
    pub description: Option<String>,
}

impl WishText {
    /// What `entry` of the wishlist knows of its book.
    #[must_use]
    pub fn of(entry: &bookclerk_library::GlobalQueueEntry) -> Self {
        Self {
            series: entry.series.clone(),
            genres: entry.genres.clone(),
            description: entry.description.clone(),
        }
    }
}

/// Whether `text` holds something other than white space.
fn filled(text: Option<&str>) -> bool {
    text.is_some_and(|text| !text.trim().is_empty())
}

/// Adds, for each of `works` with no synopsis of its own or from its wish,
/// what its pooled store listings say: the first synopsis among them in
/// listing id order, with their categories and series where neither the
/// work nor its wish names any.
///
/// A work the catalog adds from a store's series or author shelf is kept
/// with a title and credits only, while the listing it came from has the
/// store's whole synopsis; without it such a work is embedded from its
/// title and lands far from books of its kind. What names the taste's
/// interests and reads their genres (`AxisBook::of_wished`) reads the
/// same filled text, so such a work is placed and named as it is embedded.
///
/// # Arguments
///
/// * `library` - The library the listings are read from.
/// * `works` - The works being embedded.
/// * `wished` - What wishes know of them, by work id; filled in place.
///
/// # Errors
///
/// Returns the database error.
pub async fn fill_from_listings(
    library: &LibraryStore,
    works: &[WorkRecord],
    wished: &mut HashMap<String, WishText>,
) -> bookclerk_library::Result<()> {
    let missing: Vec<String> = works
        .iter()
        .filter(|work| {
            !filled(work.description.as_deref())
                && !filled(
                    wished
                        .get(&work.id)
                        .and_then(|wish| wish.description.as_deref()),
                )
        })
        .map(|work| work.id.clone())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let of_works = library.pool_listings_of_works(&missing).await?;
    let listing_ids: Vec<String> = of_works.values().flatten().cloned().collect();
    if listing_ids.is_empty() {
        return Ok(());
    }
    let listings: HashMap<String, bookclerk_library::CatalogListingRecord> = library
        .catalog_listings(&listing_ids)
        .await?
        .into_iter()
        .map(|listing| (listing.id.clone(), listing))
        .collect();
    for (work_id, ids) in of_works {
        let Some(listing) = ids
            .iter()
            .filter_map(|id| listings.get(id))
            .find(|listing| filled(listing.detail.description.as_deref()))
        else {
            continue;
        };
        let text = wished.entry(work_id).or_default();
        text.description.clone_from(&listing.detail.description);
        if !filled(text.genres.as_deref()) {
            text.genres.clone_from(&listing.categories);
        }
        if !filled(text.series.as_deref()) {
            text.series.clone_from(&listing.detail.series);
        }
    }
    Ok(())
}

/// The text embedded for a work: the work's own fields and, for each the
/// work lacks, what an open wish for it knows.
///
/// A wished book and the same book on a store shelf are then embedded
/// from the same kind of text, so they land close, and wishes group by
/// what the books are about, not by their titles' words.
///
/// # Arguments
///
/// * `work` - The library work.
/// * `wish` - What an open wish for the work knows, when there is one.
///
/// # Returns
///
/// The work's [`embed_text`].
#[must_use]
pub fn text_for_wished_work(work: &WorkRecord, wish: Option<&WishText>) -> String {
    let filled = |text: &Option<String>| text.as_deref().is_some_and(|t| !t.trim().is_empty());
    let authors = work.credits.join(", ");
    let own_series = work.series.join(", ");
    let series = if own_series.trim().is_empty() {
        wish.and_then(|wish| wish.series.clone())
            .unwrap_or_default()
    } else {
        own_series
    };
    let own_genres: Vec<&str> = [work.categories.as_deref(), work.subjects.as_deref()]
        .into_iter()
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .collect();
    let genres = if own_genres.is_empty() {
        wish.and_then(|wish| wish.genres.clone())
            .unwrap_or_default()
    } else {
        own_genres.join(", ")
    };
    let description = if filled(&work.description) {
        work.description.as_deref()
    } else {
        wish.and_then(|wish| wish.description.as_deref())
    };
    embed_text(&EmbedFields {
        title: &work.title,
        authors: Some(&authors),
        series: Some(&series),
        genres: Some(&genres),
        description,
    })
}

/// Build the text blob embedded for a work, from the work's own fields.
///
/// # Arguments
///
/// * `work` - Library work row whose metadata is turned into embedding text.
///
/// # Returns
///
/// The work's [`embed_text`]; [`text_for_wished_work`] with no wish.
#[must_use]
pub fn text_for_work(work: &WorkRecord) -> String {
    text_for_wished_work(work, None)
}

/// SHA-256 hex of embedding input text.
///
/// # Arguments
///
/// * `text` - Input text to hash or embed.
///
/// # Returns
///
/// String result for this operation.
#[must_use]
pub fn text_hash(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}

/// What is stored beside a work's vector to say what it was made from:
/// [`EMBED_TEXT_FORMAT`], `:` and the [`text_hash`] of the work's text.
///
/// A work's vector is written over in place, so while a release that
/// raised the format embeds a library again, vectors of both formats sit
/// in one space. The stamp tells them apart ([`is_current_stamp`]); a
/// vector stored before stamps has none and is embedded again.
#[must_use]
pub(crate) fn work_text_stamp(text: &str) -> String {
    format!("{EMBED_TEXT_FORMAT}:{}", text_hash(text))
}

/// [`work_text_stamp`] for a work whose vector folds in a narrative
/// vector stored with `narrative` (its language and revision): another
/// summary, or none any more, makes the work's vector stale.
#[must_use]
pub(crate) fn work_stamp(text: &str, narrative: Option<&str>) -> String {
    match narrative {
        Some(narrative) => format!("{}+n{}", work_text_stamp(text), text_hash(narrative)),
        None => work_text_stamp(text),
    }
}

/// Whether a work vector stored with `stamp` was made the way this
/// release makes vectors, whatever its text was.
#[must_use]
pub(crate) fn is_current_stamp(stamp: &str) -> bool {
    stamp
        .split_once(':')
        .is_some_and(|(format, _)| format == EMBED_TEXT_FORMAT.to_string())
}

/// Encode f32 slice as little-endian bytes.
///
/// # Arguments
///
/// * `v` - Float vector to encode.
///
/// # Returns
///
/// Collected results (may be empty).
#[must_use]
pub fn vector_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

/// Decode little-endian f32 blob.
///
/// # Arguments
///
/// * `bytes` - Little-endian f32 blob previously produced by [`vector_to_bytes`].
///
/// # Returns
///
/// Collected results (may be empty).
#[must_use]
pub fn bytes_to_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// Scales `v` to unit L2 length in place; a near-zero vector is left unchanged.
fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 1e-12 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

/// Cosine similarity for equal-length L2-normalized (or raw) vectors.
///
/// # Arguments
///
/// * `a` - Left-hand vector.
/// * `b` - Right-hand vector.
///
/// # Returns
///
/// `f32` result.
#[must_use]
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for i in 0..a.len() {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom < 1e-12 {
        0.0
    } else {
        dot / denom
    }
}

/// Works read per page by [`embed_dirty_works`]; also the most texts one
/// embedder call receives.
pub const EMBED_PAGE_WORKS: u64 = 128;

/// What one [`embed_dirty_works`] call did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EmbedPass {
    /// Vectors written.
    pub written: usize,
    /// Whether every work was looked at. False when the deadline passed
    /// first; the next call goes on from [`Self::resume`].
    pub finished: bool,
    /// Id of the last work looked at when the deadline passed, for
    /// [`embed_dirty_works_from`]; `None` once the walk finished.
    pub resume: Option<String>,
}

/// Embeds `texts` in batches of the embedder's size, checking each reply.
///
/// # Errors
///
/// Returns the embedder's error, or an error when it returns another
/// number of vectors than texts or a vector of another length than its
/// dimensions.
pub(crate) async fn embed_checked(
    embedder: &mut dyn Embedder,
    texts: &[String],
) -> Result<Vec<Vec<f32>>> {
    let plan = KindPlan::of(texts);
    let texts = plan.texts();
    let mut vectors = Vec::with_capacity(texts.len());
    for batch in texts.chunks(embedder.max_batch().max(1)) {
        let made = embedder.embed(batch).await?;
        if made.len() != batch.len() {
            return Err(DiscoverError::message(format!(
                "embedder returned {} vectors for {} texts",
                made.len(),
                batch.len()
            )));
        }
        if made
            .iter()
            .any(|vector| vector.len() != embedder.dimensions())
        {
            return Err(DiscoverError::message(
                "embedder returned a vector of another length than its dimensions",
            ));
        }
        vectors.extend(made);
    }
    plan.vectors(vectors)
        .ok_or_else(|| DiscoverError::message("embedder returned another number of vectors"))
}

/// The embedder's dimensions as the database stores them.
pub(crate) fn stored_dims(embedder: &dyn Embedder) -> Result<i64> {
    i64::try_from(embedder.dimensions())
        .map_err(|_| DiscoverError::message("embedder dimensions exceed i64"))
}

/// Embed works whose text hash changed (or are missing) in the embedder's
/// space, and drop the vectors of works that no longer exist.
///
/// Walks `works` in keyset pages of [`EMBED_PAGE_WORKS`]: each page costs
/// one read of the works, one chunked read of their stored hashes, and the
/// embedder calls for the dirty ones, so memory stays bounded by the page
/// and the store sees no per-work lookup.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `embedder` - Embedding backend that produces dense vectors.
/// * `deadline` - When to stop between pages, for a caller that checks for
///   cancellation between calls; `None` to run to the end.
///
/// # Returns
///
/// How many vectors were written, and whether the walk reached the end.
///
/// # Errors
///
/// Returns an error when a store read or write fails, or when the
/// embedder fails or returns a different number of vectors than texts.
/// Pages before the failure stay stored.
pub async fn embed_dirty_works(
    library: &LibraryStore,
    embedder: &mut dyn Embedder,
    deadline: Option<Instant>,
) -> Result<EmbedPass> {
    embed_dirty_works_from(library, embedder, deadline, None).await
}

/// [`embed_dirty_works`], going on after the work a pass that met its
/// deadline stopped at.
///
/// A walk cut into passes must not start over each time: looking at the
/// works already embedded costs a read and a hash of each, and once that
/// alone outlasts a pass's time no pass would reach a work that still
/// needs a vector. So each pass looks at one page at least, whatever its
/// deadline, and hands back where it stopped.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `embedder` - Embedding backend that produces dense vectors.
/// * `deadline` - When to stop between pages; `None` to run to the end.
/// * `resume` - [`EmbedPass::resume`] of the pass before; `None` to start
///   at the first work.
///
/// # Returns
///
/// How many vectors were written, whether the walk reached the end, and
/// where to go on when it did not.
///
/// # Errors
///
/// As [`embed_dirty_works`].
pub async fn embed_dirty_works_from(
    library: &LibraryStore,
    embedder: &mut dyn Embedder,
    deadline: Option<Instant>,
    resume: Option<&str>,
) -> Result<EmbedPass> {
    let space = embedder.space().clone();
    let dims = stored_dims(embedder)?;
    if resume.is_none() {
        library.prune_orphan_work_vectors().await?;
    }
    let mut written = 0usize;
    let mut after: Option<String> = resume.map(str::to_owned);
    let mut pages = 0usize;
    loop {
        if pages > 0 && deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(EmbedPass {
                written,
                finished: false,
                resume: after,
            });
        }
        pages += 1;
        let works = library
            .list_works_page(after.as_deref(), EMBED_PAGE_WORKS)
            .await?;
        let Some(last) = works.last() else {
            break;
        };
        after = Some(last.id.clone());
        let ids: Vec<String> = works.iter().map(|work| work.id.clone()).collect();
        // Include what an open wish knows about these works without loading
        // wishes for other pages every time the job resumes.
        let mut wished: HashMap<String, WishText> = library
            .request_queue_for_works(&ids)
            .await?
            .iter()
            .map(|entry| (entry.work_id.clone(), WishText::of(entry)))
            .collect();
        // A work the catalog added from a store's shelf carries no synopsis
        // of its own; its store listing's is read instead.
        fill_from_listings(library, &works, &mut wished).await?;
        let stored = library
            .vector_text_hashes(VECTOR_KIND_WORK, &space, &ids)
            .await?;
        // A work's plot summary, when a metadata provider answered one,
        // is folded into its vector (`passage_lookup`).
        let narratives = library
            .stamped_vectors(VECTOR_KIND_NARRATIVE, &space, &ids)
            .await?;
        let mut dirty_texts = Vec::new();
        let mut dirty_ids = Vec::new();
        for work in &works {
            let text = text_for_wished_work(work, wished.get(&work.id));
            let narrative = narratives.get(&work.id);
            let hash = work_stamp(&text, narrative.map(|n| n.stamp.as_str()));
            if stored.get(&work.id) == Some(&hash) {
                continue;
            }
            dirty_ids.push((
                work.id.clone(),
                hash,
                narrative.map(|n| bytes_to_vector(&n.vector)),
            ));
            dirty_texts.push(text);
        }
        if !dirty_texts.is_empty() {
            let vectors = embed_checked(embedder, &dirty_texts).await?;
            let bytes: Vec<Vec<u8>> = vectors
                .into_iter()
                .zip(&dirty_ids)
                .map(|(vector, (_, _, narrative))| match narrative {
                    Some(narrative) => vector_to_bytes(&with_narrative(vector, narrative)),
                    None => vector_to_bytes(&vector),
                })
                .collect();
            let rows: Vec<NewVector<'_>> = dirty_ids
                .iter()
                .zip(&bytes)
                .map(|((id, hash, _), vector)| NewVector {
                    target_id: id,
                    vector,
                    text_hash: hash,
                })
                .collect();
            library
                .put_vectors(VECTOR_KIND_WORK, &space, dims, &rows)
                .await?;
            written += rows.len();
        }
        if works.len() < usize::try_from(EMBED_PAGE_WORKS).unwrap_or(usize::MAX) {
            break;
        }
    }
    Ok(EmbedPass {
        written,
        finished: true,
        resume: None,
    })
}

/// The space a ranking reads on a node whose embedder makes `current`.
///
/// A space **covers** the library when it holds a vector for every work.
/// The rule, in order:
///
/// 1. `current`, when it is a model's space and covers the library.
/// 2. Another model's space that covers the library (the one with the
///    newest vector): the model the library used before, or the one
///    another node embeds with while this node has none.
/// 3. The stand-in's space otherwise: its vectors are made in the ranking
///    job itself, so it always can serve.
///
/// A work added since a space last covered the library costs it the
/// cover until the work is embedded, which the next embedding does.
///
/// # Errors
///
/// Returns the library read error.
pub async fn serving_space(library: &LibraryStore, current: &VectorSpace) -> Result<VectorSpace> {
    let (works, spaces) = tokio::try_join!(library.count_works(), library.work_vector_spaces())?;
    Ok(serving_of(works, &spaces, current))
}

/// [`serving_space`], given how many works the library has and the spaces
/// that hold work vectors: for a caller that asks more of the same reads.
#[must_use]
pub fn serving_of(works: u64, spaces: &[SpaceCoverage], current: &VectorSpace) -> VectorSpace {
    let mut covering: Vec<_> = spaces
        .iter()
        .filter(|coverage| coverage.works >= works)
        .collect();
    if works == 0 {
        return current.clone();
    }
    if let Some(found) = covering.iter().find(|c| c.space.same_as(current)) {
        if !is_stand_in(current) {
            return found.space.clone();
        }
    }
    covering.sort_by_key(|cover| std::cmp::Reverse(cover.newest));
    if let Some(model) = covering.iter().find(|c| !is_stand_in(&c.space)) {
        return model.space.clone();
    }
    stand_in_space()
}

/// Removes vectors nobody reads any more: text vectors unused for
/// [`TEXT_VECTOR_MAX_AGE`] and, once a model's space serves, the vectors
/// of every other space not written for [`OLD_SPACE_MAX_AGE`].
///
/// # Arguments
///
/// * `library` - The library store.
/// * `serving` - The space rankings read now ([`serving_space`]).
///
/// # Returns
///
/// How many vectors were removed.
///
/// # Errors
///
/// Returns the library error.
pub async fn prune_vectors(library: &LibraryStore, serving: &VectorSpace) -> Result<u64> {
    let now = chrono::Utc::now();
    let mut removed = library
        .prune_text_vectors(now - TEXT_VECTOR_MAX_AGE)
        .await?;
    if !is_stand_in(serving) {
        removed += library
            .prune_vectors_outside(serving, now - OLD_SPACE_MAX_AGE)
            .await?;
    }
    Ok(removed)
}

/// The vectors of `texts` in `space`, keyed by the SHA-256 of each text.
///
/// Stored vectors are read first. The texts without one are embedded and
/// stored when `embedder` makes vectors of `space`, until `deadline`; a
/// text that is not embedded has no entry, and the caller ranks it without
/// similarity. A vector is stored under the hash of its text, so the next
/// ranking of the same text, for anyone, reads it.
///
/// # Arguments
///
/// * `library` - The library store.
/// * `space` - The space to read and write.
/// * `embedder` - An embedder, used only when its space is `space`.
/// * `texts` - The texts; repeats are embedded once.
/// * `deadline` - When to stop embedding missing texts.
///
/// # Errors
///
/// Returns a library error. An embedder failure is not an error: the
/// texts it left stay without a vector, and it is logged.
pub async fn text_vectors(
    library: &LibraryStore,
    space: &VectorSpace,
    embedder: Option<&mut dyn Embedder>,
    texts: &[String],
    deadline: Option<Instant>,
) -> Result<HashMap<String, Vec<f32>>> {
    let mut by_hash: HashMap<String, &String> = HashMap::with_capacity(texts.len());
    for text in texts {
        by_hash.entry(text_hash(text)).or_insert(text);
    }
    let mut hashes: Vec<String> = by_hash.keys().cloned().collect();
    hashes.sort();
    let stored = library.vectors(VECTOR_KIND_TEXT, space, &hashes).await?;
    let mut vectors: HashMap<String, Vec<f32>> = stored
        .iter()
        .map(|(hash, bytes)| (hash.clone(), bytes_to_vector(bytes)))
        .collect();
    let known: Vec<String> = hashes
        .iter()
        .filter(|hash| vectors.contains_key(*hash))
        .cloned()
        .collect();
    library
        .touch_text_vectors(space, &known, chrono::Utc::now() - TEXT_VECTOR_TOUCH_AFTER)
        .await?;
    let Some(embedder) = embedder.filter(|embedder| embedder.space().same_as(space)) else {
        return Ok(vectors);
    };
    let dims = stored_dims(embedder)?;
    let missing: Vec<&String> = hashes
        .iter()
        .filter(|hash| !vectors.contains_key(*hash))
        .collect();
    for batch in missing.chunks(embedder.max_batch().max(1)) {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            tracing::info!(
                model = %space.model,
                left = missing.len().saturating_sub(vectors.len().saturating_sub(known.len())),
                VECTOR_KIND_TEXT,
                "ran out of time embedding texts; the rest have no vector yet"
            );
            break;
        }
        let batch_texts: Vec<String> = batch
            .iter()
            .filter_map(|hash| by_hash.get(*hash).map(|text| (*text).clone()))
            .collect();
        let made = match embed_checked(embedder, &batch_texts).await {
            Ok(made) => made,
            Err(err) => {
                tracing::warn!(
                    model = %space.model,
                    error = %err,
                    VECTOR_KIND_TEXT,
                    "could not embed texts; they have no vector yet"
                );
                break;
            }
        };
        let bytes: Vec<Vec<u8>> = made.iter().map(|v| vector_to_bytes(v)).collect();
        let rows: Vec<NewVector<'_>> = batch
            .iter()
            .zip(&bytes)
            .map(|(hash, vector)| NewVector {
                target_id: hash,
                vector,
                text_hash: hash,
            })
            .collect();
        library
            .put_vectors(VECTOR_KIND_TEXT, space, dims, &rows)
            .await?;
        for (hash, vector) in batch.iter().zip(made) {
            vectors.insert((*hash).clone(), vector);
        }
    }
    Ok(vectors)
}

/// An embedder several rankings share, one call at a time.
pub type SharedEmbedder = std::sync::Arc<tokio::sync::Mutex<Box<dyn Embedder>>>;

/// Where a ranking gets its vectors.
#[derive(Clone)]
pub struct VectorSource {
    /// The space the ranking reads ([`serving_space`]).
    pub space: VectorSpace,
    /// Makes the vectors of texts that have none stored; used only when
    /// its space is `space`. `None` when this node cannot make vectors of
    /// `space`: the ranking then compares only what is stored.
    pub embedder: Option<SharedEmbedder>,
}

impl VectorSource {
    /// The stand-in: hash vectors, made in the ranking itself.
    #[must_use]
    pub fn stand_in() -> Self {
        Self::new(stand_in_space(), Some(open_embedder()))
    }

    /// A source that reads `space` and embeds missing texts with `embedder`.
    #[must_use]
    pub fn new(space: VectorSpace, embedder: Option<Box<dyn Embedder>>) -> Self {
        Self {
            space,
            embedder: embedder
                .map(|embedder| std::sync::Arc::new(tokio::sync::Mutex::new(embedder))),
        }
    }
}

impl std::fmt::Debug for VectorSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VectorSource")
            .field("space", &self.space)
            .field("embedder", &self.embedder.is_some())
            .finish()
    }
}

/// Opens the embedder the host uses while no plugin serves text embeddings.
///
/// # Returns
///
/// The local-hash embedder, [`LOCAL_HASH_DIMENSIONS`] numbers a vector.
#[must_use]
pub fn open_embedder() -> Box<dyn Embedder> {
    Box::new(HashEmbedder::new(LOCAL_HASH_DIMENSIONS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::NewBook;

    #[tokio::test]
    async fn hash_embed_is_stable() {
        let mut e = HashEmbedder::new(32);
        let a = e
            .embed(&[String::from("The Hobbit Tolkien")])
            .await
            .unwrap();
        let b = e
            .embed(&[String::from("The Hobbit Tolkien")])
            .await
            .unwrap();
        assert_eq!(a, b);
        assert!((cosine(&a[0], &b[0]) - 1.0).abs() < 1e-5);
    }

    /// A work with only the given credits, narrators and series lists filled.
    fn work(credits: &[&str], narrators: &[&str], series: &[&str]) -> WorkRecord {
        let now = chrono::Utc::now();
        WorkRecord {
            id: "w1".into(),
            kind: "book".into(),
            title: "The Hobbit".into(),
            parent_work_id: None,
            credits: credits.iter().map(|s| (*s).to_string()).collect(),
            narrators: narrators.iter().map(|s| (*s).to_string()).collect(),
            series: series.iter().map(|s| (*s).to_string()).collect(),
            description: None,
            subjects: None,
            categories: None,
            cover_url: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn text_for_work_joins_each_present_field_on_its_own_line() {
        let mut full = work(
            &["J. R. R. Tolkien", "Christopher Tolkien"],
            &["Andy Serkis"],
            &["Middle-earth"],
        );
        full.categories = Some("Fantasy".into());
        full.subjects = Some("Dragons".into());
        full.description = Some("x".repeat(1300));
        // Neither the narrator nor, with genres and a description, the
        // authors and series are part of the text.
        let expected = format!(
            "The Hobbit\nFantasy, Dragons\n{}\u{1e}Fantasy, Dragons",
            "x".repeat(1300)
        );
        assert_eq!(text_for_work(&full), expected);
        // The genre line follows the text, to be embedded on its own.
        assert_eq!(
            text_and_kind(&expected),
            (
                expected.trim_end_matches("\u{1e}Fantasy, Dragons"),
                Some("Fantasy, Dragons")
            )
        );
        assert_eq!(
            text_and_kind("Dune\nFrank Herbert"),
            ("Dune\nFrank Herbert", None)
        );
        assert_eq!(text_and_kind("Dune\u{1e} "), ("Dune", None));
    }

    #[test]
    fn a_books_kind_is_embedded_once_and_added_to_its_text() {
        let books = vec![
            "Dune\u{1e}Science Fiction".to_string(),
            "A note".to_string(),
            "Hyperion\u{1e}Science Fiction".to_string(),
            "Emma\u{1e}Romance".to_string(),
        ];
        let plan = KindPlan::of(&books);
        assert_eq!(
            plan.texts(),
            [
                "Dune",
                "A note",
                "Hyperion",
                "Emma",
                "Science Fiction",
                "Romance"
            ]
        );
        let made = plan
            .vectors(vec![
                vec![2.0, 0.0],
                vec![0.0, 3.0],
                vec![0.0, 1.0],
                vec![1.0, 0.0],
                vec![0.0, 5.0],
                vec![0.0, 0.0],
            ])
            .unwrap();
        let half = 0.5_f32.sqrt();
        // Text and kind count alike, whatever their lengths.
        assert!((made[0][0] - half).abs() < 1e-6 && (made[0][1] - half).abs() < 1e-6);
        // A text with no kind, and one whose kind has no direction, keep
        // the text's vector.
        assert_eq!(made[1], vec![0.0, 3.0]);
        assert_eq!(made[3], vec![1.0, 0.0]);
        assert!((made[2][1] - 1.0).abs() < 1e-6);
        assert_eq!(plan.vectors(vec![vec![1.0, 0.0]]), None);
        assert_eq!(with_kind(vec![1.0, 0.0], &[1.0]), vec![1.0, 0.0]);
    }

    #[test]
    fn a_long_description_is_embedded_whole_in_pieces_at_sentence_ends() {
        // Sentences of 400 characters: four fit a piece with the spaces
        // between them only if they are shorter, so three go in each.
        let sentence = format!("{}.", "w".repeat(399));
        let description = vec![sentence.clone(); 7].join(" ");
        let text = embed_text(&EmbedFields {
            title: "Dune",
            genres: Some("Science Fiction"),
            description: Some(&description),
            ..EmbedFields::default()
        });
        let (text, kind) = text_and_kind(&text);
        assert_eq!(kind, Some("Science Fiction"));
        let pieces: Vec<&str> = text.split(CHUNK_MARK).collect();
        assert_eq!(pieces.len(), 3);
        // Each piece carries the title and genre line, then whole
        // sentences, and together they hold the whole description.
        let three = vec![sentence.clone(); 3].join(" ");
        assert_eq!(pieces[0], format!("Dune\nScience Fiction\n{three}"));
        assert_eq!(pieces[1], pieces[0]);
        assert_eq!(pieces[2], format!("Dune\nScience Fiction\n{sentence}"));

        // A sentence longer than a piece is cut at a space in its second
        // half, else at the length.
        let words = vec!["word"; 500].join(" ");
        let chunks = description_chunks(&words);
        assert!(chunks
            .iter()
            .all(|c| c.chars().count() <= EMBED_CHUNK_CHARS));
        assert!(chunks
            .iter()
            .all(|c| !c.ends_with(' ') && !c.starts_with(' ')));
        assert_eq!(chunks.join(" "), words);
        let solid = "é".repeat(EMBED_CHUNK_CHARS + 10);
        let chunks = description_chunks(&solid);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].chars().count(), EMBED_CHUNK_CHARS);
        assert_eq!(chunks.concat(), solid);

        // A description past what is embedded keeps its first pieces.
        let huge = "x".repeat((EMBED_CHUNK_CHARS * EMBED_MAX_CHUNKS) * 2);
        let chunks = description_chunks(&huge);
        assert_eq!(chunks.len(), EMBED_MAX_CHUNKS);
        assert_eq!(
            chunks.concat(),
            "x".repeat(EMBED_CHUNK_CHARS * EMBED_MAX_CHUNKS)
        );
        let many = vec!["A short one."; 10_000].join(" ");
        assert_eq!(description_chunks(&many).len(), EMBED_MAX_CHUNKS);
        assert!(description_chunks("").is_empty());
        assert_eq!(
            sentences("Who? Me! Yes. e.g.x end").collect::<Vec<_>>(),
            ["Who?", "Me!", "Yes.", "e.g.x end"]
        );
    }

    #[test]
    fn a_books_pieces_are_embedded_alone_and_averaged_before_its_kind() {
        let books = vec![
            "Dune\nA\u{1f}Dune\nB\u{1e}Science Fiction".to_string(),
            "Emma".to_string(),
        ];
        let plan = KindPlan::of(&books);
        assert_eq!(
            plan.texts(),
            ["Dune\nA", "Dune\nB", "Emma", "Science Fiction"]
        );
        let made = plan
            .vectors(vec![
                vec![3.0, 0.0, 0.0],
                vec![0.0, 2.0, 0.0],
                vec![0.0, 0.0, 7.0],
                vec![0.0, 0.0, 1.0],
            ])
            .unwrap();
        // Each piece counts alike; the mean, at length 1, then counts as
        // much as the kind.
        let half = 0.5_f32.sqrt();
        let text = [half, half, 0.0];
        let expected: Vec<f32> = {
            let mut v: Vec<f32> = text
                .iter()
                .zip([0.0, 0.0, 1.0])
                .map(|(t, k)| t + k)
                .collect();
            l2_normalize(&mut v);
            v
        };
        for (got, want) in made[0].iter().zip(&expected) {
            assert!((got - want).abs() < 1e-6, "{:?}", made[0]);
        }
        assert_eq!(made[1], vec![0.0, 0.0, 7.0]);
        assert_eq!(plan.vectors(vec![vec![1.0]; 3]), None);
        // A piece of no length or of another length is left out.
        let mean = mean_of(&[vec![2.0, 0.0], vec![0.0, 0.0], vec![1.0]]);
        assert_eq!(mean, vec![1.0, 0.0]);
        assert!(mean_of(&[]).is_empty());
    }

    #[test]
    fn a_mark_a_store_sends_does_not_cut_the_text() {
        let text = embed_text(&EmbedFields {
            title: "Foo\u{1f}",
            genres: Some("Science\u{1e}Fiction"),
            description: Some("One.\u{1f}Two."),
            ..EmbedFields::default()
        });
        assert_eq!(text, "Foo\nScience Fiction\nOne. Two.\u{1e}Science Fiction");
        assert_eq!(KindPlan::of(&[text]).texts().len(), 2);
    }

    #[test]
    fn a_description_is_embedded_without_its_markup() {
        assert_eq!(
            plain_description("<p><b>A  Tale</b></p>\n<p>Tom &amp; Jerry&#39;s&nbsp;feud.</p>"),
            "A Tale Tom & Jerry's feud."
        );
        assert_eq!(plain_description("1 < 2 and 3 > 2"), "1 2");
        assert_eq!(plain_description("<br>"), "");
        // A piece's length counts the text, not the tags.
        let text = embed_text(&EmbedFields {
            title: "T",
            description: Some(&format!("<p>{}</p>", "x".repeat(1600))),
            ..EmbedFields::default()
        });
        assert_eq!(text, format!("T\n{}", "x".repeat(1600)));
        let none = embed_text(&EmbedFields {
            title: "T",
            description: Some("<p> </p>"),
            ..EmbedFields::default()
        });
        assert_eq!(none, "T");
    }

    #[test]
    fn a_work_only_a_wish_names_is_embedded_with_what_the_wish_knows() {
        let mut wished = work(&["Stephen E. Ambrose"], &[], &[]);
        wished.title = "D-Day".into();
        let wish = WishText {
            series: None,
            genres: Some("History, Military".into()),
            description: Some("<p>The Normandy landings.</p>".into()),
        };
        assert_eq!(
            text_for_wished_work(&wished, Some(&wish)),
            "D-Day\nHistory, Military\nThe Normandy landings.\u{1e}History, Military"
        );
        assert_eq!(text_for_wished_work(&wished, None), text_for_work(&wished));
        // What the work carries itself wins, field by field.
        wished.categories = Some("World War II".into());
        wished.series = vec!["Ambrose".into()];
        wished.description = Some(" ".into());
        let other = WishText {
            series: Some("Other".into()),
            ..wish
        };
        assert_eq!(
            text_for_wished_work(&wished, Some(&other)),
            "D-Day\nWorld War II\nThe Normandy landings.\u{1e}World War II"
        );
    }

    #[tokio::test]
    async fn a_wished_work_is_embedded_again_when_its_wish_learns_of_the_book() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let wish = store
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: "D-Day".into(),
                authors: Some("Stephen E. Ambrose".into()),
                asin: Some("B0WISH0001".into()),
                isbn: None,
                notes: None,
                status: bookclerk_library::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        let mut embedder = HashEmbedder::new(64);
        let space = embedder.space().clone();
        embed_dirty_works(&store, &mut embedder, None)
            .await
            .unwrap();
        let hash_of = |store: &LibraryStore| {
            let store = store.clone();
            let space = space.clone();
            let id = wish.work_id.clone();
            async move {
                store
                    .vector_text_hashes(VECTOR_KIND_WORK, &space, std::slice::from_ref(&id))
                    .await
                    .unwrap()
                    .remove(&id)
                    .unwrap()
            }
        };
        let thin = hash_of(&store).await;
        store
            .upsert_title_request_sources(
                wish.id,
                &[bookclerk_library::NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B0WISH0001".into(),
                    description: Some("<p>The Normandy landings.</p>".into()),
                    categories: Some("History".into()),
                    ..Default::default()
                }],
            )
            .await
            .unwrap();
        let pass = embed_dirty_works(&store, &mut embedder, None)
            .await
            .unwrap();
        assert_eq!(pass.written, 1);
        let rich = hash_of(&store).await;
        assert_ne!(thin, rich);
        let work = store.get_work(&wish.work_id).await.unwrap().unwrap();
        let entry = store
            .list_global_request_queue()
            .await
            .unwrap()
            .into_iter()
            .find(|entry| entry.work_id == wish.work_id)
            .unwrap();
        let selected = store
            .request_queue_for_works(&[wish.work_id.clone(), wish.work_id.clone()])
            .await
            .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].wish_count, entry.wish_count);
        assert_eq!(WishText::of(&selected[0]), WishText::of(&entry));
        assert!(store
            .request_queue_for_works(&["unrelated-work".into()])
            .await
            .unwrap()
            .is_empty());
        let text = text_for_wished_work(&work, Some(&WishText::of(&entry)));
        assert!(
            text.ends_with("History\nThe Normandy landings.\u{1e}History"),
            "{text}"
        );
        assert_eq!(rich, work_text_stamp(&text));
        assert!(is_current_stamp(&rich));
        assert!(!is_current_stamp(&text_hash(&text)));
        assert!(!is_current_stamp(&format!(
            "{}:{}",
            EMBED_TEXT_FORMAT - 1,
            text_hash(&text)
        )));
    }

    #[tokio::test]
    async fn a_catalog_work_is_embedded_from_its_listing_synopsis() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let hit = bookclerk_source::CatalogHit {
            product_id: "B0CASTLE01".into(),
            title: "The Man in the High Castle".into(),
            description: Some("The Axis powers won the Second World War.".into()),
            categories: Some("Alternate History".into()),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..bookclerk_source::CatalogHit::default()
        };
        let listing = crate::pool::catalog_listing("audible", "us", &hit, chrono::Utc::now());
        let id = store
            .record_catalog_listings(&[listing])
            .await
            .unwrap()
            .ids
            .remove(0)
            .unwrap();
        let work_id = store.work_of_listing(&id).await.unwrap().unwrap();
        let work = store.get_work(&work_id).await.unwrap().unwrap();
        assert!(!filled(work.description.as_deref()));
        let mut embedder = HashEmbedder::new(64);
        let space = embedder.space().clone();
        embed_dirty_works(&store, &mut embedder, None)
            .await
            .unwrap();
        let stamp = store
            .vector_text_hashes(VECTOR_KIND_WORK, &space, std::slice::from_ref(&work_id))
            .await
            .unwrap()
            .remove(&work_id)
            .unwrap();
        let mut wished = HashMap::new();
        fill_from_listings(&store, std::slice::from_ref(&work), &mut wished)
            .await
            .unwrap();
        let listed = wished.get(&work_id).unwrap();
        assert_eq!(
            listed.description.as_deref(),
            Some("The Axis powers won the Second World War.")
        );
        // Embedded from the synopsis, not the title alone.
        let text = text_for_wished_work(&work, Some(listed));
        assert!(text.contains("The Axis powers won"), "{text}");
        assert_eq!(stamp, work_text_stamp(&text));
        assert_ne!(stamp, work_text_stamp(&text_for_work(&work)));
    }

    #[test]
    fn text_for_work_leaves_out_empty_fields() {
        assert_eq!(text_for_work(&work(&[], &[], &[])), "The Hobbit");
        assert_eq!(text_for_work(&work(&["A"], &[], &[])), "The Hobbit\nA");
        assert_eq!(text_for_work(&work(&[], &["N"], &[])), "The Hobbit");
        assert_eq!(text_for_work(&work(&[], &[], &["S"])), "The Hobbit\nS");
        // With anything said of what it is about, a book is embedded
        // without its names.
        let mut described = work(&["A"], &[], &["S"]);
        described.description = Some("A quest.".into());
        assert_eq!(text_for_work(&described), "The Hobbit\nA quest.");
    }

    #[test]
    fn a_candidate_and_a_work_with_the_same_facts_have_the_same_text() {
        let mut held = work(&["Ursula K. Le Guin"], &["A Narrator"], &["Hainish Cycle"]);
        held.title = "The Dispossessed".into();
        held.categories = Some("Science Fiction".into());
        held.description = Some(" An ambiguous utopia. ".into());
        let candidate = embed_text(&EmbedFields {
            title: "The Dispossessed",
            authors: Some("Ursula K. Le Guin"),
            series: Some("Hainish Cycle"),
            genres: Some("Science Fiction"),
            description: Some("An ambiguous utopia."),
        });
        assert_eq!(text_for_work(&held), candidate);
        // Blank fields add no empty line.
        let bare = embed_text(&EmbedFields {
            title: " Dune ",
            authors: Some("  "),
            ..EmbedFields::default()
        });
        assert_eq!(bare, "Dune");
    }

    #[test]
    fn vector_roundtrip() {
        let v = vec![0.1f32, -0.2, 0.3];
        let back = bytes_to_vector(&vector_to_bytes(&v));
        assert_eq!(v, back);
    }

    #[test]
    fn the_stand_in_embedder_is_local_hash() {
        let embedder = open_embedder();
        assert_eq!(embedder.space(), &stand_in_space());
        assert!(is_stand_in(embedder.space()));
        assert_eq!(embedder.dimensions(), LOCAL_HASH_DIMENSIONS);
        let source = VectorSource::stand_in();
        assert!(source.embedder.is_some());
        assert!(format!("{source:?}").contains("local-hash-v1"));
    }

    /// An embedder standing for a model: hash vectors under a model's
    /// space, with every call recorded and failures on demand.
    struct FakeModel {
        /// Makes the vectors.
        inner: HashEmbedder,
        /// The space it claims.
        space: VectorSpace,
        /// Texts per call, in call order.
        calls: Vec<usize>,
        /// Most texts per call.
        batch: usize,
        /// When set, every call fails.
        fail: bool,
        /// When set, every call returns one vector too few.
        short: bool,
    }

    impl FakeModel {
        /// A model `model` at `revision` making 16 numbers a vector.
        fn new(model: &str, revision: &str) -> Self {
            Self {
                inner: HashEmbedder::new(16),
                space: VectorSpace {
                    model: model.into(),
                    revision: revision.into(),
                    packs: "en".into(),
                },
                calls: Vec::new(),
                batch: usize::try_from(EMBED_PAGE_WORKS).unwrap(),
                fail: false,
                short: false,
            }
        }
    }

    #[async_trait]
    impl Embedder for FakeModel {
        fn space(&self) -> &VectorSpace {
            &self.space
        }

        fn dimensions(&self) -> usize {
            self.inner.dimensions()
        }

        fn max_batch(&self) -> usize {
            self.batch
        }

        async fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            self.calls.push(texts.len());
            if self.fail {
                return Err(DiscoverError::message("the model is away"));
            }
            let mut vectors = self.inner.embed(texts).await?;
            if self.short {
                vectors.pop();
            }
            Ok(vectors)
        }
    }

    /// A library of `total` works, one book each.
    async fn library_of(total: usize) -> LibraryStore {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        for i in 0..total {
            let mut book = NewBook::minimal(format!("B{i:09}"), "acct", "us", format!("Title {i}"));
            book.authors = Some(format!("Author {i}"));
            store.upsert_book(&book).await.unwrap();
        }
        assert_eq!(store.list_works().await.unwrap().len(), total);
        store
    }

    /// How many work vectors `space` holds.
    async fn stored_works(store: &LibraryStore, space: &VectorSpace) -> u64 {
        store
            .work_vector_spaces()
            .await
            .unwrap()
            .into_iter()
            .find(|coverage| coverage.space.same_as(space))
            .map_or(0, |coverage| coverage.works)
    }

    #[tokio::test]
    async fn embeds_each_page_once_skips_clean_works_and_drops_orphans() {
        // One page and a bit, so the walk crosses a page boundary.
        let page = usize::try_from(EMBED_PAGE_WORKS).unwrap();
        let total = page + 3;
        let store = library_of(total).await;
        let mut embedder = FakeModel::new("@embedder/m", "r1");
        let space = embedder.space().clone();
        // A vector left behind by a work that no longer exists.
        store
            .put_vectors(
                VECTOR_KIND_WORK,
                &space,
                16,
                &[NewVector {
                    target_id: "deleted-work",
                    vector: &[0; 64],
                    text_hash: "stale",
                }],
            )
            .await
            .unwrap();

        let pass = embed_dirty_works(&store, &mut embedder, None)
            .await
            .unwrap();
        assert_eq!(
            pass,
            EmbedPass {
                written: total,
                finished: true,
                resume: None,
            }
        );
        assert_eq!(embedder.calls, [page, 3]);
        assert_eq!(stored_works(&store, &space).await, total as u64);
        let gone = store
            .vectors(VECTOR_KIND_WORK, &space, &[String::from("deleted-work")])
            .await
            .unwrap();
        assert!(gone.is_empty());

        // Nothing changed: no embedder call, nothing written.
        embedder.calls.clear();
        let again = embed_dirty_works(&store, &mut embedder, None)
            .await
            .unwrap();
        assert_eq!(again.written, 0);
        assert!(again.finished);
        assert!(embedder.calls.is_empty());
    }

    #[tokio::test]
    async fn a_pass_stops_at_its_deadline_and_the_next_one_goes_on() {
        let page = usize::try_from(EMBED_PAGE_WORKS).unwrap();
        let store = library_of(page + 3).await;
        let mut embedder = FakeModel::new("@embedder/m", "r1");
        embedder.batch = 50;
        // Already past: one page is still looked at, in batches of the
        // embedder's size, so every pass gets somewhere.
        let stopped = embed_dirty_works(&store, &mut embedder, Some(Instant::now()))
            .await
            .unwrap();
        assert_eq!(stopped.written, page);
        assert!(!stopped.finished);
        assert_eq!(embedder.calls, [50, 50, 28]);
        // The next pass goes on after the last work looked at: it reads
        // none of the first page again.
        let done = embed_dirty_works_from(
            &store,
            &mut embedder,
            Some(Instant::now()),
            stopped.resume.as_deref(),
        )
        .await
        .unwrap();
        assert_eq!(done.written, 3);
        assert!(done.finished && done.resume.is_none());
        assert_eq!(embedder.calls, [50, 50, 28, 3]);

        // A library whose embedded works alone outlast every pass is still
        // finished by passes that each start where the last one stopped.
        let store = library_of(2 * page + 5).await;
        let mut embedder = FakeModel::new("@embedder/m", "r1");
        embedder.batch = page;
        let mut resume: Option<String> = None;
        let mut passes = 0;
        loop {
            let pass = embed_dirty_works_from(
                &store,
                &mut embedder,
                Some(Instant::now()),
                resume.as_deref(),
            )
            .await
            .unwrap();
            passes += 1;
            if pass.finished {
                break;
            }
            assert_ne!(pass.resume, resume, "each pass moves on");
            resume = pass.resume;
        }
        assert_eq!(passes, 3);
        assert_eq!(embedder.calls, [page, page, 5]);
    }

    #[tokio::test]
    async fn a_clean_prefix_consuming_the_slice_still_reaches_the_dirty_tail() {
        let page = usize::try_from(EMBED_PAGE_WORKS).unwrap();
        let store = library_of(page + 3).await;
        let mut model = FakeModel::new("@embedder/m", "r1");
        let first = embed_dirty_works(&store, &mut model, Some(Instant::now()))
            .await
            .unwrap();
        assert_eq!(first.written, page);
        let clean = embed_dirty_works(&store, &mut model, Some(Instant::now()))
            .await
            .unwrap();
        assert_eq!(clean.written, 0);
        assert!(!clean.finished);
        assert_eq!(clean.resume, first.resume);
        let tail = embed_dirty_works_from(
            &store,
            &mut model,
            Some(Instant::now()),
            clean.resume.as_deref(),
        )
        .await
        .unwrap();
        assert!(tail.finished);
        assert_eq!(tail.written, 3);
    }

    #[tokio::test]
    async fn a_failing_or_short_embedder_is_an_error_for_works() {
        let store = library_of(2).await;
        let mut away = FakeModel::new("@embedder/m", "r1");
        away.fail = true;
        assert!(embed_dirty_works(&store, &mut away, None).await.is_err());
        let mut short = FakeModel::new("@embedder/m", "r1");
        short.short = true;
        let err = embed_dirty_works(&store, &mut short, None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("1 vectors for 2 texts"), "{err}");
        assert_eq!(stored_works(&store, short.space()).await, 0);
    }

    #[tokio::test]
    async fn the_old_space_serves_until_the_new_model_covers_every_work() {
        let store = library_of(3).await;
        let stand_in = stand_in_space();
        let mut hash = HashEmbedder::new(16);
        let mut first = FakeModel::new("@embedder/m", "r1");
        let r1 = first.space().clone();

        // Nothing stored: only the stand-in can serve, whoever asks.
        assert_eq!(serving_space(&store, &stand_in).await.unwrap(), stand_in);
        assert_eq!(serving_space(&store, &r1).await.unwrap(), stand_in);

        // The stand-in covers the library; a model that has not embedded
        // yet does not take over.
        embed_dirty_works(&store, &mut hash, None).await.unwrap();
        assert_eq!(serving_space(&store, &r1).await.unwrap(), stand_in);

        // Part of the library is not enough.
        let ids: Vec<String> = store
            .list_works()
            .await
            .unwrap()
            .into_iter()
            .map(|work| work.id)
            .collect();
        store
            .put_vectors(
                VECTOR_KIND_WORK,
                &r1,
                16,
                &[NewVector {
                    target_id: &ids[0],
                    vector: &[0; 64],
                    text_hash: "partial",
                }],
            )
            .await
            .unwrap();
        assert_eq!(serving_space(&store, &r1).await.unwrap(), stand_in);

        // Once the model has every work, it serves: on this node, and on a
        // node that has no model (whose own embedder is the stand-in).
        embed_dirty_works(&store, &mut first, None).await.unwrap();
        assert_eq!(serving_space(&store, &r1).await.unwrap(), r1);
        assert_eq!(serving_space(&store, &stand_in).await.unwrap(), r1);

        // The model changed (another revision, or another model): the old
        // vectors keep serving until the new ones cover the library.
        let mut second = FakeModel::new("@embedder/m", "r2");
        let r2 = second.space().clone();
        assert_eq!(serving_space(&store, &r2).await.unwrap(), r1);
        embed_dirty_works(&store, &mut second, None).await.unwrap();
        assert_eq!(serving_space(&store, &r2).await.unwrap(), r2);

        // The spaces the library left stay for a day, so a node still on
        // one keeps its vectors, and go after it.
        assert_eq!(prune_vectors(&store, &r2).await.unwrap(), 0);
        let later = chrono::Utc::now() + chrono::Duration::hours(1);
        assert_eq!(store.prune_vectors_outside(&r2, later).await.unwrap(), 6);
        assert_eq!(serving_space(&store, &stand_in).await.unwrap(), r2);
        // The stand-in never removes a model's vectors.
        assert_eq!(prune_vectors(&store, &stand_in).await.unwrap(), 0);
        assert_eq!(stored_works(&store, &r2).await, 3);

        // A new work costs the model its cover until it is embedded.
        let book = NewBook::minimal("B-NEW", "acct", "us", "A New One");
        store.upsert_book(&book).await.unwrap();
        assert_eq!(serving_space(&store, &r2).await.unwrap(), stand_in);
        embed_dirty_works(&store, &mut second, None).await.unwrap();
        assert_eq!(serving_space(&store, &r2).await.unwrap(), r2);
    }

    #[tokio::test]
    async fn an_empty_library_serves_the_nodes_own_space() {
        let store = library_of(0).await;
        let model = FakeModel::new("@embedder/m", "r1");
        assert_eq!(
            serving_space(&store, model.space()).await.unwrap(),
            *model.space()
        );
    }

    #[tokio::test]
    async fn a_text_is_embedded_once_and_shared() {
        let store = library_of(0).await;
        let mut model = FakeModel::new("@embedder/m", "r1");
        model.batch = 2;
        let space = model.space().clone();
        let texts = vec![
            String::from("Dune\nFrank Herbert"),
            String::from("Hyperion\nDan Simmons"),
            String::from("Dune\nFrank Herbert"),
            String::from("Ubik\nPhilip K. Dick"),
        ];
        let first = text_vectors(&store, &space, Some(&mut model), &texts, None)
            .await
            .unwrap();
        // Three distinct texts, in batches of two.
        assert_eq!(first.len(), 3);
        assert_eq!(model.calls, [2, 1]);
        assert!(first.contains_key(&text_hash("Dune\nFrank Herbert")));

        // The second ranking reads them: no call, with or without an
        // embedder.
        model.calls.clear();
        let second = text_vectors(&store, &space, Some(&mut model), &texts, None)
            .await
            .unwrap();
        assert_eq!(second, first);
        let stored_only = text_vectors(&store, &space, None, &texts, None)
            .await
            .unwrap();
        assert_eq!(stored_only, first);
        assert!(model.calls.is_empty());

        // Another space shares nothing, and an embedder of another space
        // is not used to fill it.
        let other = VectorSpace {
            revision: "r2".into(),
            ..space.clone()
        };
        let none = text_vectors(&store, &other, Some(&mut model), &texts, None)
            .await
            .unwrap();
        assert!(none.is_empty());
        assert!(model.calls.is_empty());
    }

    #[tokio::test]
    async fn texts_left_without_a_vector_are_not_an_error() {
        let store = library_of(0).await;
        let texts = vec![String::from("Dune"), String::from("Hyperion")];

        // Out of time before the first batch.
        let mut model = FakeModel::new("@embedder/m", "r1");
        let space = model.space().clone();
        let late = text_vectors(
            &store,
            &space,
            Some(&mut model),
            &texts,
            Some(Instant::now()),
        )
        .await
        .unwrap();
        assert!(late.is_empty());
        assert!(model.calls.is_empty());

        // The model is away.
        model.fail = true;
        let away = text_vectors(&store, &space, Some(&mut model), &texts, None)
            .await
            .unwrap();
        assert!(away.is_empty());
        assert_eq!(model.calls, [2]);

        // It answers with too few vectors: nothing of the batch is stored.
        model.fail = false;
        model.short = true;
        let short = text_vectors(&store, &space, Some(&mut model), &texts, None)
            .await
            .unwrap();
        assert!(short.is_empty());
        let stored = text_vectors(&store, &space, None, &texts, None)
            .await
            .unwrap();
        assert!(stored.is_empty());
    }
}
