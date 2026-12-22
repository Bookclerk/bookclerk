//! Moves sample payloads to their new places inside the file they are in.
//!
//! The output of a remux is a header followed by the kept payloads with
//! nothing between them. When those payloads already lie in the file in that
//! order, each one moves by its own distance, and the distance only shrinks
//! from one to the next: the bytes a remux drops (boxes between the
//! payloads, trimmed samples) close up as it goes. So the payloads that move
//! towards the end of the file come first and the ones that move towards the
//! start come after, and moving the second group front to back, then the
//! first group back to front, never writes over a payload still to be read.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::error::{Mp4Error, Result};

/// Most bytes of the file read into memory for one move, except that a
/// single larger sample is moved whole.
const BATCH_BYTES: u64 = 4 << 20;

/// Rewrites the payload of sample `index` of track `track` in place
/// (`transform(track, index, payload)`).
pub(crate) type Transform<'t> = &'t mut dyn FnMut(usize, usize, &mut [u8]) -> Result<()>;

/// Where one kept track's payloads are in the file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slots<'a> {
    /// File offset of each payload, in output order.
    pub(crate) offsets: &'a [u64],
    /// Size in bytes of each payload; as many entries as `offsets`.
    pub(crate) sizes: &'a [u32],
}

/// One payload to move.
#[derive(Debug, Clone, Copy)]
struct Sample {
    /// Which kept track it belongs to.
    track: usize,
    /// Its position in the track's output.
    index: usize,
    /// File offset it is read from.
    from: u64,
    /// Its size in bytes.
    size: u64,
}

impl Sample {
    /// File offset just past the payload's old place. [`in_file_order`] has
    /// checked that every sample ends inside the file, so this never
    /// saturates.
    fn end(self) -> u64 {
        self.from.saturating_add(self.size)
    }
}

/// Every payload in output order: track after track.
fn samples<'a>(tracks: &'a [Slots<'a>]) -> impl DoubleEndedIterator<Item = Sample> + 'a {
    tracks.iter().enumerate().flat_map(|(track, slots)| {
        slots
            .offsets
            .iter()
            .zip(slots.sizes)
            .enumerate()
            .map(move |(index, (&from, &size))| Sample {
                track,
                index,
                from,
                size: u64::from(size),
            })
    })
}

/// Whether the payloads lie in the file in output order without overlapping,
/// so [`rewrite`] may move them.
///
/// # Arguments
///
/// * `tracks` - The kept payloads.
/// * `file_len` - The file's length in bytes.
///
/// # Errors
///
/// [`Mp4Error::Container`] when a payload runs past the end of the file (a
/// forged or truncated sample table).
pub(crate) fn in_file_order(tracks: &[Slots<'_>], file_len: u64) -> Result<bool> {
    let mut ordered = true;
    let mut at = 0u64;
    for sample in samples(tracks) {
        match sample.from.checked_add(sample.size) {
            Some(end) if end <= file_len => {
                ordered &= sample.from >= at;
                at = end;
            }
            _ => {
                return Err(Mp4Error::container(format!(
                    "sample of {} bytes at offset {} runs past the end of the {file_len}-byte file",
                    sample.size, sample.from
                )));
            }
        }
    }
    Ok(ordered)
}

/// Moves every payload of `tracks` to its place behind `header` inside
/// `source`, writes `header`, and renames the file to `output`.
///
/// The file carries a name of its own (`<output>.rewriting`) while it is
/// neither the old file nor the new one, so nothing takes a half-moved file
/// for either.
///
/// # Arguments
///
/// * `source` - The file; [`in_file_order`] must have accepted its payloads.
/// * `output` - The finished file's name, on the same file system.
/// * `header` - Everything in front of the payloads.
/// * `tracks` - The payloads in output order.
/// * `transform` - Rewrites sample `index` of track `track` in place.
///
/// # Errors
///
/// An I/O failure, or the transform's refusal. The file is deleted then.
pub(crate) fn rewrite(
    source: &Path,
    output: &Path,
    header: &[u8],
    tracks: &[Slots<'_>],
    transform: Transform<'_>,
) -> Result<()> {
    let mut name = output.as_os_str().to_owned();
    name.push(".rewriting");
    let moving = PathBuf::from(name);
    std::fs::rename(source, &moving)?;
    let done = rewrite_file(&moving, header, tracks, transform)
        .and_then(|()| Ok(std::fs::rename(&moving, output)?));
    if done.is_err() {
        let _ = std::fs::remove_file(&moving);
    }
    done
}

/// The moves of [`rewrite`], on the file at `path`.
///
/// # Errors
///
/// As [`rewrite`].
fn rewrite_file(
    path: &Path,
    header: &[u8],
    tracks: &[Slots<'_>],
    transform: Transform<'_>,
) -> Result<()> {
    let mut mover = Mover {
        file: OpenOptions::new().read(true).write(true).open(path)?,
        buf: Vec::new(),
        transform,
    };
    let media_start =
        u64::try_from(header.len()).map_err(|_| Mp4Error::container("moov too large"))?;

    // The payloads that move towards the end of the file: a prefix, since
    // the distance only shrinks.
    let mut later = 0usize;
    let mut split = media_start;
    for sample in samples(tracks) {
        if split <= sample.from {
            break;
        }
        later += 1;
        split = split.saturating_add(sample.size);
    }

    // The rest move towards the start (or stay): front to back.
    let mut to = split;
    let mut batch: Vec<Sample> = Vec::new();
    for sample in samples(tracks).skip(later) {
        if batch
            .first()
            .is_some_and(|first| sample.end().saturating_sub(first.from) > BATCH_BYTES)
        {
            to = mover.shift(&batch, to)?;
            batch.clear();
        }
        batch.push(sample);
    }
    let end = mover.shift(&batch, to)?;
    batch.clear();

    // Then the prefix, back to front, each batch ending where the one
    // before it started.
    let mut to_end = split;
    let after = samples(tracks).count().saturating_sub(later);
    for sample in samples(tracks).rev().skip(after) {
        if batch
            .first()
            .is_some_and(|last| last.end().saturating_sub(sample.from) > BATCH_BYTES)
        {
            to_end = mover.shift_ending_at(&mut batch, to_end)?;
            batch.clear();
        }
        batch.push(sample);
    }
    mover.shift_ending_at(&mut batch, to_end)?;

    // Every payload has left the space the header takes.
    let mut file = mover.file;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(header)?;
    file.set_len(end)?;
    file.sync_all()?;
    Ok(())
}

/// Moves batches of neighbouring payloads within one file.
struct Mover<'t> {
    /// The file, open for reading and writing.
    file: File,
    /// The bytes of the batch being moved, reused between batches.
    buf: Vec<u8>,
    /// Rewrites sample `index` of track `track` in place.
    transform: Transform<'t>,
}

impl Mover<'_> {
    /// Moves `batch` (payloads in file order) so its first payload starts at
    /// `to` and the rest follow without gaps. The whole batch is read before
    /// any of it is written, so its old and new places may overlap.
    ///
    /// # Returns
    ///
    /// The offset just past the last payload written; `to` for an empty
    /// batch.
    ///
    /// # Errors
    ///
    /// An I/O failure, or the transform's refusal.
    fn shift(&mut self, batch: &[Sample], to: u64) -> Result<u64> {
        let (Some(first), Some(last)) = (batch.first(), batch.last()) else {
            return Ok(to);
        };
        self.buf
            .resize(in_memory(last.end().saturating_sub(first.from))?, 0);
        self.file.seek(SeekFrom::Start(first.from))?;
        self.file.read_exact(&mut self.buf)?;
        let mut packed = 0usize;
        for sample in batch {
            let start = in_memory(sample.from.saturating_sub(first.from))?;
            let size = in_memory(sample.size)?;
            (self.transform)(
                sample.track,
                sample.index,
                &mut self.buf[start..start + size],
            )?;
            self.buf.copy_within(start..start + size, packed);
            packed += size;
        }
        self.file.seek(SeekFrom::Start(to))?;
        self.file.write_all(&self.buf[..packed])?;
        Ok(batch
            .iter()
            .fold(to, |at, sample| at.saturating_add(sample.size)))
    }

    /// [`Self::shift`] of a `batch` collected back to front, placed so its
    /// last payload ends at `end`.
    ///
    /// # Returns
    ///
    /// The offset the batch now starts at.
    ///
    /// # Errors
    ///
    /// As [`Self::shift`].
    fn shift_ending_at(&mut self, batch: &mut [Sample], end: u64) -> Result<u64> {
        batch.reverse();
        let start = batch
            .iter()
            .fold(end, |at, sample| at.saturating_sub(sample.size));
        self.shift(batch, start)?;
        Ok(start)
    }
}

/// `bytes` as a length in memory.
///
/// # Errors
///
/// [`Mp4Error::Container`] when it does not fit this platform's `usize`.
fn in_memory(bytes: u64) -> Result<usize> {
    usize::try_from(bytes).map_err(|_| Mp4Error::container("sample size overflow"))
}
