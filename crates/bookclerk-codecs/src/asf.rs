//! Where the packets of an ASF (WMA) file are, so a seek reads a few of
//! them instead of the whole file.
//!
//! The WMA decoder ([`crate::karbon`]) finds a position by counting the
//! frames of every packet, which for a book on a remote destination means
//! downloading all of it to resume near the end. ASF data packets all have
//! one size and carry their own times, so [`AsfLayout::packet_before`]
//! searches them, and [`AsfFrom`] shows the decoder a file whose data
//! starts at the packet found.
//!
//! The file is untrusted: every length is checked, and a file this module
//! does not understand is refused before the decoder sees it.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use symphonia::core::audio::Position;

/// Id of the header object every ASF file starts with.
pub(crate) const HEADER_OBJECT: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
/// Id of the File Properties object inside the header.
const FILE_PROPERTIES: [u8; 16] = [
    0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
/// Id of a Stream Properties object.
const STREAM_PROPERTIES: [u8; 16] = [
    0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
/// Id of the Header Extension object, which holds more objects.
const HEADER_EXTENSION: [u8; 16] = [
    0xB5, 0x03, 0xBF, 0x5F, 0x2E, 0xA9, 0xCF, 0x11, 0x8E, 0xE3, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
/// Id of an Extended Stream Properties object inside the extension.
const EXTENDED_STREAM_PROPERTIES: [u8; 16] = [
    0xCB, 0xA5, 0xE6, 0x14, 0x72, 0xC6, 0x32, 0x43, 0x83, 0x99, 0xA9, 0x69, 0x52, 0x06, 0x5B, 0x5A,
];
/// The kind of an audio stream, in its Stream Properties.
const AUDIO_MEDIA: [u8; 16] = [
    0x40, 0x9E, 0x69, 0xF8, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];
/// Bytes of the extension object's contents before the objects inside it.
const EXTENSION_PREFIX: u64 = 22;
/// Most bytes read of one stream's properties (64 KiB).
const MAX_STREAM_PROPERTIES: u64 = 1 << 16;
/// Bytes of the header object before the objects inside it.
const HEADER_PREFIX: u64 = 30;
/// Bytes of an object's id and size.
const OBJECT_PREFIX: u64 = 24;
/// Bytes of the data object before its packets.
const DATA_PREFIX: u64 = 50;
/// Bytes read of File Properties: everything up to the packet sizes.
const PROPERTIES_LEN: usize = 76;
/// Most objects looked at in the header.
const MAX_OBJECTS: usize = 1_000;
/// Largest data packet accepted (1 MiB), the decoder's own limit.
const MAX_PACKET: u32 = 1 << 20;
/// Most packets one object spans.
const MAX_SPAN: usize = 64;
/// How far before the wanted time a search may stop, in milliseconds.
const CLOSE_ENOUGH_MS: u64 = 1_500;

/// Little-endian reads over a packet, `None` past its end.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    /// The next `len` bytes.
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }

    /// A number of 0, 1, 2 or 4 bytes, as the low two bits of `kind` say.
    fn sized(&mut self, kind: u8) -> Option<u32> {
        let len = match kind & 3 {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        let mut bytes = [0u8; 4];
        bytes[..len].copy_from_slice(self.take(len)?);
        Some(u32::from_le_bytes(bytes))
    }
}

/// Where the audio in a packet belongs, in milliseconds with the preroll
/// still in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Payload {
    /// An object that starts here and plays at this time.
    Start(u32),
    /// The rest of an object from an earlier packet.
    Rest,
}

/// Calls `each` for every payload of stream `stream` in `packet`, up to the
/// first that is damaged.
///
/// # Returns
///
/// `None` when the packet is damaged.
fn payloads(packet: &[u8], stream: u8, mut each: impl FnMut(Payload)) -> Option<()> {
    let mut cursor = Cursor(packet);
    let mut flags = cursor.take(1)?[0];
    if flags & 0x80 != 0 {
        // Error correction data, whose length is in the low four bits.
        if flags & 0x60 == 0 {
            cursor.take(usize::from(flags & 0x0F))?;
        }
        flags = cursor.take(1)?[0];
    }
    let property = cursor.take(1)?[0];
    cursor.sized(flags >> 5)?; // Packet length.
    cursor.sized(flags >> 1)?; // Sequence.
    cursor.sized(flags >> 3)?; // Padding length.
    cursor.take(6)?; // Send time and duration.
    let (count, length_kind) = if flags & 1 != 0 {
        let payloads = cursor.take(1)?[0];
        (payloads & 0x3F, payloads >> 6)
    } else {
        (1, 0)
    };
    for _ in 0..count {
        // The top bit marks a key frame.
        let ours = cursor.take(1)?[0] & 0x7F == stream;
        cursor.sized(property >> 4)?; // Object number.
        let offset = cursor.sized(property >> 2)?;
        let replicated = usize::try_from(cursor.sized(property)?).ok()?;
        let data = cursor.take(replicated)?;
        let payload = match (replicated, offset) {
            // Whole small objects packed together: `offset` is the time.
            (1, time) => Payload::Start(time),
            // The object's size, then its time.
            (_, 0) => Payload::Start(u32::from_le_bytes(*data.get(4..)?.first_chunk()?)),
            _ => Payload::Rest,
        };
        if ours {
            each(payload);
        }
        // A packet with a single payload has no length: nothing follows it.
        if flags & 1 == 0 {
            break;
        }
        let len = usize::try_from(cursor.sized(length_kind)?).ok()?;
        cursor.take(len)?;
    }
    Some(())
}

/// When the first object of stream `stream` that starts in `packet` plays,
/// or `None` when none starts there.
fn first_start(packet: &[u8], stream: u8) -> Option<u32> {
    let mut first = None;
    // What was read before any damage counts.
    let _ = payloads(packet, stream, |payload| match payload {
        Payload::Start(time) => first = first.or(Some(time)),
        Payload::Rest => {}
    });
    first
}

/// Format tags of the WMA versions that state their speakers: WMA
/// Professional and WMA Lossless.
const WITH_SPEAKERS: [[u8; 2]; 2] = [0x0162u16.to_le_bytes(), 0x0163u16.to_le_bytes()];
/// The positions a WAVE channel mask can hold, which are the first of
/// Symphonia's.
const WAVE_POSITIONS: u32 = (1 << 18) - 1;

/// The audio stream of an ASF file, from its Stream Properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AudioStream {
    /// Its number, which its payloads carry.
    number: u8,
    /// Samples per second; at least 1.
    rate: u32,
    /// Where its speakers are, when it says.
    speakers: Option<Position>,
}

impl AudioStream {
    /// Reads the contents of a Stream Properties object, or `None` when it is
    /// damaged or not of an audio stream.
    fn parse(object: &[u8]) -> Option<Self> {
        let mut cursor = Cursor(object);
        if cursor.take(16)? != AUDIO_MEDIA {
            return None;
        }
        // Error correction's id, the time offset and the two lengths.
        cursor.take(16 + 8 + 8)?;
        let number = cursor.take(1)?[0] & 0x7F;
        cursor.take(1 + 4)?;
        let format = cursor.take(2)?;
        cursor.take(2)?; // Channels.
        let rate = u32::from_le_bytes(*cursor.take(4)?.first_chunk()?);
        let speakers = WITH_SPEAKERS
            .iter()
            .any(|tag| tag == format)
            .then(|| Self::speakers(cursor))
            .flatten();
        Some(Self {
            number,
            rate: rate.max(1),
            speakers,
        })
    }

    /// The speakers stated in the rest of a WMA Professional or Lossless
    /// format, or `None` when it states none, or some a WAVE file cannot.
    fn speakers(mut format: Cursor<'_>) -> Option<Position> {
        // The bytes per second, block size, sample size and length of the
        // codec's own part, which starts with the sample size again.
        format.take(4 + 2 + 2 + 2 + 2)?;
        let mask = u32::from_le_bytes(*format.take(4)?.first_chunk()?);
        (mask != 0 && mask & !WAVE_POSITIONS == 0)
            .then(|| Position::from_bits_truncate(mask.into()))
    }

    /// As [`Self::parse`], from the contents of an Extended Stream Properties
    /// object, which may hold a Stream Properties object at its end.
    fn parse_extended(object: &[u8]) -> Option<Self> {
        let mut cursor = Cursor(object);
        cursor.take(60)?;
        let names = cursor.sized(2)?;
        let systems = cursor.sized(2)?;
        for _ in 0..names {
            cursor.take(2)?;
            let len = usize::try_from(cursor.sized(2)?).ok()?;
            cursor.take(len)?;
        }
        for _ in 0..systems {
            cursor.take(18)?;
            let len = usize::try_from(cursor.sized(3)?).ok()?;
            cursor.take(len)?;
        }
        if cursor.take(16)? != STREAM_PROPERTIES {
            return None;
        }
        cursor.take(8)?;
        Self::parse(cursor.0)
    }
}

/// The id and size of the object at `at`, when it starts before `end`.
/// Leaves `source` at the object's contents.
///
/// # Errors
///
/// The source's I/O errors, a cut file included.
fn object(
    source: &mut (impl Read + Seek),
    at: u64,
    end: u64,
) -> io::Result<Option<([u8; 16], u64)>> {
    if end.saturating_sub(at) < OBJECT_PREFIX {
        return Ok(None);
    }
    source.seek(SeekFrom::Start(at))?;
    let (mut id, mut size) = ([0u8; 16], [0u8; 8]);
    source.read_exact(&mut id)?;
    source.read_exact(&mut size)?;
    Ok(Some((id, u64::from_le_bytes(size))))
}

/// The data packets of an ASF file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AsfLayout {
    /// Offset of the first packet, in bytes.
    data_start: u64,
    /// Offset past the last packet, in bytes.
    data_end: u64,
    /// Size of every packet, in bytes; at least 1.
    packet_size: u32,
    /// Milliseconds every packet's time is ahead of the audio.
    preroll_ms: u64,
    /// The stated length in milliseconds, preroll included.
    play_ms: u64,
    /// The stream decoded.
    stream: AudioStream,
}

/// Finds the first audio stream described by the objects in `from..end` of
/// `source`, or by those in a Header Extension there.
///
/// It is the one karbon-audio decodes, which looks in the same order.
///
/// # Errors
///
/// The source's I/O errors.
fn audio_stream(
    source: &mut (impl Read + Seek),
    from: u64,
    end: u64,
) -> io::Result<Option<AudioStream>> {
    // What is left to look at: the header, and an extension inside it.
    let mut spans = vec![(from, end)];
    for _ in 0..MAX_OBJECTS {
        let Some((at, end)) = spans.pop() else {
            break;
        };
        let Some((id, len)) = object(source, at, end)? else {
            continue;
        };
        let Some(next) = at.checked_add(len).filter(|_| len >= OBJECT_PREFIX) else {
            continue;
        };
        spans.push((next, end));
        let contents = at + OBJECT_PREFIX;
        if id == HEADER_EXTENSION && spans.len() == 1 {
            spans.push((contents.saturating_add(EXTENSION_PREFIX), next.min(end)));
        }
        let parse = match id {
            STREAM_PROPERTIES => AudioStream::parse,
            EXTENDED_STREAM_PROPERTIES => AudioStream::parse_extended,
            _ => continue,
        };
        let mut body = Vec::new();
        source
            .by_ref()
            .take((len - OBJECT_PREFIX).min(MAX_STREAM_PROPERTIES))
            .read_to_end(&mut body)?;
        if let Some(stream) = parse(&body) {
            return Ok(Some(stream));
        }
    }
    Ok(None)
}

impl AsfLayout {
    /// Reads the layout from the header of `source`.
    ///
    /// # Errors
    ///
    /// The source's I/O errors, or [`io::ErrorKind::InvalidData`] when the
    /// header is damaged, or states a length over 49 days or a packet size
    /// over 1 MiB.
    pub(crate) fn read(source: &mut (impl Read + Seek)) -> io::Result<Self> {
        let refuse = |why| io::Error::new(io::ErrorKind::InvalidData, why);
        let file_end = source.seek(SeekFrom::End(0))?;
        let header_len = match object(source, 0, file_end)? {
            Some((HEADER_OBJECT, len)) if len >= HEADER_PREFIX => len,
            _ => return Err(refuse("not an ASF file")),
        };
        let data_start = header_len
            .checked_add(DATA_PREFIX)
            .filter(|start| *start <= file_end)
            .ok_or_else(|| refuse("the ASF header is longer than the file"))?;
        let mut found = None;
        let mut at = HEADER_PREFIX;
        for _ in 0..MAX_OBJECTS {
            let Some((id, len)) = object(source, at, header_len)? else {
                break;
            };
            let next = at
                .checked_add(len)
                .filter(|_| len >= OBJECT_PREFIX)
                .ok_or_else(|| refuse("an ASF header object has no usable length"))?;
            if id == FILE_PROPERTIES {
                let mut body = [0u8; PROPERTIES_LEN];
                source.read_exact(&mut body)?;
                let long = |from: usize| {
                    let mut bytes = [0u8; 8];
                    bytes.copy_from_slice(&body[from..from + 8]);
                    u64::from_le_bytes(bytes)
                };
                let mut size = [0u8; 4];
                size.copy_from_slice(&body[72..76]);
                // Which of two the decoder would take is not worth guessing.
                if found.is_some() {
                    return Err(refuse("the ASF header states its properties twice"));
                }
                found = Some((long(40) / 10_000, long(56), u32::from_le_bytes(size)));
            }
            at = next;
        }
        let (play_ms, preroll_ms, packet_size) =
            found.ok_or_else(|| refuse("the ASF header states no file properties"))?;
        if play_ms > u64::from(u32::MAX) || preroll_ms > u64::from(u32::MAX) {
            return Err(refuse("the ASF header states an impossible length"));
        }
        if !(1..=MAX_PACKET).contains(&packet_size) {
            return Err(refuse("the ASF header states an unusable packet size"));
        }
        let stream = audio_stream(source, HEADER_PREFIX, header_len)?
            .ok_or_else(|| refuse("the ASF header describes no audio"))?;
        // The data object may state its length, or 0 for a live recording.
        let data_end = object(source, header_len, file_end)?
            .and_then(|(_, len)| header_len.checked_add(len))
            .filter(|end| (data_start..=file_end).contains(end))
            .unwrap_or(file_end);
        Ok(Self {
            data_start,
            data_end,
            packet_size,
            preroll_ms,
            play_ms,
            stream,
        })
    }

    /// Where the speakers of the audio's channels are, when the header says.
    pub(crate) fn speakers(&self) -> Option<Position> {
        self.stream.speakers
    }

    /// Packets in the file, a cut last one included.
    fn packets(&self) -> u64 {
        (self.data_end - self.data_start).div_ceil(u64::from(self.packet_size))
    }

    /// Reads packet `index`, which is under [`Self::packets`].
    ///
    /// # Errors
    ///
    /// The source's I/O errors.
    fn packet(&self, source: &mut (impl Read + Seek), index: u64) -> io::Result<Vec<u8>> {
        let size = u64::from(self.packet_size);
        source.seek(SeekFrom::Start(self.data_start + index * size))?;
        let mut packet = Vec::new();
        source.by_ref().take(size).read_to_end(&mut packet)?;
        Ok(packet)
    }

    /// When the first object plays that is not complete before packet
    /// `index`: the sound of the packets before it ends there.
    ///
    /// # Returns
    ///
    /// The time in samples, or `None` when the packets do not say.
    ///
    /// # Errors
    ///
    /// The source's I/O errors.
    pub(crate) fn ends_before(
        &self,
        source: &mut (impl Read + Seek),
        index: u64,
    ) -> io::Result<Option<u64>> {
        let packet = self.packet(source, index)?;
        let mut first = None;
        let _ = payloads(&packet, self.stream.number, |payload| {
            first = first.or(Some(payload));
        });
        let time = match first {
            None => None,
            Some(Payload::Start(time)) => Some(time),
            Some(Payload::Rest) => {
                // Of the object that started last before it.
                let mut last = None;
                for index in (0..index).rev().take(MAX_SPAN) {
                    let packet = self.packet(source, index)?;
                    let _ = payloads(&packet, self.stream.number, |payload| match payload {
                        Payload::Start(time) => last = Some(time),
                        Payload::Rest => {}
                    });
                    if last.is_some() {
                        break;
                    }
                }
                last
            }
        };
        let ms = time.map(|time| u64::from(time).saturating_sub(self.preroll_ms));
        Ok(ms.map(|ms| ms * u64::from(self.stream.rate) / 1_000))
    }

    /// The first packet at or after `index` and before `end` in which an
    /// object starts, with the time it plays at in milliseconds.
    ///
    /// # Errors
    ///
    /// The source's I/O errors.
    fn start_from(
        &self,
        source: &mut (impl Read + Seek),
        index: u64,
        end: u64,
    ) -> io::Result<Option<(u64, u64)>> {
        // A large object spans a few packets; more without a start is damage.
        for index in (index..end).take(MAX_SPAN) {
            let packet = self.packet(source, index)?;
            if let Some(time) = first_start(&packet, self.stream.number) {
                return Ok(Some((
                    index,
                    u64::from(time).saturating_sub(self.preroll_ms),
                )));
            }
        }
        Ok(None)
    }

    /// Finds a packet in which audio from at most `ms` starts, close before
    /// it.
    ///
    /// # Returns
    ///
    /// The packet's index and the time in milliseconds its first object
    /// plays at, or `None` when only the start of the file is before `ms`.
    ///
    /// # Errors
    ///
    /// The source's I/O errors.
    pub(crate) fn packet_before(
        &self,
        source: &mut (impl Read + Seek),
        ms: u64,
    ) -> io::Result<Option<(u64, u64)>> {
        // `low` starts at or before `ms`; everything from `high` on is after.
        let (mut low, mut high) = ((0u64, 0u64), self.packets());
        let mut high_ms = self.play_ms.saturating_sub(self.preroll_ms).max(ms + 1);
        // Guessing by time finds the packet of a constant bit rate at once;
        // halving every other step bounds the rest.
        for step in 0..64 {
            let gap = high - low.0;
            if gap <= 1 || (low.0 > 0 && ms - low.1 <= CLOSE_ENOUGH_MS) {
                break;
            }
            let guess = if step % 2 == 0 {
                let wanted = ms.saturating_sub(CLOSE_ENOUGH_MS / 2).saturating_sub(low.1);
                let span = u128::from((high_ms - low.1).max(1));
                u64::try_from(u128::from(gap) * u128::from(wanted) / span).unwrap_or(gap / 2)
            } else {
                gap / 2
            };
            let middle = low.0 + guess.clamp(1, gap - 1);
            match self.start_from(source, middle, high)? {
                Some((index, time)) if time <= ms && time >= low.1 => low = (index, time),
                Some((_, time)) => {
                    high = middle;
                    high_ms = time.max(ms + 1);
                }
                None => high = middle,
            }
        }
        Ok((low.0 > 0).then_some(low))
    }
}

/// An ASF file as if its data started at a later packet: the header, then
/// the packets from that one on.
pub(crate) struct AsfFrom<S> {
    /// The whole file.
    source: S,
    /// Its layout.
    layout: AsfLayout,
    /// Bytes of packets left out.
    skipped: u64,
    /// The packet of the whole file read last.
    last: Arc<AtomicU64>,
    /// The read position in the shortened file.
    position: u64,
}

impl<S: Read + Seek> AsfFrom<S> {
    /// `source` without the packets before `packet`.
    pub(crate) fn new(source: S, layout: AsfLayout, packet: u64) -> Self {
        let skipped = packet.min(layout.packets()) * u64::from(layout.packet_size);
        Self {
            source,
            layout,
            skipped: skipped.min(layout.data_end - layout.data_start),
            last: Arc::new(AtomicU64::new(0)),
            position: 0,
        }
    }

    /// Where the packet read last is kept up to date, as its index in the
    /// whole file: the decoder reads one packet at a time.
    pub(crate) fn last_packet(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.last)
    }

    /// The shortened file's length in bytes.
    fn len(&self) -> u64 {
        self.layout.data_end - self.skipped
    }
}

impl<S: Read + Seek> Read for AsfFrom<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (from, end) = if self.position < self.layout.data_start {
            (self.position, self.layout.data_start)
        } else {
            (
                self.position.saturating_add(self.skipped),
                self.layout.data_end,
            )
        };
        let left = usize::try_from(end.saturating_sub(from)).unwrap_or(usize::MAX);
        let len = left.min(buf.len());
        if len == 0 {
            return Ok(0);
        }
        self.source.seek(SeekFrom::Start(from))?;
        let read = self.source.read(&mut buf[..len])?;
        if let Some(into) = from.checked_sub(self.layout.data_start) {
            let packet = into / u64::from(self.layout.packet_size);
            self.last.store(packet, Ordering::Relaxed);
        }
        self.position += u64::try_from(read).map_err(io::Error::other)?;
        Ok(read)
    }
}

impl<S: Read + Seek> Seek for AsfFrom<S> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => self.len().checked_add_signed(delta),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
        };
        self.position =
            target.ok_or_else(|| io::Error::other("seek before the start of the file"))?;
        Ok(self.position)
    }
}

#[cfg(test)]
#[path = "asf_tests.rs"]
mod tests;
