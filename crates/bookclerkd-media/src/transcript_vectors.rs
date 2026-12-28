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
//! A window's vector is stored under its transcript's write, so two
//! nodes at work on two writes of one edition never mix their windows,
//! and a job that gave way finds the windows it had done.
//!
//! Nothing here leaves the node: the text goes to the model plugin
//! deployed on it and the vectors to the library's database.

use std::collections::HashMap;

use bookclerk_discover::{bytes_to_vector, vector_to_bytes, Embedder};
use bookclerk_library::{
    section_target, LibraryStore, NewVector, VectorSpace, VECTOR_KIND_SECTION,
    VECTOR_KIND_TRANSCRIPT,
};
use bookclerk_transcript::file::Transcript;
use bookclerk_transcript::passages::{self, CopyFile};
use tracing::{debug, warn};

use crate::node_api::uploads::OwnerDestination;
use crate::transcribe::{Pace, Stop};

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
    /// The job stopped before the vectors were all made; the window
    /// vectors it stored are kept.
    Paused(Stop),
}

/// Why the transcript files of an edition were not all read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unread {
    /// One could not be fetched or is no transcript file.
    Failed,
    /// The job was cancelled.
    Cancelled,
}

/// Reads the transcript files of `rows` from `destination`, asking `pace`
/// before each whether the job is cancelled.
///
/// # Returns
///
/// Each file's transcript with where the file starts in the copy.
///
/// # Errors
///
/// Says why they were not all read.
pub(crate) async fn read_files(
    destination: &OwnerDestination,
    edition_id: &str,
    rows: &[bookclerk_library::FileTranscript],
    pace: &mut Pace<'_>,
) -> Result<Vec<(u64, Transcript)>, Unread> {
    let mut files = Vec::new();
    for row in rows {
        let Some(key) = row.transcript_key.as_deref() else {
            continue;
        };
        if pace.cancel_asked().await {
            return Err(Unread::Cancelled);
        }
        let bytes = match destination.backend.get(key).await {
            Ok(bytes) => bytes,
            Err(err) => {
                debug!(edition_id, key, error = %err, "could not fetch a transcript file");
                return Err(Unread::Failed);
            }
        };
        match Transcript::parse(&bytes) {
            Ok(transcript) => files.push((row.offset_ms, transcript)),
            Err(err) => {
                warn!(edition_id, key, error = %err, "a stored transcript file could not be read");
                return Err(Unread::Failed);
            }
        }
    }
    Ok(files)
}

/// The spans of the copy's running time that were listened to whole and
/// hold no speech: the files of `rows` with no transcript file.
///
/// A file heard in part with nothing said in those parts is not among
/// them: its row says how much was listened to and not where.
pub(crate) fn silent_spans(rows: &[bookclerk_library::FileTranscript]) -> Vec<(u64, u64)> {
    rows.iter()
        .filter(|row| {
            row.transcript_key.is_none()
                && row.readable
                && row.duration_ms > 0
                && row.covered_ms >= row.duration_ms
        })
        .map(|row| (row.offset_ms, row.offset_ms.saturating_add(row.duration_ms)))
        .collect()
}

/// Embeds `texts` a batch at a time, asking `pace` before each run of
/// the model.
///
/// # Returns
///
/// One vector of the embedder's dimensions for each text; the stop when
/// the job is to give way before they are all made.
///
/// # Errors
///
/// Returns what went wrong with the model as one line.
async fn embed(
    embedder: &mut dyn Embedder,
    texts: &[String],
    pace: &mut Pace<'_>,
) -> Result<Result<Vec<Vec<f32>>, Stop>, String> {
    let mut vectors = Vec::with_capacity(texts.len());
    for batch in texts.chunks(embedder.max_batch().max(1)) {
        if let Some(stop) = pace.stop().await {
            return Ok(Err(stop));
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
    Ok(Ok(vectors))
}

/// The window vectors of the write already stored in `space`, by target
/// id: what an earlier slice of the job, or another node, made of the
/// same transcript.
///
/// # Errors
///
/// Returns the library error of a failed read.
async fn stored_sections(
    library: &LibraryStore,
    space: &VectorSpace,
    targets: &[String],
    write_id: &str,
    dimensions: usize,
) -> bookclerk_library::Result<HashMap<String, Vec<f32>>> {
    Ok(library
        .stamped_vectors(VECTOR_KIND_SECTION, space, targets)
        .await?
        .into_iter()
        .filter(|(_, stored)| stored.stamp == write_id)
        .map(|(target, stored)| (target, bytes_to_vector(&stored.vector)))
        .filter(|(_, vector)| vector.len() == dimensions)
        .collect())
}

/// Makes and stores the vectors of the transcript of `edition_id`.
///
/// The windows are embedded a few at a time and each group's vectors
/// are stored before the next is made, so a job that gives way in the
/// middle of a long book continues where it stopped. The book's vector
/// is written last, and the walk looks for transcripts without one.
///
/// # Arguments
///
/// * `library` - The library.
/// * `destinations` - This node's destinations; the transcript files are
///   read from the one that holds them.
/// * `embedder` - The library's text-embedding model on this node.
/// * `piece_chars` - Most characters of text the model is given at once
///   ([`passages::piece_chars`]).
/// * `edition_id` - The edition.
/// * `pace` - When to stop, asked before each run of the model.
///
/// # Errors
///
/// Returns the library error of a failed read or write.
pub(crate) async fn embed_edition(
    library: &LibraryStore,
    destinations: &[OwnerDestination],
    embedder: &mut dyn Embedder,
    piece_chars: usize,
    edition_id: &str,
    pace: &mut Pace<'_>,
) -> bookclerk_library::Result<Embedded> {
    let rows = library.edition_transcript(edition_id).await?;
    let Some(first) = rows.first() else {
        return Ok(Embedded::Gone);
    };
    let write_id = first.write_id.clone();
    let Some(destination) = destinations.iter().find(|d| d.id == first.destination) else {
        return Ok(Embedded::Skipped);
    };
    let files = match read_files(destination, edition_id, &rows, pace).await {
        Ok(files) => files,
        Err(Unread::Failed) => return Ok(Embedded::Skipped),
        Err(Unread::Cancelled) => return Ok(Embedded::Paused(Stop::Cancelled)),
    };
    // The files are written over when the transcript is made again: were
    // that to happen between the read of the rows and of the files, the
    // text of the new write would be stored under the stamp of the old.
    let stands = library
        .edition_transcript(edition_id)
        .await?
        .first()
        .is_some_and(|row| row.write_id == write_id);
    if !stands {
        return Ok(Embedded::Skipped);
    }
    let Ok(dims) = i64::try_from(embedder.dimensions()) else {
        return Ok(Embedded::Skipped);
    };
    let copy: Vec<CopyFile<'_>> = files
        .iter()
        .map(|(offset_ms, transcript)| CopyFile {
            offset_ms: *offset_ms,
            transcript,
        })
        .collect();
    let windows = passages::windows_with(&copy, &silent_spans(&rows), piece_chars);
    let targets: Vec<String> = windows
        .iter()
        .map(|window| section_target(edition_id, &write_id, window.start_ms))
        .collect();
    let space = embedder.space().clone();
    let mut sections =
        stored_sections(library, &space, &targets, &write_id, embedder.dimensions()).await?;
    let missing: Vec<usize> = (0..windows.len())
        .filter(|at| !sections.contains_key(&targets[*at]))
        .collect();
    // Whole windows, about one run of the model at a time.
    let batch = embedder.max_batch().max(1);
    let mut from = 0;
    while from < missing.len() {
        let mut to = from;
        let mut texts: Vec<String> = Vec::new();
        while to < missing.len() && (texts.is_empty() || texts.len() < batch) {
            texts.extend(windows[missing[to]].pieces.iter().cloned());
            to += 1;
        }
        let pieces = match embed(embedder, &texts, pace).await {
            Ok(Ok(pieces)) => pieces,
            Ok(Err(stop)) => return Ok(Embedded::Paused(stop)),
            Err(error) => {
                warn!(edition_id, error, "a transcript could not be embedded");
                return Ok(Embedded::Skipped);
            }
        };
        let mut made: Vec<(&str, Vec<f32>)> = Vec::with_capacity(to - from);
        let mut next = 0;
        for at in &missing[from..to] {
            let count = windows[*at].pieces.len();
            let own = pieces.get(next..next + count).unwrap_or_default();
            next += count;
            if let Some((vector, _)) = passages::mean(own.iter().map(Vec::as_slice)) {
                made.push((targets[*at].as_str(), vector));
            }
        }
        let bytes: Vec<Vec<u8>> = made
            .iter()
            .map(|(_, vector)| vector_to_bytes(vector))
            .collect();
        let rows: Vec<NewVector<'_>> = made
            .iter()
            .zip(&bytes)
            .map(|((target_id, _), vector)| NewVector {
                target_id,
                vector,
                text_hash: &write_id,
            })
            .collect();
        library
            .put_vectors(VECTOR_KIND_SECTION, &space, dims, &rows)
            .await?;
        sections.extend(
            made.into_iter()
                .map(|(target, vector)| (target.to_owned(), vector)),
        );
        from = to;
    }
    // The book's vector from its windows', in the windows' order.
    // A window the model gave no direction for (every number zero) has
    // no vector and is left out like one in which nothing was said: the
    // model would answer the same on every later walk.
    let ordered: Vec<&[f32]> = targets
        .iter()
        .filter_map(|target| sections.get(target).map(Vec::as_slice))
        .collect();
    let Some((book, count)) = passages::mean(ordered) else {
        debug!(edition_id, "a transcript holds no text to embed");
        return Ok(Embedded::Skipped);
    };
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
    Ok(Embedded::Stored(count))
}
