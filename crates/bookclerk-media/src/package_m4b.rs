//! Packaging ordered audio parts into one M4B, as a host asks for it.

use std::path::PathBuf;

use crate::error::{MediaError, Result};

/// Request to package ordered MP3 parts into one M4B.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PackageM4bRequest {
    /// Ordered MP3 chapter / part files.
    pub parts: Vec<PathBuf>,
    /// Destination `.m4b` path.
    pub output: PathBuf,
    /// Optional chapter titles (length may match `parts`).
    pub chapter_titles: Vec<String>,
    /// Keep Opus, FLAC, ALAC, E-AC-3 or AC-4 audio as it is inside the
    /// M4B instead of encoding it to AAC (`output.keep_codec_in_m4b`).
    /// Parts that cannot be kept together are encoded to AAC as usual.
    #[serde(default)]
    pub keep_codec: bool,
}

/// What packaging wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagedM4b {
    /// The M4B.
    pub output: PathBuf,
    /// One chapter per part, as `(title, start_ms)`.
    pub chapters: Vec<(String, u64)>,
    /// The audio track packaging read from a single part, by the id the
    /// part's container gives it (an MP4's `tkhd` id, a Matroska track
    /// number: the tag reader's `track_ref`). `None` for several parts, and
    /// for a track without a readable id.
    pub track: Option<u32>,
}

/// Decode/remux ordered parts → progressive M4B.
///
/// Clear AAC MP4/M4A/M4B parts are remuxed without re-encoding. MP3 parts are
/// decoded and encoded to AAC-LC via a streaming path.
///
/// Runs in a confined media worker; see the [crate] documentation.
///
/// # Errors
///
/// Returns [`MediaError::InputMissing`] when a part is missing, and propagates
/// packaging and worker failures otherwise.
pub async fn package_m4b_from_mp3(req: PackageM4bRequest) -> Result<PackagedM4b> {
    package_in(&crate::pool(), req).await
}

/// [`package_m4b_from_mp3`] in the given pool.
///
/// # Errors
///
/// As [`package_m4b_from_mp3`].
pub(crate) async fn package_in(
    pool: &crate::MediaPool,
    req: PackageM4bRequest,
) -> Result<PackagedM4b> {
    if req.parts.is_empty() {
        return Err(MediaError::Native(
            "package_m4b_from_mp3 requires at least one audio part".into(),
        ));
    }
    for part in &req.parts {
        if !part.exists() {
            return Err(MediaError::InputMissing(part.clone()));
        }
    }

    let output = req.output.clone();
    let done = pool
        .run(crate::MediaJob::PackageM4b {
            request: Box::new(req),
        })
        .await?;
    Ok(PackagedM4b {
        output,
        chapters: done.chapters().unwrap_or_default().to_vec(),
        track: done.packaged_track(),
    })
}
