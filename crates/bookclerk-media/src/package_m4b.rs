//! Package ordered audio chapter files into a single progressive M4B (AAC-LC).
//!
//! - Clear AAC in MP4/M4A/M4B parts are **losslessly remuxed** (sample copy; no
//!   decode/re-encode) — the fast path for Chirp and similar sources.
//! - MP3 (and other decode-only) parts stream through Symphonia → a small PCM
//!   staging buffer → fdk-aac, and each access unit goes straight into the M4B
//!   being written, so the full book is never held in memory or staged on disk.
//!   This is typically much faster than realtime playback for a single encode
//!   pass.

use std::path::{Path, PathBuf};

use fdk_aac::enc::{AudioObjectType, BitRate, ChannelMode, Encoder, EncoderParams, Transport};
use tempfile::NamedTempFile;

use crate::decode::{open_audio_file, OutChannels};
use crate::error::{MediaError, Result};
use bookclerk_mp4::{extract_mp4a_config, parse_mp4, SampleEntryKind, SampleReader};

use crate::mux_aac::AacM4bWriter;
use crate::MediaOutcome;

/// Open a scratch file in the directory `output` will be written to.
///
/// Not the system temp directory: packaging runs in a confined worker whose
/// write allowlist is exactly the job's output directory (see
/// `MediaJob::write_dirs`), so `$TMPDIR` is denied and every book would fail to
/// package. Staging beside the destination is also what makes the eventual
/// rename cheap, since scratch and output share a filesystem.
///
/// The handle deletes itself on drop, including on the error paths below.
pub(crate) fn scratch_beside(output: &Path) -> Result<NamedTempFile> {
    let dir = match output.parent() {
        // A bare relative filename has an empty parent, which is the cwd.
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    NamedTempFile::new_in(dir).map_err(|err| {
        MediaError::Native(format!("create scratch file in {}: {err}", dir.display()))
    })
}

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

    let pool = crate::pool();
    let output = pool
        .run(crate::MediaJob::PackageM4b {
            request: Box::new(req),
        })
        .await?;
    let chapters = output.chapters().unwrap_or_default().to_vec();
    let track = output.packaged_track();
    let path = output
        .output()
        .ok_or_else(|| MediaError::Native("m4b package returned no output path".into()))?
        .to_path_buf();
    Ok(PackagedM4b {
        output: path,
        chapters,
        track,
    })
}

/// Encode interleaved PCM to AAC-LC and mux an M4B (test / internal helper).
///
/// Feeds PCM in bounded chunks so callers with large buffers still do not
/// duplicate the full stream as AAC access units in memory.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn package_m4b_from_pcm(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    output: &Path,
    chapter_boundaries_ms: &[(String, u64)],
) -> Result<(MediaOutcome, Vec<(String, u64)>)> {
    let bitrate = if channels == 1 { 64_000 } else { 96_000 };
    package_m4b_from_pcm_at(
        pcm,
        sample_rate,
        channels,
        bitrate,
        output,
        chapter_boundaries_ms,
    )
}

/// Encode interleaved PCM at `bitrate_bps` and mux an M4B.
///
/// Used to build a low-bitrate AAC source for expansion tests. The public
/// helper keeps the speech defaults (64 kbps mono / 96 kbps stereo).
///
/// # Errors
///
/// Returns an error when the encoder or muxer fails.
#[cfg(test)]
pub(crate) fn package_m4b_from_pcm_cbr(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    bitrate_bps: u32,
    output: &Path,
    chapter_boundaries_ms: &[(String, u64)],
) -> Result<(MediaOutcome, Vec<(String, u64)>)> {
    package_m4b_from_pcm_at(
        pcm,
        sample_rate,
        channels,
        bitrate_bps,
        output,
        chapter_boundaries_ms,
    )
}

/// Encodes interleaved PCM as HE-AAC (`v2` adds parametric stereo) at
/// `bitrate_bps` and muxes an M4B, the way FDK signals it by default
/// (implicitly: the container states the half-rate AAC-LC core). Builds
/// sources for the HE-AAC decode tests and fuzz seeds.
///
/// # Errors
///
/// Returns an error when the encoder or muxer fails.
#[cfg(test)]
pub(crate) fn package_he_aac_m4b_from_pcm(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    bitrate_bps: u32,
    v2: bool,
    output: &Path,
) -> Result<()> {
    let object_type = if v2 {
        AudioObjectType::Mpeg4HeAacV2
    } else {
        AudioObjectType::Mpeg4HeAac
    };
    let mut session = StreamingAacSession::new_with_object_type(
        sample_rate,
        channels,
        bitrate_bps,
        output,
        object_type,
    )?;
    let stride = sample_rate.max(1) as usize * usize::from(channels);
    for chunk in pcm.chunks(stride) {
        session.push_pcm(chunk)?;
    }
    session.finish()
}

/// Shared PCM-to-M4B body for the speech default and an explicit CBR.
fn package_m4b_from_pcm_at(
    pcm: &[i16],
    sample_rate: u32,
    channels: u16,
    bitrate_bps: u32,
    output: &Path,
    chapter_boundaries_ms: &[(String, u64)],
) -> Result<(MediaOutcome, Vec<(String, u64)>)> {
    if pcm.is_empty() {
        return Err(MediaError::Native("PCM is empty".into()));
    }
    if sample_rate == 0 || channels == 0 || bitrate_bps == 0 {
        return Err(MediaError::Native(
            "sample_rate, channels, and bitrate must be non-zero".into(),
        ));
    }
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut session = StreamingAacSession::new(sample_rate, channels, bitrate_bps, output)?;
    // Feed in ~1s chunks so even large test buffers encode without holding AUs.
    let chunk_frames = sample_rate.max(1) as usize;
    let stride = chunk_frames * usize::from(channels);
    for chunk in pcm.chunks(stride) {
        session.push_pcm(chunk)?;
    }
    session.finish()?;

    let chapters = if chapter_boundaries_ms.is_empty() {
        vec![("Chapter 1".into(), 0u64)]
    } else {
        chapter_boundaries_ms.to_vec()
    };

    Ok((
        MediaOutcome {
            output: output.to_path_buf(),
        },
        chapters,
    ))
}

/// Remuxes AAC MP4 parts losslessly, otherwise transcodes through fdk-aac.
pub(crate) fn package_m4b_from_parts_native(req: &PackageM4bRequest) -> Result<PackagedM4b> {
    // Each way of packaging picks the audio track its own way, so each says
    // which one it read.
    let packaged = |chapters, track| PackagedM4b {
        output: req.output.clone(),
        chapters,
        track,
    };
    let single = match req.parts.as_slice() {
        [part] => Some(part.as_path()),
        _ => None,
    };
    if req.parts.iter().all(|p| is_clear_aac_mp4_part(p)) {
        let (_, chapters) = package_m4b_remux_aac_parts(req)?;
        let track = single.and_then(|part| parse_mp4(part).ok()?.audio.track_id);
        return Ok(packaged(chapters, track));
    }
    if req.keep_codec {
        tracing::info!(
            parts = req.parts.len(),
            output = %req.output.display(),
            "package m4b keeping the source codec"
        );
        if let Some(chapters) =
            crate::mux_keep::package_keeping_codec(&req.parts, &req.output, &req.chapter_titles)?
        {
            let track = single.and_then(crate::mux_keep::kept_track);
            return Ok(packaged(chapters, track));
        }
    }
    let (_, chapters) = package_m4b_transcode_parts(req)?;
    let track = single
        .and_then(|part| open_audio_file(part, false).ok())
        .map(|opened| opened.track_id);
    Ok(packaged(chapters, track))
}

/// True when the part is an MP4 whose audio track is clear AAC (`mp4a`),
/// which can be remuxed without decoding. Decided by parsing the file, not
/// by its name: an `.m4a` holding ALAC (or Opus, FLAC, encrypted audio) is
/// transcoded instead.
fn is_clear_aac_mp4_part(path: &Path) -> bool {
    parse_mp4(path).is_ok_and(|mp4| mp4.audio.sample_entry_kind == SampleEntryKind::Mp4a)
}

/// Losslessly concatenate clear AAC MP4/M4A parts into one progressive M4B.
fn package_m4b_remux_aac_parts(
    req: &PackageM4bRequest,
) -> Result<(MediaOutcome, Vec<(String, u64)>)> {
    tracing::info!(
        parts = req.parts.len(),
        output = %req.output.display(),
        "package m4b from aac parts (lossless remux)"
    );

    let mut chapter_starts_ms: Vec<u64> = Vec::with_capacity(req.parts.len());
    let mut cumulative_ticks: u64 = 0;
    let mut config = None;
    let mut timescale = 0u32;
    let mut writer: Option<AacM4bWriter> = None;
    let mut sample_buf = Vec::new();

    for part in &req.parts {
        let mp4 = parse_mp4(part)?;
        if mp4.audio.sample_entry_kind != SampleEntryKind::Mp4a {
            return Err(MediaError::Native(format!(
                "part {} is not clear AAC (mp4a); found {:?}",
                part.display(),
                mp4.audio.sample_entry_kind
            )));
        }
        let part_cfg = extract_mp4a_config(&mp4)?;
        match &config {
            None => {
                timescale = mp4.audio.timescale.max(1);
                config = Some(part_cfg);
            }
            Some(prev) => {
                if prev.sample_rate != part_cfg.sample_rate
                    || prev.channels != part_cfg.channels
                    || prev.asc != part_cfg.asc
                {
                    return Err(MediaError::Native(format!(
                        "AAC parts have mismatched decoder config ({} vs {})",
                        part.display(),
                        req.parts[0].display()
                    )));
                }
                if mp4.audio.timescale != timescale {
                    return Err(MediaError::Native(format!(
                        "AAC parts have mismatched timescale ({timescale} vs {})",
                        mp4.audio.timescale
                    )));
                }
            }
        }

        let start_ms = if timescale == 0 {
            0
        } else {
            cumulative_ticks.saturating_mul(1000) / u64::from(timescale)
        };
        chapter_starts_ms.push(start_ms);

        if mp4.audio.samples.is_empty() {
            return Err(MediaError::Native(format!(
                "part {} has no AAC samples",
                part.display()
            )));
        }

        let config = config.as_ref().expect("config set above");
        let out = match &mut writer {
            Some(writer) => writer,
            slot => slot.insert(AacM4bWriter::create(
                &req.output,
                config.sample_rate,
                config.channels,
                &config.asc,
            )?),
        };

        let mut input = SampleReader::open(part).map_err(|err| {
            MediaError::Native(format!("open AAC part {}: {err}", part.display()))
        })?;
        for sample in &mp4.audio.samples {
            input
                .read_sample(sample.offset, sample.size as usize, &mut sample_buf)
                .map_err(|err| {
                    MediaError::Native(format!(
                        "read AAC sample at offset {} in {}: {err}",
                        sample.offset,
                        part.display()
                    ))
                })?;
            out.push(&sample_buf, sample.duration.max(1))?;
            cumulative_ticks = cumulative_ticks.saturating_add(u64::from(sample.duration));
        }
    }

    writer
        .ok_or_else(|| MediaError::Native("no AAC samples to remux".into()))?
        .finish()?;

    let chapters: Vec<(String, u64)> = chapter_starts_ms
        .into_iter()
        .enumerate()
        .map(|(i, start_ms)| {
            let title = req
                .chapter_titles
                .get(i)
                .cloned()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("Chapter {}", i + 1));
            (title, start_ms)
        })
        .collect();

    if !req.output.exists() {
        return Err(MediaError::OutputMissing(req.output.clone()));
    }

    Ok((
        MediaOutcome {
            output: req.output.clone(),
        },
        chapters,
    ))
}

/// Decodes each part to PCM and encodes a progressive AAC M4B via fdk-aac.
fn package_m4b_transcode_parts(
    req: &PackageM4bRequest,
) -> Result<(MediaOutcome, Vec<(String, u64)>)> {
    tracing::info!(
        parts = req.parts.len(),
        output = %req.output.display(),
        "package m4b from mp3 (streaming symphonia + fdk-aac)"
    );

    let mut sample_rate: Option<u32> = None;
    let mut channels: Option<u16> = None;
    let mut chapter_starts_ms: Vec<u64> = Vec::with_capacity(req.parts.len());
    let mut cumulative_frames: u64 = 0;
    let mut session: Option<StreamingAacSession> = None;
    let mut decoded_any = false;

    for part in &req.parts {
        let start_ms = match (sample_rate, channels) {
            (Some(rate), Some(_)) if rate > 0 => {
                cumulative_frames.saturating_mul(1000) / u64::from(rate)
            }
            _ => 0,
        };
        chapter_starts_ms.push(start_ms);

        decode_audio_file_streaming(part, |rate, ch, pcm_chunk| {
            match sample_rate {
                None => sample_rate = Some(rate),
                Some(prev) if prev != rate => {
                    return Err(MediaError::Native(format!(
                        "MP3 parts have mismatched sample rates ({prev} vs {rate})"
                    )));
                }
                _ => {}
            }
            match channels {
                None => channels = Some(ch),
                Some(prev) if prev != ch => {
                    return Err(MediaError::Native(format!(
                        "MP3 parts have mismatched channel counts ({prev} vs {ch})"
                    )));
                }
                _ => {}
            }

            if session.is_none() {
                let bitrate = if ch == 1 { 64_000 } else { 96_000 };
                session = Some(StreamingAacSession::new(rate, ch, bitrate, &req.output)?);
            }
            let sess = session.as_mut().expect("session just initialized");
            let frames = (pcm_chunk.len() as u64) / u64::from(ch.max(1));
            cumulative_frames = cumulative_frames.saturating_add(frames);
            decoded_any = true;
            sess.push_pcm(pcm_chunk)
        })?;
    }

    if !decoded_any {
        return Err(MediaError::Native("decoded no PCM from input parts".into()));
    }

    session
        .ok_or_else(|| MediaError::Native("AAC encoder was never initialized".into()))?
        .finish()?;

    let chapters: Vec<(String, u64)> = chapter_starts_ms
        .into_iter()
        .enumerate()
        .map(|(i, start_ms)| {
            let title = req
                .chapter_titles
                .get(i)
                .cloned()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("Chapter {}", i + 1));
            (title, start_ms)
        })
        .collect();

    if !req.output.exists() {
        return Err(MediaError::OutputMissing(req.output.clone()));
    }

    Ok((
        MediaOutcome {
            output: req.output.clone(),
        },
        chapters,
    ))
}

/// Streaming fdk-aac session: bounded PCM staging, access units written straight
/// into the M4B being built.
struct StreamingAacSession {
    /// Channel count of PCM fed via [`Self::push_pcm`].
    pcm_channels: u16,
    /// fdk-aac encoder writing raw AAC access units.
    encoder: Encoder,
    /// Encoder frame length in samples per channel.
    frame_length: u32,
    /// Interleaved samples required for one encoder frame.
    samples_per_frame: usize,
    /// Encoder input channel count (may differ from PCM after up/downmix).
    out_channels: usize,
    /// Interleaved PCM awaiting encode (encoder input channel layout).
    staging: Vec<i16>,
    /// Scratch buffer sized to the encoder's max access-unit bytes.
    out_buf: Vec<u8>,
    /// Progressive M4B writer that receives each encoded access unit.
    out: AacM4bWriter,
}

impl StreamingAacSession {
    /// `output` is the M4B, and the encoder writes each access unit into it as
    /// it comes out.
    fn new(sample_rate: u32, pcm_channels: u16, bitrate_bps: u32, output: &Path) -> Result<Self> {
        Self::new_with_object_type(
            sample_rate,
            pcm_channels,
            bitrate_bps,
            output,
            AudioObjectType::Mpeg4LowComplexity,
        )
    }

    /// [`Self::new`] for an explicit AAC object type (HE-AAC test sources).
    fn new_with_object_type(
        sample_rate: u32,
        pcm_channels: u16,
        bitrate_bps: u32,
        output: &Path,
        audio_object_type: AudioObjectType,
    ) -> Result<Self> {
        let channel_mode = match pcm_channels {
            1 => ChannelMode::Mono,
            _ => ChannelMode::Stereo,
        };

        let encoder = Encoder::new(EncoderParams {
            bit_rate: BitRate::Cbr(bitrate_bps),
            sample_rate,
            transport: Transport::Raw,
            channels: channel_mode,
            audio_object_type,
        })
        .map_err(|err| MediaError::Native(format!("fdk-aac init failed: {err}")))?;

        let info = encoder
            .info()
            .map_err(|err| MediaError::Native(format!("fdk-aac info failed: {err}")))?;
        let frame_length = info.frameLength.max(1);
        let out_channels = info.inputChannels.max(1) as usize;
        let samples_per_frame = frame_length as usize * out_channels;
        let asc = info.confBuf[..info.confSize as usize].to_vec();
        if asc.is_empty() {
            return Err(MediaError::Native(
                "fdk-aac returned empty AudioSpecificConfig".into(),
            ));
        }

        Ok(Self {
            pcm_channels,
            encoder,
            frame_length,
            samples_per_frame,
            out_channels,
            staging: Vec::with_capacity(samples_per_frame * 4),
            out_buf: vec![0u8; info.maxOutBufBytes.max(2048) as usize],
            out: AacM4bWriter::create(output, sample_rate, pcm_channels, &asc)?,
        })
    }

    /// Stages converted PCM and encodes every full encoder frame.
    fn push_pcm(&mut self, pcm: &[i16]) -> Result<()> {
        if pcm.is_empty() {
            return Ok(());
        }
        self.append_converted(pcm);
        self.encode_full_frames()
    }

    /// Zero-pads a partial frame, encodes the remainder, and finishes the M4B.
    fn finish(mut self) -> Result<()> {
        // Pad to a whole number of encoder frames so we never need EOF flush.
        let rem = self.staging.len() % self.samples_per_frame;
        if rem != 0 {
            self.staging
                .resize(self.staging.len() + (self.samples_per_frame - rem), 0);
        }
        self.encode_full_frames()?;

        if self.out.samples() == 0 {
            return Err(MediaError::Native(
                "fdk-aac produced no AAC access units".into(),
            ));
        }
        self.out.finish()
    }

    /// Up/downmixes PCM to the encoder channel layout before staging.
    fn append_converted(&mut self, pcm: &[i16]) {
        match (self.pcm_channels, self.out_channels) {
            (1, 2) => {
                self.staging.reserve(pcm.len() * 2);
                for &s in pcm {
                    self.staging.push(s);
                    self.staging.push(s);
                }
            }
            (2, 1) => {
                self.staging.reserve(pcm.len() / 2);
                for sample in pcm.iter().step_by(2) {
                    self.staging.push(*sample);
                }
            }
            _ => {
                self.staging.extend_from_slice(pcm);
            }
        }
    }

    /// Encodes complete frames from `staging` until fewer than one frame remain.
    fn encode_full_frames(&mut self) -> Result<()> {
        while self.staging.len() >= self.samples_per_frame {
            let enc = self
                .encoder
                .encode(&self.staging[..self.samples_per_frame], &mut self.out_buf)
                .map_err(|err| MediaError::Native(format!("fdk-aac encode failed: {err}")))?;
            if enc.input_consumed == 0 {
                // Avoid infinite loop if encoder stalls.
                break;
            }
            self.staging.drain(..enc.input_consumed);
            if enc.output_size > 0 {
                self.out
                    .push(&self.out_buf[..enc.output_size], self.frame_length)?;
            }
        }
        Ok(())
    }
}

/// Decode one audio file, invoking `on_pcm` with interleaved i16 chunks.
///
/// Only one decoded packet's PCM is staged at a time (plus the encoder's small buffer).
fn decode_audio_file_streaming<F>(input: &Path, mut on_pcm: F) -> Result<()>
where
    F: FnMut(u32, u16, &[i16]) -> Result<()>,
{
    let mut opened = open_audio_file(input, false)?;
    let format = opened.pcm_format(OutChannels::SourceUpToStereo);
    let decoded_any = opened.decode_each(OutChannels::SourceUpToStereo, |pcm| {
        on_pcm(format.sample_rate, format.channels, pcm)
    })?;
    if !decoded_any {
        return Err(MediaError::Native(format!(
            "decoded no PCM from {}",
            input.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_mp4::{parse_mp4, track_duration_ms};

    #[test]
    fn package_silent_pcm_to_m4b() {
        let sample_rate = 44_100u32;
        let channels = 2u16;
        // ~0.25 s of silence.
        let frames = sample_rate / 4;
        let pcm = vec![0i16; (frames * u32::from(channels)) as usize];
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("silent.m4b");

        let (outcome, chapters) = package_m4b_from_pcm(
            &pcm,
            sample_rate,
            channels,
            &out,
            &[("Part 1".into(), 0), ("Part 2".into(), 100)],
        )
        .unwrap();

        assert_eq!(outcome.output, out);
        assert!(out.exists());
        assert!(out.metadata().unwrap().len() > 100);
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].0, "Part 1");

        let mp4 = parse_mp4(&out).unwrap();
        assert!(!mp4.audio.samples.is_empty());
        assert_eq!(mp4.audio.timescale, sample_rate);
    }

    #[test]
    fn package_two_tone_parts_as_chapters() {
        let sample_rate = 24_000u32;
        let channels = 1u16;
        let frames_a = sample_rate / 5; // 200 ms
        let frames_b = sample_rate / 5;
        let mut pcm = Vec::new();
        for i in 0..frames_a {
            let t = i as f32 / sample_rate as f32;
            let s = (2.0 * std::f32::consts::PI * 440.0 * t).sin();
            pcm.push((s * 0.2 * f32::from(i16::MAX)) as i16);
        }
        let boundary_ms = u64::from(frames_a) * 1000 / u64::from(sample_rate);
        for i in 0..frames_b {
            let t = i as f32 / sample_rate as f32;
            let s = (2.0 * std::f32::consts::PI * 660.0 * t).sin();
            pcm.push((s * 0.2 * f32::from(i16::MAX)) as i16);
        }

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("tone.m4b");
        let (_outcome, chapters) = package_m4b_from_pcm(
            &pcm,
            sample_rate,
            channels,
            &out,
            &[("A".into(), 0), ("B".into(), boundary_ms)],
        )
        .unwrap();

        assert_eq!(chapters[1].1, boundary_ms);
        let mp4 = parse_mp4(&out).unwrap();
        assert!(mp4.audio.samples.len() >= 2);
    }

    /// The encoder writes each access unit into the M4B as it comes out, so the
    /// only thing left over at the end is the file itself.
    #[test]
    fn a_streaming_encode_leaves_no_scratch_behind() {
        let sample_rate = 16_000u32;
        let channels = 1u16;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("stream.m4b");
        let mut session = StreamingAacSession::new(sample_rate, channels, 64_000, &out).unwrap();
        // ~2 seconds of silence, pushed in small packets.
        let packet = vec![0i16; 256];
        for _ in 0..(sample_rate as usize * 2 / 256) {
            session.push_pcm(&packet).unwrap();
        }
        session.finish().unwrap();

        let mp4 = parse_mp4(&out).unwrap();
        assert!(!mp4.audio.samples.is_empty());
        let left_over: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| *path != out)
            .collect();
        assert!(left_over.is_empty(), "encode left {left_over:?} on disk");
    }

    /// `mdat` declares its length before the media arrives, so the placeholder
    /// has to end up holding the length that was actually written.
    #[test]
    fn the_patched_mdat_length_matches_the_media_written() {
        let sample_rate = 22_050u32;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("patched.m4b");
        let mut session = StreamingAacSession::new(sample_rate, 2, 96_000, &out).unwrap();
        session
            .push_pcm(&vec![0i16; (sample_rate as usize) * 2])
            .unwrap();
        session.finish().unwrap();

        let mp4 = parse_mp4(&out).unwrap();
        let media: u64 = mp4.audio.samples.iter().map(|s| u64::from(s.size)).sum();
        let last = mp4
            .audio
            .samples
            .last()
            .expect("the encode produced samples");

        let data = std::fs::read(&out).unwrap();
        let mdat = data
            .windows(4)
            .position(|w| w == b"mdat")
            .expect("mdat header");
        // The extended-size form: `1`, the type, then the real length.
        assert_eq!(
            u32::from_be_bytes(data[mdat - 4..mdat].try_into().unwrap()),
            1
        );
        let declared = u64::from_be_bytes(data[mdat + 4..mdat + 12].try_into().unwrap());
        assert_eq!(
            declared,
            16 + media,
            "the placeholder was not patched to the media it holds"
        );
        assert_eq!(
            (mdat as u64 - 4) + declared,
            last.offset + u64::from(last.size),
            "mdat must end where the last sample does"
        );
    }

    #[test]
    fn remux_two_aac_parts_losslessly() {
        let sample_rate = 24_000u32;
        let channels = 1u16;
        let dir = tempfile::tempdir().unwrap();
        let part_a = dir.path().join("a.m4b");
        let part_b = dir.path().join("b.m4b");
        let frames = sample_rate / 5;
        let pcm_a = vec![1_000i16; (frames * u32::from(channels)) as usize];
        let pcm_b = vec![-1_000i16; (frames * u32::from(channels)) as usize];
        package_m4b_from_pcm(&pcm_a, sample_rate, channels, &part_a, &[]).unwrap();
        package_m4b_from_pcm(&pcm_b, sample_rate, channels, &part_b, &[]).unwrap();

        let out = dir.path().join("joined.m4b");
        let (_outcome, chapters) = package_m4b_remux_aac_parts(&PackageM4bRequest {
            parts: vec![part_a.clone(), part_b.clone()],
            output: out.clone(),
            chapter_titles: vec!["A".into(), "B".into()],
            keep_codec: false,
        })
        .unwrap();

        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0], ("A".into(), 0));
        assert!(chapters[1].1 > 0);
        let mp4 = parse_mp4(&out).unwrap();
        let a = parse_mp4(&part_a).unwrap();
        let b = parse_mp4(&part_b).unwrap();
        assert_eq!(
            mp4.audio.samples.len(),
            a.audio.samples.len() + b.audio.samples.len()
        );
        assert!(out.metadata().unwrap().len() > 100);
    }

    #[test]
    fn lossless_parts_named_like_aac_are_transcoded_not_remuxed() {
        // An ALAC `.m4a` and a FLAC part (ffmpeg-made fuzz seeds, 0.25 s
        // each at 16 kHz stereo): the ALAC part must not reach the AAC
        // remuxer just because of its name.
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/media_decode");
        let dir = tempfile::tempdir().unwrap();
        let alac = dir.path().join("a.m4a");
        let flac = dir.path().join("b.flac");
        std::fs::copy(corpus.join("tone_2ch_alac.m4a"), &alac).unwrap();
        std::fs::copy(corpus.join("tone_2ch.flac"), &flac).unwrap();
        assert!(!is_clear_aac_mp4_part(&alac));

        for parts in [vec![alac.clone()], vec![alac, flac]] {
            let out = dir.path().join(format!("joined{}.m4b", parts.len()));
            let titles = (1..=parts.len()).map(|i| format!("Part {i}")).collect();
            let n = parts.len();
            let PackagedM4b { chapters, .. } = package_m4b_from_parts_native(&PackageM4bRequest {
                parts,
                output: out.clone(),
                chapter_titles: titles,
                keep_codec: false,
            })
            .unwrap();
            assert_eq!(chapters.len(), n);
            let mp4 = parse_mp4(&out).unwrap();
            assert_eq!(mp4.audio.sample_entry_kind, SampleEntryKind::Mp4a);
            assert!(is_clear_aac_mp4_part(&out));
            let ms = track_duration_ms(&mp4.audio);
            let want = 250 * u64::try_from(n).unwrap();
            assert!(ms.abs_diff(want) < 150, "{ms} ms for {n} parts");
        }
    }

    #[test]
    fn keep_codec_copies_opus_flac_and_alac_into_m4b() {
        // Each seed is copied into an M4B with its own sample entry, plays
        // as long as the source, and decodes; parts that differ fall back
        // to AAC.
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/media_decode");
        let dir = tempfile::tempdir().unwrap();
        for (seed, kind) in [
            ("tone_2ch.opus", *b"Opus"),
            ("tone_1ch.opus", *b"Opus"),
            ("tone_2ch.flac", *b"fLaC"),
            ("tone_2ch_alac.m4a", *b"alac"),
        ] {
            let part = dir.path().join(seed);
            std::fs::copy(corpus.join(seed), &part).unwrap();
            let out = dir.path().join(format!("{seed}.m4b"));
            let PackagedM4b { chapters, .. } = package_m4b_from_parts_native(&PackageM4bRequest {
                parts: vec![part.clone(), part.clone()],
                output: out.clone(),
                chapter_titles: vec!["One".into(), "Two".into()],
                keep_codec: true,
            })
            .unwrap();
            assert_eq!(chapters.len(), 2, "{seed}");
            assert_eq!(chapters[0], ("One".into(), 0));
            let mp4 = parse_mp4(&out).unwrap();
            assert_eq!(
                mp4.audio.sample_entry_kind,
                SampleEntryKind::Other(bookclerk_mp4::boxutil::FourCC(kind)),
                "{seed}"
            );
            let mut decoded = 0usize;
            let mut rate = 0u32;
            crate::decode::open_audio_file(&out, false)
                .and_then(|mut opened| {
                    rate = opened.sample_rate;
                    opened.decode_each(crate::decode::OutChannels::SourceUpToStereo, |pcm| {
                        decoded += pcm.len();
                        Ok(())
                    })
                })
                .unwrap_or_else(|err| panic!("{seed}: {err}"));
            assert!(decoded > 0, "{seed} decodes");
            let mut source_frames = 0usize;
            let mut source = crate::decode::open_audio_file(&part, false).unwrap();
            let source_channels = source.channels.min(2);
            source
                .decode_each(crate::decode::OutChannels::SourceUpToStereo, |pcm| {
                    source_frames += pcm.len();
                    Ok(())
                })
                .unwrap();
            let source_frames = source_frames / source_channels;
            let ms = track_duration_ms(&mp4.audio);
            let want = u64::try_from(source_frames * 2 * 1000).unwrap() / u64::from(rate.max(1));
            assert!(
                ms.abs_diff(want) < 60,
                "{seed}: {ms} ms, source twice is {want} ms"
            );
        }

        let flac = dir.path().join("tone_2ch.flac");
        let alac = dir.path().join("tone_2ch_alac.m4a");
        let out = dir.path().join("mixed.m4b");
        package_m4b_from_parts_native(&PackageM4bRequest {
            parts: vec![flac, alac],
            output: out.clone(),
            chapter_titles: vec![],
            keep_codec: true,
        })
        .unwrap();
        assert!(
            is_clear_aac_mp4_part(&out),
            "mixed parts are encoded to AAC"
        );
    }

    /// Packaging says which stream of a file it read, which is not always
    /// the tag reader's default: a Matroska track whose default flag is left
    /// out is a default track to the tag reader, not to the demuxer.
    #[test]
    fn packaging_names_the_track_it_read() {
        let dir = tempfile::tempdir().unwrap();
        let track_of = |part: &Path, keep_codec| {
            package_m4b_from_parts_native(&PackageM4bRequest {
                parts: vec![part.to_path_buf()],
                output: dir.path().join("out.m4b"),
                chapter_titles: Vec::new(),
                keep_codec,
            })
            .unwrap()
            .track
        };
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/corpus/media_decode/tone_two_tracks.mka");
        let mut bytes = std::fs::read(corpus).unwrap();
        let find =
            |bytes: &[u8], element: [u8; 3]| bytes.windows(3).position(|at| at == element).unwrap();
        let default_of = |bytes: &[u8]| {
            let record = bookclerk_tags::read_all(bytes).unwrap();
            record
                .default_stream()
                .map(|stream| u32::try_from(stream.track_ref).unwrap())
        };
        let part = dir.path().join("two.mka");
        let first = default_of(&bytes);
        std::fs::write(&part, &bytes).unwrap();
        assert_eq!([track_of(&part, false), track_of(&part, true)], [first; 2]);

        // The second track's flag (no default) becomes a void element, so
        // it says nothing, and the first says it is no default in place of
        // its lacing flag.
        let second = find(&bytes, [0x88, 0x81, 0]);
        bytes[second] = 0xEC;
        let lacing = find(&bytes, [0x9C, 0x81, 0]);
        assert!(lacing < second);
        bytes[lacing] = 0x88;
        std::fs::write(&part, &bytes).unwrap();
        assert_ne!(default_of(&bytes), first);
        assert_eq!([track_of(&part, false), track_of(&part, true)], [first; 2]);

        let m4b = dir.path().join("one.m4b");
        package_m4b_from_pcm(&vec![0; 44_100], 44_100, 1, &m4b, &[]).unwrap();
        let id = parse_mp4(&m4b).unwrap().audio.track_id;
        assert!(id.is_some());
        assert_eq!(track_of(&m4b, false), id);

        // Reopened through the FFmpeg demuxer.
        #[cfg(feature = "libav")]
        {
            let mut bytes = bookclerk_libav::fixtures::AMR_WB_3GP.to_vec();
            let tkhd = bytes.windows(4).position(|w| w == b"tkhd").unwrap();
            bytes[tkhd + 16..tkhd + 20].copy_from_slice(&7u32.to_be_bytes());
            let phone = dir.path().join("one.3gp");
            std::fs::write(&phone, &bytes).unwrap();
            assert_eq!(track_of(&phone, false), Some(7));
        }
    }
}
