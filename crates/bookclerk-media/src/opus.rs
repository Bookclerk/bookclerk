//! Settings of an Opus copy.

use serde::{Deserialize, Serialize};

/// Lowest bitrate an Opus copy is encoded at, in kbit/s.
pub const MIN_OPUS_KBPS: u16 = 6;

/// Highest bitrate an Opus copy is encoded at, in kbit/s (per stream; the
/// Opus limit for stereo).
pub const MAX_OPUS_KBPS: u16 = 510;

/// How an Opus copy is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpusEncodeOptions {
    /// Target bitrate in kbit/s, between [`MIN_OPUS_KBPS`] and
    /// [`MAX_OPUS_KBPS`] (others are clamped). Opus encodes in variable
    /// bitrate around it.
    pub bitrate_kbps: u16,
    /// Mix down to one channel.
    pub mono: bool,
}
