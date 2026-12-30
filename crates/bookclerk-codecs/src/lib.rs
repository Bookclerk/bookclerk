//! The codecs and file writers that run inside `bookclerk-media-worker`.
//!
//! [`run`] carries out one [`MediaJob`] and [`serve_pcm`] decodes for a
//! player. Only the worker links this crate: the hosts depend on
//! `bookclerk-media`, which describes jobs and starts workers, and never on
//! this one. That keeps the C libraries that parse untrusted audio out of the
//! process that holds the keys, and keeps FDK AAC, whose licence the GPL does
//! not allow beside code under the GPL alone, out of every binary that holds
//! such code (`docs/contributing/licensing.md`). Host crates may use it as a
//! dev-dependency, to run jobs in a test's own process ([`in_process_pool`]).
//!
//! Style: `docs/contributing/code-documentation.md`. Product narrative:
//! `docs/server/media.md`.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

mod aac_enc;
mod aac_fdk;
mod ac3;
mod amr;
mod archive;
mod asf;
mod chapter_align;
mod chapters_mp4;
mod decode;
#[cfg(all(test, target_os = "linux"))]
mod fdk_comparison;
#[cfg(all(test, target_os = "linux"))]
mod ffmpeg_comparison;
#[cfg(test)]
mod fixtures;
mod karbon;
mod metadata;
mod moov;
mod mp3;
mod mux_aac;
mod mux_keep;
mod native;
#[cfg(all(test, target_os = "linux"))]
mod opus_comparison;
mod opus_dec;
mod opus_enc;
mod package_m4b;
mod pcm_worker;
mod resample;
mod run;
mod sample_enc;
mod vorbis_tags;

pub use chapter_align::align_chapter_starts;
#[doc(hidden)] // For the fuzz target and its replay test.
pub use chapters_mp4::{main_stream_has_chapters, write_audiobook_chapters};
pub use decode::{decode_pcm_bytes, decode_pcm_bytes_from, OutChannels, PcmFormat};
#[doc(hidden)] // For the fuzz target and its replay test.
pub use metadata::fixup_audiobook_sync;
pub use mp3::write_output_within_budget;
pub use mux_keep::package_keeping_codec;
pub use native::remux_trimmed;
pub use opus_enc::encode_to_opus_native;
pub use package_m4b::package_m4b_from_pcm;
pub use pcm_worker::serve_pcm;
pub use run::run;

#[cfg(doc)]
use bookclerk_media::MediaJob;

/// A pool that runs every job on a blocking thread of this process, for
/// tests that have no worker binary to start.
#[must_use]
pub fn in_process_pool() -> bookclerk_media::MediaPool {
    bookclerk_media::MediaPool::in_process(run)
}
