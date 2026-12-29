//! What a book sample is encoded as, and the size it comes to
//! (`docs/adr/book-samples.md`).
//!
//! The media worker encodes to a [`SampleLayout`] and the host states the
//! size from it, so both compute it here.

/// Samples per channel in one AAC-LC frame.
pub const AAC_FRAME_SAMPLES: u64 = 1024;

/// Samples per channel FDK-AAC holds back before the first frame that
/// carries audio (its codec delay for AAC-LC).
pub const AAC_ENCODER_DELAY: u64 = 2048;

/// Bytes of the ADTS header FDK-AAC writes before each frame, which a sample
/// drops: its MP4 index describes the frames instead.
pub const ADTS_HEADER_BYTES: u64 = 7;

/// Samples of silence LAME puts before the audio (its encoder delay), at
/// the stream's rate.
pub const LAME_ENCODER_DELAY: u64 = 576;

/// Frames a sample's layout leaves after the delayed audio for what
/// LAME's flush writes.
pub const LAME_FLUSH_FRAMES: u64 = 2;

/// The MP3 sample rates a sample is encoded at, in Hz, slowest first: the
/// rates (of MPEG-1, -2 and -2.5) at which every frame of a constant bit
/// rate stream has the same length. The 44.1 kHz family pads some frames
/// by a byte, so a sample's size could not be known before it is encoded.
pub const MP3_RATES_HZ: [u32; 6] = [8_000, 12_000, 16_000, 24_000, 32_000, 48_000];

/// The fastest sample rate ([`MP3_RATES_HZ`]) no faster than `hz`, or the
/// slowest when `hz` is below every one.
#[must_use]
pub fn mp3_rate_for(hz: u32) -> u32 {
    MP3_RATES_HZ
        .iter()
        .rev()
        .copied()
        .find(|&rate| rate <= hz)
        .unwrap_or(MP3_RATES_HZ[0])
}

/// A format a sample is offered in.
///
/// Opus and AAC are laid in MP4 with the index in front, not in Ogg or
/// ADTS: a browser reads the end of an Ogg or ADTS file before it plays it,
/// to learn how long it runs, and the end of a sample still being encoded
/// arrives last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleCodec {
    /// MPEG-1/2 Layer III: plays everywhere.
    Mp3,
    /// Opus in MP4: the best sound for its size.
    Opus,
    /// AAC-LC in MP4.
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
            Self::Opus => "audio/mp4; codecs=opus",
            Self::Aac => "audio/mp4; codecs=mp4a.40.2",
        }
    }

    /// The format a sample of a source is encoded in when this one was asked
    /// for: this one, or MP3 when the source states no duration. An MP4's
    /// index says how long the sample is, and only MP3 plays without it.
    #[must_use]
    pub const fn for_duration(self, duration_ms: Option<u64>) -> Self {
        match duration_ms {
            Some(_) => self,
            None => Self::Mp3,
        }
    }

    /// The `Content-Type` of a sample asked for in this format whose first
    /// bytes are `head`: this format's, or MP3's for a sample that came out
    /// as MP3 instead ([`Self::for_duration`]).
    #[must_use]
    pub fn content_type_of(self, head: &[u8]) -> &'static str {
        match self {
            Self::Opus | Self::Aac if head.get(4..8) == Some(b"ftyp".as_slice()) => {
                self.content_type()
            }
            Self::Opus | Self::Aac | Self::Mp3 => Self::Mp3.content_type(),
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
    #[must_use]
    pub fn rates(self) -> &'static [u32] {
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

/// The rates Opus encodes at, in Hz.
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
pub const OPUS_PACKET_MS: u32 = 20;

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
    pub encoding: SampleEncoding,
    /// Samples per channel of the source the sample holds, at the
    /// encoding's rate.
    pub samples: u64,
    /// Frames or packets of audio.
    pub units: u64,
    /// Bytes in every frame or packet, as the sample holds it.
    pub unit_bytes: u64,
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
    #[must_use]
    pub fn for_samples(encoding: SampleEncoding, samples: u64) -> Option<Self> {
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
                (
                    frames,
                    (bitrate * AAC_FRAME_SAMPLES / 8 / rate).saturating_sub(ADTS_HEADER_BYTES),
                )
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
            SampleCodec::Opus | SampleCodec::Aac => {
                u64::try_from(self.mp4_head().len()).unwrap_or(u64::MAX)
                    + self.units * self.unit_bytes
            }
        }
    }

    /// What an Opus or AAC sample opens with: an MP4's `ftyp` and `moov`
    /// boxes and the header of the `mdat` box its frames follow in. The
    /// index is complete because every frame has one size, so a player
    /// knows the running time, and where to seek to, from the first bytes.
    #[must_use]
    pub fn mp4_head(&self) -> Vec<u8> {
        crate::sample_mp4::head(self)
    }

    /// Bytes of MP3 audio after the Info frame.
    #[must_use]
    pub fn mp3_audio_bytes(&self) -> u64 {
        self.units * self.unit_bytes
    }

    /// An MP3 frame header of this stream: sync, MPEG version, layer III,
    /// no CRC, the bit rate and sample rate, no padding, mono or joint
    /// stereo, original.
    #[must_use]
    pub fn mp3_header(&self) -> [u8; 4] {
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
    #[must_use]
    pub fn mp3_silent_frame(&self) -> Vec<u8> {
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
    #[must_use]
    pub fn mp3_info_frame(&self) -> Vec<u8> {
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

/// The Opus encoder's look-ahead in `Application::Audio` at `rate_hz`, in samples:
/// 6.5 ms.
#[must_use]
pub fn opus_lookahead(rate_hz: u32) -> u64 {
    u64::from(rate_hz) * 13 / 2000
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every rate and channel count a format encodes at.
    fn shapes(codec: SampleCodec) -> Vec<(u32, u8)> {
        codec
            .rates()
            .iter()
            .flat_map(|rate| [(*rate, 1), (*rate, 2)])
            .collect()
    }

    /// A sample is encoded at a rate MP3 has.
    #[test]
    fn a_sample_is_encoded_at_an_mp3_rate() {
        assert_eq!(mp3_rate_for(37_800), 32_000);
        assert_eq!(mp3_rate_for(44_100), 32_000);
        assert_eq!(mp3_rate_for(6_000), 8_000);
        assert_eq!(mp3_rate_for(96_000), 48_000);
    }

    #[test]
    fn formats_have_names_types_and_wire_bytes() {
        for codec in SampleCodec::PREFERRED {
            assert_eq!(SampleCodec::from_name(codec.name()), Some(codec));
            assert_eq!(SampleCodec::from_wire(codec.wire()), Some(codec));
            assert!(codec.content_type().starts_with("audio/"));
        }
        for codec in [SampleCodec::Opus, SampleCodec::Aac] {
            assert_eq!(codec.for_duration(Some(1)), codec);
            assert_eq!(codec.for_duration(None), SampleCodec::Mp3);
            let encoding = SampleEncoding::for_source(codec, 48_000, 2, None);
            let head = SampleLayout::for_samples(encoding, 48_000)
                .unwrap()
                .mp4_head();
            assert_eq!(codec.content_type_of(&head), codec.content_type());
            assert_eq!(codec.content_type_of(&[0xff; 12]), "audio/mpeg");
            assert_eq!(codec.content_type_of(&[]), "audio/mpeg");
        }
        assert_eq!(SampleCodec::from_name("flac"), None);
        assert_eq!(SampleCodec::from_wire(3), None);
        assert_eq!(SampleCodec::PREFERRED.last(), Some(&SampleCodec::Mp3));
    }

    #[test]
    fn a_sample_keeps_the_source_channels_and_about_its_bit_rate() {
        // A 64 kbit/s stereo source.
        let size = 64_000 / 8 * 600;
        let bps = source_bitrate(size, Some(600_000));
        assert_eq!(bps, Some(64_000));
        let mp3 = SampleEncoding::for_source(SampleCodec::Mp3, 44_100, 2, bps);
        assert_eq!(
            (mp3.rate_hz, mp3.channels, mp3.bitrate_bps),
            (32_000, 2, 64_000)
        );
        let opus = SampleEncoding::for_source(SampleCodec::Opus, 44_100, 2, bps);
        assert_eq!(
            (opus.rate_hz, opus.channels, opus.bitrate_bps),
            (48_000, 2, 64_000)
        );
        let aac = SampleEncoding::for_source(SampleCodec::Aac, 44_100, 2, bps);
        assert_eq!((aac.rate_hz, aac.channels), (44_100, 2));
        // The next whole-byte frame at or above 64 kbit/s: 192 bytes.
        assert_eq!(aac.bitrate_bps, 66_150);
        // A source with more channels is folded to stereo; mono stays mono.
        assert_eq!(
            SampleEncoding::for_source(SampleCodec::Opus, 48_000, 6, bps).channels,
            2
        );
        assert_eq!(
            SampleEncoding::for_source(SampleCodec::Opus, 48_000, 1, bps).channels,
            1
        );
        // No duration, no bit rate: 64 kbit/s a channel.
        assert_eq!(source_bitrate(1, None), None);
        let guess = SampleEncoding::for_source(SampleCodec::Mp3, 48_000, 2, None);
        assert_eq!(guess.bitrate_bps, 128_000);
        // A very rich source is capped.
        let rich = Some(2_000_000);
        assert_eq!(
            SampleEncoding::for_source(SampleCodec::Mp3, 48_000, 2, rich).bitrate_bps,
            320_000
        );
        assert_eq!(
            SampleEncoding::for_source(SampleCodec::Mp3, 8_000, 1, rich).bitrate_bps,
            64_000
        );
        assert_eq!(
            SampleEncoding::for_source(SampleCodec::Opus, 48_000, 2, rich).bitrate_bps,
            256_000
        );
    }

    #[test]
    fn the_host_states_the_encoding_the_worker_picks() {
        for codec in SampleCodec::PREFERRED {
            for source_hz in [6_000, 8_000, 11_025, 22_050, 37_800, 44_100, 48_000, 96_000] {
                for channels in [1, 2, 6] {
                    for bps in [None, Some(20_000), Some(64_000), Some(900_000)] {
                        let picked = SampleEncoding::for_source(codec, source_hz, channels, bps);
                        let stated = SampleEncoding::stated(
                            codec,
                            picked.rate_hz,
                            u16::from(picked.channels),
                            bps,
                        );
                        assert_eq!(stated, Some(picked), "{codec:?} {source_hz} {channels}");
                    }
                }
            }
        }
        assert_eq!(
            SampleEncoding::stated(SampleCodec::Mp3, 44_100, 1, None),
            None
        );
        assert_eq!(
            SampleEncoding::stated(SampleCodec::Opus, 44_100, 1, None),
            None
        );
        assert_eq!(
            SampleEncoding::stated(SampleCodec::Aac, 48_000, 3, None),
            None
        );
    }

    #[test]
    fn every_bit_rate_gives_frames_of_whole_bytes() {
        for codec in SampleCodec::PREFERRED {
            for (rate, channels) in shapes(codec) {
                for bps in [None, Some(1), Some(33_333), Some(97_000), Some(10_000_000)] {
                    let encoding = SampleEncoding {
                        codec,
                        rate_hz: rate,
                        channels,
                        bitrate_bps: bitrate_for(codec, rate, channels, bps),
                    };
                    let bits = u64::from(encoding.bitrate_bps);
                    let per_unit = match codec {
                        SampleCodec::Mp3 if rate >= 32_000 => bits * 1152,
                        SampleCodec::Mp3 => bits * 576,
                        SampleCodec::Opus => bits * u64::from(rate) / 50,
                        SampleCodec::Aac => bits * 1024,
                    };
                    assert_eq!(
                        per_unit % (8 * u64::from(rate)),
                        0,
                        "{codec:?} {rate} Hz {channels} ch at {bits} bit/s"
                    );
                }
            }
        }
    }

    #[test]
    fn a_layout_needs_a_stated_duration() {
        let encoding = SampleEncoding::for_source(SampleCodec::Opus, 48_000, 1, None);
        assert_eq!(SampleLayout::of(encoding, 0, None, 1_000), None);
        // What is left of the source, not the length asked for.
        assert_eq!(
            SampleLayout::of(encoding, 1_000, Some(3_000), 60_000),
            SampleLayout::for_samples(encoding, 96_000)
        );
    }
}
