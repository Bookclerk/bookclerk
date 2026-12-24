//! WMA, AC-3, E-AC-3 and AMR, which Symphonia has no decoders for, read
//! through the `karbon-audio` crate.
//!
//! karbon-audio reads a whole file: its container and its codec together.
//! [`KarbonReader`] presents that to the decode front ([`crate::decode`]) as
//! a Symphonia format reader whose one track is float PCM, which Symphonia's
//! own PCM decoder then passes on.
//!
//! It is used for the containers Symphonia does not read (ASF, raw
//! AC-3/E-AC-3, raw AMR) and for AMR in 3GP, which Symphonia's MP4 reader
//! does not name. AC-3 and E-AC-3 in MP4 or Matroska stay with Symphonia's
//! reader, so the track played is the one chosen there: its packets, which
//! together are a raw stream, are handed on as one ([`TrackBytes`]).
//!
//! Everything here runs inside the media worker's confinement, like every
//! other decoder; nothing opens files or networks.

use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, PoisonError};

use karbon_audio::decoder::{
    open_audio_decoder_from, AudioBlock, AudioDecoder, AudioPlanes, AudioSpec, DecoderOptions,
    SampleFormat,
};
use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::audio::well_known::{CODEC_ID_AC3, CODEC_ID_EAC3, CODEC_ID_PCM_F32LE};
use symphonia::core::codecs::audio::AudioCodecParameters;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::common::FourCc;
use symphonia::core::errors::{
    decode_error, seek_error, unsupported_error, Error as SymphoniaError, Result, SeekErrorKind,
};
use symphonia::core::formats::{
    FormatId, FormatInfo, FormatReader, MediaInfo, SeekMode, SeekTo, SeekedTo, Track, TrackFlags,
    TrackType,
};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::{Metadata, MetadataLog};
use symphonia::core::packet::Packet;
use symphonia::core::units::{Duration, Time, TimeBase, Timestamp};

use crate::asf::{AsfFrom, AsfLayout, HEADER_OBJECT};
use crate::decode::{open_reader, probe, Opened, OpenedAudio};
use bookclerk_media::{MediaError, MAX_SAMPLE_RATE_HZ};

/// What [`KarbonReader::format_info`] answers.
const FORMAT_INFO: FormatInfo = FormatInfo {
    format: FormatId::new(FourCc::new(*b"bckb")),
    short_name: "karbon",
    long_name: "karbon-audio (WMA, AC-3, E-AC-3, AMR)",
};

/// Bytes [`sniff`] needs to decide.
const SNIFF_LEN: usize = 16;

/// Whether `head`, the first bytes of a file, starts a container only
/// karbon-audio reads: ASF, raw AMR (`#!AMR`) or a raw AC-3/E-AC-3 stream
/// (sync word `0x0B77` at offset 0).
///
/// Checked before Symphonia's probe, which might otherwise mistake a raw
/// stream for MPEG audio while hunting for frame syncs.
fn sniff(head: &[u8]) -> bool {
    head.starts_with(&HEADER_OBJECT)
        || head.starts_with(b"#!AMR")
        || head.starts_with(&[0x0B, 0x77])
}

/// The speaker positions of `count` decoded channels.
///
/// karbon-audio gives channels in the order of the WAVE channel mask but
/// not the mask, so each count gets its usual layout. The first two are the
/// front pair in every layout of more than one channel; a less usual layout
/// only changes how the others fold to stereo, and none is lost.
fn layout(count: u16) -> Channels {
    let front = Position::FRONT_LEFT | Position::FRONT_RIGHT;
    let centre = front | Position::FRONT_CENTER;
    let side = Position::SIDE_LEFT | Position::SIDE_RIGHT;
    let rear = Position::REAR_LEFT | Position::REAR_RIGHT;
    let positions = match count {
        1 => Position::FRONT_CENTER,
        2 => front,
        3 => centre,
        4 => centre | Position::REAR_CENTER,
        5 => centre | side,
        6 => centre | Position::LFE1 | side,
        7 => centre | Position::LFE1 | Position::REAR_CENTER | side,
        8 => centre | Position::LFE1 | rear | side,
        _ => return Channels::Discrete(count),
    };
    Channels::Positioned(positions)
}

/// Appends the samples of `block` to `out`, interleaved, as little-endian
/// 32-bit floats.
///
/// # Returns
///
/// Whether the block held PCM. Direct Stream Digital, which no codec this
/// module opens decodes to, is refused.
fn interleave(block: &AudioBlock<'_>, out: &mut Vec<u8>) -> bool {
    let channels = usize::from(block.spec.channels);
    out.reserve(block.frames.saturating_mul(channels).saturating_mul(4));
    match (block.planes, block.spec.format) {
        (AudioPlanes::Float(planes), _) if planes.len() >= channels => {
            for frame in 0..block.frames {
                for plane in &planes[..channels] {
                    let sample = plane.get(frame).copied().unwrap_or_default();
                    out.extend_from_slice(&sample.to_le_bytes());
                }
            }
            true
        }
        (AudioPlanes::Int(planes), SampleFormat::Int { bits })
            if planes.len() >= channels && (1..=32).contains(&bits) =>
        {
            let scale = 0.5f64.powi(i32::from(bits) - 1);
            for frame in 0..block.frames {
                for plane in &planes[..channels] {
                    let sample = plane.get(frame).copied().unwrap_or_default();
                    // Rounding to the 24 bits an f32 holds is well below the
                    // 16 bits the decode front keeps.
                    #[allow(clippy::cast_possible_truncation)]
                    let sample = (f64::from(sample) * scale) as f32;
                    out.extend_from_slice(&sample.to_le_bytes());
                }
            }
            true
        }
        _ => false,
    }
}

/// A Symphonia reader shared between a [`KarbonReader`], which seeks it,
/// and the [`TrackBytes`] its decoder reads. Never contended.
type SharedFormat = Arc<Mutex<Demuxed>>;

/// A Symphonia reader that can go on after its end.
struct Demuxed {
    /// The file it reads.
    source: SharedSource,
    /// The reader.
    format: Box<dyn FormatReader>,
    /// Whether it has said there are no more packets.
    ended: bool,
}

impl Demuxed {
    /// Seeks to `to`.
    ///
    /// Symphonia's MP4 reader reads nothing more once it has ended, also
    /// after seeking back, so the file is then opened again.
    ///
    /// # Errors
    ///
    /// The reader's.
    fn seek(&mut self, to: SeekTo) -> Result<SeekedTo> {
        if self.ended {
            self.source.rewind()?;
            self.format = probe(Box::new(self.source.clone()), true)
                .map_err(|err| std::io::Error::other(err.to_string()))?;
            self.ended = false;
        }
        self.format.seek(SeekMode::Accurate, to)
    }

    /// The next packet of any track, or `None` at the end.
    ///
    /// # Errors
    ///
    /// The reader's, except where it has ended before.
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        match self.format.next_packet() {
            Ok(None) => {
                self.ended = true;
                Ok(None)
            }
            Err(SymphoniaError::DecodeError(_)) if self.ended => Ok(None),
            other => other,
        }
    }
}

/// The packets of one track of a Symphonia reader, as one run of bytes.
///
/// karbon-audio probes a source by seeking near its start, then reads on.
/// So the last [`Self::WINDOW`] bytes are kept to go back to, and the end,
/// which is not known, is reported far past the audio, where nothing is
/// read.
struct TrackBytes {
    /// The reader.
    format: SharedFormat,
    /// The track whose packets are read.
    track_id: u32,
    /// The bytes kept.
    kept: Vec<u8>,
    /// The position of the first byte kept.
    kept_from: u64,
    /// The read position.
    position: u64,
}

impl TrackBytes {
    /// Bytes that can always be gone back to (1 MiB).
    const WINDOW: usize = 1 << 20;
    /// The length reported, past any real track (1 TiB).
    const LENGTH: u64 = 1 << 40;

    /// The bytes of track `track_id` from where `format` is now.
    fn new(format: SharedFormat, track_id: u32) -> Self {
        Self {
            format,
            track_id,
            kept: Vec::new(),
            kept_from: 0,
            position: 0,
        }
    }

    /// The position after the last byte kept.
    fn kept_to(&self) -> u64 {
        self.kept_from
            .saturating_add(u64::try_from(self.kept.len()).unwrap_or(u64::MAX))
    }

    /// Reads the track's next packet into [`Self::kept`].
    ///
    /// # Returns
    ///
    /// Whether there was one.
    ///
    /// # Errors
    ///
    /// An I/O error when the container cannot be read further.
    fn fill(&mut self) -> std::io::Result<bool> {
        let mut format = self.format.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match format.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track_id => {
                    if self.kept.len() > 2 * Self::WINDOW {
                        let drop = self.kept.len() - Self::WINDOW;
                        self.kept.drain(..drop);
                        self.kept_from += u64::try_from(drop).map_err(std::io::Error::other)?;
                    }
                    self.kept.extend_from_slice(&packet.data);
                    return Ok(true);
                }
                Ok(Some(_)) => {}
                Ok(None) => return Ok(false),
                Err(SymphoniaError::IoError(err)) => return Err(err),
                Err(err) => return Err(std::io::Error::other(err)),
            }
        }
    }
}

impl Read for TrackBytes {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while !buf.is_empty() && self.position == self.kept_to() {
            if !self.fill()? {
                return Ok(0);
            }
        }
        let Some(from) = self.position.checked_sub(self.kept_from) else {
            return Err(std::io::Error::other("seek too far back in a track"));
        };
        let from = usize::try_from(from).unwrap_or(usize::MAX);
        let rest = self.kept.get(from..).unwrap_or_default();
        let len = rest.len().min(buf.len());
        buf[..len].copy_from_slice(&rest[..len]);
        self.position += u64::try_from(len).map_err(std::io::Error::other)?;
        Ok(len)
    }
}

impl Seek for TrackBytes {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => Self::LENGTH.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
        };
        self.position =
            target.ok_or_else(|| std::io::Error::other("seek before the start of the track"))?;
        Ok(self.position)
    }
}

/// What a [`KarbonReader`]'s decoder reads, and so how it seeks.
enum Input {
    /// A whole file, which the decoder seeks in itself.
    File,
    /// An ASF file, which is opened again from a later packet.
    Asf(SharedSource, AsfLayout),
    /// A track of a Symphonia reader, which seeks.
    Track(SharedFormat, Track),
}

/// How long before a seek's target decoding starts, in milliseconds: the
/// decoder needs a few frames before its output is right.
const SEEK_LEAD_MS: u64 = 500;

/// A Symphonia format reader over a karbon-audio decoder.
pub(crate) struct KarbonReader {
    /// The decoder, from the start of the file or the last seek.
    /// `FormatReader` must be `Sync`; every use goes through `&mut self`
    /// ([`Mutex::get_mut`]), so the lock is never taken.
    decoder: Mutex<Box<dyn AudioDecoder>>,
    /// What it reads.
    input: Input,
    /// Rate, channels and sample format of every block.
    spec: AudioSpec,
    /// The one track: float PCM, timed in samples.
    tracks: Vec<Track>,
    /// Media timing, from the track.
    media: MediaInfo,
    /// Always empty: tags are read by `bookclerk-tags`, not here.
    metadata: MetadataLog,
    /// The sample the next block starts at.
    next_ts: u64,
    /// Samples still to drop from the next blocks, to land on a seek's
    /// target.
    skip: u64,
}

impl KarbonReader {
    /// Opens the file in `source`, whose track is called `track_id`.
    ///
    /// # Errors
    ///
    /// An unsupported-format error when karbon-audio does not read the file
    /// or its audio has no usable layout.
    fn open(mut source: SharedSource, track_id: u32) -> Result<Self> {
        source.rewind()?;
        let mut head = [0u8; 16];
        let input = if source.read_exact(&mut head).is_ok() && head == HEADER_OBJECT {
            // Checks the numbers the decoder computes with before it does.
            let layout = AsfLayout::read(&mut source).map_err(refused)?;
            Input::Asf(source.clone(), layout)
        } else {
            Input::File
        };
        source.rewind()?;
        let decoder = open_decoder(source).map_err(refused)?;
        let frames = decoder.estimated_total_frames();
        Self::new(decoder, input, track_id, frames)
    }

    /// Opens an AC-3 or E-AC-3 `track` of `format`, which reads `source`.
    ///
    /// # Errors
    ///
    /// An unsupported-format error when karbon-audio does not read the
    /// track or its audio has no usable layout.
    fn open_track(
        source: SharedSource,
        format: Box<dyn FormatReader>,
        track: Track,
    ) -> Result<Self> {
        let format = Arc::new(Mutex::new(Demuxed {
            source,
            format,
            ended: false,
        }));
        let bytes = TrackBytes::new(Arc::clone(&format), track.id);
        let decoder = open_decoder(bytes).map_err(refused)?;
        let frames = track
            .duration
            .zip(track.time_base)
            .and_then(|(duration, base)| base.calc_duration(duration))
            .and_then(|time| u64::try_from(time.as_millis()).ok())
            .map(|ms| ms.saturating_mul(u64::from(decoder.spec().sample_rate)) / 1000);
        let id = track.id;
        Self::new(decoder, Input::Track(format, track), id, frames)
    }

    /// A reader over `decoder`.
    ///
    /// # Arguments
    ///
    /// * `decoder` - The decoder, at the start.
    /// * `input` - What it reads.
    /// * `track_id` - The container's id for the track.
    /// * `frames` - The length in samples per channel, when known.
    ///
    /// # Errors
    ///
    /// An unsupported-format error when the audio has no usable layout.
    fn new(
        decoder: Box<dyn AudioDecoder>,
        input: Input,
        track_id: u32,
        frames: Option<u64>,
    ) -> Result<Self> {
        let spec = decoder.spec();
        let rate = Some(spec.sample_rate).filter(|rate| (1..=MAX_SAMPLE_RATE_HZ).contains(rate));
        let Some(time_base) = rate.and_then(|rate| TimeBase::try_new(1, rate)) else {
            return unsupported_error("karbon: unusable sample rate");
        };
        if spec.channels == 0 {
            return unsupported_error("karbon: no channels");
        }
        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_PCM_F32LE)
            .with_sample_rate(spec.sample_rate)
            .with_channels(layout(spec.channels));
        let mut track = Track::new(track_id);
        track
            .with_codec_params(CodecParameters::Audio(params))
            .with_time_base(time_base)
            .with_flags(TrackFlags::DEFAULT);
        if let Some(frames) = frames {
            track.with_duration(Duration::new(frames));
        }
        let tracks = vec![track];
        Ok(Self {
            decoder: Mutex::new(decoder),
            input,
            spec,
            media: MediaInfo::from_tracks(&tracks),
            tracks,
            metadata: MetadataLog::default(),
            next_ts: 0,
            skip: 0,
        })
    }

    /// The container's id for the track.
    fn track_id(&self) -> u32 {
        self.tracks.first().map_or(0, |track| track.id)
    }

    /// The decoder.
    fn decoder(&mut self) -> &mut dyn AudioDecoder {
        self.decoder
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
    }

    /// Opens a decoder on the input from a little before `ms`, when the
    /// input rather than the decoder seeks.
    ///
    /// # Returns
    ///
    /// The decoder and the time in milliseconds it starts at, or `None` when
    /// the decoder in use should seek itself.
    ///
    /// # Errors
    ///
    /// The input's errors, or the decoder's when it refuses the audio there.
    fn open_from(&mut self, ms: u64) -> Result<Option<(Box<dyn AudioDecoder>, u64)>> {
        let lead = ms.saturating_sub(SEEK_LEAD_MS);
        match &mut self.input {
            Input::File => Ok(None),
            Input::Asf(source, layout) => {
                // The decoder's own seek would read the whole file.
                let (packet, start_ms) = layout.packet_before(source, lead)?.unwrap_or((0, 0));
                let from = AsfFrom::new(source.clone(), *layout, packet);
                Ok(Some((open_decoder(from)?, start_ms)))
            }
            Input::Track(format, track) => {
                let to = SeekTo::Time {
                    time: Time::from_millis_u64(lead),
                    track_id: Some(track.id),
                };
                let seeked = format
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .seek(to)?;
                let start_ms = track
                    .time_base
                    .and_then(|base| base.calc_time(seeked.actual_ts))
                    .and_then(|time| u64::try_from(time.as_millis()).ok())
                    .unwrap_or(lead);
                let bytes = TrackBytes::new(Arc::clone(format), track.id);
                Ok(Some((open_decoder(bytes)?, start_ms)))
            }
        }
    }
}

/// Opens karbon-audio's decoder for what `source` holds.
///
/// # Errors
///
/// The decoder's, when it does not read the source.
fn open_decoder(
    source: impl Read + Seek + Send + 'static,
) -> std::io::Result<Box<dyn AudioDecoder>> {
    open_audio_decoder_from(Box::new(source), DecoderOptions::default())
}

/// The error for a file karbon-audio does not open.
fn refused(_: std::io::Error) -> SymphoniaError {
    SymphoniaError::Unsupported("karbon: this file cannot be read")
}

impl FormatReader for KarbonReader {
    fn format_info(&self) -> &FormatInfo {
        &FORMAT_INFO
    }

    fn media_info(&self) -> &MediaInfo {
        &self.media
    }

    fn metadata(&mut self) -> Metadata<'_> {
        self.metadata.metadata()
    }

    fn seek(&mut self, _mode: SeekMode, to: SeekTo) -> Result<SeekedTo> {
        let required = match to {
            SeekTo::Timestamp { ts, .. } => Some(ts),
            SeekTo::Time { time, .. } => TimeBase::try_new(1, self.spec.sample_rate)
                .and_then(|base| base.calc_timestamp(time)),
        };
        let Some((required, target)) =
            required.and_then(|ts| Some((ts, u64::try_from(ts.get()).ok()?)))
        else {
            return seek_error(SeekErrorKind::OutOfRange);
        };
        let rate = u64::from(self.spec.sample_rate);
        let ms = target.saturating_mul(1000) / rate;
        match self.open_from(ms) {
            Ok(Some((decoder, start_ms))) if decoder.spec() == self.spec => {
                self.decoder = Mutex::new(decoder);
                self.next_ts = start_ms.saturating_mul(rate) / 1000;
                self.skip = target.saturating_sub(self.next_ts);
            }
            Ok(None) => {
                self.next_ts = match self.decoder().seek(target) {
                    Ok(at) => at,
                    Err(_) => return seek_error(SeekErrorKind::Unseekable),
                };
                self.skip = 0;
            }
            Ok(Some(_)) | Err(_) => return seek_error(SeekErrorKind::Unseekable),
        }
        let actual = i64::try_from(self.next_ts.saturating_add(self.skip)).unwrap_or(i64::MAX);
        Ok(SeekedTo {
            track_id: self.track_id(),
            required_ts: required,
            actual_ts: Timestamp::new(actual),
        })
    }

    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let spec = self.spec;
        loop {
            let mut data = Vec::new();
            let block = match self.decoder().next_block() {
                Ok(Some(block)) => block,
                Ok(None) => return Ok(None),
                Err(_) => return decode_error("karbon: the file could not be read"),
            };
            if block.spec != spec || !interleave(&block, &mut data) {
                return decode_error("karbon: the audio changes its layout partway");
            }
            let frames = u64::try_from(block.frames).unwrap_or(u64::MAX);
            let dropped = self.skip.min(frames);
            self.skip -= dropped;
            self.next_ts = self.next_ts.saturating_add(frames);
            if dropped == frames {
                continue;
            }
            // `dropped` is under `frames`, whose samples are in `data`.
            let bytes = usize::try_from(dropped).unwrap_or(0) * usize::from(spec.channels) * 4;
            data.drain(..bytes);
            let left = frames - dropped;
            let start = i64::try_from(self.next_ts - left).unwrap_or(i64::MAX);
            return Ok(Some(Packet::new(
                self.track_id(),
                Timestamp::new(start),
                Duration::new(left),
                data,
            )));
        }
    }

    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        // The source now belongs to the decoder and goes with it. No caller
        // rereads a file after this reader; an empty stream keeps the
        // trait's contract without handing back half-read state.
        MediaSourceStream::new(Box::new(Cursor::new(Vec::new())), Default::default())
    }
}

/// Opens `source` for decoding, through karbon-audio where Symphonia cannot.
///
/// Files [`sniff`] claims go straight to [`KarbonReader`]. Everything else
/// is probed by Symphonia. An AC-3 or E-AC-3 track it chooses is decoded
/// from its packets; a file with only tracks it cannot name (AMR in 3GP) is
/// opened again through karbon-audio.
///
/// # Arguments
///
/// * `source` - The whole media file.
/// * `seek_index` - Build Symphonia's seek index up front.
///
/// # Errors
///
/// What [`crate::decode::open_audio`] documents.
pub(crate) fn open_audio(
    source: Box<dyn MediaSource>,
    seek_index: bool,
) -> bookclerk_media::Result<OpenedAudio> {
    let mut source = SharedSource::new(source);
    if sniffed(&mut source)? {
        let reader = KarbonReader::open(source, 0)
            .map_err(|err| MediaError::Native(format!("probe failed: {err}")))?;
        return ready(open_reader(Box::new(reader))?);
    }
    let format = probe(Box::new(source.clone()), seek_index)?;
    let chosen = format.default_track(TrackType::Audio).cloned();
    if let Some(track) = chosen.as_ref().filter(|track| is_ac3(track)) {
        let reader = KarbonReader::open_track(source, format, track.clone())
            .map_err(|err| MediaError::Native(format!("decoder init failed: {err}")))?;
        return ready(open_reader(Box::new(reader))?);
    }
    // karbon-audio takes the first audio track it knows, so it is only asked
    // when Symphonia named none.
    let unnamed = format
        .tracks()
        .iter()
        .find(|track| track.codec_params.is_none())
        .map(|track| track.id)
        .filter(|_| chosen.is_none());
    match (open_reader(format)?, unnamed) {
        (Opened::NoDecoder(reason), Some(track_id)) => match KarbonReader::open(source, track_id) {
            Ok(reader) => ready(open_reader(Box::new(reader))?),
            Err(_) => Err(MediaError::Native(reason)),
        },
        (opened, _) => ready(opened),
    }
}

/// Whether Symphonia read `track` as AC-3 or E-AC-3.
fn is_ac3(track: &Track) -> bool {
    matches!(
        &track.codec_params,
        Some(CodecParameters::Audio(params))
            if params.codec == CODEC_ID_AC3 || params.codec == CODEC_ID_EAC3
    )
}

/// The opened stream, or the reason there is no decoder for it.
fn ready(opened: Opened) -> bookclerk_media::Result<OpenedAudio> {
    match opened {
        Opened::Ready(opened) => Ok(opened),
        Opened::NoDecoder(reason) => Err(MediaError::Native(reason)),
    }
}

/// Whether the start of `source` is a container only karbon-audio reads.
/// Leaves the source at its start.
///
/// # Errors
///
/// An I/O error from reading or rewinding the source.
fn sniffed(source: &mut SharedSource) -> bookclerk_media::Result<bool> {
    let mut head = [0u8; SNIFF_LEN];
    let mut filled = 0;
    while filled < head.len() {
        match source.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    source.rewind()?;
    Ok(sniff(&head[..filled]))
}

/// A media source two readers can take turns on: Symphonia's probe gets
/// one handle, and the other reopens the file through karbon-audio once
/// Symphonia's reader has been dropped. Only one reader uses it at a
/// time, so the lock is never contended.
#[derive(Clone)]
struct SharedSource(Arc<Mutex<Box<dyn MediaSource>>>);

impl SharedSource {
    /// Shares `source`.
    fn new(source: Box<dyn MediaSource>) -> Self {
        Self(Arc::new(Mutex::new(source)))
    }

    /// Seeks back to the start of the file.
    ///
    /// # Errors
    ///
    /// The source's seek error.
    fn rewind(&self) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seek(SeekFrom::Start(0))
            .map(|_| ())
    }
}

impl Read for SharedSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .read(buf)
    }
}

impl Seek for SharedSource {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seek(pos)
    }
}

impl MediaSource for SharedSource {
    fn is_seekable(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .byte_len()
    }
}

#[cfg(test)]
#[path = "karbon_tests.rs"]
mod tests;
