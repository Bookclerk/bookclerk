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
