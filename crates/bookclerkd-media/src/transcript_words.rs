//! The words of a stored transcript, for the search index
//! (`docs/adr/transcripts.md`, *Words*).
//!
//! The `transcribe` job ([`crate::transcribe`]) calls this for an edition
//! whose transcript stands and whose words are not in the library's
//! database: it reads the transcript files beside the audio, counts their
//! words ([`bookclerk_transcript::words`]) and stores the counts, stamped
//! with the transcript's write id. It needs no model. Every node's search
//! index then reads the book again.

use bookclerk_library::{LibraryStore, SpokenWords};

use crate::node_api::uploads::OwnerDestination;
use crate::transcribe::Pace;
use crate::transcript_vectors::{read_files, Unread};

/// What became of one edition's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Counted {
    /// They are stored.
    Stored,
    /// A transcript file could not be read, or the transcript was made
    /// again meanwhile; a later walk tries again.
    Skipped,
    /// The edition has no transcript any more.
    Gone,
    /// The job was cancelled before they were stored.
    Cancelled,
}

/// Counts and stores the words of the transcript of `edition_id`.
///
/// # Arguments
///
/// * `library` - The library.
/// * `destinations` - This node's destinations; the transcript files are
///   read from the one that holds them.
/// * `edition_id` - The edition.
/// * `pace` - Whether the job is cancelled, asked before each file and
///   before the words are stored. The end of a slice or a busy node does
///   not stop an edition halfway: nothing of it would be kept.
///
/// # Errors
///
/// Returns the library error of a failed read or write.
pub(crate) async fn count_words(
    library: &LibraryStore,
    destinations: &[OwnerDestination],
    edition_id: &str,
    pace: &mut Pace<'_>,
) -> bookclerk_library::Result<Counted> {
    let rows = library.edition_transcript(edition_id).await?;
    let Some(first) = rows.first() else {
        return Ok(Counted::Gone);
    };
    let Some(destination) = destinations.iter().find(|d| d.id == first.destination) else {
        return Ok(Counted::Skipped);
    };
    let files = match read_files(destination, edition_id, &rows, pace).await {
        Ok(files) => files,
        Err(Unread::Failed) => return Ok(Counted::Skipped),
        Err(Unread::Cancelled) => return Ok(Counted::Cancelled),
    };
    let words = SpokenWords::of(files.iter().map(|(_, transcript)| transcript));
    if pace.cancel_asked().await {
        return Ok(Counted::Cancelled);
    }
    // The files are written over when the transcript is made again. That
    // forgets the write read here first, and then nothing is stored.
    let stored = library
        .store_transcript_words(edition_id, &first.write_id, &words)
        .await?;
    Ok(if stored {
        Counted::Stored
    } else {
        Counted::Skipped
    })
}
