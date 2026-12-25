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
//! together are a raw stream, are handed on as one ([`TrackBytes`]). Raw AMR
//! goes through [`crate::amr`], a minute at a time.
//!
//! karbon-audio drops channels and conceals frames where an AC-3 stream
//! changes its layout, without an error. [`crate::ac3`] watches for that, and
//! the decode fails instead.
//!
//! Everything here runs inside the media worker's confinement, like every
//! other decoder; nothing opens files or networks.

use std::collections::VecDeque;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering};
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

use crate::ac3::{self, starts_cleanly, Changed, Watch, Watched};
use crate::amr::{is_amr, AmrReader};
use crate::asf::{AsfFrom, AsfLayout, HEADER_OBJECT};
use bookclerk_mp4::boxutil::{
    find_child, read_box_header, read_full_box_version_flags, read_u32, walk_children, BoxHeader,
    FourCC,
};

use crate::decode::{open_reader, probe, Opened, OpenedAudio};
use bookclerk_media::{MediaError, MAX_SAMPLE_RATE_HZ};

/// What [`KarbonReader::format_info`] answers.
const FORMAT_INFO: FormatInfo = FormatInfo {
    format: FormatId::new(FourCc::new(*b"bckb")),
    short_name: "karbon",
    long_name: "karbon-audio (WMA, AC-3, E-AC-3, AMR)",
};

/// What every AC-3 and E-AC-3 frame starts with.
const AC3_SYNC: [u8; 2] = [0x0B, 0x77];

/// Bytes [`sniff`] needs to decide.
const SNIFF_LEN: usize = 16;

/// Whether `head`, the first bytes of a file, starts a container only
/// karbon-audio reads: ASF, raw AMR (`#!AMR`) or a raw AC-3/E-AC-3 stream
/// (sync word `0x0B77` at offset 0).
///
/// Checked before Symphonia's probe, which might otherwise mistake a raw
/// stream for MPEG audio while hunting for frame syncs.
fn sniff(head: &[u8]) -> bool {
    head.starts_with(&HEADER_OBJECT) || head.starts_with(b"#!AMR") || head.starts_with(&AC3_SYNC)
}

/// The speaker positions of `count` decoded channels.
///
/// karbon-audio gives channels in the order of the WAVE channel mask but
/// not the mask. `stated`, what the audio's own header says, is used when it
/// has a speaker for every channel. Otherwise (AMR, older WMA, or E-AC-3
/// with channels added by dependent frames) each count gets its usual
/// layout.
fn layout(count: u16, stated: Option<Position>) -> Channels {
    if let Some(stated) = stated.filter(|stated| stated.bits().count_ones() == u32::from(count)) {
        return Channels::Positioned(stated);
    }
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

/// A track shared between a [`KarbonReader`], which seeks it, and the
/// [`TrackBytes`] its decoder reads. Never contended.
type SharedTrack = Arc<Mutex<Demuxed>>;

/// One track of a Symphonia reader, which can be gone back in and read past
/// its end.
struct Demuxed {
    /// The file it reads.
    source: SharedSource,
    /// The reader.
    format: Box<dyn FormatReader>,
    /// The track.
    track: Track,
    /// Whether the reader has said there are no more packets.
    ended: bool,
    /// How far the track has been read, in its own time.
    reached: Option<Timestamp>,
}

impl Demuxed {
    /// Seeks to the packet that plays at `ms` milliseconds.
    ///
    /// Symphonia's MP4 reader reads nothing more once it has ended, also
    /// after seeking back, and its Matroska reader cannot go back in a file
    /// without an index. The file is then opened again.
    ///
    /// # Errors
    ///
    /// The reader's.
    fn seek(&mut self, ms: u64) -> Result<()> {
        let time = Time::from_millis_u64(ms);
        let to = || SeekTo::Time {
            time,
            track_id: Some(self.track.id),
        };
        let wanted = self
            .track
            .time_base
            .and_then(|base| base.calc_timestamp(time));
        // `None`, which nothing was read for, is before every time.
        let back = wanted.is_some() && self.reached > wanted;
        if !self.ended {
            let seeked = self.format.seek(SeekMode::Accurate, to());
            let missed = seeked
                .as_ref()
                .map_or(true, |seeked| Some(seeked.actual_ts) > wanted);
            if !(back && missed) {
                self.reached = Some(seeked?.actual_ts);
                return Ok(());
            }
        }
        self.source.rewind()?;
        self.format = probe(Box::new(self.source.clone()), true)
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        self.ended = false;
        self.reached = Some(self.format.seek(SeekMode::Accurate, to())?.actual_ts);
        Ok(())
    }

    /// The track's next packet, or `None` at the end.
    ///
    /// # Errors
    ///
    /// An I/O error when the container cannot be read further.
    fn next_packet(&mut self) -> std::io::Result<Option<Packet>> {
        loop {
            match self.format.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track.id => {
                    self.reached = Some(packet.pts);
                    return Ok(Some(packet));
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    self.ended = true;
                    return Ok(None);
                }
                Err(SymphoniaError::DecodeError(_)) if self.ended => return Ok(None),
                Err(SymphoniaError::IoError(err)) => return Err(err),
                Err(err) => return Err(std::io::Error::other(err)),
            }
        }
    }

    /// `at`, a time of the track, in milliseconds.
    fn millis(&self, at: Timestamp) -> Option<u64> {
        let time = self.track.time_base?.calc_time(at)?;
        u64::try_from(time.as_millis()).ok()
    }
}

/// The packets of an AC-3 or E-AC-3 track, as one run of bytes.
///
/// karbon-audio probes a source by seeking near its start, then reads on.
/// So the last [`Self::WINDOW`] bytes are kept to go back to, and the end,
/// which is not known, is reported far past the audio, where nothing is
/// read.
struct TrackBytes {
    /// The track.
    track: SharedTrack,
    /// Sees whether the audio changes on the way.
    watch: Watch,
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
    /// Most packets looked at for one the decoder can start with.
    const MAX_LEAD: usize = 64;

    /// The bytes of `track` from where it is now.
    ///
    /// Packets before the first the decoder recognises are left out: it
    /// refuses a track that starts with a damaged one.
    ///
    /// # Returns
    ///
    /// The bytes, and when the first packet in them plays, in milliseconds,
    /// where the track has any and says.
    ///
    /// # Errors
    ///
    /// An I/O error when the container cannot be read, or [`Changed`] inside
    /// one when the audio changes right away.
    fn new(track: SharedTrack) -> std::io::Result<(Self, Option<u64>)> {
        let mut packets = VecDeque::new();
        let mut start = None;
        {
            let mut track = track.lock().unwrap_or_else(PoisonError::into_inner);
            let mut dropped = Vec::new();
            loop {
                let bytes: Vec<u8> = packets
                    .iter()
                    .flat_map(|packet: &Packet| packet.data.iter().copied())
                    .collect();
                match starts_cleanly(&bytes) {
                    Some(true) => break,
                    Some(false) if dropped.len() < Self::MAX_LEAD => {
                        dropped.extend(packets.pop_front());
                    }
                    None if packets.len() < Self::MAX_LEAD => {
                        let Some(packet) = track.next_packet()? else {
                            break;
                        };
                        packets.push_back(packet);
                        continue;
                    }
                    // Not found, or too few to tell: the decoder's to judge.
                    Some(false) | None => break,
                }
            }
            if packets.is_empty() {
                packets.extend(dropped);
            }
            if let Some(first) = packets.front() {
                start = track.millis(first.pts);
            }
        }
        let mut bytes = Self {
            track,
            watch: Watch::default(),
            kept: Vec::new(),
            kept_from: 0,
            position: 0,
        };
        for packet in packets {
            bytes.keep(&packet)?;
        }
        Ok((bytes, start))
    }

    /// The position after the last byte kept.
    fn kept_to(&self) -> u64 {
        self.kept_from
            .saturating_add(u64::try_from(self.kept.len()).unwrap_or(u64::MAX))
    }

    /// Adds `packet` to [`Self::kept`].
    ///
    /// # Errors
    ///
    /// [`Changed`] inside an I/O error, when the audio changes in it.
    fn keep(&mut self, packet: &Packet) -> std::io::Result<()> {
        self.watch
            .feed(&packet.data)
            .map_err(std::io::Error::other)?;
        if self.kept.len() > 2 * Self::WINDOW {
            let drop = self.kept.len() - Self::WINDOW;
            self.kept.drain(..drop);
            self.kept_from += u64::try_from(drop).map_err(std::io::Error::other)?;
        }
        self.kept.extend_from_slice(&packet.data);
        Ok(())
    }

    /// Reads the track's next packet into [`Self::kept`].
    ///
    /// # Returns
    ///
    /// Whether there was one.
    ///
    /// # Errors
    ///
    /// An I/O error when the container cannot be read further, or
    /// [`Changed`] inside one when the audio changes.
    fn fill(&mut self) -> std::io::Result<bool> {
        let packet = self
            .track
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .next_packet()?;
        let Some(packet) = packet else {
            return Ok(false);
        };
        self.keep(&packet)?;
        Ok(true)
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
    Asf {
        /// The file.
        source: SharedSource,
        /// Its packets.
        layout: AsfLayout,
        /// How far the packets' times are ahead of the samples decoded, in
        /// samples, once a seek has measured it.
        ahead: Option<i64>,
    },
    /// A track of a Symphonia reader, which seeks.
    Track(SharedTrack),
}

/// How long before a seek's target decoding starts, in milliseconds: the
/// decoder needs a few frames before its output is right. The later ones are
/// tried when it needs more, as WMA Lossless may.
const SEEK_LEADS_MS: [u64; 3] = [500, 3_000, 15_000];
/// Most blocks [`settle`] decodes to find where they belong.
const MAX_SETTLE: usize = 256;

/// Decoded samples of one block.
struct Pcm {
    /// Samples per channel; at least 1.
    frames: u64,
    /// The samples, interleaved, as little-endian 32-bit floats.
    data: Vec<u8>,
}

/// Decodes the next block that has samples, or `None` at the end.
///
/// # Errors
///
/// A decode error when the file cannot be read further or its audio is no
/// longer laid out as `spec`.
fn next_pcm(decoder: &mut dyn AudioDecoder, spec: AudioSpec) -> Result<Option<Pcm>> {
    loop {
        let block = match decoder.next_block() {
            Ok(Some(block)) => block,
            Ok(None) => return Ok(None),
            Err(err) if Changed::is(&err) => return decode_error(CHANGED),
            Err(_) => return decode_error("karbon: the file could not be read"),
        };
        let mut data = Vec::new();
        if block.spec != spec || !interleave(&block, &mut data) {
            return decode_error(CHANGED);
        }
        let frames = u64::try_from(block.frames).unwrap_or(u64::MAX);
        if frames > 0 {
            return Ok(Some(Pcm { frames, data }));
        }
    }
}

/// The error for audio that does not keep its rate and channels.
const CHANGED: &str = "karbon: the audio changes its sample rate or channels partway";

/// A decoder opened partway through a file.
struct Landed {
    /// The decoder.
    decoder: Box<dyn AudioDecoder>,
    /// What it has decoded already.
    ready: VecDeque<Pcm>,
    /// The sample its first block starts at.
    start: u64,
}

/// Finds where in an ASF file a decoder started partway through it begins.
///
/// It drops what it cannot decode without the packets before, which is
/// different for every kind of WMA, and does not say. What it does give is
/// whole from there on, so the end of a packet, whose time is known, tells
/// where the samples before that end began.
///
/// # Arguments
///
/// * `decoder` - The decoder.
/// * `last_packet` - The packet the decoder read last.
/// * `ends_before` - When the packets before one end, in samples, where they
///   say.
///
/// # Returns
///
/// The time of the first sample, itself in samples, or `None` when the audio
/// ends before a packet tells, and what was decoded to find it.
///
/// # Errors
///
/// What [`next_pcm`] and `ends_before` return.
fn settle(
    decoder: &mut dyn AudioDecoder,
    last_packet: &AtomicU64,
    mut ends_before: impl FnMut(u64) -> std::io::Result<Option<u64>>,
) -> Result<(Option<i64>, VecDeque<Pcm>)> {
    let spec = decoder.spec();
    let mut ready = VecDeque::new();
    let mut heard = 0u64;
    let mut packet = None;
    while ready.len() < MAX_SETTLE {
        let Some(pcm) = next_pcm(decoder, spec)? else {
            break;
        };
        let frames = pcm.frames;
        ready.push_back(pcm);
        let now = last_packet.load(Ordering::Relaxed);
        if packet.is_some_and(|packet| packet != now) {
            // It read on because it had decoded all it had read before.
            if let Some(end) = ends_before(now)? {
                return Ok((end.checked_signed_diff(heard), ready));
            }
        }
        packet = Some(now);
        heard = heard.saturating_add(frames);
    }
    Ok((None, ready))
}

/// A Symphonia format reader over a karbon-audio decoder.
pub(crate) struct KarbonReader {
    /// The decoder, from the start of the file or the last seek.
    /// `FormatReader` must be `Sync`; every use goes through `&mut self`
    /// ([`Mutex::get_mut`]), so the lock is never taken.
    decoder: Mutex<Box<dyn AudioDecoder>>,
    /// Blocks decoded already, before the decoder's next.
    ready: VecDeque<Pcm>,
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
        let mut head = [0u8; SNIFF_LEN];
        let read = read_head(&mut source, &mut head)?;
        let head = &head[..read];
        source.rewind()?;
        let mut speakers = None;
        let (decoder, input) = if head == HEADER_OBJECT {
            // Checks the numbers the decoder computes with before it does.
            let layout = AsfLayout::read(&mut source).map_err(refused)?;
            source.rewind()?;
            speakers = layout.speakers();
            let decoder = open_decoder(source.clone());
            let input = Input::Asf {
                source,
                layout,
                ahead: None,
            };
            (decoder, input)
        } else if is_amr(head) {
            let decoder = AmrReader::open(source).map(|reader| Box::new(reader) as _);
            (decoder, Input::File)
        } else if head.starts_with(&AC3_SYNC) {
            speakers = ac3::speakers(head);
            (open_decoder(Watched::new(source)), Input::File)
        } else {
            (open_decoder(source), Input::File)
        };
        let decoder = decoder.map_err(refused)?;
        let frames = decoder.estimated_total_frames();
        Self::new(decoder, input, track_id, frames, speakers)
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
        let id = track.id;
        let length = track
            .duration
            .zip(track.time_base)
            .and_then(|(duration, base)| base.calc_duration(duration))
            .and_then(|time| u64::try_from(time.as_millis()).ok());
        let track = Arc::new(Mutex::new(Demuxed {
            source,
            format,
            track,
            ended: false,
            reached: None,
        }));
        let (bytes, _) = TrackBytes::new(Arc::clone(&track)).map_err(refused)?;
        let speakers = ac3::speakers(&bytes.kept);
        let decoder = open_decoder(bytes).map_err(refused)?;
        let rate = u64::from(decoder.spec().sample_rate);
        let frames = length.map(|ms| ms.saturating_mul(rate) / 1000);
        Self::new(decoder, Input::Track(track), id, frames, speakers)
    }

    /// A reader over `decoder`.
    ///
    /// # Arguments
    ///
    /// * `decoder` - The decoder, at the start.
    /// * `input` - What it reads.
    /// * `track_id` - The container's id for the track.
    /// * `frames` - The length in samples per channel, when known.
    /// * `speakers` - Where the audio says its speakers are, when it does.
    ///
    /// # Errors
    ///
    /// An unsupported-format error when the audio has no usable layout.
    fn new(
        decoder: Box<dyn AudioDecoder>,
        input: Input,
        track_id: u32,
        frames: Option<u64>,
        speakers: Option<Position>,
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
            .with_channels(layout(spec.channels, speakers));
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
            ready: VecDeque::new(),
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

    /// Opens a decoder on the input from `lead` milliseconds before `target`,
    /// or from its start, when the input rather than the decoder seeks.
    ///
    /// # Returns
    ///
    /// `None` when the decoder in use should seek itself.
    ///
    /// # Errors
    ///
    /// The input's errors, or the decoder's when it refuses the audio there.
    fn open_before(&mut self, target: u64, lead: u64) -> Result<Option<Landed>> {
        let rate = u64::from(self.spec.sample_rate);
        let ms = (target.saturating_mul(1000) / rate).saturating_sub(lead);
        match &mut self.input {
            Input::File => Ok(None),
            Input::Asf {
                source,
                layout,
                ahead,
            } => {
                // The decoder's own seek would read the whole file.
                let Some((packet, start_ms)) = layout.packet_before(source, ms)? else {
                    source.rewind()?;
                    return Ok(Some(Landed {
                        decoder: open_decoder(source.clone())?,
                        ready: VecDeque::new(),
                        start: 0,
                    }));
                };
                let mut from = |packet| {
                    let from = AsfFrom::new(source.clone(), *layout, packet);
                    let last_packet = from.last_packet();
                    let mut decoder = open_decoder(from)?;
                    let (time, ready) = settle(decoder.as_mut(), &last_packet, |packet| {
                        layout.ends_before(source, packet)
                    })?;
                    Result::Ok((decoder, time, ready))
                };
                let ahead = match ahead {
                    Some(ahead) => *ahead,
                    // The first sample is sample 0, whatever time it has.
                    None => *ahead.insert(from(0)?.1.unwrap_or(0)),
                };
                let (decoder, time, ready) = from(packet)?;
                let start = time
                    .and_then(|time| u64::try_from(time.saturating_sub(ahead)).ok())
                    .unwrap_or(start_ms.saturating_mul(rate) / 1000);
                Ok(Some(Landed {
                    decoder,
                    ready,
                    start,
                }))
            }
            Input::Track(track) => {
                track
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .seek(ms)?;
                let (bytes, start_ms) = TrackBytes::new(Arc::clone(track))?;
                Ok(Some(Landed {
                    decoder: open_decoder(bytes)?,
                    ready: VecDeque::new(),
                    start: start_ms.unwrap_or(ms).saturating_mul(rate) / 1000,
                }))
            }
        }
    }

    /// Goes on from sample `target`, or the first after it that can be
    /// decoded.
    ///
    /// # Errors
    ///
    /// What [`Self::open_before`] returns, or an unseekable error.
    fn land(&mut self, target: u64) -> Result<()> {
        for lead in SEEK_LEADS_MS {
            let Some(landed) = self.open_before(target, lead)? else {
                self.next_ts = self.decoder().seek(target)?;
                self.skip = 0;
                return Ok(());
            };
            if landed.decoder.spec() != self.spec {
                return seek_error(SeekErrorKind::Unseekable);
            }
            self.skip = target.saturating_sub(landed.start);
            self.next_ts = landed.start;
            self.decoder = Mutex::new(landed.decoder);
            self.ready = landed.ready;
            if self.next_ts <= target {
                break;
            }
        }
        Ok(())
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

/// The error for a file karbon-audio does not open, because of `err`.
fn refused(err: std::io::Error) -> SymphoniaError {
    SymphoniaError::Unsupported(if Changed::is(&err) {
        CHANGED
    } else {
        "karbon: this file cannot be read"
    })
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
        if self.land(target).is_err() {
            return seek_error(SeekErrorKind::Unseekable);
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
            let next = match self.ready.pop_front() {
                Some(pcm) => Some(pcm),
                None => next_pcm(self.decoder(), spec)?,
            };
            let Some(Pcm { frames, mut data }) = next else {
                return Ok(None);
            };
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
/// from its packets. An MP4 it cannot read, or has no decoder for, is opened
/// again through karbon-audio when that would play one of these codecs
/// ([`fallback_track`]): AMR in 3GP, which Symphonia does not name.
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
    let reason = match probe(Box::new(source.clone()), seek_index) {
        Ok(format) => {
            let chosen = format.default_track(TrackType::Audio).cloned();
            if let Some(track) = chosen.filter(is_ac3) {
                let reader = KarbonReader::open_track(source, format, track)
                    .map_err(|err| MediaError::Native(format!("decoder init failed: {err}")))?;
                return ready(open_reader(Box::new(reader))?);
            }
            match open_reader(format)? {
                Opened::Ready(opened) => return Ok(opened),
                Opened::NoDecoder(reason) => MediaError::Native(reason),
            }
        }
        Err(err) => err,
    };
    match fallback_track(&mut source).map(|id| KarbonReader::open(source, id)) {
        Some(Ok(reader)) => ready(open_reader(Box::new(reader))?),
        Some(Err(_)) | None => Err(reason),
    }
}

/// Sample entries of MP4 tracks karbon-audio plays, as it lists them: it
/// takes the first track that has one.
const MP4_AUDIO: [&[u8; 4]; 21] = [
    b"mp4a", b"alac", b"samr", b"sawb", b"ac-3", b"ec-3", b"fLaC", b"Opus", b".mp3", b"lpcm",
    b"raw ", b"twos", b"sowt", b"in24", b"in32", b"fl32", b"fl64", b"ulaw", b"alaw", b"NONE",
    b"dtsc",
];
/// Those this module decodes; the others are Symphonia's.
const FALLBACK_AUDIO: [&[u8; 4]; 4] = [b"samr", b"sawb", b"ac-3", b"ec-3"];

/// The id of the track karbon-audio would play of the MP4 in `source`, when
/// that is in a codec this module decodes.
fn fallback_track(source: &mut SharedSource) -> Option<u32> {
    let end = source.seek(SeekFrom::End(0)).ok()?;
    let mut audio = None;
    // Damage after the track found does not matter.
    let _ = walk_children(
        source,
        0,
        end,
        |source, moov| -> bookclerk_mp4::Result<()> {
            if &moov.kind.0 != b"moov" {
                return Ok(());
            }
            walk_children(source, moov.content_start(), moov.end(), |source, trak| {
                if &trak.kind.0 == b"trak" && audio.is_none() {
                    audio =
                        track_entry(source, trak)?.filter(|(kind, _)| MP4_AUDIO.contains(&kind));
                }
                Ok(())
            })
        },
    );
    audio
        .filter(|(kind, _)| FALLBACK_AUDIO.contains(&kind))
        .map(|(_, id)| id)
}

/// The kind of the first sample entry of `trak`, and the track's id.
///
/// # Errors
///
/// When a box in it is damaged.
fn track_entry(
    source: &mut SharedSource,
    trak: &BoxHeader,
) -> bookclerk_mp4::Result<Option<([u8; 4], u32)>> {
    let mut table = trak.clone();
    for kind in [b"mdia", b"minf", b"stbl", b"stsd"] {
        let inside = (table.content_start(), table.end());
        let Some(child) = find_child(source, inside.0, inside.1, FourCC(*kind))? else {
            return Ok(None);
        };
        table = child;
    }
    let Some(header) = find_child(source, trak.content_start(), trak.end(), FourCC(*b"tkhd"))?
    else {
        return Ok(None);
    };
    // Version, flags and the number of entries.
    source.seek(SeekFrom::Start(table.content_start() + 8))?;
    let kind = read_box_header(source)?.kind.0;
    source.seek(SeekFrom::Start(header.content_start()))?;
    let (version, _) = read_full_box_version_flags(source)?;
    let times = if version == 1 { 16 } else { 8 };
    source.seek(SeekFrom::Current(times))?;
    Ok(Some((kind, read_u32(source)?)))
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
    let read = read_head(source, &mut head)?;
    source.rewind()?;
    Ok(sniff(&head[..read]))
}

/// Reads until `head` is full or the source ends.
///
/// # Returns
///
/// The bytes read.
///
/// # Errors
///
/// The source's.
fn read_head(source: &mut SharedSource, head: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < head.len() {
        match source.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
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
