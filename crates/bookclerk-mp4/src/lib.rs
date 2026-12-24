//! ISO-BMFF (MP4) container plumbing: read a progressive file, pick samples by
//! media time, and write a faststart `ftyp` + `moov` + `mdat` M4B in one pass.
//!
//! # No cryptography here
//!
//! [`remux_progressive`] streams payloads through a [`SampleTransform`], and the
//! only implementation this crate ships is [`CopySamples`]. A store that has to
//! turn its own ciphertext into plaintext keeps both the key and the cipher on
//! its side of that trait, inside its own plugin process.
//!
//! That split is why two very similar remuxers used to exist: the host needed
//! one for clear media and the Audible plugin needed one that could decrypt
//! mid-copy, and neither could take on the other's dependencies. The transform
//! hook removes the copy without moving the boundary — see `docs/server/media.md` for
//! why the boundary is where it is.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

pub mod boxutil;
mod brand;
pub mod edit;
/// [`Mp4Error`] and the crate [`Result`] alias.
mod error;
#[cfg(feature = "fixtures")]
pub mod fixture;
mod fs_path;
mod in_place;
mod parser;
mod patch;
mod read;
mod remux;
mod samples;
mod view;

pub use brand::{
    brand_durations_from_chapter_info, brand_trim_range, rebase_chapters_after_brand_trim,
    runtime_length_ms_from_chapter_info, BrandDurations,
};
pub use error::{Mp4Error, Result};
pub use parser::{
    extract_mp4a_config, parse_mp4, sample_entry_bytes, track_duration_ms, AudioTrack,
    ChapterTrack, Mp4File, Mp4aConfig, SampleEntryKind, MAX_AUDIO_TRACKS, MAX_CHAPTER_SAMPLES,
    MAX_CHAPTER_SAMPLE_BYTES,
};
pub use patch::{
    pad_moov_to, read_moov, shift_chunk_offsets, strip_trailing_free, top_level_boxes,
    write_moov_in_place, MoovLocation, RESERVED_MOOV_SLACK,
};
pub use read::SampleReader;
pub use remux::{
    remux_progressive, remux_progressive_in_place, write_progressive_m4b,
    write_progressive_m4b_in_place, CopySamples, ProgressiveWriteInput, RemuxOptions,
    SampleTransform, TrimRange,
};
pub use samples::{build_samples, select_samples_by_ms, ChunkMapEntry, SampleInfo};
pub use view::{stream_view, StreamView, TopLevelBox, MAX_TOP_LEVEL_BOXES, TOP_LEVEL_HEADER_BYTES};
