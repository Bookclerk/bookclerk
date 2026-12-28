//! Vectors of what a stored transcript says (`docs/adr/transcripts.md`,
//! *Vectors*).
//!
//! The `transcribe` job ([`crate::transcribe`]) calls this for an edition
//! whose transcript stands and has no vector in the space of the
//! library's text-embedding model: it reads the transcript files beside
//! the audio, cuts what was listened to into two-minute windows
//! ([`bookclerk_transcript::passages`]), embeds each window's text with
//! that model, and stores one vector for each window and one for the
//! book in `embeddings`. The vectors carry the transcript's write id, so
//! a transcript made again is embedded again, and they are made in the
//! library's own space, so they compare with every other vector there.
//!
//! Nothing here leaves the node: the text goes to the model plugin
//! deployed on it and the vectors to the library's database.

use bookclerk_discover::{vector_to_bytes, Embedder};
use bookclerk_library::{
    section_target, LibraryStore, NewVector, VECTOR_KIND_SECTION, VECTOR_KIND_TRANSCRIPT,
};
use bookclerk_transcript::file::Transcript;
use bookclerk_transcript::passages::{self, CopyFile};
use tracing::{debug, warn};

use crate::node_api::uploads::OwnerDestination;

/// What became of one edition's transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Embedded {
    /// Its vectors are stored: one for each of this many windows, and
    /// one for the book.
    Stored(usize),
    /// A transcript file could not be read or the model failed; a later
    /// walk tries again.
    Skipped,
    /// The edition has no transcript any more.
    Gone,
    /// The job was cancelled before the vectors were made.
    Cancelled,
}

/// Reads the transcript files of `rows` from `destination`.
///
/// # Returns
///
/// Each file's transcript with where the file starts in the copy; `None`
/// when one could not be fetched or is no transcript file.
async fn read_files(
    destination: &OwnerDestination,
    edition_id: &str,
    rows: &[bookclerk_library::FileTranscript],
) -> Option<Vec<(u64, Transcript)>> {
    let mut files = Vec::new();
    for row in rows {
        let Some(key) = row.transcript_key.as_deref() else {
            continue;
        };
        let bytes = match destination.backend.get(key).await {
            Ok(bytes) => bytes,
            Err(err) => {
                debug!(edition_id, key, error = %err, "could not fetch a transcript file");
                return None;
            }
        };
        match Transcript::parse(&bytes) {
            Ok(transcript) => files.push((row.offset_ms, transcript)),
            Err(err) => {
                warn!(edition_id, key, error = %err, "a stored transcript file could not be read");
                return None;
            }
        }
    }
    Some(files)
}

/// Embeds `texts` a batch at a time.
///
/// # Returns
///
/// One vector of the embedder's dimensions for each text; `Ok(None)` when
/// `cancelled` said so between two batches.
///
/// # Errors
///
/// Returns what went wrong with the model as one line.
async fn embed(
    embedder: &mut dyn Embedder,
    texts: &[String],
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<Vec<Vec<f32>>>, String> {
    let mut vectors = Vec::with_capacity(texts.len());
    for batch in texts.chunks(embedder.max_batch().max(1)) {
        if cancelled() {
            return Ok(None);
        }
        let made = embedder.embed(batch).await.map_err(|err| err.to_string())?;
        if made.len() != batch.len()
            || made
                .iter()
                .any(|vector| vector.len() != embedder.dimensions())
        {
            return Err("the model answered with other vectors than it lists".to_owned());
        }
        vectors.extend(made);
    }
    Ok(Some(vectors))
}

/// Makes and stores the vectors of the transcript of `edition_id`.
///
/// The window vectors are written before the book's, and the walk looks
/// for transcripts without a book vector, so vectors half written are
/// written again.
///
/// # Arguments
///
/// * `library` - The library.
/// * `destinations` - This node's destinations; the transcript files are
///   read from the one that holds them.
/// * `embedder` - The library's text-embedding model on this node.
/// * `edition_id` - The edition.
/// * `cancelled` - Whether the job was cancelled, asked between two runs
///   of the model.
///
/// # Errors
///
/// Returns the library error of a failed read or write.
pub(crate) async fn embed_edition(
    library: &LibraryStore,
    destinations: &[OwnerDestination],
    embedder: &mut dyn Embedder,
    edition_id: &str,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> bookclerk_library::Result<Embedded> {
    let rows = library.edition_transcript(edition_id).await?;
    let Some(first) = rows.first() else {
        return Ok(Embedded::Gone);
    };
    let write_id = first.write_id.clone();
    let Some(destination) = destinations.iter().find(|d| d.id == first.destination) else {
        return Ok(Embedded::Skipped);
    };
    let Some(files) = read_files(destination, edition_id, &rows).await else {
        return Ok(Embedded::Skipped);
    };
    let copy: Vec<CopyFile<'_>> = files
        .iter()
        .map(|(offset_ms, transcript)| CopyFile {
            offset_ms: *offset_ms,
            transcript,
        })
        .collect();
    let windows = passages::windows(&copy);
    let texts: Vec<String> = windows
        .iter()
        .flat_map(|window| window.pieces.iter().cloned())
        .collect();
    let pieces = match embed(embedder, &texts, cancelled).await {
        Ok(Some(pieces)) => pieces,
        Ok(None) => return Ok(Embedded::Cancelled),
        Err(error) => {
            warn!(edition_id, error, "a transcript could not be embedded");
            return Ok(Embedded::Skipped);
        }
    };
    // Each window's vector from its pieces', in the windows' order.
    let mut sections: Vec<(String, Vec<f32>)> = Vec::with_capacity(windows.len());
    let mut next = 0;
    for window in &windows {
        let own = pieces
            .get(next..next + window.pieces.len())
            .unwrap_or_default();
        next += window.pieces.len();
        if let Some((vector, _)) = passages::mean(own.iter().map(Vec::as_slice)) {
            sections.push((section_target(edition_id, window.start_ms), vector));
        }
    }
    let Some((book, _)) = passages::mean(sections.iter().map(|(_, vector)| vector.as_slice()))
    else {
        debug!(edition_id, "a transcript holds no text to embed");
        return Ok(Embedded::Skipped);
    };
    let Ok(dims) = i64::try_from(embedder.dimensions()) else {
        return Ok(Embedded::Skipped);
    };
    let space = embedder.space().clone();
    let stored: Vec<(&str, Vec<u8>)> = sections
        .iter()
        .map(|(target, vector)| (target.as_str(), vector_to_bytes(vector)))
        .collect();
    let rows: Vec<NewVector<'_>> = stored
        .iter()
        .map(|(target_id, vector)| NewVector {
            target_id,
            vector,
            text_hash: &write_id,
        })
        .collect();
    library
        .put_vectors(VECTOR_KIND_SECTION, &space, dims, &rows)
        .await?;
    library
        .put_vectors(
            VECTOR_KIND_TRANSCRIPT,
            &space,
            dims,
            &[NewVector {
                target_id: edition_id,
                vector: &vector_to_bytes(&book),
                text_hash: &write_id,
            }],
        )
        .await?;
    Ok(Embedded::Stored(sections.len()))
}
