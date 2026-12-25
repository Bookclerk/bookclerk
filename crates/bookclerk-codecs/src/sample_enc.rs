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

use kodecs_opus::{Application, Encoder};

use crate::aac_enc::AacStream;
use crate::mp3::Mp3Stream;
use crate::opus_enc::{ogg_crc, opus_error};
use crate::resample::Resampler;
use bookclerk_media::sample::{
    opus_lookahead, opus_packets_per_page, AAC_FRAME_SAMPLES, OPUS_PACKET_MS, OPUS_VENDOR,
};
use bookclerk_media::{MediaError, Result, SampleCodec, SampleEncoding, SampleLayout};

/// Serial number of a sample's Ogg stream.
const OGG_SERIAL: u32 = 0x4243_4C53;

/// Ogg page header flag: the first page.
const BEGINNING_OF_STREAM: u8 = 0x02;

/// Ogg page header flag: the last page.
const END_OF_STREAM: u8 = 0x04;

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
    /// The Opus encoder and its Ogg pages.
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

/// Opus packets of one size, laid on Ogg pages.
///
/// The encoder only writes packets of varying size, so each gets a buffer
/// of the wanted size, which it doesn't pass, and is padded to that size
/// ([`pad_packet`]). From about 64 kbit/s it fills the buffer.
struct OpusPages {
    /// The encoder.
    encoder: Encoder,
    /// Interleaved channels: 1 or 2.
    channels: u8,
    /// Interleaved samples per packet.
    frame: usize,
    /// Samples per channel per packet.
    per_packet: u64,
    /// 48 kHz samples per encoder-rate sample (granule positions count
    /// 48 kHz samples whatever the rate).
    scale: u64,
    /// The encoder's look-ahead, in samples at its rate.
    lookahead: u64,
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
    /// Buffer the encoder writes one packet into, as long as every packet
    /// of the sample is.
    scratch: Vec<u8>,
}

impl OpusPages {
    /// An encoder for `encoding` and the bytes of its two header pages.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when the encoder refuses a setting or its
    /// look-ahead is not the one the layout assumes.
    fn new(encoding: SampleEncoding, layout: Option<SampleLayout>) -> Result<(Self, Vec<u8>)> {
        let mut encoder = Encoder::new(encoding.rate_hz, encoding.channels, Application::Audio)
            .map_err(|err| opus_error("encoder", err))?;
        encoder
            .set_bitrate(encoding.bitrate_bps)
            .map_err(|err| opus_error("bitrate", err))?;
        let lookahead = encoder
            .lookahead()
            .map_err(|err| opus_error("look-ahead", err))?;
        let lookahead = u64::try_from(lookahead).unwrap_or(u64::MAX);
        if lookahead != opus_lookahead(encoding.rate_hz) {
            return Err(MediaError::Native(format!(
                "opus look-ahead {lookahead} is not the {} a sample assumes",
                opus_lookahead(encoding.rate_hz)
            )));
        }
        let scale = u64::from(48_000 / encoding.rate_hz);
        let per_packet = u64::from(encoding.rate_hz * OPUS_PACKET_MS / 1000);
        let packet_bytes = encoding.bitrate_bps / 400;
        let buffer = usize::try_from(packet_bytes).unwrap_or(0);
        let mut pages = Self {
            encoder,
            channels: encoding.channels,
            frame: usize::try_from(per_packet).unwrap_or(960) * usize::from(encoding.channels),
            per_packet,
            scale,
            lookahead,
            per_page: usize::try_from(opus_packets_per_page(u64::from(packet_bytes))).unwrap_or(1),
            pending: Vec::new(),
            page: Vec::new(),
            packets: 0,
            fed: 0,
            layout: layout.map(|layout| (layout.units, layout.samples)),
            sequence: 0,
            scratch: vec![0; buffer],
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
        let frames = samples.len() / usize::from(self.channels).max(1);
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
            .encode_float(packet, &mut self.scratch)
            .map_err(|err| opus_error("encode", err))?;
        let coded = pad_packet(&self.scratch[..len], self.scratch.len())?;
        if self.page.len() >= self.per_page {
            let granule = self.packets * self.per_packet * self.scale;
            let packets = std::mem::take(&mut self.page);
            self.write_page(0, granule, &packets, out)?;
        }
        self.page.push(coded);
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
