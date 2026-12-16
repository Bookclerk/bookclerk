//! Book samples encoded for streaming in the formats browsers play: MP3,
//! Opus in Ogg, and AAC-LC in ADTS (`docs/adr/book-samples.md`).
//!
//! The listener's player picks the format; the worker re-encodes the
//! source into it at the source's own channels (up to stereo) and about
//! its own bit rate, so a sample sounds as the source does.
//!
//! Every format is encoded at a constant bit rate whose frames (MP3, AAC)
//! or packets (Opus) all have one size. When the source states its
//! duration, the sample's size follows before a byte is encoded
//! ([`SampleLayout`]): the worker holds the stream to exactly that many
//! frames, cutting what runs past and padding a short end with silence, and
//! the host computes the same size from the same facts, so it can answer
//! with `Content-Length` and serve byte ranges while the cut runs.

use opusic_c::{Application, Bitrate, Channels as OpusChannels, Encoder, SampleRate};

use crate::aac_enc::{AacStream, AAC_ENCODER_DELAY, AAC_FRAME_SAMPLES};
use crate::error::{MediaError, Result};
use crate::mp3::{mp3_rate_for, Mp3Stream, LAME_ENCODER_DELAY, LAME_FLUSH_FRAMES, MP3_RATES_HZ};
use crate::opus_enc::ogg_crc;
use crate::resample::Resampler;

/// A format a sample is offered in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleCodec {
    /// MPEG-1/2 Layer III: plays everywhere.
    Mp3,
    /// Opus in an Ogg stream (RFC 7845): the best sound for its size.
    Opus,
    /// AAC-LC in ADTS frames.
    Aac,
}

impl SampleCodec {
    /// Every format, in the order a player should prefer them: the best
    /// sound for the bytes first, the one every player has last.
    pub const PREFERRED: [Self; 3] = [Self::Opus, Self::Aac, Self::Mp3];

    /// The format's name in a sample URL's `format` parameter.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
            Self::Aac => "aac",
        }
    }

    /// The format a `format` parameter names, if any.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::PREFERRED
            .into_iter()
            .find(|codec| codec.name() == name)
    }

    /// The `Content-Type` a sample in this format is served with, which a
    /// player also tests with `canPlayType`.
    #[must_use]
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::Opus => "audio/ogg; codecs=opus",
            Self::Aac => "audio/aac",
        }
    }

    /// The format's byte on the worker wire.
    #[must_use]
    pub const fn wire(self) -> u8 {
        match self {
            Self::Mp3 => 0,
            Self::Opus => 1,
            Self::Aac => 2,
        }
    }

    /// The format a wire byte names, if any.
    #[must_use]
    pub const fn from_wire(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Mp3),
            1 => Some(Self::Opus),
            2 => Some(Self::Aac),
            _ => None,
        }
    }

    /// The sample rates this format is encoded at, in Hz, slowest first.
    fn rates(self) -> &'static [u32] {
        match self {
            Self::Mp3 => &MP3_RATES_HZ,
            Self::Opus => &OPUS_RATES_HZ,
            Self::Aac => &AAC_RATES_HZ,
        }
    }

    /// The rate a source at `source_hz` is encoded at: for MP3 the fastest
    /// of its fixed-frame rates no faster than the source; for the others
    /// the slowest rate no slower than the source, or 48 kHz above it.
    fn rate_for(self, source_hz: u32) -> u32 {
        match self {
            Self::Mp3 => mp3_rate_for(source_hz.min(48_000)),
            Self::Opus | Self::Aac => self
                .rates()
                .iter()
                .copied()
                .find(|&rate| rate >= source_hz)
                .unwrap_or(48_000),
        }
    }
}

/// The rates libopus encodes at, in Hz.
const OPUS_RATES_HZ: [u32; 5] = [8_000, 12_000, 16_000, 24_000, 48_000];

/// The rates a sample is encoded in AAC-LC at, in Hz.
const AAC_RATES_HZ: [u32; 9] = [
    8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
];

/// MPEG-1 Layer III bit rates LAME writes, in kbit/s (32 and 48 kHz).
const MP3_MPEG1_KBPS: [u32; 13] = [32, 40, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];

/// MPEG-2 Layer III bit rates LAME writes, in kbit/s (16 and 24 kHz).
const MP3_MPEG2_KBPS: [u32; 12] = [8, 16, 24, 32, 40, 48, 64, 80, 96, 112, 128, 160];

/// MPEG-2.5 Layer III bit rates LAME writes, in kbit/s (8 and 12 kHz): it
/// writes no faster than 64 kbit/s there.
const MP3_MPEG25_KBPS: [u32; 7] = [8, 16, 24, 32, 40, 48, 64];

/// Bit rate assumed per channel for a source that states no duration (so
/// its own rate is unknown), in bit/s.
const DEFAULT_BPS_PER_CHANNEL: u64 = 64_000;

/// Opus packet length, in milliseconds.
const OPUS_PACKET_MS: u32 = 20;

/// Most Opus packets on one Ogg page: one second of audio.
const OPUS_PACKETS_PER_PAGE: u64 = 50;

/// Serial number of a sample's Ogg stream.
const OGG_SERIAL: u32 = 0x4243_4C53;

/// Vendor string of a sample's `OpusTags` header; fixed, so the header's
/// size is known to the host.
const OPUS_VENDOR: &[u8] = b"bookclerk";

/// Ogg page header flag: the first page.
const BEGINNING_OF_STREAM: u8 = 0x02;

/// Ogg page header flag: the last page.
const END_OF_STREAM: u8 = 0x04;

/// The bit rate of a source `size` bytes long that runs `duration_ms`, in
/// bit/s; `None` when it states no duration.
#[must_use]
pub fn source_bitrate(size: u64, duration_ms: Option<u64>) -> Option<u64> {
    let duration_ms = duration_ms.filter(|ms| *ms > 0)?;
    Some(size.saturating_mul(8_000) / duration_ms)
}

/// How a sample is encoded: format, rate, channels and bit rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleEncoding {
    /// The format.
    pub codec: SampleCodec,
    /// Samples per second per channel, in Hz.
    pub rate_hz: u32,
    /// Channels: 1 or 2.
    pub channels: u8,
    /// Constant bit rate, in bit/s.
    pub bitrate_bps: u32,
}

impl SampleEncoding {
    /// The encoding of a sample in `codec` of a source at `source_hz` with
    /// `source_channels`, whose own bit rate is `source_bps` (see
    /// [`source_bitrate`]): the source's channels up to stereo, the rate
    /// [`SampleCodec`] picks for it, and the bit rate nearest the source's
    /// that the format encodes with frames of one size.
    #[must_use]
    pub fn for_source(
        codec: SampleCodec,
        source_hz: u32,
        source_channels: u16,
        source_bps: Option<u64>,
    ) -> Self {
        let rate_hz = codec.rate_for(source_hz);
        let channels = if source_channels >= 2 { 2 } else { 1 };
        Self {
            codec,
            rate_hz,
            channels,
            bitrate_bps: bitrate_for(codec, rate_hz, channels, source_bps),
        }
    }

    /// The encoding a worker states it uses (its `Format` reply's rate and
    /// channels) for a source whose own bit rate is `source_bps`, computed
    /// as [`Self::for_source`] does.
    ///
    /// # Returns
    ///
    /// `None` when `codec` is never encoded at that rate or channel count.
    #[must_use]
    pub fn stated(
        codec: SampleCodec,
        rate_hz: u32,
        channels: u16,
        source_bps: Option<u64>,
    ) -> Option<Self> {
        if !codec.rates().contains(&rate_hz) {
            return None;
        }
        let channels = u8::try_from(channels)
            .ok()
            .filter(|c| (1..=2).contains(c))?;
        Some(Self {
            codec,
            rate_hz,
            channels,
            bitrate_bps: bitrate_for(codec, rate_hz, channels, source_bps),
        })
    }
}

/// The constant bit rate a sample in `codec` at `rate_hz` with `channels`
/// is encoded at, for a source at `source_bps`: the nearest rate at or
/// above the source's whose frames are a whole number of bytes, within the
/// format's sensible range.
fn bitrate_for(codec: SampleCodec, rate_hz: u32, channels: u8, source_bps: Option<u64>) -> u32 {
    let per = u64::from(channels);
    let target = source_bps.unwrap_or(DEFAULT_BPS_PER_CHANNEL * per);
    let bps = match codec {
        SampleCodec::Mp3 => {
            let table: &[u32] = match rate_hz {
                32_000.. => &MP3_MPEG1_KBPS,
                16_000.. => &MP3_MPEG2_KBPS,
                _ => &MP3_MPEG25_KBPS,
            };
            // At least 32 kbit/s, so even the shortest frame holds the
            // Info tag.
            let target = target.max(32_000);
            let kbps = table
                .iter()
                .copied()
                .find(|kbps| u64::from(*kbps) * 1000 >= target)
                .or_else(|| table.last().copied())
                .unwrap_or(64);
            u64::from(kbps) * 1000
        }
        SampleCodec::Opus => {
            // A 20 ms packet is bitrate / 400 bytes.
            target.clamp(6_000 * per, 128_000 * per).div_ceil(400) * 400
        }
        SampleCodec::Aac => {
            let rate = u64::from(rate_hz);
            // Below about 1.25 bits a sample FDK-AAC cannot hold every
            // frame to one size.
            let floor = (16_000 * per).max(rate * 5 / 4);
            let top = (160_000 * per).min(5 * rate * per);
            let target = target.clamp(floor, top);
            // A frame is bitrate * 1024 / 8 / rate bytes; whole only when
            // its byte count is a multiple of 128 / gcd(rate, 128).
            let step = 128 / gcd(rate, 128);
            let bytes = (target * 128).div_ceil(rate).div_ceil(step) * step;
            bytes * rate / 128
        }
    };
    u32::try_from(bps).unwrap_or(u32::MAX)
}

/// Greatest common divisor.
fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// How a sample of known length is laid out: exactly `units` frames (MP3,
/// AAC) or packets (Opus) of `unit_bytes` each, plus the format's fixed
/// headers. Both the worker that encodes it and the host that answers with
/// it compute this from the same facts, so the host can state the sample's
/// size before it exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleLayout {
    /// The encoding.
    encoding: SampleEncoding,
    /// Samples per channel of the source the sample holds, at the
    /// encoding's rate.
    samples: u64,
    /// Frames or packets of audio.
    units: u64,
    /// Bytes in every frame or packet.
    unit_bytes: u64,
}

impl SampleLayout {
    /// The layout of a sample cut from `start_ms` for at most `length_ms`
    /// of a source the container says runs `duration_ms`, in `encoding`.
    ///
    /// # Returns
    ///
    /// The layout; `None` when the source states no duration.
    #[must_use]
    pub fn of(
        encoding: SampleEncoding,
        start_ms: u64,
        duration_ms: Option<u64>,
        length_ms: u64,
    ) -> Option<Self> {
        let sample_ms = length_ms.min(duration_ms?.saturating_sub(start_ms));
        let samples = sample_ms.saturating_mul(u64::from(encoding.rate_hz)) / 1000;
        Self::for_samples(encoding, samples)
    }

    /// The layout of `samples` samples per channel in `encoding`: the
    /// encoder's delay before the audio and whole frames, plus, for MP3,
    /// room for what LAME's flush adds.
    ///
    /// # Returns
    ///
    /// The layout; `None` when a count passes `u32`.
    fn for_samples(encoding: SampleEncoding, samples: u64) -> Option<Self> {
        let rate = u64::from(encoding.rate_hz);
        let bitrate = u64::from(encoding.bitrate_bps);
        let (units, unit_bytes) = match encoding.codec {
            SampleCodec::Mp3 => {
                let per_frame = if rate >= 32_000 { 1152 } else { 576 };
                let frames = samples
                    .saturating_add(LAME_ENCODER_DELAY)
                    .div_ceil(per_frame)
                    .saturating_add(LAME_FLUSH_FRAMES);
                // 144 (MPEG-1) or 72 (MPEG-2 and 2.5) times the bit rate
                // over the sample rate; exact at every MP3 sample rate.
                (frames, per_frame / 8 * bitrate / rate)
            }
            SampleCodec::Opus => {
                let per_packet = rate * u64::from(OPUS_PACKET_MS) / 1000;
                let packets = samples
                    .saturating_add(opus_lookahead(encoding.rate_hz))
                    .div_ceil(per_packet);
                (packets, bitrate / 400)
            }
            SampleCodec::Aac => {
                let frames = samples
                    .saturating_add(AAC_ENCODER_DELAY)
                    .div_ceil(AAC_FRAME_SAMPLES);
                (frames, bitrate * AAC_FRAME_SAMPLES / 8 / rate)
            }
        };
        u32::try_from(units).ok()?;
        Some(Self {
            encoding,
            samples,
            units,
            unit_bytes,
        })
    }

    /// The sample's size in bytes.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        match self.encoding.codec {
            // The Info frame, then the audio frames.
            SampleCodec::Mp3 => (self.units + 1) * self.unit_bytes,
            SampleCodec::Aac => self.units * self.unit_bytes,
            SampleCodec::Opus => {
                let lacing = self.unit_bytes / 255 + 1;
                let pages = self.units.div_ceil(opus_packets_per_page(self.unit_bytes));
                ogg_page_bytes(OPUS_HEAD_BYTES)
                    + ogg_page_bytes(opus_tags_bytes())
                    + pages * 27
                    + self.units * (lacing + self.unit_bytes)
            }
        }
    }

    /// Bytes of MP3 audio after the Info frame.
    fn mp3_audio_bytes(&self) -> u64 {
        self.units * self.unit_bytes
    }

    /// An MP3 frame header of this stream: sync, MPEG version, layer III,
    /// no CRC, the bit rate and sample rate, no padding, mono or joint
    /// stereo, original.
    fn mp3_header(&self) -> [u8; 4] {
        let (version, rate_index) = match self.encoding.rate_hz {
            48_000 => (0b11, 0b01),
            32_000 => (0b11, 0b10),
            24_000 => (0b10, 0b01),
            16_000 => (0b10, 0b10),
            12_000 => (0b00, 0b01),
            _ => (0b00, 0b10),
        };
        let kbps = self.encoding.bitrate_bps / 1000;
        let table: &[u32] = if version == 0b11 {
            &[
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ]
        } else {
            &[0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
        };
        let bitrate_index = table
            .iter()
            .position(|rate| *rate == kbps)
            .and_then(|index| u8::try_from(index).ok())
            .unwrap_or(0);
        let mode: u8 = if self.encoding.channels == 1 {
            0b11
        } else {
            0b01
        };
        [
            0xff,
            0xe0 | (version << 3) | (0b01 << 1) | 1,
            (bitrate_index << 4) | (rate_index << 2),
            (mode << 6) | 0b0000_0100,
        ]
    }

    /// An MP3 frame with this stream's header and no audio data: zeroed
    /// side information, which decodes as silence.
    fn mp3_silent_frame(&self) -> Vec<u8> {
        let mut frame = vec![0_u8; usize::try_from(self.unit_bytes).unwrap_or(0)];
        if let Some(head) = frame.get_mut(..4) {
            head.copy_from_slice(&self.mp3_header());
        }
        frame
    }

    /// The MP3 Info frame (the Xing header of a constant bit rate stream)
    /// that opens the sample and states its frame count, so a player knows
    /// the running time of a stream that is still arriving. Decoders skip
    /// it as audio.
    fn mp3_info_frame(&self) -> Vec<u8> {
        let mut frame = self.mp3_silent_frame();
        // After the header and the side information: the tag, its flags
        // (frame count present) and the count.
        let side = match (self.encoding.rate_hz >= 32_000, self.encoding.channels) {
            (true, 1) => 17,
            (true, _) => 32,
            (false, 1) => 9,
            (false, _) => 17,
        };
        let tag = 4 + side;
        let frames = u32::try_from(self.units).unwrap_or(u32::MAX);
        if let Some(field) = frame.get_mut(tag..tag + 12) {
            field.copy_from_slice(&[*b"Info", 1_u32.to_be_bytes(), frames.to_be_bytes()].concat());
        }
        frame
    }
}

/// Bytes of an `OpusHead` header.
const OPUS_HEAD_BYTES: u64 = 19;

/// Bytes of a sample's `OpusTags` header: magic, vendor and an empty
/// comment list.
fn opus_tags_bytes() -> u64 {
    8 + 4 + OPUS_VENDOR.len() as u64 + 4
}

/// Bytes of an Ogg page holding one packet of `packet` bytes.
fn ogg_page_bytes(packet: u64) -> u64 {
    27 + packet / 255 + 1 + packet
}

/// Packets of `packet_bytes` on each full Ogg page: a second's worth, or
/// fewer when their lacing values would pass a page's 255.
fn opus_packets_per_page(packet_bytes: u64) -> u64 {
    (255 / (packet_bytes / 255 + 1)).clamp(1, OPUS_PACKETS_PER_PAGE)
}

/// libopus's look-ahead in `Application::Audio` at `rate_hz`, in samples:
/// 6.5 ms.
fn opus_lookahead(rate_hz: u32) -> u64 {
    u64::from(rate_hz) * 13 / 2000
}

/// Encodes a sample: PCM at the source's rate in, the encoding's bytes
/// out, held to its [`SampleLayout`] when it has one.
pub(crate) struct SampleEncoder {
    /// Rate conversion when the source's rate is not the encoding's.
    resampler: Option<Resampler>,
    /// Bytes to send before the first audio (Info frame, Ogg headers).
    head: Vec<u8>,
    /// The format's encoder.
    inner: Inner,
}

/// A format's encoder.
enum Inner {
    /// LAME, and the gate holding it to its layout.
    Mp3(Mp3Stream, Option<ExactBytes>),
    /// libopus and its Ogg pages.
    Opus(Box<OpusPages>),
    /// FDK-AAC, and the frames its layout still owes and their size.
    Aac(AacStream, Option<(u64, usize)>),
}

impl SampleEncoder {
    /// An encoder for `encoding` fed PCM at `source_hz` with the
    /// encoding's channels.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when the codec library refuses the settings.
    pub(crate) fn new(
        encoding: SampleEncoding,
        source_hz: u32,
        layout: Option<SampleLayout>,
    ) -> Result<Self> {
        let channels = usize::from(encoding.channels);
        let resampler = (source_hz != encoding.rate_hz)
            .then(|| Resampler::new(source_hz, encoding.rate_hz, channels));
        let (head, inner) = match encoding.codec {
            SampleCodec::Mp3 => {
                let stream = Mp3Stream::new(
                    encoding.rate_hz,
                    encoding.channels,
                    encoding.bitrate_bps / 1000,
                )?;
                let head = layout
                    .as_ref()
                    .map(SampleLayout::mp3_info_frame)
                    .unwrap_or_default();
                let gate = layout.as_ref().map(|layout| ExactBytes {
                    left: layout.mp3_audio_bytes(),
                    silence: layout.mp3_silent_frame(),
                    header: Some(layout.mp3_header()),
                });
                (head, Inner::Mp3(stream, gate))
            }
            SampleCodec::Opus => {
                let (pages, head) = OpusPages::new(encoding, layout)?;
                (head, Inner::Opus(Box::new(pages)))
            }
            SampleCodec::Aac => {
                let stream =
                    AacStream::new(encoding.rate_hz, encoding.channels, encoding.bitrate_bps)?;
                let owed = layout.map(|layout| {
                    (
                        layout.units,
                        usize::try_from(layout.unit_bytes).unwrap_or(usize::MAX),
                    )
                });
                (Vec::new(), Inner::Aac(stream, owed))
            }
        };
        Ok(Self {
            resampler,
            head,
            inner,
        })
    }

    /// Encodes `pcm` (interleaved, at the source's rate).
    ///
    /// # Returns
    ///
    /// The bytes ready so far.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when the codec library fails.
    pub(crate) fn push(&mut self, pcm: &[i16]) -> Result<Vec<u8>> {
        let mut out = std::mem::take(&mut self.head);
        let converted;
        let floats: Vec<f32> = pcm.iter().map(|s| f32::from(*s) / 32_768.0).collect();
        let at_rate = match self.resampler.as_mut() {
            Some(resampler) => {
                let mut buffer = Vec::new();
                resampler.push(&floats, &mut buffer);
                converted = buffer;
                &converted
            }
            None => &floats,
        };
        self.encode(at_rate, &mut out)?;
        Ok(out)
    }

    /// Encodes what the resampler holds, flushes the encoder and fills the
    /// layout.
    ///
    /// # Returns
    ///
    /// The last bytes.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when the codec library fails.
    pub(crate) fn finish(mut self) -> Result<Vec<u8>> {
        let mut out = std::mem::take(&mut self.head);
        if let Some(resampler) = self.resampler.as_mut() {
            let mut rest = Vec::new();
            resampler.flush(&mut rest);
            self.encode(&rest, &mut out)?;
        }
        match self.inner {
            Inner::Mp3(stream, gate) => {
                let tail = stream.finish()?;
                match gate {
                    Some(mut gate) => {
                        out.extend(gate.pass(tail)?);
                        out.extend(gate.finish());
                    }
                    None => out.extend(tail),
                }
            }
            Inner::Opus(pages) => pages.finish(&mut out)?,
            Inner::Aac(stream, Some((owed, size))) => aac_fill(stream, owed, size, &mut out)?,
            Inner::Aac(stream, None) => out.extend(stream.finish()?.concat()),
        }
        Ok(out)
    }

    /// Encodes `samples` (interleaved floats at the encoding's rate) into
    /// `out`.
    fn encode(&mut self, samples: &[f32], out: &mut Vec<u8>) -> Result<()> {
        match &mut self.inner {
            Inner::Mp3(stream, gate) => {
                let bytes = stream.push(&to_i16(samples))?;
                match gate {
                    Some(gate) => out.extend(gate.pass(bytes)?),
                    None => out.extend(bytes),
                }
            }
            Inner::Opus(pages) => pages.push(samples, out)?,
            Inner::Aac(stream, owed) => {
                for frame in stream.push(&to_i16(samples))? {
                    match owed {
                        Some((0, _)) => {}
                        Some((left, size)) => {
                            check_aac_frame(&frame, *size)?;
                            *left -= 1;
                            out.extend(frame);
                        }
                        None => out.extend(frame),
                    }
                }
            }
        }
        Ok(())
    }
}

/// Floats in `-1.0..1.0` as 16-bit samples.
fn to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|sample| {
            // Clamped into range first, so the cast cannot wrap.
            #[allow(clippy::cast_possible_truncation)]
            let value = (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
            value
        })
        .collect()
}

/// Fails unless an AAC `frame` is the `size` its layout states.
///
/// # Errors
///
/// [`MediaError::Native`] for a frame of another size, which would make
/// the sample's stated size wrong.
fn check_aac_frame(frame: &[u8], size: usize) -> Result<()> {
    if frame.len() == size {
        Ok(())
    } else {
        Err(MediaError::Native(format!(
            "fdk-aac wrote a {} byte frame, not {size}",
            frame.len()
        )))
    }
}

/// Feeds an AAC encoder silence until it has written the `owed` frames
/// (of `size` bytes) its layout still needs, appending them to `out`.
///
/// # Errors
///
/// [`MediaError::Native`] when FDK-AAC fails, writes a frame of another
/// size, or stops writing frames.
fn aac_fill(mut stream: AacStream, mut owed: u64, size: usize, out: &mut Vec<u8>) -> Result<()> {
    let silence = vec![0_i16; usize::try_from(AAC_FRAME_SAMPLES).unwrap_or(1024) * 2];
    // Every whole frame of silence fed past the delay yields a frame.
    let mut budget = owed.saturating_add(8);
    while owed > 0 {
        if budget == 0 {
            return Err(MediaError::Native("fdk-aac stopped writing frames".into()));
        }
        budget -= 1;
        let feed = usize::try_from(AAC_FRAME_SAMPLES).unwrap_or(1024) * stream.channels();
        for frame in stream.push(&silence[..feed])? {
            if owed > 0 {
                check_aac_frame(&frame, size)?;
                owed -= 1;
                out.extend(frame);
            }
        }
    }
    Ok(())
}

/// Holds an MP3 stream to the size its [`SampleLayout`] stated: bytes past
/// it are dropped, and a stream that ends short is padded with silent
/// frames. Every frame of a layout has the same length, so both happen on
/// frame boundaries.
struct ExactBytes {
    /// Audio bytes still owed.
    left: u64,
    /// One silent frame, to pad with.
    silence: Vec<u8>,
    /// The frame header LAME's first frame must start with, until it is
    /// checked.
    header: Option<[u8; 4]>,
}

impl ExactBytes {
    /// Passes on what of `bytes` the layout still has room for.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when LAME's first frame is not at the bit
    /// rate, sample rate and padding the layout states, so the frames
    /// would not be the size it states.
    fn pass(&mut self, mut bytes: Vec<u8>) -> Result<Vec<u8>> {
        if let (Some(header), Some(first)) = (self.header, bytes.get(..3)) {
            // Version, layer, bit rate, sample rate and padding.
            if first[..2] != header[..2] || first[2] & 0xfe != header[2] & 0xfe {
                return Err(MediaError::Native(format!(
                    "lame wrote frame header {first:02x?}, not {:02x?}",
                    &header[..3]
                )));
            }
            self.header = None;
        }
        let room = usize::try_from(self.left).unwrap_or(usize::MAX);
        bytes.truncate(room);
        self.left -= u64::try_from(bytes.len()).unwrap_or(self.left);
        Ok(bytes)
    }

    /// The silent frames that fill what the encoder left short.
    fn finish(self) -> Vec<u8> {
        let frame = u64::try_from(self.silence.len()).unwrap_or(u64::MAX).max(1);
        let count = usize::try_from(self.left / frame).unwrap_or(0);
        self.silence.repeat(count)
    }
}

/// libopus in hard constant bit rate, its packets laid on Ogg pages.
struct OpusPages {
    /// The encoder.
    encoder: Encoder,
    /// Interleaved samples per packet.
    frame: usize,
    /// Samples per channel per packet.
    per_packet: u64,
    /// 48 kHz samples per encoder-rate sample (granule positions count
    /// 48 kHz samples whatever the rate).
    scale: u64,
    /// The encoder's look-ahead, in samples at its rate.
    lookahead: u64,
    /// Bytes every packet has.
    packet_bytes: usize,
    /// Packets on a full page.
    per_page: usize,
    /// Samples not yet a whole packet.
    pending: Vec<f32>,
    /// Encoded packets waiting for their page.
    page: Vec<Vec<u8>>,
    /// Packets encoded so far.
    packets: u64,
    /// Samples per channel of audio fed so far.
    fed: u64,
    /// The layout's packets and samples, when it has one.
    layout: Option<(u64, u64)>,
    /// The next page's sequence number.
    sequence: u32,
    /// Buffer libopus writes one packet into.
    scratch: Vec<u8>,
}

impl OpusPages {
    /// An encoder for `encoding` and the bytes of its two header pages.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when libopus refuses a setting or its
    /// look-ahead is not the one the layout assumes.
    fn new(encoding: SampleEncoding, layout: Option<SampleLayout>) -> Result<(Self, Vec<u8>)> {
        let rate = match encoding.rate_hz {
            8_000 => SampleRate::Hz8000,
            12_000 => SampleRate::Hz12000,
            16_000 => SampleRate::Hz16000,
            24_000 => SampleRate::Hz24000,
            48_000 => SampleRate::Hz48000,
            other => {
                return Err(MediaError::Native(format!(
                    "opus cannot encode at {other} Hz"
                )))
            }
        };
        let channels = if encoding.channels == 1 {
            OpusChannels::Mono
        } else {
            OpusChannels::Stereo
        };
        let opus_error = |what: &str, err: opusic_c::ErrorCode| {
            MediaError::Native(format!("opus {what}: {}", err.message()))
        };
        let mut encoder = Encoder::new(channels, rate, Application::Audio)
            .map_err(|err| opus_error("encoder", err))?;
        encoder
            .set_bitrate(Bitrate::Value(encoding.bitrate_bps))
            .map_err(|err| opus_error("bitrate", err))?;
        encoder
            .set_vbr(false)
            .map_err(|err| opus_error("cbr", err))?;
        encoder
            .set_complexity(10)
            .map_err(|err| opus_error("complexity", err))?;
        let lookahead = u64::from(
            encoder
                .get_look_ahead()
                .map_err(|err| opus_error("look-ahead", err))?,
        );
        if lookahead != opus_lookahead(encoding.rate_hz) {
            return Err(MediaError::Native(format!(
                "opus look-ahead {lookahead} is not the {} a sample assumes",
                opus_lookahead(encoding.rate_hz)
            )));
        }
        let scale = u64::from(48_000 / encoding.rate_hz);
        let per_packet = u64::from(encoding.rate_hz * OPUS_PACKET_MS / 1000);
        let packet_bytes = u64::from(encoding.bitrate_bps / 400);
        let mut pages = Self {
            encoder,
            frame: usize::try_from(per_packet).unwrap_or(960) * usize::from(encoding.channels),
            per_packet,
            scale,
            lookahead,
            packet_bytes: usize::try_from(packet_bytes).unwrap_or(0),
            per_page: usize::try_from(opus_packets_per_page(packet_bytes)).unwrap_or(1),
            pending: Vec::new(),
            page: Vec::new(),
            packets: 0,
            fed: 0,
            layout: layout.map(|layout| (layout.units, layout.samples)),
            sequence: 0,
            scratch: vec![0; 4_000],
        };
        let pre_skip = u16::try_from(lookahead * scale)
            .map_err(|_| MediaError::Native("opus pre-skip out of range".into()))?;
        let mut opus_head = b"OpusHead".to_vec();
        opus_head.push(1);
        opus_head.push(encoding.channels);
        opus_head.extend_from_slice(&pre_skip.to_le_bytes());
        opus_head.extend_from_slice(&encoding.rate_hz.to_le_bytes());
        opus_head.extend_from_slice(&0_i16.to_le_bytes());
        opus_head.push(0);
        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&u32::try_from(OPUS_VENDOR.len()).unwrap_or(0).to_le_bytes());
        tags.extend_from_slice(OPUS_VENDOR);
        tags.extend_from_slice(&0_u32.to_le_bytes());
        let mut head = Vec::new();
        pages.write_page(BEGINNING_OF_STREAM, 0, &[opus_head], &mut head)?;
        pages.write_page(0, 0, &[tags], &mut head)?;
        Ok((pages, head))
    }

    /// Queues samples (interleaved floats at the encoder's rate) and
    /// encodes every whole packet the layout has room for.
    fn push(&mut self, samples: &[f32], out: &mut Vec<u8>) -> Result<()> {
        let frames = samples.len() / usize::from(self.channels()).max(1);
        self.fed += u64::try_from(frames).unwrap_or(0);
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= self.frame {
            let packet: Vec<f32> = self.pending.drain(..self.frame).collect();
            if self.full() {
                continue;
            }
            self.encode(&packet, out)?;
        }
        Ok(())
    }

    /// Interleaved channels.
    fn channels(&self) -> u8 {
        match self.encoder.channels() {
            OpusChannels::Mono => 1,
            OpusChannels::Stereo => 2,
        }
    }

    /// Whether the layout's packets are all encoded.
    fn full(&self) -> bool {
        self.layout
            .is_some_and(|(packets, _)| self.packets >= packets)
    }

    /// Encodes one packet, first writing the queued page when it is full.
    /// A page is written only when another packet needs room, so the last
    /// packets always stay for the end-of-stream page.
    fn encode(&mut self, packet: &[f32], out: &mut Vec<u8>) -> Result<()> {
        let len = self
            .encoder
            .encode_float_to_slice(packet, &mut self.scratch)
            .map_err(|err| MediaError::Native(format!("opus encode: {}", err.message())))?;
        if len != self.packet_bytes {
            return Err(MediaError::Native(format!(
                "opus wrote a {len} byte packet, not {}",
                self.packet_bytes
            )));
        }
        if self.page.len() >= self.per_page {
            let granule = self.packets * self.per_packet * self.scale;
            let packets = std::mem::take(&mut self.page);
            self.write_page(0, granule, &packets, out)?;
        }
        self.page.push(self.scratch[..len].to_vec());
        self.packets += 1;
        Ok(())
    }

    /// Encodes the rest: the partial packet padded with silence, then
    /// silent packets until the layout's count (or, without one, one more
    /// to carry the look-ahead out), and the last page, whose granule ends
    /// the stream at the last sample of audio.
    fn finish(mut self, out: &mut Vec<u8>) -> Result<()> {
        let silence = vec![0.0; self.frame];
        if !self.pending.is_empty() && !self.full() {
            let mut last = std::mem::take(&mut self.pending);
            last.resize(self.frame, 0.0);
            self.encode(&last, out)?;
        }
        let (packets, samples) = match self.layout {
            Some(layout) => layout,
            None => {
                let samples = self.fed;
                let packets = (samples + self.lookahead).div_ceil(self.per_packet).max(1);
                (packets, samples)
            }
        };
        while self.packets < packets {
            self.encode(&silence, out)?;
        }
        let granule = (self.lookahead + samples) * self.scale;
        let last = std::mem::take(&mut self.page);
        self.write_page(END_OF_STREAM, granule, &last, out)
    }

    /// Appends one Ogg page holding `packets`, each ending on it.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when the packets need more than 255 lacing
    /// values.
    fn write_page(
        &mut self,
        flags: u8,
        granule: u64,
        packets: &[Vec<u8>],
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let mut lacing = Vec::new();
        for packet in packets {
            lacing.extend(std::iter::repeat_n(255_u8, packet.len() / 255));
            lacing.push(u8::try_from(packet.len() % 255).unwrap_or(0));
        }
        let segments = u8::try_from(lacing.len())
            .map_err(|_| MediaError::Native("Ogg page needs too many segments".into()))?;
        let mut page = b"OggS\0".to_vec();
        page.push(flags);
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&OGG_SERIAL.to_le_bytes());
        page.extend_from_slice(&self.sequence.to_le_bytes());
        page.extend_from_slice(&0_u32.to_le_bytes());
        page.push(segments);
        page.extend_from_slice(&lacing);
        for packet in packets {
            page.extend_from_slice(packet);
        }
        let crc = ogg_crc(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&page);
        self.sequence = self.sequence.wrapping_add(1);
        Ok(())
    }
}

#[cfg(test)]
#[path = "sample_enc_tests.rs"]
mod tests;
