//! Settings of chapter alignment, and scaling chapters to a duration.
//!
//! The alignment itself decodes audio, so it runs in the media worker
//! ([`crate::MediaJob::AlignChapters`]).

/// Tunables for silence / speech-onset chapter snapping.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ChapterAlignOptions {
    /// Search window on each side of the expected chapter start.
    pub window_ms: u64,
    /// Minimum contiguous quiet frames before a speech onset counts.
    pub min_silence_ms: u64,
    /// RMS frame size used for energy analysis.
    pub frame_ms: u64,
    /// Absolute speech-band RMS floor (s16) treated as quiet.
    pub silence_rms_floor: f32,
    /// Fraction of window median speech-band RMS used as the quiet threshold.
    pub silence_rms_ratio: f32,
    /// Maximum ms to place the marker before the spoken-title onset. The
    /// marker stops earlier when walking back would hit prior vocal energy.
    pub max_lead_in_ms: u64,
    /// Bandpass low cutoff for vocal detection (Hz).
    pub vocal_low_hz: f32,
    /// Bandpass high cutoff for vocal detection (Hz).
    pub vocal_high_hz: f32,
}

impl Default for ChapterAlignOptions {
    fn default() -> Self {
        Self {
            window_ms: 5_000,
            min_silence_ms: 80,
            frame_ms: 20,
            silence_rms_floor: 200.0,
            silence_rms_ratio: 0.35,
            max_lead_in_ms: 2_000,
            // Telephone/speech formant band — rejects bass beds and bright FX
            // better than broadband RMS (GraphicAudio-style scores).
            vocal_low_hz: 300.0,
            vocal_high_hz: 3_400.0,
        }
    }
}

/// Scale rebased chapter starts so they span the probed plain-audio duration.
///
/// When Audible content duration (`runtime - intro - outro`) differs from the
/// plain file, apply a uniform scale. No-ops when either duration is missing or
/// the relative delta is tiny.
#[must_use]
pub fn scale_chapters_to_duration(
    chapters: &[(String, u64)],
    content_duration_ms: Option<u64>,
    plain_duration_ms: Option<u64>,
) -> Vec<(String, u64)> {
    let (Some(content), Some(plain)) = (content_duration_ms, plain_duration_ms) else {
        return chapters.to_vec();
    };
    if content == 0 || plain == 0 || content == plain {
        return chapters.to_vec();
    }
    let delta = content.abs_diff(plain);
    // Ignore sub-250ms measurement noise.
    if delta < 250 {
        return chapters.to_vec();
    }
    let scale = plain as f64 / content as f64;
    // Guard against pathological mismatches (wrong title / bad runtime).
    if !(0.98..=1.02).contains(&scale) {
        tracing::debug!(
            content_duration_ms = content,
            plain_duration_ms = plain,
            scale,
            "skipping chapter duration scale; ratio outside ±2%"
        );
        return chapters.to_vec();
    }
    tracing::info!(
        content_duration_ms = content,
        plain_duration_ms = plain,
        scale,
        "scaling chapter starts to plain-audio duration"
    );
    chapters
        .iter()
        .map(|(title, start)| {
            let scaled = ((*start as f64) * scale).round().max(0.0) as u64;
            let clamped = scaled.min(plain.saturating_sub(1));
            (title.clone(), if *start == 0 { 0 } else { clamped })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_when_plain_shorter() {
        // ~1% shorter plain duration (within the ±2% safety guard).
        let chapters = vec![
            ("A".into(), 0u64),
            ("B".into(), 1_000_000),
            ("C".into(), 2_000_000),
        ];
        let out = scale_chapters_to_duration(&chapters, Some(2_000_000), Some(1_980_000));
        assert_eq!(out[0].1, 0);
        assert_eq!(out[1].1, 990_000);
        assert_eq!(out[2].1, 1_980_000 - 1);
    }
}
