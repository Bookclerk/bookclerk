//! Book samples encoded for streaming in the formats browsers play: MP3,
//! Opus and AAC-LC in MP4 (`docs/adr/book-samples.md`).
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
//! with `Content-Length` and serve byte ranges while the cut runs. The same
//! facts give the MP4 index of an Opus or AAC sample, which goes out first
//! ([`SampleLayout::mp4_head`]), so a player needs nothing from the end.

use kodecs_opus::{Application, Encoder};

use crate::aac_enc::AacStream;
use crate::mp3::Mp3Stream;
use crate::opus_enc::opus_error;
use crate::resample::Resampler;
use bookclerk_media::sample::{
    opus_lookahead, AAC_FRAME_SAMPLES, ADTS_HEADER_BYTES, OPUS_PACKET_MS,
};
use bookclerk_media::{MediaError, Result, SampleCodec, SampleEncoding, SampleLayout};

/// Encodes a sample: PCM at the source's rate in, the encoding's bytes
/// out, held to its [`SampleLayout`] when it has one.
pub(crate) struct SampleEncoder {
    /// Rate conversion when the source's rate is not the encoding's.
    resampler: Option<Resampler>,
    /// Bytes to send before the first audio (Info frame, MP4 index).
    head: Vec<u8>,
    /// The format's encoder.
    inner: Inner,
}

/// A format's encoder.
enum Inner {
    /// LAME, and the gate holding it to its layout.
    Mp3(Mp3Stream, Option<ExactBytes>),
    /// The Opus encoder and its packets.
    Opus(Box<OpusPackets>),
    /// FDK-AAC, and the frames its layout still owes and their size.
    Aac(AacStream, OwedFrames),
}

impl SampleEncoder {
    /// An encoder for `encoding` fed PCM at `source_hz` with the
    /// encoding's channels.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when the codec library refuses the settings,
    /// or an Opus or AAC sample has no `layout` to write its index from.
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
                let layout = layout.ok_or_else(no_layout)?;
                let packets = OpusPackets::new(encoding, layout)?;
                (layout.mp4_head(), Inner::Opus(Box::new(packets)))
            }
            SampleCodec::Aac => {
                let layout = layout.ok_or_else(no_layout)?;
                let stream =
                    AacStream::new(encoding.rate_hz, encoding.channels, encoding.bitrate_bps)?;
                let owed = OwedFrames {
                    left: layout.units,
                    size: usize::try_from(layout.unit_bytes).unwrap_or(usize::MAX),
                };
                (layout.mp4_head(), Inner::Aac(stream, owed))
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
            Inner::Opus(packets) => packets.finish(&mut out)?,
            Inner::Aac(stream, owed) => aac_fill(stream, owed, &mut out)?,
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
            Inner::Opus(packets) => packets.push(samples, out)?,
            Inner::Aac(stream, owed) => {
                for frame in stream.push(&to_i16(samples))? {
                    owed.pass(&frame, out)?;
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

/// The error for an Opus or AAC sample of unknown length: its index, which
/// goes out first, cannot be written.
fn no_layout() -> MediaError {
    MediaError::Native("a sample in MP4 needs a stated duration".into())
}

/// The AAC frames a sample's layout still needs.
struct OwedFrames {
    /// How many.
    left: u64,
    /// Bytes in each, without its ADTS header.
    size: usize,
}

impl OwedFrames {
    /// Appends one ADTS `frame` to `out` without its header, unless the
    /// layout has all its frames.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] for a frame of another size than the layout
    /// states, which would make the sample's index wrong.
    fn pass(&mut self, frame: &[u8], out: &mut Vec<u8>) -> Result<()> {
        if self.left == 0 {
            return Ok(());
        }
        let header = usize::try_from(ADTS_HEADER_BYTES).unwrap_or(usize::MAX);
        let audio = frame
            .get(header..)
            .filter(|audio| audio.len() == self.size)
            .ok_or_else(|| {
                MediaError::Native(format!(
                    "fdk-aac wrote a {} byte frame, not {}",
                    frame.len(),
                    self.size.saturating_add(header)
                ))
            })?;
        out.extend_from_slice(audio);
        self.left -= 1;
        Ok(())
    }
}

/// Feeds an AAC encoder silence until it has written the `owed` frames its
/// layout still needs, appending them to `out`.
///
/// # Errors
///
/// [`MediaError::Native`] when FDK-AAC fails, writes a frame of another
/// size, or stops writing frames.
fn aac_fill(mut stream: AacStream, mut owed: OwedFrames, out: &mut Vec<u8>) -> Result<()> {
    let frame = usize::try_from(AAC_FRAME_SAMPLES).unwrap_or(1024) * stream.channels();
    let silence = vec![0_i16; frame];
    // Every whole frame of silence fed past the delay yields a frame.
    let mut budget = owed.left.saturating_add(8);
    while owed.left > 0 {
        if budget == 0 {
            return Err(MediaError::Native("fdk-aac stopped writing frames".into()));
        }
        budget -= 1;
        for frame in stream.push(&silence)? {
            owed.pass(&frame, out)?;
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

/// Opus packets of one size, one after another as an MP4 holds them.
///
/// The encoder only writes packets of varying size, so each gets a buffer
/// of the wanted size, which it doesn't pass, and is padded to that size
/// ([`pad_packet`]). From about 64 kbit/s it fills the buffer.
struct OpusPackets {
    /// The encoder.
    encoder: Encoder,
    /// Interleaved samples per packet.
    frame: usize,
    /// Samples not yet a whole packet.
    pending: Vec<f32>,
    /// Packets the layout still needs.
    left: u64,
    /// Buffer the encoder writes one packet into, as long as every packet
    /// of the sample is.
    scratch: Vec<u8>,
}

impl OpusPackets {
    /// An encoder for the packets of `layout`.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when the encoder refuses a setting or its
    /// look-ahead is not the one the layout assumes.
    fn new(encoding: SampleEncoding, layout: SampleLayout) -> Result<Self> {
        let mut encoder = Encoder::new(encoding.rate_hz, encoding.channels, Application::Audio)
            .map_err(|err| opus_error("encoder", err))?;
        encoder
            .set_bitrate(encoding.bitrate_bps)
            .map_err(|err| opus_error("bitrate", err))?;
        let lookahead = encoder
            .lookahead()
            .map_err(|err| opus_error("look-ahead", err))?;
        if u64::try_from(lookahead).ok() != Some(opus_lookahead(encoding.rate_hz)) {
            return Err(MediaError::Native(format!(
                "opus look-ahead {lookahead} is not the {} a sample assumes",
                opus_lookahead(encoding.rate_hz)
            )));
        }
        let per_packet = encoding.rate_hz * OPUS_PACKET_MS / 1000;
        Ok(Self {
            encoder,
            frame: usize::try_from(per_packet).unwrap_or(960) * usize::from(encoding.channels),
            pending: Vec::new(),
            left: layout.units,
            scratch: vec![0; usize::try_from(layout.unit_bytes).unwrap_or(0)],
        })
    }

    /// Queues samples (interleaved floats at the encoder's rate) and
    /// encodes every whole packet the layout has room for.
    fn push(&mut self, samples: &[f32], out: &mut Vec<u8>) -> Result<()> {
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= self.frame {
            let packet: Vec<f32> = self.pending.drain(..self.frame).collect();
            self.encode(&packet, out)?;
        }
        Ok(())
    }

    /// Appends one packet to `out`, unless the layout has all its packets.
    fn encode(&mut self, packet: &[f32], out: &mut Vec<u8>) -> Result<()> {
        if self.left == 0 {
            return Ok(());
        }
        let len = self
            .encoder
            .encode_float(packet, &mut self.scratch)
            .map_err(|err| opus_error("encode", err))?;
        out.extend(pad_packet(&self.scratch[..len], self.scratch.len())?);
        self.left -= 1;
        Ok(())
    }

    /// Encodes the rest: the partial packet padded with silence, then
    /// silent packets until the layout's count.
    fn finish(mut self, out: &mut Vec<u8>) -> Result<()> {
        let mut last = std::mem::take(&mut self.pending);
        if !last.is_empty() {
            last.resize(self.frame, 0.0);
            self.encode(&last, out)?;
        }
        let silence = vec![0.0; self.frame];
        while self.left > 0 {
            self.encode(&silence, out)?;
        }
        Ok(())
    }
}

/// Makes a packet that holds one frame `size` bytes long, with the padding
/// Opus has for constant bit rates (RFC 6716 section 3.2.5): the packet
/// becomes one of frame count code 3, which states its count and padding.
///
/// # Errors
///
/// [`MediaError::Native`] when `packet` is empty, longer than `size` or
/// holds more than one frame, so the sample would not have the size its
/// layout states.
fn pad_packet(packet: &[u8], size: usize) -> Result<Vec<u8>> {
    /// The low two bits of the first byte: the frame count code.
    const COUNT_CODE: u8 = 0b11;
    /// The flag in the second byte that padding follows.
    const PADDED: u8 = 0x40;
    /// Bytes of padding, itself included, a length byte of 255 stands for.
    const LONGEST: usize = 255;
    let missing = size.checked_sub(packet.len());
    let (Some(missing), Some((&toc, frame))) = (missing, packet.split_first()) else {
        return Err(MediaError::Native(format!(
            "opus wrote a {} byte packet for one of {size}",
            packet.len()
        )));
    };
    if missing == 0 {
        return Ok(packet.to_vec());
    }
    if toc & COUNT_CODE != 0 {
        return Err(MediaError::Native(
            "opus wrote a packet of several frames".into(),
        ));
    }
    let mut padded = Vec::with_capacity(size);
    padded.push(toc | COUNT_CODE);
    // One frame, and the padding's length when one extra byte isn't enough.
    if let Some(rest) = (missing - 1).checked_sub(1) {
        padded.push(PADDED | 1);
        padded.extend(std::iter::repeat_n(u8::MAX, rest / LONGEST));
        padded.push(u8::try_from(rest % LONGEST).unwrap_or(0));
    } else {
        padded.push(1);
    }
    padded.extend_from_slice(frame);
    padded.resize(size, 0);
    Ok(padded)
}

#[cfg(test)]
#[path = "sample_enc_tests.rs"]
mod tests;
