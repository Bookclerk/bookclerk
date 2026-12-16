//! Native MP3 re-encode via Symphonia (decode) + LAME (encode).

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use crate::decode::{open_audio_file, OutChannels};
use crate::error::{MediaError, Result};
use crate::MediaOutcome;
use mp3lame_encoder::{Builder, DualPcm, Encoder, FlushGap, MonoPcm};

/// Re-encode audio to MP3 (classic Libation `DecryptToLossy`).
///
/// Defaults to the source sample rate. When `max_sample_rate` is set lower than
/// the source, PCM is linearly resampled before LAME so the MP3 header matches
/// the encoded PCM rate.
pub fn encode_to_mp3_native(
    input: &Path,
    output: &Path,
    lame: &bookclerk_config::LameConfig,
    max_sample_rate: Option<u32>,
    max_output_bytes: Option<u64>,
) -> Result<MediaOutcome> {
    if !input.exists() {
        return Err(MediaError::InputMissing(input.to_path_buf()));
    }
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }

    tracing::info!(
        input = %input.display(),
        output = %output.display(),
        "native mp3 encode (symphonia + lame)"
    );

    let mut opened = open_audio_file(input, false)?;
    let sample_rate = opened.sample_rate;

    let out_layout = if lame.downsample_mono || lame.mode.eq_ignore_ascii_case("mono") {
        OutChannels::Mono
    } else {
        OutChannels::SourceUpToStereo
    };
    let out_channels = u32::from(opened.pcm_format(out_layout).channels);

    // Default: match source. Optional down-sample only when max_sample_rate is lower.
    let target_rate = match max_sample_rate {
        Some(max) if max > 0 && max < sample_rate => {
            tracing::warn!(
                source_hz = sample_rate,
                target_hz = max,
                "max_sample_rate below source; resampling PCM before MP3 encode"
            );
            max
        }
        Some(max) if max > 0 && max > sample_rate => {
            tracing::info!(
                source_hz = sample_rate,
                max_sample_rate = max,
                "max_sample_rate above source; encoding at source rate"
            );
            sample_rate
        }
        _ => sample_rate,
    };

    let mut builder = Builder::new()
        .ok_or_else(|| MediaError::Native("failed to create LAME encoder (mp3lame)".into()))?;
    builder
        .set_num_channels(out_channels as u8)
        .map_err(|err| MediaError::Native(format!("lame channels: {err:?}")))?;
    builder
        .set_sample_rate(target_rate)
        .map_err(|err| MediaError::Native(format!("lame sample rate: {err:?}")))?;

    if lame.constant_bitrate || lame.target.eq_ignore_ascii_case("bitrate") {
        let br = match lame.bitrate_kbps {
            0..=64 => mp3lame_encoder::Bitrate::Kbps64,
            65..=96 => mp3lame_encoder::Bitrate::Kbps96,
            97..=128 => mp3lame_encoder::Bitrate::Kbps128,
            129..=160 => mp3lame_encoder::Bitrate::Kbps160,
            161..=192 => mp3lame_encoder::Bitrate::Kbps192,
            193..=256 => mp3lame_encoder::Bitrate::Kbps256,
            _ => mp3lame_encoder::Bitrate::Kbps320,
        };
        // LAME defaults to VBR. Leave that on and `bitrate_kbps` does not
        // bound the file; silence stays far below the requested constant rate.
        builder
            .set_vbr_mode(mp3lame_encoder::VbrMode::Off)
            .map_err(|err| MediaError::Native(format!("lame cbr mode: {err:?}")))?;
        builder
            .set_brate(br)
            .map_err(|err| MediaError::Native(format!("lame bitrate: {err:?}")))?;
    } else {
        let quality = match lame.vbr_quality.min(9) {
            0 => mp3lame_encoder::Quality::Best,
            1 => mp3lame_encoder::Quality::SecondBest,
            2 => mp3lame_encoder::Quality::NearBest,
            3 => mp3lame_encoder::Quality::VeryNice,
            4 => mp3lame_encoder::Quality::Nice,
            5 => mp3lame_encoder::Quality::Good,
            6 => mp3lame_encoder::Quality::Decent,
            7 => mp3lame_encoder::Quality::Ok,
            8 => mp3lame_encoder::Quality::SecondWorst,
            _ => mp3lame_encoder::Quality::Worst,
        };
        builder
            .set_vbr_mode(mp3lame_encoder::VbrMode::Mtrh)
            .map_err(|err| MediaError::Native(format!("lame vbr mode: {err:?}")))?;
        builder
            .set_vbr_quality(quality)
            .map_err(|err| MediaError::Native(format!("lame vbr quality: {err:?}")))?;
    }

    let mut encoder: Encoder = builder
        .build()
        .map_err(|err| MediaError::Native(format!("lame build: {err:?}")))?;

    let mut out_file = File::create(output)?;
    let mut output_written = 0u64;
    let mut mp3_chunk = Vec::new();
    let mut encode_pcm: Vec<i16> = Vec::new();
    let mut resampler = (target_rate != sample_rate)
        .then(|| LinearResampler::new(sample_rate, target_rate, out_channels as usize));

    opened.decode_each(out_layout, |decoded_pcm| {
        if let Some(rs) = resampler.as_mut() {
            rs.push(decoded_pcm, &mut encode_pcm);
        } else {
            encode_pcm.extend_from_slice(decoded_pcm);
        }
        drain_encode_chunks(
            &mut encoder,
            &mut encode_pcm,
            out_channels,
            &mut mp3_chunk,
            &mut out_file,
            &mut output_written,
            max_output_bytes,
        )
    })?;

    if let Some(rs) = resampler.as_mut() {
        rs.flush(&mut encode_pcm);
    }
    if !encode_pcm.is_empty() {
        encode_pcm_chunk(&mut encoder, &encode_pcm, out_channels, &mut mp3_chunk)?;
        write_output_within_budget(
            &mut out_file,
            &mp3_chunk,
            &mut output_written,
            max_output_bytes,
        )?;
        mp3_chunk.clear();
        encode_pcm.clear();
    }

    // Same contract as encode_pcm_chunk: the flush needs real spare capacity,
    // at minimum one whole MP3 frame.
    mp3_chunk.reserve(mp3lame_encoder::max_required_buffer_size(0));
    encoder
        .flush_to_vec::<FlushGap>(&mut mp3_chunk)
        .map_err(|err| MediaError::Native(format!("lame flush: {err:?}")))?;
    if !mp3_chunk.is_empty() {
        write_output_within_budget(
            &mut out_file,
            &mp3_chunk,
            &mut output_written,
            max_output_bytes,
        )?;
    }
    write_lame_tag(&encoder, &mut out_file)?;
    out_file.sync_all()?;

    let expected_rate = max_sample_rate
        .filter(|m| *m > 0)
        .map(|m| m.min(sample_rate))
        .unwrap_or(sample_rate);
    if target_rate != expected_rate {
        tracing::warn!(
            source_hz = sample_rate,
            expected_hz = expected_rate,
            encoded_hz = target_rate,
            "MP3 output sample rate does not match configured target"
        );
    }

    if !output.exists() {
        return Err(MediaError::OutputMissing(output.to_path_buf()));
    }
    Ok(MediaOutcome {
        output: output.to_path_buf(),
    })
}

/// Frames of PCM handed to LAME at a time by [`Mp3Stream`].
const ENCODE_CHUNK_FRAMES: usize = 1152 * 8;

/// Samples of silence LAME puts before the audio (its encoder delay), at
/// the stream's rate.
pub(crate) const LAME_ENCODER_DELAY: u64 = 576;

/// Frames a sample's layout leaves after the delayed audio for what
/// LAME's flush writes.
pub(crate) const LAME_FLUSH_FRAMES: u64 = 2;

/// The MP3 sample rates a sample is encoded at, in Hz, slowest first: the
/// rates (of MPEG-1, -2 and -2.5) at which every frame of a constant bit
/// rate stream has the same length. The 44.1 kHz family pads some frames
/// by a byte, so a sample's size could not be known before it is encoded.
pub(crate) const MP3_RATES_HZ: [u32; 6] = [8_000, 12_000, 16_000, 24_000, 32_000, 48_000];

/// The fastest sample rate ([`MP3_RATES_HZ`]) no faster than `hz`, or the
/// slowest when `hz` is below every one.
pub(crate) fn mp3_rate_for(hz: u32) -> u32 {
    MP3_RATES_HZ
        .iter()
        .rev()
        .copied()
        .find(|&rate| rate <= hz)
        .unwrap_or(MP3_RATES_HZ[0])
}

/// LAME's constant bit rates, by kbit/s.
const LAME_BITRATES: [(u32, mp3lame_encoder::Bitrate); 16] = {
    use mp3lame_encoder::Bitrate as B;
    [
        (8, B::Kbps8),
        (16, B::Kbps16),
        (24, B::Kbps24),
        (32, B::Kbps32),
        (40, B::Kbps40),
        (48, B::Kbps48),
        (64, B::Kbps64),
        (80, B::Kbps80),
        (96, B::Kbps96),
        (112, B::Kbps112),
        (128, B::Kbps128),
        (160, B::Kbps160),
        (192, B::Kbps192),
        (224, B::Kbps224),
        (256, B::Kbps256),
        (320, B::Kbps320),
    ]
};

/// A constant bit rate MP3 encoder fed PCM in pieces, for a book sample
/// streamed out as it is encoded (`bookclerk-media-worker pcm` in sample
/// mode, through [`crate::sample_enc`]).
///
/// Unlike [`encode_to_mp3_native`] LAME writes no Xing/Info frame here,
/// which would need a seek back to the start. When the sample's length is
/// known before it is encoded, its layout states it up front instead.
pub(crate) struct Mp3Stream {
    /// The LAME encoder.
    encoder: Encoder,
    /// Interleaved channels (1 or 2).
    channels: u32,
    /// PCM waiting for a whole encode chunk.
    pending: Vec<i16>,
}

impl Mp3Stream {
    /// Encoder for PCM already at `rate_hz` (one of [`MP3_RATES_HZ`]),
    /// written at that rate and `kbps` in constant bit rate, joint stereo
    /// for two channels.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when `kbps` is not a LAME bit rate or LAME
    /// refuses the settings.
    pub(crate) fn new(rate_hz: u32, channels: u8, kbps: u32) -> Result<Self> {
        let bitrate = LAME_BITRATES
            .iter()
            .find(|(rate, _)| *rate == kbps)
            .map(|(_, bitrate)| *bitrate)
            .ok_or_else(|| MediaError::Native(format!("no LAME bit rate of {kbps} kbit/s")))?;
        let mut builder = Builder::new()
            .ok_or_else(|| MediaError::Native("failed to create LAME encoder (mp3lame)".into()))?;
        builder
            .set_num_channels(channels)
            .map_err(|err| MediaError::Native(format!("lame channels: {err:?}")))?;
        builder
            .set_sample_rate(rate_hz)
            .map_err(|err| MediaError::Native(format!("lame sample rate: {err:?}")))?;
        builder
            .set_output_sample_rate(std::num::NonZeroU32::new(rate_hz))
            .map_err(|err| MediaError::Native(format!("lame output rate: {err:?}")))?;
        builder
            .set_mode(if channels == 1 {
                mp3lame_encoder::Mode::Mono
            } else {
                mp3lame_encoder::Mode::JointStereo
            })
            .map_err(|err| MediaError::Native(format!("lame mode: {err:?}")))?;
        builder
            .set_vbr_mode(mp3lame_encoder::VbrMode::Off)
            .map_err(|err| MediaError::Native(format!("lame cbr mode: {err:?}")))?;
        builder
            .set_brate(bitrate)
            .map_err(|err| MediaError::Native(format!("lame bitrate: {err:?}")))?;
        builder
            .set_to_write_vbr_tag(false)
            .map_err(|err| MediaError::Native(format!("lame tag frame: {err:?}")))?;
        let encoder = builder
            .build()
            .map_err(|err| MediaError::Native(format!("lame build: {err:?}")))?;
        Ok(Self {
            encoder,
            channels: u32::from(channels),
            pending: Vec::new(),
        })
    }

    /// Interleaved samples in one encode chunk.
    fn chunk(&self) -> usize {
        ENCODE_CHUNK_FRAMES * usize::try_from(self.channels).unwrap_or(1)
    }

    /// Encodes `pcm` (interleaved, at the stream's rate).
    ///
    /// # Returns
    ///
    /// The MP3 bytes ready so far; often empty, since LAME holds a few
    /// frames back.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when LAME fails.
    pub(crate) fn push(&mut self, pcm: &[i16]) -> Result<Vec<u8>> {
        self.pending.extend_from_slice(pcm);
        let mut out = Vec::new();
        let chunk = self.chunk();
        let whole = self.pending.len() - self.pending.len() % chunk;
        if whole > 0 {
            for part in self.pending[..whole].chunks(chunk) {
                encode_pcm_chunk(&mut self.encoder, part, self.channels, &mut out)?;
            }
            self.pending.drain(..whole);
        }
        Ok(out)
    }

    /// Encodes what is left and flushes LAME.
    ///
    /// # Returns
    ///
    /// The last MP3 bytes.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when LAME fails.
    pub(crate) fn finish(mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        if !self.pending.is_empty() {
            encode_pcm_chunk(&mut self.encoder, &self.pending, self.channels, &mut out)?;
        }
        out.reserve(mp3lame_encoder::max_required_buffer_size(0));
        self.encoder
            .flush_to_vec::<FlushGap>(&mut out)
            .map_err(|err| MediaError::Native(format!("lame flush: {err:?}")))?;
        Ok(out)
    }
}

/// Encodes 1152×8-frame PCM chunks through LAME and appends MP3 bytes to `out_file`.
fn drain_encode_chunks(
    encoder: &mut Encoder,
    pcm: &mut Vec<i16>,
    channels: u32,
    mp3_chunk: &mut Vec<u8>,
    out_file: &mut File,
    written: &mut u64,
    max_output_bytes: Option<u64>,
) -> Result<()> {
    const CHUNK: usize = 1152 * 8;
    let frame = channels as usize;
    while pcm.len() >= CHUNK * frame {
        let take = CHUNK * frame;
        let chunk: Vec<i16> = pcm.drain(..take).collect();
        encode_pcm_chunk(encoder, &chunk, channels, mp3_chunk)?;
        write_output_within_budget(out_file, mp3_chunk, written, max_output_bytes)?;
        mp3_chunk.clear();
    }
    Ok(())
}

/// Appends `data` only when the result stays within `max`.
///
/// The failing call writes nothing, so the file length never passes the budget.
/// `max == None` does not impose a byte ceiling.
///
/// # Errors
///
/// Returns [`MediaError::Native`] when `written + data.len()` would exceed
/// `max`. Returns [`MediaError::Io`] when the accepted bytes cannot be written.
pub fn write_output_within_budget(
    file: &mut impl Write,
    data: &[u8],
    written: &mut u64,
    max: Option<u64>,
) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let next = written.saturating_add(data.len() as u64);
    if let Some(max) = max {
        if next > max {
            return Err(MediaError::Native(format!(
                "output of {next} bytes would exceed the {max} byte budget"
            )));
        }
    }
    file.write_all(data)?;
    *written = next;
    Ok(())
}

/// Streaming linear resampler for interleaved PCM.
struct LinearResampler {
    /// Interleaved channel count; `0` makes `push`/`emit` no-ops.
    channels: usize,
    /// Input-frame advance per output frame (`in_hz / out_hz`).
    step: f64,
    /// Position in `buf` (input frames) for the next output sample.
    pos: f64,
    /// Pending interleaved input samples not yet consumed by `pos`.
    buf: Vec<i16>,
}

impl LinearResampler {
    /// Builds a linear resampler from `from_hz` to `to_hz` for interleaved PCM.
    fn new(from_hz: u32, to_hz: u32, channels: usize) -> Self {
        Self {
            channels,
            step: f64::from(from_hz) / f64::from(to_hz),
            pos: 0.0,
            buf: Vec::new(),
        }
    }

    /// Appends interleaved input and emits as many output frames as the buffer allows.
    fn push(&mut self, input: &[i16], out: &mut Vec<i16>) {
        if self.channels == 0 || input.is_empty() {
            return;
        }
        self.buf.extend_from_slice(input);
        self.emit(out, false);
    }

    /// Emits a held last frame if needed, then clears the input buffer and position.
    fn flush(&mut self, out: &mut Vec<i16>) {
        self.emit(out, true);
        self.buf.clear();
        self.pos = 0.0;
    }

    /// Linear-interpolates output frames; on final flush, holds the last input frame.
    fn emit(&mut self, out: &mut Vec<i16>, final_flush: bool) {
        let ch = self.channels;
        if ch == 0 {
            return;
        }
        loop {
            let frames = self.buf.len() / ch;
            let i0 = self.pos.floor() as usize;
            let i1 = i0 + 1;
            if i1 >= frames {
                if final_flush && i0 < frames {
                    // Last partial: hold the final input frame.
                    let base = i0 * ch;
                    out.extend_from_slice(&self.buf[base..base + ch]);
                    self.pos += self.step;
                }
                break;
            }
            let frac = self.pos - i0 as f64;
            for c in 0..ch {
                let a = f64::from(self.buf[i0 * ch + c]);
                let b = f64::from(self.buf[i1 * ch + c]);
                let sample = a + (b - a) * frac;
                out.push(sample.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16);
            }
            self.pos += self.step;
        }

        let consumed = self.pos.floor() as usize;
        if consumed > 0 {
            let max_consume = (self.buf.len() / ch).saturating_sub(1);
            let drop_frames = consumed.min(max_consume);
            if drop_frames > 0 {
                self.buf.drain(..drop_frames * ch);
                self.pos -= drop_frames as f64;
            }
        }
    }
}

/// Encode one PCM chunk, appending MP3 bytes to `out`.
///
/// `encode_to_vec` writes into `out`'s *spare capacity* and passes that length
/// to LAME. LAME reads a length of zero as "caller guarantees the buffer is big
/// enough" and writes regardless, so calling it on a `Vec` with no spare room
/// corrupts the heap instead of returning an error. Reserving up front is not
/// an optimisation here — it is what keeps the call in bounds.
fn encode_pcm_chunk(
    encoder: &mut Encoder,
    pcm: &[i16],
    channels: u32,
    out: &mut Vec<u8>,
) -> Result<()> {
    out.reserve(mp3lame_encoder::max_required_buffer_size(pcm.len()));
    if channels == 1 {
        encoder
            // One channel goes in as `MonoPcm`: `InterleavedPcm` counts
            // samples as stereo pairs, so mono audio came out half as long.
            .encode_to_vec(MonoPcm(pcm), out)
            .map_err(|err| MediaError::Native(format!("lame encode: {err:?}")))?;
    } else {
        let frames = pcm.len() / 2;
        let mut left = Vec::with_capacity(frames);
        let mut right = Vec::with_capacity(frames);
        for pair in pcm.as_chunks::<2>().0 {
            left.push(pair[0]);
            right.push(pair[1]);
        }
        encoder
            .encode_to_vec(
                DualPcm {
                    left: &left,
                    right: &right,
                },
                out,
            )
            .map_err(|err| MediaError::Native(format!("lame encode: {err:?}")))?;
    }
    Ok(())
}

/// Fills the Xing/Info frame LAME reserved at the start of `out_file` with
/// the finished stream's frame count, so readers get an exact running time
/// for variable bit rate output instead of estimating it from the opening.
///
/// LAME writes no ID3 tag here, so the reserved frame is the first bytes of
/// the file. A no-op when the encoder reserved no frame.
///
/// # Errors
///
/// Returns an error when LAME cannot build the frame or the file cannot be
/// written.
fn write_lame_tag(encoder: &Encoder, out_file: &mut File) -> Result<()> {
    let size = encoder.lame_tag_size();
    if size == 0 {
        return Ok(());
    }
    let mut bytes = Vec::with_capacity(size);
    encoder
        .lame_tag_encode_to_vec(&mut bytes)
        .ok_or_else(|| MediaError::Native("lame tag frame not built".into()))?;
    out_file.seek(SeekFrom::Start(0))?;
    out_file.write_all(&bytes)?;
    out_file.seek(SeekFrom::End(0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sample is encoded at a rate MP3 has.
    #[test]
    fn a_sample_is_encoded_at_an_mp3_rate() {
        assert_eq!(mp3_rate_for(37_800), 32_000);
        assert_eq!(mp3_rate_for(44_100), 32_000);
        assert_eq!(mp3_rate_for(6_000), 8_000);
        assert_eq!(mp3_rate_for(96_000), 48_000);
    }

    #[test]
    fn linear_resampler_halves_mono_rate() {
        let mut rs = LinearResampler::new(4, 2, 1);
        let mut out = Vec::new();
        rs.push(&[0, 1000, 2000, 3000], &mut out);
        rs.flush(&mut out);
        // 4 input frames @ 4 Hz → ~2 output frames @ 2 Hz (+ possible final hold).
        assert!(out.len() >= 2, "got {} samples: {out:?}", out.len());
        assert!(out.len() <= 4, "got {} samples: {out:?}", out.len());
    }

    #[test]
    fn linear_resampler_step_for_identity() {
        let rs = LinearResampler::new(44100, 44100, 2);
        assert!((rs.step - 1.0).abs() < f64::EPSILON);
    }

    /// Encoding into a `Vec` with no spare capacity used to hand LAME a buffer
    /// length of zero, which it reads as "no bounds check" — the encoder then
    /// wrote past the allocation and the process died with SIGSEGV. Nothing
    /// covered a full encode, so it went unnoticed.
    ///
    /// A regression here aborts the test process rather than failing an
    /// assertion, which is exactly the signal we want.
    /// Frame count stated by the Info/Xing header in the first MP3 frame of
    /// `bytes`, which starts with that frame (LAME writes no ID3 tag).
    fn info_frame_count(bytes: &[u8]) -> Option<u32> {
        let first_frame = bytes.get(..bytes.len().min(256))?;
        let at = first_frame
            .windows(4)
            .position(|window| window == b"Info" || window == b"Xing")?;
        let flags = u32::from_be_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?);
        if flags & 1 == 0 {
            return None;
        }
        Some(u32::from_be_bytes(
            bytes.get(at + 8..at + 12)?.try_into().ok()?,
        ))
    }

    #[test]
    fn encodes_a_full_file_without_overrunning_the_output_buffer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("source.m4b");
        let encoded = dir.path().join("encoded.mp3");

        let sample_rate = 44_100usize;
        let pcm: Vec<i16> = (0..sample_rate * 2)
            .map(|n| {
                #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
                let value = ((n as f32 / 40.0).sin() * 2_000.0) as i16;
                value
            })
            .collect();
        crate::package_m4b_from_pcm(
            &pcm,
            u32::try_from(sample_rate).expect("sample rate fits u32"),
            1,
            &source,
            &[("One".to_string(), 0)],
        )
        .expect("build source audiobook");

        encode_to_mp3_native(
            &source,
            &encoded,
            &bookclerk_config::LameConfig::default(),
            None,
            None,
        )
        .expect("encode to mp3");

        let size = std::fs::metadata(&encoded).expect("encoded file").len();
        assert!(
            size > 1_000,
            "encoded MP3 is implausibly small: {size} bytes"
        );
        let bytes = std::fs::read(&encoded).expect("read mp3");
        assert!(
            info_frame_count(&bytes).is_some_and(|frames| frames > 0),
            "the first frame carries a filled Info/Xing frame count"
        );
        let record = bookclerk_tags::read_all(&bytes).expect("tags");
        let duration = record.duration.expect("running time");
        assert_eq!(
            duration.precision,
            bookclerk_tags::DurationPrecision::Exact,
            "the LAME Info/Xing frame states the frame count"
        );
        assert!(
            duration.ms.abs_diff(2_000) < 100,
            "running time {} ms for 2 s of audio",
            duration.ms
        );
    }

    /// The buffer contract also has to hold when the resampler is in play,
    /// since that path feeds differently-sized chunks to the encoder.
    #[test]
    fn encodes_with_downsampling_without_overrunning_the_output_buffer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("source.m4b");
        let encoded = dir.path().join("encoded.mp3");

        let sample_rate = 44_100usize;
        let pcm: Vec<i16> = (0..sample_rate)
            .map(|n| {
                #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
                let value = ((n as f32 / 40.0).sin() * 2_000.0) as i16;
                value
            })
            .collect();
        crate::package_m4b_from_pcm(
            &pcm,
            u32::try_from(sample_rate).expect("sample rate fits u32"),
            1,
            &source,
            &[("One".to_string(), 0)],
        )
        .expect("build source audiobook");

        encode_to_mp3_native(
            &source,
            &encoded,
            &bookclerk_config::LameConfig::default(),
            Some(22_050),
            None,
        )
        .expect("encode to mp3 at a lower rate");

        assert!(std::fs::metadata(&encoded).expect("encoded file").len() > 500);
    }

    #[test]
    fn encode_stops_before_the_output_file_passes_the_budget() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("source.m4b");
        let encoded = dir.path().join("encoded.mp3");
        let sample_rate = 44_100usize;
        let pcm: Vec<i16> = (0..sample_rate * 2)
            .map(|n| {
                #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
                let value = ((n as f32 / 40.0).sin() * 2_000.0) as i16;
                value
            })
            .collect();
        crate::package_m4b_from_pcm(
            &pcm,
            u32::try_from(sample_rate).expect("sample rate fits u32"),
            1,
            &source,
            &[("One".to_string(), 0)],
        )
        .expect("build source audiobook");
        let budget = 256u64;
        let err = encode_to_mp3_native(
            &source,
            &encoded,
            &bookclerk_config::LameConfig::default(),
            None,
            Some(budget),
        )
        .expect_err("an expanding encode must stop at the output budget");
        assert!(err.to_string().contains("budget"), "{err}");
        let len = std::fs::metadata(&encoded).expect("partial output").len();
        assert!(
            len <= budget,
            "output grew to {len} while the encoder was still inside the {budget} byte budget"
        );
    }

    /// A short source at a high constant bitrate can produce a larger MP3.
    /// The worker cap must allow that expansion; capping at the input length
    /// rejects a valid encode.
    #[test]
    fn high_bitrate_mp3_may_exceed_a_short_source() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("source.m4b");
        let encoded = dir.path().join("encoded.mp3");
        // Long enough at 320 kbps stereo to outgrow the source's reserved
        // `moov` slack, which an M4B carries however short its audio.
        let sample_rate = 48_000usize;
        let pcm = vec![0i16; sample_rate * 2 * 40];
        crate::package_m4b_from_pcm(
            &pcm,
            u32::try_from(sample_rate).expect("rate"),
            2,
            &source,
            &[("One".to_string(), 0)],
        )
        .expect("tiny source");
        let source_len = std::fs::metadata(&source).expect("source").len();
        let lame = bookclerk_config::LameConfig {
            constant_bitrate: true,
            bitrate_kbps: 320,
            ..bookclerk_config::LameConfig::default()
        };
        let capped = encode_to_mp3_native(&source, &encoded, &lame, None, Some(source_len));
        let expanded = dir.path().join("expanded.mp3");
        encode_to_mp3_native(&source, &expanded, &lame, None, None).expect("encode without a cap");
        let out_len = std::fs::metadata(&expanded).expect("mp3").len();
        assert!(
            out_len > source_len,
            "expected the 320 kbps MP3 ({out_len}) to exceed the short source ({source_len})"
        );
        assert!(
            capped.is_err(),
            "capping the MP3 at the {source_len} byte source must fail when output is {out_len}"
        );
    }

    /// 32 kbps AAC-LC converted at 320 kbps CBR expands by about ten times.
    /// Eight times the source is not an encoded-size bound.
    #[test]
    fn low_bitrate_aac_at_320kbps_exceeds_eight_times_the_source() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("source.m4b");
        let encoded = dir.path().join("encoded.mp3");
        // Stereo so LAME can use MPEG-1 320 kbps. Mono is capped near 160 kbps,
        // which does not clear 8× a 32 kbps AAC file.
        let sample_rate = 48_000u32;
        let seconds = 4usize;
        let channels = 2u16;
        let pcm = vec![0i16; sample_rate as usize * seconds * usize::from(channels)];
        crate::package_m4b::package_m4b_from_pcm_cbr(
            &pcm,
            sample_rate,
            channels,
            32_000,
            &source,
            &[("One".to_string(), 0)],
        )
        .expect("32 kbps AAC source");
        // The audio, without the `moov` slack reserved for later edits.
        let (moov, _) = bookclerk_mp4::read_moov(&source).expect("moov");
        let source_len = std::fs::metadata(&source).expect("source").len() - moov.len;
        let lame = bookclerk_config::LameConfig {
            constant_bitrate: true,
            bitrate_kbps: 320,
            ..bookclerk_config::LameConfig::default()
        };
        encode_to_mp3_native(&source, &encoded, &lame, None, None).expect("320 kbps encode");
        let out_len = std::fs::metadata(&encoded).expect("mp3").len();
        assert!(
            out_len > source_len.saturating_mul(8),
            "320 kbps MP3 ({out_len}) did not exceed 8× the 32 kbps AAC source ({source_len})"
        );
    }
}
