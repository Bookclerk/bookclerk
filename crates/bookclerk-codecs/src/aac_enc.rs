//! AAC-LC in ADTS, encoded by FDK AAC with every frame the same size, for
//! book samples whose size is stated before they are encoded
//! ([`crate::sample_enc`]).
//!
//! Setting the peak bit rate to the average leaves the encoder no bit
//! reservoir, so its frames differ by a few bytes at most. It is asked for
//! frames a little shorter than wanted ([`HEADROOM_BYTES`]), and each one is
//! then lengthened with a fill element, which decoders skip
//! ([`lengthen_frame`]).
//!
//! The library is the same one the decoder and the M4B packager use, and
//! runs only inside the confined media worker.

use fdk_aac_rs::encoder::{Aot, Bitrate, ChannelMode, Encoder, EncoderError, ParamId, Transport};

use bookclerk_media::sample::AAC_FRAME_SAMPLES;
use bookclerk_media::{MediaError, Result};

/// Bytes the encoder is asked to leave free in each frame.
///
/// It goes one byte over the average now and then, and a bit rate that is not
/// a whole number of bytes a frame may round up by another.
const HEADROOM_BYTES: u64 = 2;

/// Bytes of an ADTS header without a checksum, as the encoder writes it.
const ADTS_HEADER_BYTES: usize = 7;

/// A constant frame size AAC-LC encoder fed interleaved PCM in pieces.
pub(crate) struct AacStream {
    /// The configured encoder.
    encoder: Encoder,
    /// Interleaved channels in the PCM fed (1 or 2).
    channels: usize,
    /// PCM not yet a whole frame.
    pending: Vec<i16>,
    /// Buffer the encoder writes one frame into.
    out: Vec<u8>,
    /// Bytes every frame is brought to, header included.
    frame_bytes: usize,
}

/// An FDK AAC error as a media error.
fn fdk_error(what: &str, err: impl std::fmt::Display) -> MediaError {
    MediaError::Native(format!("fdk-aac {what}: {err}"))
}

impl AacStream {
    /// An encoder for `channels` channels at `rate_hz`, at `bitrate_bps`
    /// with every frame the same size.
    ///
    /// # Arguments
    ///
    /// * `rate_hz` - A sample rate AAC-LC encodes at.
    /// * `channels` - 1 or 2.
    /// * `bitrate_bps` - The bit rate of the frames written; each is
    ///   `bitrate_bps * 128 / rate_hz` bytes long, rounded down.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK AAC refuses a setting, or would
    /// encode at another bit rate or frame length than asked, or when a
    /// frame at `bitrate_bps` has no room for audio.
    pub(crate) fn new(rate_hz: u32, channels: u8, bitrate_bps: u32) -> Result<Self> {
        let mode = match channels {
            1 => ChannelMode::Mono,
            2 => ChannelMode::Stereo,
            _ => return Err(fdk_error("open", "only mono and stereo are encoded")),
        };
        let frame_bytes =
            u64::from(bitrate_bps) * (AAC_FRAME_SAMPLES / 8) / u64::from(rate_hz.max(1));
        let asked_bytes = frame_bytes.saturating_sub(HEADROOM_BYTES);
        let asked_bps = u32::try_from(asked_bytes * u64::from(rate_hz) / (AAC_FRAME_SAMPLES / 8))
            .map_err(|_| fdk_error("open", "the bit rate is too high"))?;
        let frame_bytes = usize::try_from(frame_bytes)
            .map_err(|_| fdk_error("open", "the bit rate is too high"))?;
        let mut encoder = Encoder::builder()
            .aot(Aot::AacLc)
            .sample_rate(rate_hz)
            .channel_mode(mode)
            .bitrate(Bitrate::Cbr(asked_bps))
            .peak_bitrate(asked_bps)
            .transport(Transport::Adts)
            .afterburner(true)
            .build()
            .map_err(|err| fdk_error("init", err))?;
        let actual = encoder.get(ParamId::Bitrate);
        if actual != asked_bps {
            return Err(MediaError::Native(format!(
                "fdk-aac encodes at {actual} bit/s, not the {asked_bps} asked"
            )));
        }
        let info = encoder.info().map_err(|err| fdk_error("info", err))?;
        if u64::from(info.frame_length()) != AAC_FRAME_SAMPLES {
            return Err(MediaError::Native(format!(
                "fdk-aac frame length {} is not {AAC_FRAME_SAMPLES}",
                info.frame_length()
            )));
        }
        let out_len = usize::try_from(info.max_out_buf_bytes())
            .map_err(|_| MediaError::Native("fdk-aac output buffer size".into()))?;
        Ok(Self {
            encoder,
            channels: usize::from(channels),
            pending: Vec::new(),
            out: vec![0; out_len.max(8_192)],
            frame_bytes,
        })
    }

    /// Interleaved channels in the PCM fed.
    pub(crate) fn channels(&self) -> usize {
        self.channels
    }

    /// Interleaved samples in one frame.
    fn frame(&self) -> usize {
        // 1024 samples per channel; the cast is exact.
        1024 * self.channels
    }

    /// Encodes `pcm` (interleaved, at the encoder's rate and channels).
    ///
    /// # Returns
    ///
    /// The ADTS frames ready so far, one per entry; often none, since the
    /// encoder holds its delay back.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK AAC fails.
    pub(crate) fn push(&mut self, pcm: &[i16]) -> Result<Vec<Vec<u8>>> {
        self.pending.extend_from_slice(pcm);
        let mut frames = Vec::new();
        let frame = self.frame();
        while self.pending.len() >= frame {
            let chunk: Vec<i16> = self.pending.drain(..frame).collect();
            let mut at = 0;
            while at < chunk.len() {
                let (consumed, encoded) = self.encode(Some(&chunk[at..]))?;
                if let Some(encoded) = encoded {
                    frames.push(encoded);
                }
                if consumed == 0 {
                    return Err(MediaError::Native("fdk-aac took no input".into()));
                }
                at += consumed;
            }
        }
        Ok(frames)
    }

    /// Encodes the PCM left (padded with silence to a whole frame) and
    /// drains the encoder.
    ///
    /// # Returns
    ///
    /// The last ADTS frames, one per entry.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK AAC fails.
    #[cfg(test)]
    pub(crate) fn finish(mut self) -> Result<Vec<Vec<u8>>> {
        let mut frames = Vec::new();
        if !self.pending.is_empty() {
            let mut last = std::mem::take(&mut self.pending);
            last.resize(self.frame(), 0);
            frames.extend(self.push(&last)?);
        }
        // Each call drains at most one frame; the delay is two frames.
        for _ in 0..64 {
            match self.encode(None)? {
                (_, Some(encoded)) => frames.push(encoded),
                (_, None) => return Ok(frames),
            }
        }
        Err(MediaError::Native("fdk-aac did not finish draining".into()))
    }

    /// One call of the encoder: `input` samples, or the end of input.
    ///
    /// # Returns
    ///
    /// The interleaved samples it consumed and the frame it wrote, if any.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK AAC fails; the end of a drained
    /// stream is `(0, None)`, not an error.
    fn encode(&mut self, input: Option<&[i16]>) -> Result<(usize, Option<Vec<u8>>)> {
        let result = match input {
            Some(samples) => self.encoder.encode(samples, &mut self.out),
            None => self.encoder.flush(&mut self.out),
        };
        let output = match result {
            Ok(output) => output,
            Err(EncoderError::EncodeEof) => return Ok((0, None)),
            Err(err) => return Err(fdk_error("encode", err)),
        };
        let frame = self
            .out
            .get(..output.out_bytes())
            .filter(|bytes| !bytes.is_empty())
            .map(|bytes| lengthen_frame(bytes, self.frame_bytes))
            .transpose()?;
        Ok((output.in_samples(), frame))
    }
}

/// Brings an ADTS frame to `size` bytes by putting fill elements (ISO/IEC
/// 14496-3, 4.4.2.7) before the element that ends it.
///
/// # Arguments
///
/// * `frame` - One frame with one raw data block and no checksum.
/// * `size` - Its length afterwards, header included.
///
/// # Errors
///
/// [`MediaError::Native`] when the frame is longer than `size`, or is not one
/// the encoder writes.
fn lengthen_frame(frame: &[u8], size: usize) -> Result<Vec<u8>> {
    /// Most bytes one fill element carries: a count of 15, then 255 more
    /// than 14.
    const LARGEST_FILL: usize = 269;

    if frame.len() == size {
        return Ok(frame.to_vec());
    }
    if frame.len() > size {
        return Err(MediaError::Native(format!(
            "fdk-aac wrote a {} byte frame, over {size}",
            frame.len()
        )));
    }
    let malformed = || MediaError::Native("fdk-aac wrote a frame without an end".into());
    // The frame ends with the end element, three set bits, and zeros up to a
    // whole byte.
    let last = *frame.last().ok_or_else(malformed)?;
    let padding = usize::try_from(last.trailing_zeros()).map_err(|_| malformed())?;
    let end = (frame.len() * 8)
        .checked_sub(padding + 3)
        .filter(|end| padding < 8 && *end >= ADTS_HEADER_BYTES * 8)
        .ok_or_else(malformed)?;

    let mut bits = BitWriter {
        bytes: frame.to_vec(),
        at: end,
    };
    bits.bytes.resize(size, 0);
    // Bits to use up before the end element, leaving under a byte unused.
    let mut free = size * 8 - 3 - end;
    while free >= 7 {
        // An element is its id (3 bits) and count (4 bits), a second count
        // (8 bits) from 15 bytes on, and the bytes: zeros, which name the
        // extension type for padding.
        let plain = (free - 7) / 8;
        let fill = if plain < 15 {
            plain
        } else {
            ((free - 15) / 8).min(LARGEST_FILL)
        };
        bits.put(0b110, 3);
        if fill < 15 && plain < 15 {
            bits.put(fill, 4);
            free -= 7;
        } else {
            bits.put(15, 4);
            bits.put(fill - 14, 8);
            free -= 15;
        }
        for _ in 0..fill {
            bits.put(0, 8);
        }
        free -= fill * 8;
    }
    bits.put(0b111, 3);
    // The header states the frame's length in 13 bits, from bit 30.
    bits.at = 30;
    bits.put(size, 13);
    // Zeros after the end element, where the shorter frame had its own.
    let used = size * 8 - free;
    for at in used..size * 8 {
        bits.at = at;
        bits.put(0, 1);
    }
    Ok(bits.bytes)
}

/// Overwrites bits of a buffer, most significant first.
struct BitWriter {
    /// The buffer.
    bytes: Vec<u8>,
    /// The next bit to write, from the start of [`Self::bytes`].
    at: usize,
}

impl BitWriter {
    /// Writes the low `count` bits of `value`; bits past the end of the
    /// buffer are dropped.
    fn put(&mut self, value: usize, count: u32) {
        for bit in (0..count).rev() {
            let mask = 0x80 >> (self.at % 8);
            if let Some(byte) = self.bytes.get_mut(self.at / 8) {
                if (value >> bit) & 1 == 1 {
                    *byte |= mask;
                } else {
                    *byte &= !mask;
                }
            }
            self.at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    // Test code: a stream that does not encode or decode is the test failing.
    #![allow(clippy::unwrap_used)]

    use super::*;
    use fdk_aac_rs::decoder::{DecodeFlags, Decoder, Transport as Input};

    /// A second of `kind`: loud noise, quiet noise, clicks, a rising tone or
    /// silence, in `channels` interleaved channels.
    fn signal(kind: u32, rate_hz: u32, channels: u8) -> Vec<i16> {
        let mut noise = 1_u32;
        let mut pcm = Vec::new();
        for frame in 0..rate_hz {
            let t = f64::from(frame) / f64::from(rate_hz);
            for _ in 0..channels {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let hiss = f64::from(noise >> 16) / 32_768.0 - 1.0;
                let value = match kind {
                    0 => hiss,
                    1 => hiss * 0.03,
                    2 => f64::from(u8::from(frame % 997 == 0)),
                    3 => (t * t * 2_000.0 * std::f64::consts::TAU).sin() * 0.9,
                    _ => 0.0,
                };
                pcm.push((value * 32_767.0) as i16);
            }
        }
        pcm
    }

    /// The samples `frame`s decode to.
    fn decode<'a>(frames: impl IntoIterator<Item = &'a [u8]>) -> Vec<i16> {
        let mut decoder = Decoder::new(Input::Adts).unwrap();
        let mut scratch = vec![0; 16_384];
        let mut pcm = Vec::new();
        for frame in frames {
            assert_eq!(decoder.fill(frame).unwrap(), frame.len());
            let decoded = decoder
                .decode_frame(&mut scratch, DecodeFlags::empty())
                .unwrap();
            assert_eq!(decoded.error(), None);
            pcm.extend_from_slice(decoded.samples());
        }
        pcm
    }

    #[test]
    fn every_frame_has_the_length_asked_for() {
        for rate_hz in [
            8_000_u32, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
        ] {
            for channels in [1, 2_u8] {
                for quarter_bits in [5_u32, 6, 8, 16] {
                    let bitrate_bps =
                        (rate_hz * quarter_bits / 4).max(16_000 * u32::from(channels));
                    let size = usize::try_from(bitrate_bps * 128 / rate_hz).unwrap();
                    for kind in 0..5 {
                        let mut stream = AacStream::new(rate_hz, channels, bitrate_bps).unwrap();
                        let mut frames = stream.push(&signal(kind, rate_hz, channels)).unwrap();
                        frames.extend(stream.finish().unwrap());
                        for frame in &frames {
                            assert_eq!(frame.len(), size);
                        }
                        decode(frames.iter().map(Vec::as_slice));
                    }
                }
            }
        }
    }

    #[test]
    fn a_lengthened_frame_decodes_to_the_same_sound() {
        let mut stream = AacStream::new(44_100, 2, 88_200).unwrap();
        let frames = stream.push(&signal(3, 44_100, 2)).unwrap();
        let plain = decode(frames.iter().map(Vec::as_slice));
        for more in (0..40).chain([200, 269, 270, 271, 272, 273, 600]) {
            let longer: Vec<Vec<u8>> = frames
                .iter()
                .map(|frame| lengthen_frame(frame, frame.len() + more).unwrap())
                .collect();
            for (frame, before) in longer.iter().zip(&frames) {
                assert_eq!(frame.len(), before.len() + more);
            }
            assert!(decode(longer.iter().map(Vec::as_slice)) == plain, "{more}");
        }
    }

    #[test]
    fn a_frame_that_is_too_long_or_has_no_end_is_refused() {
        let frame = [0xff, 0xf1, 0x50, 0x80, 0x01, 0x3f, 0xfc, 0b0000_1110];
        assert!(lengthen_frame(&frame, 7).is_err());
        assert_eq!(lengthen_frame(&frame, 8).unwrap(), frame);
        assert!(lengthen_frame(&[0; 9], 12).is_err());
        assert!(lengthen_frame(&[], 12).is_err());
    }
}
