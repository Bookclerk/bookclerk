//! Media work a host asks for: packaging, remuxing, metadata fix-up, encoding
//! and decoding, run in confined worker processes.
//!
//! # Audience
//!
//! Host acquire / media-worker code. Store plugins may call helpers that are
//! re-exported here, but DRM (Adrm / CENC) stays in those plugins. The
//! ISO-BMFF reading and writing underneath is [`bookclerk_mp4`], which both this
//! crate and those plugins share; the keys and ciphers stay with the plugin.
//!
//! Style: `docs/contributing/code-documentation.md`. Product narrative: `docs/server/media.md`.
//!
//! # Where the work runs
//!
//! The async entry points in this module do not decode anything themselves.
//! They build a [`MediaJob`] and hand it to a [`MediaPool`], which runs it in a
//! short-lived child process confined to the paths that job declared. Hosts
//! install the pool once at startup with [`init_pool`]; anything that skips
//! that gets a default pool, which still isolates as long as the worker binary
//! is installed alongside the host.
//!
//! The codecs themselves are in `bookclerk-codecs`, which only the worker
//! links, so no host binary carries them.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

mod adopt;
mod archive;
pub mod capabilities;
mod chapter_align;
mod cover_worker;
/// Media-worker error types (`MediaError`) for remux, encode, and pool failures.
mod error;
mod job;
mod metadata;
mod opus;
mod package_m4b;
/// Decoded samples for a player, from a confined worker.
mod pcm_stream;
pub mod pcm_wire;
mod pool;
mod probe;
mod reply;
pub mod sample;
mod sample_mp4;
mod stream_view;
mod tag_worker;
mod worker_pipe;

pub use archive::{check_report as check_archive_report, extract_archive};
pub use bookclerk_cover::{CoverSet, CoverSize, CoverSizes, Rendition};
/// The trim window of [`remux_trimmed_async`]. The parser itself is not
/// re-exported: a file nobody vouches for is parsed in the worker.
pub use bookclerk_mp4::TrimRange;
pub use bookclerk_mp4::{
    brand_durations_from_chapter_info, brand_trim_range, rebase_chapters_after_brand_trim,
    runtime_length_ms_from_chapter_info, BrandDurations,
};
pub use bookclerk_tags::{ByteSpan, TagRecord};
pub use chapter_align::{scale_chapters_to_duration, ChapterAlignOptions};
pub use cover_worker::{COVER_THREADS_ENV, COVER_WORKER_ARG};
pub use error::{MediaError, Result};
pub use job::{MediaJob, MediaJobOutput, MediaJobReply};
pub use metadata::{bookclerk_tool_tag, fixup_audiobook, FixupRequest, BOOKCLERK_TOOL_NAME};
pub use opus::{OpusEncodeOptions, MAX_OPUS_KBPS, MIN_OPUS_KBPS};
pub use package_m4b::{package_m4b_from_mp3, PackageM4bRequest, PackagedM4b};
pub use pcm_stream::{EncodedSample, PcmStream, SampleStream, MAX_SAMPLE_BYTES, SAMPLE_TIMEOUT};
pub use pcm_wire::{PcmHeader, MAX_SAMPLE_RATE_HZ, PCM_WORKER_ARG};
pub use pool::{
    init_pool, init_pool_from_config, pool, replace_pool, Confinement, JobRunner, MediaPool,
    MediaPoolConfig, JAIL_BIN_ENV, JAIL_BIN_NAME, WORKER_BIN_ENV, WORKER_BIN_NAME,
    WORKER_ENFORCEMENT_ENV,
};
pub use probe::{AudioProbe, FileRange};
pub use reply::{parse_reply, ReplyError, ReplyRules, MAX_MESSAGE_CHARS, MAX_REPLY_BYTES};
pub use sample::{source_bitrate, SampleCodec, SampleEncoding, SampleLayout};
pub use stream_view::{header_boxes, ViewRange, MAX_STREAM_VIEW_INPUT_BYTES};
pub use tag_worker::{RangeSource, TAG_WORKER_ARG};

use std::path::{Path, PathBuf};

/// Outcome of a successful media operation.
#[derive(Debug, Clone)]
pub struct MediaOutcome {
    /// Absolute path of the written media file.
    pub output: PathBuf,
}

/// Re-encode audio to MP3 via Symphonia + LAME (classic Libation `DecryptToLossy`).
///
/// Runs in a confined media worker; see the module documentation.
///
/// # Errors
///
/// Returns [`MediaError::InputMissing`] when `input` does not exist, and
/// propagates encode and worker failures otherwise.
pub async fn encode_to_mp3(
    input: &Path,
    output: &Path,
    lame: &bookclerk_config::LameConfig,
    max_sample_rate: Option<u32>,
    max_output_bytes: Option<u64>,
) -> Result<MediaOutcome> {
    if !input.exists() {
        return Err(MediaError::InputMissing(input.to_path_buf()));
    }
    let output = output.to_path_buf();
    // Bound rather than used inline: holding the handle for the whole job is
    // what lets a config reload swap the pool without disturbing this one.
    let pool = pool();
    pool.run(MediaJob::EncodeMp3 {
        input: input.to_path_buf(),
        output: output.clone(),
        lame: Box::new(lame.clone()),
        max_sample_rate,
        max_output_bytes,
    })
    .await?;
    if !output.exists() {
        return Err(MediaError::OutputMissing(output));
    }
    Ok(MediaOutcome { output })
}

/// Encode audio to Ogg Opus via Symphonia + kodecs-opus.
///
/// Runs in a confined media worker; see the module documentation.
///
/// # Errors
///
/// Returns [`MediaError::InputMissing`] when `input` does not exist, and
/// propagates encode and worker failures otherwise.
pub async fn encode_to_opus(
    input: &Path,
    output: &Path,
    options: OpusEncodeOptions,
    max_output_bytes: Option<u64>,
) -> Result<MediaOutcome> {
    if !input.exists() {
        return Err(MediaError::InputMissing(input.to_path_buf()));
    }
    let output = output.to_path_buf();
    let pool = pool();
    pool.run(MediaJob::EncodeOpus {
        input: input.to_path_buf(),
        output: output.clone(),
        options,
        max_output_bytes,
    })
    .await?;
    if !output.exists() {
        return Err(MediaError::OutputMissing(output));
    }
    Ok(MediaOutcome { output })
}

/// Copy/trim a progressive M4B/M4A into a new file (chapter split helper).
///
/// Runs in a confined media worker; see the module documentation.
///
/// # Errors
///
/// Returns [`MediaError::InputMissing`] when `input` does not exist, and
/// propagates remux and worker failures otherwise.
pub async fn remux_trimmed_async(
    input: &Path,
    output: &Path,
    trim: TrimRange,
) -> Result<MediaOutcome> {
    if !input.exists() {
        return Err(MediaError::InputMissing(input.to_path_buf()));
    }
    let output = output.to_path_buf();
    let pool = pool();
    pool.run(MediaJob::RemuxTrimmed {
        input: input.to_path_buf(),
        output: output.clone(),
        trim,
    })
    .await?;
    if !output.exists() {
        return Err(MediaError::OutputMissing(output));
    }
    Ok(MediaOutcome { output })
}

/// Snap chapter starts to spoken-title onsets by local waveform analysis.
///
/// Runs in a confined media worker; see the module documentation.
///
/// Analysis never fails the acquire: a decode problem leaves the original
/// chapter starts in place, matching the synchronous behaviour.
pub async fn align_chapter_starts_async(
    path: &Path,
    chapters: &[(String, u64)],
    options: ChapterAlignOptions,
) -> Vec<(String, u64)> {
    let job = MediaJob::AlignChapters {
        path: path.to_path_buf(),
        chapters: chapters.to_vec(),
        options,
    };
    let pool = pool();
    match pool.run(job).await {
        Ok(output) => output
            .chapters()
            .map(<[(String, u64)]>::to_vec)
            .unwrap_or_else(|| chapters.to_vec()),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "chapter align failed; keeping original chapter starts"
            );
            chapters.to_vec()
        }
    }
}

#[cfg(all(test, unix))]
mod adopt_tests;
