//! Clear-media remux helpers (no DRM).

use std::path::Path;

use bookclerk_mp4::{remux_progressive, CopySamples, RemuxOptions, TrimRange};

use crate::error::{MediaError, Result};
use crate::MediaOutcome;

/// Remux a progressive clear M4B/M4A with an optional media-time trim (chapter split).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn remux_trimmed(input: &Path, output: &Path, trim: TrimRange) -> Result<MediaOutcome> {
    if !input.exists() {
        return Err(MediaError::InputMissing(input.to_path_buf()));
    }
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    remux_progressive(
        input,
        output,
        &RemuxOptions {
            trim: Some(trim),
            track: None,
        },
        &mut CopySamples,
    )?;
    if !output.exists() {
        return Err(MediaError::OutputMissing(output.to_path_buf()));
    }
    Ok(MediaOutcome {
        output: output.to_path_buf(),
    })
}

/// Largest `ftyp` and `moov` a stream view reads: a `moov` holds every
/// track's sample tables, a few MiB for a long book.
pub const MAX_STREAM_VIEW_INPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Builds the single-stream view of the audio track whose `tkhd` id is
/// `track`, from `input` (a stored file's `ftyp` box followed by its
/// `moov` box), and writes the view's header to `output`.
///
/// # Returns
///
/// Where the view's media starts in the stored file and how many bytes
/// of it follow the header.
///
/// # Errors
///
/// [`MediaError::InputMissing`] when `input` does not exist; an I/O error
/// when it is over [`MAX_STREAM_VIEW_INPUT_BYTES`] or cannot be read or
/// written; an MP4 error when its boxes are malformed or hold no audio
/// track with that id.
pub fn stream_view(input: &Path, output: &Path, track: u32) -> Result<(u64, u64)> {
    use std::io::Read as _;
    if !input.exists() {
        return Err(MediaError::InputMissing(input.to_path_buf()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(input)?
        .take(MAX_STREAM_VIEW_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_STREAM_VIEW_INPUT_BYTES {
        return Err(MediaError::Io(std::io::Error::other(
            "the stream view's header boxes are too large",
        )));
    }
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let ftyp = bookclerk_mp4::TopLevelBox::parse(&bytes, 0, size)?;
    let ftyp_end = usize::try_from(ftyp.end())
        .map_err(|_| bookclerk_mp4::Mp4Error::container("ftyp too large"))?;
    let (ftyp_bytes, moov_bytes) = bytes.split_at(ftyp_end);
    let view = bookclerk_mp4::stream_view(ftyp_bytes, moov_bytes, track)?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, &view.header)?;
    Ok((view.source_start, view.source_len))
}

/// Copy the audio track whose `tkhd` id is `track` out of a progressive
/// MP4 into an M4B holding that stream alone, so a reader that takes one
/// stream (an MP3 or Opus encode) gets the one asked for.
///
/// # Errors
///
/// [`MediaError::InputMissing`] when `input` does not exist; an MP4 error
/// when it does not parse or holds no audio track with that id.
pub fn keep_stream(input: &Path, output: &Path, track: u32) -> Result<MediaOutcome> {
    if !input.exists() {
        return Err(MediaError::InputMissing(input.to_path_buf()));
    }
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    remux_progressive(
        input,
        output,
        &RemuxOptions {
            trim: None,
            track: Some(track),
        },
        &mut CopySamples,
    )?;
    if !output.exists() {
        return Err(MediaError::OutputMissing(output.to_path_buf()));
    }
    Ok(MediaOutcome {
        output: output.to_path_buf(),
    })
}
