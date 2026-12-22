//! Ogg files holding Opus (RFC 7845) or Vorbis: each logical stream's
//! identification and comment headers, and its last granule position for
//! the running time.
//!
//! A multiplexed file begins every logical stream on the pages at its
//! start; each Opus or Vorbis stream becomes one [`crate::AudioStream`],
//! and the first is the default whose comments (text, chapters, cover)
//! describe the file. Streams of other kinds (Skeleton, video) are
//! skipped, as are streams chained after the first group. The header
//! packets come first in each stream, so only the pages that carry them
//! are read, plus the file's last page. Page checksums are not verified: a
//! damaged page gives wrong text, never a read outside the file.

use crate::cache::{Miss, Source, Step};
use crate::flac;
use crate::text::RecordBuilder;
use crate::{
    AudioCodec, AudioFormat, AudioStream, ByteSpan, Container, Duration, DurationPrecision,
    StreamRole, TagError, TagField, TagRecord, MAX_STREAMS,
};

/// Container name in errors.
const NAME: &str = "Ogg";

/// Bytes in a page header before its segment table.
const PAGE_HEADER_BYTES: u64 = 27;

/// Longest page: the header, 255 lacing values, and 255 segments of 255
/// bytes.
const MAX_PAGE_BYTES: u64 = PAGE_HEADER_BYTES + 255 + 255 * 255;

/// Most pages walked while gathering the two header packets. A comment
/// header holding a large cover spans a few hundred pages at most.
const MAX_HEADER_PAGES: usize = 1024;

/// Page header flag: this page continues a packet from the previous page.
const CONTINUED: u8 = 0x01;

/// Page header flag: the first page of a logical stream.
const BEGINNING_OF_STREAM: u8 = 0x02;

/// Page flag: the page ends its logical stream.
const END_OF_STREAM: u8 = 0x04;

/// A granule position of all ones: no packet ends on the page.
const NO_GRANULE: u64 = u64::MAX;

/// The rate Opus granule positions count in, in Hz.
const OPUS_GRANULE_HZ: u64 = 48_000;

/// Front cover, in the ID3 picture type numbering FLAC pictures use.
const FRONT_COVER: u32 = 3;

/// A malformed-Ogg failure.
fn malformed(detail: &'static str) -> Miss {
    Miss::Fail(TagError::Malformed {
        container: NAME,
        detail,
    })
}

/// One page's header fields.
struct Page<'a> {
    /// Header type flags.
    flags: u8,
    /// The logical stream the page belongs to.
    serial: u32,
    /// The lacing values.
    lacing: &'a [u8],
    /// Offset of the first body byte.
    body_at: u64,
    /// Body length: the sum of the lacing values.
    body_len: u64,
}

impl Page<'_> {
    /// Offset one past the page's last byte.
    fn end(&self) -> u64 {
        self.body_at + self.body_len
    }
}

/// Reads the header of the page at `at`.
fn page<'a>(src: &Source<'a>, at: u64) -> Step<Page<'a>> {
    let header = src.bytes(at, PAGE_HEADER_BYTES, NAME)?;
    let Some(fields) = page_fields(header) else {
        return Err(malformed("page does not start with OggS"));
    };
    let lacing = src.bytes(at + PAGE_HEADER_BYTES, u64::from(fields.3), NAME)?;
    Ok(Page {
        flags: fields.0,
        serial: fields.2,
        lacing,
        body_at: at + PAGE_HEADER_BYTES + u64::from(fields.3),
        body_len: lacing.iter().map(|len| u64::from(*len)).sum(),
    })
}

/// A page header's flags, granule position, serial and segment count, or
/// `None` when the 27 bytes are not a version 0 page header.
fn page_fields(header: &[u8]) -> Option<(u8, u64, u32, u8)> {
    let [b'O', b'g', b'g', b'S', 0, flags, rest @ ..] = header else {
        return None;
    };
    let granule = u64::from_le_bytes(rest.get(..8)?.try_into().ok()?);
    let serial = u32::from_le_bytes(rest.get(8..12)?.try_into().ok()?);
    let segments = *rest.get(20)?;
    Some((*flags, granule, serial, segments))
}

/// The stream's encoding and what its granule positions need.
#[derive(Clone, Copy)]
enum Codec {
    /// Opus: granules count 48 kHz samples, `pre_skip` of them not played.
    Opus {
        /// Samples at 48 kHz the decoder discards at the start.
        pre_skip: u16,
    },
    /// Vorbis: granules count samples at the stream's rate.
    Vorbis {
        /// The sample rate in Hz.
        rate: u32,
    },
}

/// One logical stream's header packets and where they lie.
struct Headers {
    /// The identification and comment packets.
    packets: [Vec<u8>; 2],
    /// The spans of the pages that carry the comment packet.
    comment_pages: Vec<ByteSpan>,
    /// The stream's serial.
    serial: u32,
    /// Offset of the page after the one that ends the comment packet.
    audio_at: u64,
}

/// Reads an Ogg file.
pub(crate) fn read(src: &Source<'_>) -> Step<TagRecord> {
    let mut builder = RecordBuilder::new(Container::Ogg);
    let mut primary = true;
    let (serials, more) = beginning_serials(src)?;
    if more {
        // Streams past the discovery bound were not looked at.
        builder.mark_truncated();
    }
    for serial in serials {
        let (
            Headers {
                packets,
                comment_pages,
                serial,
                audio_at,
            },
            codec,
        ) = match header_packets(src, serial) {
            Ok(found) => found,
            // A Skeleton or video stream beside the audio is not audio.
            Err(Miss::Fail(TagError::Unsupported)) => continue,
            Err(other) => return Err(other),
        };
        let [identification, comment] = packets;
        let body = match codec {
            Codec::Opus { .. } => comment.strip_prefix(b"OpusTags"),
            Codec::Vorbis { .. } => comment.strip_prefix(b"\x03vorbis"),
        }
        .ok_or_else(|| malformed("second packet is not a comment header"))?;
        // The first audio stream's comments describe the file; another
        // stream's are read only for its language.
        let mut scratch = RecordBuilder::new(Container::Ogg);
        let comments = if primary { &mut builder } else { &mut scratch };
        if primary {
            for span in comment_pages {
                comments.region(span);
            }
        }
        let pictures = flac::read_comments(body, comments)?;
        let language = comments.first_value(&TagField::Language).map(str::to_owned);
        if primary {
            let cover = pictures
                .iter()
                .find(|(kind, _)| *kind == FRONT_COVER)
                .or_else(|| pictures.first());
            if let Some((_, data)) = cover {
                // Base64 inside a comment: the bytes are nowhere in the
                // file as is.
                builder.cover(data, None);
            }
        }
        let start = match codec {
            Codec::Opus { .. } => opus_initial_granule(src, audio_at, serial)?,
            Codec::Vorbis { .. } => 0,
        };
        let duration = last_granule(src, serial)?
            .and_then(|granule| duration(codec, granule.checked_sub(start)?));
        if primary {
            builder.duration = duration;
        }
        builder.stream(AudioStream {
            track_ref: u64::from(serial),
            language,
            name: None,
            role: StreamRole::Main,
            is_default: primary,
            alt_group: None,
            codec: Some(match codec {
                Codec::Opus { .. } => AudioCodec::Opus,
                Codec::Vorbis { .. } => AudioCodec::Vorbis,
            }),
            format: head_format(&identification),
            bitrate_kbps: None,
            duration,
            chapters: Vec::new(),
            plays_file_chapters: false,
        });
        primary = false;
    }
    if primary {
        // No stream was Opus or Vorbis.
        return Err(Miss::Fail(TagError::Unsupported));
    }
    builder.finish(src)
}

/// The most logical streams [`beginning_serials`] looks at: room for a
/// full set of [`MAX_STREAMS`] audio streams and as many others beside
/// them. The audio limit itself applies once each stream is identified.
const MAX_DISCOVERED_STREAMS: usize = MAX_STREAMS * 2;

/// The serials of the logical streams the file begins with: every
/// beginning-of-stream page before the first page that is not one (RFC
/// 3533 groups them first), at most [`MAX_DISCOVERED_STREAMS`], and
/// whether more began past that bound.
///
/// # Errors
///
/// A malformed failure when the file does not start with a beginning-of-
/// stream page.
fn beginning_serials(src: &Source<'_>) -> Step<(Vec<u32>, bool)> {
    let mut serials = Vec::new();
    let mut at = 0u64;
    while at < src.size {
        let page = page(src, at)?;
        if page.flags & BEGINNING_OF_STREAM == 0 {
            break;
        }
        if !serials.contains(&page.serial) {
            if serials.len() == MAX_DISCOVERED_STREAMS {
                return Ok((serials, true));
            }
            serials.push(page.serial);
        }
        at = page.end();
    }
    if serials.is_empty() {
        return Err(malformed("first page does not begin a stream"));
    }
    Ok((serials, false))
}

/// The first two packets of logical stream `serial` and where they lie
/// ([`Headers`]), with the encoding the first names. The first packet is
/// identified as soon as it is whole, so a stream that is not audio is
/// left before its second packet is looked for.
///
/// # Errors
///
/// [`TagError::Unsupported`] for a stream that is neither Opus nor Vorbis
/// (see [`identify`]); a malformed failure when a page runs past the end,
/// the stream's first
/// page continues a packet or a later one begins the stream again, or the
/// packets take more than [`MAX_HEADER_PAGES`] pages or
/// [`crate::MAX_FETCH_BYTES`] bytes.
fn header_packets(src: &Source<'_>, serial: u32) -> Step<(Headers, Codec)> {
    let mut packets: Vec<Vec<u8>> = Vec::with_capacity(2);
    let mut current: Vec<u8> = Vec::new();
    let mut comment_pages = Vec::new();
    let mut at = 0u64;
    let mut seen = 0usize;
    let mut codec = None;
    let limit = usize::try_from(crate::MAX_FETCH_BYTES).unwrap_or(usize::MAX);
    for _ in 0..MAX_HEADER_PAGES {
        let page = page(src, at)?;
        let page_span = ByteSpan {
            offset: at,
            len: page.end() - at,
        };
        at = page.end();
        if page.serial != serial {
            if at >= src.size {
                return Err(malformed("stream ends inside its headers"));
            }
            continue;
        }
        if seen == 0 && page.flags & CONTINUED != 0 {
            return Err(malformed("first packet continues a missing page"));
        }
        if seen > 0 && page.flags & BEGINNING_OF_STREAM != 0 {
            return Err(malformed("stream begins twice"));
        }
        seen += 1;
        // Whether bytes of the comment packet (the second) lie on this page.
        let mut holds_comment = packets.len() == 1;
        let body = src.bytes(page.body_at, page.body_len, NAME)?;
        let mut offset = 0usize;
        for lace in page.lacing {
            let len = usize::from(*lace);
            current.extend_from_slice(&body[offset..offset + len]);
            offset += len;
            if current.len() > limit {
                return Err(Miss::Fail(TagError::TooLarge));
            }
            if *lace == 255 {
                continue;
            }
            packets.push(std::mem::take(&mut current));
            match (packets.len(), codec) {
                (1, _) => {
                    holds_comment = true;
                    if let Some(first) = packets.first() {
                        codec = Some(identify(first)?);
                    }
                }
                (_, None) => return Err(malformed("header packets missing")),
                (_, Some(codec)) => {
                    comment_pages.push(page_span);
                    let mut iter = packets.into_iter();
                    let (Some(id), Some(comment)) = (iter.next(), iter.next()) else {
                        return Err(malformed("header packets missing"));
                    };
                    return Ok((
                        Headers {
                            packets: [id, comment],
                            comment_pages,
                            serial,
                            audio_at: at,
                        },
                        codec,
                    ));
                }
            }
        }
        if holds_comment {
            comment_pages.push(page_span);
        }
        if at >= src.size {
            return Err(malformed("stream ends inside its headers"));
        }
    }
    Err(malformed("headers span too many pages"))
}

/// The encoding an identification packet names.
///
/// # Errors
///
/// [`TagError::Unsupported`] for a stream that is neither Opus nor Vorbis,
/// or a malformed failure for a short or zero-rate header.
fn identify(packet: &[u8]) -> Step<Codec> {
    if let Some(head) = packet.strip_prefix(b"OpusHead") {
        let &[_version, _channels, pre0, pre1, ..] = head else {
            return Err(malformed("OpusHead too short"));
        };
        return Ok(Codec::Opus {
            pre_skip: u16::from_le_bytes([pre0, pre1]),
        });
    }
    if let Some(head) = packet.strip_prefix(b"\x01vorbis") {
        // Version (4), channels (1), then the rate.
        let rate = head
            .get(5..9)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| malformed("Vorbis identification header too short"))?;
        if rate == 0 {
            return Err(malformed("Vorbis stream has no sample rate"));
        }
        return Ok(Codec::Vorbis { rate });
    }
    Err(Miss::Fail(TagError::Unsupported))
}

/// The channel count and sample rate an identification header states.
///
/// `OpusHead` carries the version, the channel count, the pre-skip and then
/// the encoder's input rate, which is zero when unknown (Opus itself always
/// decodes at 48 kHz). The Vorbis header carries a 4-byte version, the
/// channel count and the rate.
pub(crate) fn head_format(packet: &[u8]) -> AudioFormat {
    let rate_at = |head: &[u8], at: usize| {
        head.get(at..at + 4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .map(u32::from_le_bytes)
            .filter(|&rate| rate > 0)
    };
    if let Some(head) = packet.strip_prefix(b"OpusHead") {
        return AudioFormat {
            channels: head.get(1).copied(),
            sample_rate_hz: rate_at(head, 4),
            aac_profile: None,
        };
    }
    if let Some(head) = packet.strip_prefix(b"\x01vorbis") {
        return AudioFormat {
            channels: head.get(4).copied(),
            sample_rate_hz: rate_at(head, 5),
            aac_profile: None,
        };
    }
    AudioFormat::default()
}

/// The granule position of the last page of stream `serial` that ends a
/// packet, found in the file's last [`MAX_PAGE_BYTES`] bytes.
///
/// The window may start inside a page, and a page body (a comment
/// extension, say) may hold bytes that look like whole pages, checksum
/// included. So the window is anchored at the first capture pattern from
/// which checksummed pages follow one another to the end of the file (or
/// to a last page the file cuts short), and only that chain is read.
fn last_granule(src: &Source<'_>, serial: u32) -> Step<Option<u64>> {
    let start = src.size.saturating_sub(MAX_PAGE_BYTES);
    let tail = src.up_to(start, MAX_PAGE_BYTES, NAME)?;
    let mut from = 0usize;
    while let Some(found) = memchr::memmem::find(&tail[from..], b"OggS") {
        let at = from + found;
        if let Some(best) = chain_to_end(&tail[at..], serial) {
            return Ok(best);
        }
        from = at + 1;
    }
    Ok(None)
}

/// When `bytes` are checksummed pages back to back to their end (the last
/// one possibly cut short), the granule of the last of them that belongs
/// to `serial` and ends a packet (`Some(None)` when none does). `None` when
/// they are not such a chain.
fn chain_to_end(bytes: &[u8], serial: u32) -> Option<Option<u64>> {
    let mut best = None;
    let mut at = 0usize;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let Some((granule, page_serial, len)) = checked_page(rest) else {
            return cut_page(rest).then_some(best);
        };
        if page_serial == serial && granule != NO_GRANULE {
            best = Some(granule);
        }
        at += len;
    }
    Some(best)
}

/// Whether `bytes` are the start of a page that the end of the file cuts
/// short: a capture pattern (or the part of one that fits), then a header
/// whose stated length runs past the end.
fn cut_page(bytes: &[u8]) -> bool {
    let Some(header) = bytes.get(..27) else {
        return bytes.starts_with(b"OggS") || b"OggS".starts_with(bytes);
    };
    let Some((_, _, _, segments)) = page_fields(header) else {
        return false;
    };
    let table_end = 27 + usize::from(segments);
    let Some(table) = bytes.get(27..table_end) else {
        return true;
    };
    let body: usize = table.iter().map(|len| usize::from(*len)).sum();
    table_end + body > bytes.len()
}

/// The granule position, serial and length of the page at the start of
/// `bytes`, or `None` when they do not start with a whole version 0 page
/// whose checksum matches.
fn checked_page(bytes: &[u8]) -> Option<(u64, u32, usize)> {
    let header = bytes.get(..27)?;
    let (_, granule, serial, segments) = page_fields(header)?;
    let table_end = 27 + usize::from(segments);
    let table = bytes.get(27..table_end)?;
    let body: usize = table.iter().map(|len| usize::from(*len)).sum();
    let page = bytes.get(..table_end + body)?;
    let stored = u32::from_le_bytes(page.get(22..26)?.try_into().ok()?);
    let crc = page_crc(page.get(..22)?, page.get(26..)?);
    (crc == stored).then_some((granule, serial, page.len()))
}

/// The Ogg page checksum of a page whose checksum field (four zero bytes
/// in the computation) lies between `before` and `after`: CRC-32 with
/// polynomial `0x04C11DB7`, no reflection, zero initial value and no final
/// XOR.
pub(crate) fn page_crc(before: &[u8], after: &[u8]) -> u32 {
    /// The table for one byte at a time, built at compile time.
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut index = 0;
        while index < 256 {
            // In range: `index` is below 256.
            #[allow(clippy::cast_possible_truncation)]
            let mut crc = (index as u32) << 24;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 0x8000_0000 != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
                bit += 1;
            }
            table[index] = crc;
            index += 1;
        }
        table
    };
    let step =
        |crc: u32, byte: &u8| (crc << 8) ^ TABLE[usize::from((crc >> 24).to_le_bytes()[0] ^ byte)];
    let crc = before.iter().fold(0u32, step);
    let crc = [0u8; 4].iter().fold(crc, step);
    after.iter().fold(crc, step)
}

/// How many pages past the headers [`opus_initial_granule`] reads to find
/// the first page that ends a packet.
const MAX_AUDIO_SEARCH_PAGES: usize = 64;

/// The granule position an Opus stream starts at: zero for a stream
/// encoded from the start, more for one cropped from a longer stream
/// (RFC 7845 section 4.5).
///
/// It is the granule of the first page that ends a packet, less the samples
/// of every packet completed by then, worked out from each packet's TOC
/// byte. Packets may span pages, so pages before it (which end no packet
/// and carry no granule) are read through. Zero when the stream cannot be
/// read this way: no such page within [`MAX_AUDIO_SEARCH_PAGES`] pages, the
/// first audio page continues a packet, that page also ends the stream, or
/// its granule is below the packets' samples.
fn opus_initial_granule(src: &Source<'_>, mut at: u64, serial: u32) -> Step<u64> {
    let mut first = true;
    let mut samples = 0u64;
    // The first two bytes of the packet in progress: its TOC byte and, for
    // a code 3 packet, the frame count.
    let mut head: Vec<u8> = Vec::with_capacity(2);
    for _ in 0..MAX_AUDIO_SEARCH_PAGES {
        if at >= src.size {
            return Ok(0);
        }
        let header = src.bytes(at, PAGE_HEADER_BYTES, NAME)?;
        let Some((flags, granule, page_serial, _)) = page_fields(header) else {
            return Ok(0);
        };
        let page = page(src, at)?;
        at = page.end();
        if page_serial != serial {
            continue;
        }
        // An end-of-stream page's granule may be end-trimmed (RFC 7845
        // section 4.4), so it says nothing about where the stream starts.
        if flags & END_OF_STREAM != 0 || (first && flags & CONTINUED != 0) {
            return Ok(0);
        }
        first = false;
        let body = src.bytes(page.body_at, page.body_len, NAME)?;
        let mut offset = 0usize;
        for lace in page.lacing {
            let len = usize::from(*lace);
            if head.len() < 2 {
                let want = 2 - head.len();
                let take = body.get(offset..offset + len.min(want)).unwrap_or(&[]);
                head.extend_from_slice(take);
            }
            offset += len;
            if *lace == 255 {
                continue;
            }
            let Some(count) = opus_packet_samples(&head) else {
                return Ok(0);
            };
            samples += count;
            head.clear();
        }
        if granule != NO_GRANULE {
            return Ok(granule.saturating_sub(samples));
        }
    }
    Ok(0)
}

/// The 48 kHz samples one Opus packet decodes to, from its TOC byte and,
/// for a code 3 packet, its frame count byte (RFC 6716 section 3.1).
/// `None` for an empty or truncated packet.
fn opus_packet_samples(packet: &[u8]) -> Option<u64> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    let frame: u64 = match config {
        // SILK: 10, 20, 40 or 60 ms.
        0..=11 => [480, 960, 1920, 2880][usize::from(config % 4)],
        // Hybrid: 10 or 20 ms.
        12..=15 => [480, 960][usize::from(config % 2)],
        // CELT: 2.5, 5, 10 or 20 ms.
        _ => [120, 240, 480, 960][usize::from(config % 4)],
    };
    let frames = match toc & 0x03 {
        0 => 1,
        1 | 2 => 2,
        _ => u64::from(*packet.get(1)? & 0x3F),
    };
    Some(frame * frames)
}

/// The running time a final granule position gives, or `None` when it is
/// not past the pre-skip.
fn duration(codec: Codec, granule: u64) -> Option<Duration> {
    let (samples, rate) = match codec {
        Codec::Opus { pre_skip } => (granule.checked_sub(u64::from(pre_skip))?, OPUS_GRANULE_HZ),
        Codec::Vorbis { rate } => (granule, u64::from(rate)),
    };
    if samples == 0 {
        return None;
    }
    let ms = u128::from(samples) * 1000 / u128::from(rate);
    Some(Duration {
        ms: u64::try_from(ms).ok()?,
        precision: DurationPrecision::Exact,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{ogg_page, tagged_ogg_opus};
    use crate::reader::tests::drive;
    use crate::{read_all, PictureFormat, TagField};

    #[test]
    fn every_opus_stream_of_a_multiplexed_file_is_a_stream() {
        let file = crate::fixtures::two_language_ogg_opus();
        let record = read_all(&file).expect("record");
        let size = u64::try_from(file.len()).expect("len");
        record.validate(size).expect("valid");
        assert_eq!(drive(&file).expect("driven"), record);
        // The Skeleton-like stream is skipped; English is first and
        // default, and its comments describe the file.
        assert_eq!(record.streams.len(), 2);
        let [en, de] = [&record.streams[0], &record.streams[1]];
        assert!(en.is_default && !de.is_default);
        assert_eq!(en.track_ref, 0x0E01);
        assert_eq!(de.track_ref, 0x0D03);
        assert_eq!(en.language.as_deref(), Some("en"));
        assert_eq!(de.language.as_deref(), Some("de"));
        assert_eq!(en.codec, Some(AudioCodec::Opus));
        assert_eq!(en.duration.map(|d| d.ms), Some(10_000));
        assert_eq!(de.duration.map(|d| d.ms), Some(12_000));
        assert_eq!(record.duration.map(|d| d.ms), Some(10_000));
        assert!(record
            .entries
            .iter()
            .any(|entry| entry.field == TagField::Title && entry.value == "The Book"));
        assert!(!record.entries.iter().any(|entry| entry.value == "Das Buch"));
    }

    #[test]
    fn a_one_packet_stream_of_another_kind_is_skipped() {
        let opus = tagged_ogg_opus();
        // An auxiliary stream whose only packet is on a page that both
        // begins and ends it, after the Opus stream's first page.
        let mut file = Vec::new();
        let head_page_len = {
            let segments = usize::from(opus[26]);
            27 + segments
                + opus[27..27 + segments]
                    .iter()
                    .map(|&l| usize::from(l))
                    .sum::<usize>()
        };
        file.extend_from_slice(&opus[..head_page_len]);
        file.extend(ogg_page(0x06, 0, 0x0A0A, &[b"fishead\0only"]));
        file.extend_from_slice(&opus[head_page_len..]);
        let record = read_all(&file).expect("record");
        assert_eq!(record.streams.len(), 1);
        assert_eq!(record.streams[0].codec, Some(AudioCodec::Opus));
    }

    #[test]
    fn a_file_with_no_opus_or_vorbis_stream_is_unsupported() {
        let mut file = ogg_page(0x02, 0, 7, &[b"fishead\0rest"]);
        file.extend(ogg_page(0x04, 0, 7, &[b"\0"]));
        assert_eq!(read_all(&file), Err(TagError::Unsupported));
    }

    #[test]
    fn reads_comments_chapters_cover_and_duration() {
        let file = tagged_ogg_opus();
        let record = drive(&file).expect("read");
        assert_eq!(record, read_all(&file).expect("read all"));
        assert_eq!(record.container, Container::Ogg);
        assert_eq!(record.codec(), Some(AudioCodec::Opus));
        assert_eq!(record.entries[0].field, TagField::Title);
        assert_eq!(record.entries[0].value, "The Book");
        assert!(record
            .entries
            .iter()
            .all(|entry| !matches!(&entry.field, TagField::Freeform { name, .. } if name.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE"))));
        assert_eq!(record.chapters.len(), 2);
        assert_eq!(record.chapters[1].title, "Later");
        // 48,000 * 10 samples past a 312-sample pre-skip.
        assert_eq!(record.duration.map(|d| d.ms), Some(10_000));
        assert_eq!(
            record.format(),
            crate::AudioFormat {
                channels: Some(2),
                sample_rate_hz: Some(48_000),
                aac_profile: None,
            }
        );
        record
            .validate(u64::try_from(file.len()).expect("len"))
            .expect("valid");
        let cover = record.cover.expect("cover");
        assert_eq!(cover.format, PictureFormat::Png);
        assert_eq!(cover.span, None);
    }

    #[test]
    fn files_from_a_real_muxer_read() {
        // Quarter-second tones muxed by ffmpeg (libopus, libvorbis).
        let corpus =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/tags_read");
        for (name, codec) in [
            ("ffmpeg.opus", AudioCodec::Opus),
            ("ffmpeg.ogg", AudioCodec::Vorbis),
        ] {
            let file = std::fs::read(corpus.join(name)).expect(name);
            let record = drive(&file).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert_eq!(record.codec(), Some(codec), "{name}");
            let ms = record.duration.expect("duration").ms;
            assert!((240..=270).contains(&ms), "{name}: {ms} ms");
        }
    }

    #[test]
    fn vorbis_streams_count_at_their_own_rate() {
        let mut id = b"\x01vorbis".to_vec();
        id.extend(0u32.to_le_bytes());
        id.push(2);
        id.extend(22_050u32.to_le_bytes());
        id.extend([0u8; 13]);
        let mut comment = b"\x03vorbis".to_vec();
        comment.extend(crate::fixtures::vorbis_comments(&["ARTIST=Someone"]));
        comment.push(1);
        let mut file = ogg_page(BEGINNING_OF_STREAM, 0, 7, &[&id]);
        file.extend(ogg_page(0, 0, 7, &[&comment]));
        file.extend(ogg_page(0x04, 44_100, 7, &[&[0u8; 10]]));
        let record = drive(&file).expect("read");
        assert_eq!(record.codec(), Some(AudioCodec::Vorbis));
        assert_eq!(record.duration.map(|d| d.ms), Some(2_000));
        assert_eq!(
            record.format(),
            crate::AudioFormat {
                channels: Some(2),
                sample_rate_hz: Some(22_050),
                aac_profile: None,
            }
        );
    }

    #[test]
    fn a_comment_packet_across_pages_is_joined() {
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 2]);
        head.extend(0u16.to_le_bytes());
        head.extend([0u8; 7]);
        let long = format!("DESCRIPTION={}", "x".repeat(65_100));
        let mut comment = b"OpusTags".to_vec();
        comment.extend(crate::fixtures::vorbis_comments(&[&long]));
        let mut file = ogg_page(BEGINNING_OF_STREAM, 0, 1, &[&head]);
        // The first page takes 255 full segments; the rest continues.
        let (first, rest) = comment.split_at(255 * 255);
        file.extend(ogg_page(0, NO_GRANULE, 1, &[first]));
        file.extend(ogg_page(CONTINUED, 0, 1, &[rest]));
        let record = drive(&file).expect("read");
        assert_eq!(record, read_all(&file).expect("read all"));
        assert_eq!(record.entries.len(), 1);
        assert_eq!(record.entries[0].value.len(), 65_100);
        assert_eq!(record.duration, None);
    }

    /// An Opus file with the fixture's headers (pre-skip 312) and `audio`
    /// pages after them.
    fn opus_with(audio: &[Vec<u8>]) -> Vec<u8> {
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 2]);
        head.extend(312u16.to_le_bytes());
        head.extend([0u8; 7]);
        let mut tags = b"OpusTags".to_vec();
        tags.extend(crate::fixtures::vorbis_comments(&["TITLE=Cropped"]));
        let mut file = ogg_page(BEGINNING_OF_STREAM, 0, 9, &[&head]);
        file.extend(ogg_page(0, 0, 9, &[&tags]));
        for page in audio {
            file.extend_from_slice(page);
        }
        file
    }

    #[test]
    fn a_cropped_opus_stream_counts_from_its_first_granule() {
        // Starts 480,000 samples in: the first page's one 20 ms packet
        // (960 samples) ends at 480,960.
        let file = opus_with(&[
            ogg_page(0, 480_960, 9, &[&[0xF8]]),
            ogg_page(END_OF_STREAM, 480_000 + 312 + 480_000, 9, &[&[0xF8]]),
        ]);
        let record = drive(&file).expect("read");
        assert_eq!(record.duration.map(|d| d.ms), Some(10_000));
        // Packet sizes from the TOC byte: code 0, 1 and 3 packets.
        assert_eq!(opus_packet_samples(&[0xF8]), Some(960));
        assert_eq!(opus_packet_samples(&[0x01]), Some(960));
        assert_eq!(opus_packet_samples(&[0x63, 0x03]), Some(3 * 480));
        assert_eq!(opus_packet_samples(&[0x83]), None);
        assert_eq!(opus_packet_samples(&[]), None);
    }

    #[test]
    fn a_window_that_starts_inside_a_page_skips_pages_in_its_body() {
        // Stream 9 ends early; stream 10's next page is so long that the
        // search window starts inside it, and its body holds a whole,
        // checksummed page of stream 9 with a false granule.
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 2]);
        head.extend(312u16.to_le_bytes());
        head.extend([0u8; 7]);
        let mut tags = b"OpusTags".to_vec();
        tags.extend(crate::fixtures::vorbis_comments(&["TITLE=Early"]));
        let mut file = ogg_page(BEGINNING_OF_STREAM, 0, 9, &[&head]);
        file.extend(ogg_page(BEGINNING_OF_STREAM, 0, 10, &[b"other"]));
        file.extend(ogg_page(0, 0, 9, &[&tags]));
        file.extend(ogg_page(END_OF_STREAM, 312 + 480_000, 9, &[&[0xF8]]));
        let mut body = vec![b'a'; 3_000];
        body.extend(ogg_page(0, 12_345, 9, &[b"x"]));
        body.resize(63_000, b'b');
        let enclosing_at = file.len();
        file.extend(ogg_page(0, 1, 10, &[&body]));
        for granule in 2..10 {
            file.extend(ogg_page(0, granule, 10, &[&[0u8; 500]]));
        }
        let window = file.len() - usize::try_from(MAX_PAGE_BYTES).expect("fits");
        assert!(enclosing_at < window && window < enclosing_at + 3_000);
        let record = drive(&file).expect("read");
        // Stream 9's real last page lies before the window: no duration,
        // rather than the false one.
        assert_eq!(record.duration, None);
        // A last page cut short still ends the chain.
        let mut cut = tagged_ogg_opus();
        cut.extend(&ogg_page(0, 11, 10, &[&[0u8; 500]])[..100]);
        assert_eq!(
            drive(&cut).expect("read").duration.map(|d| d.ms),
            Some(10_000)
        );
        assert!(cut_page(b"Og"));
        assert!(!cut_page(b"xx"));
    }

    #[test]
    fn a_cropped_stream_whose_first_packet_spans_pages() {
        // A 20 ms code 0 packet of 65,100 bytes laid across two pages: the
        // first ends no packet (no granule), the second ends it.
        let mut packet = vec![0xF8];
        packet.resize(65_100, 0);
        let (head, tail) = packet.split_at(255 * 255);
        let file = opus_with(&[
            ogg_page(0, NO_GRANULE, 9, &[head]),
            ogg_page(CONTINUED, 480_960, 9, &[tail]),
            ogg_page(END_OF_STREAM, 480_000 + 312 + 480_000, 9, &[&[0xF8]]),
        ]);
        let record = drive(&file).expect("read");
        assert_eq!(record.duration.map(|d| d.ms), Some(10_000));
    }

    #[test]
    fn a_page_inside_a_page_body_is_not_a_page() {
        // The last page's body carries a whole, valid page of the same
        // stream with another granule, as a comment extension could.
        let inner = ogg_page(0, 12_345, 9, &[b"x"]);
        let mut body = vec![0xF8];
        body.extend_from_slice(&inner);
        let file = opus_with(&[ogg_page(END_OF_STREAM, 312 + 480_000, 9, &[&body])]);
        let record = drive(&file).expect("read");
        assert_eq!(record.duration.map(|d| d.ms), Some(10_000));
        // A page whose checksum does not match is no page.
        assert!(checked_page(&inner).is_some());
        let mut bad = inner;
        bad[6] ^= 1;
        assert_eq!(checked_page(&bad), None);
    }

    #[test]
    fn broken_streams_are_refused() {
        let file = tagged_ogg_opus();
        let mut cut = file.clone();
        cut.truncate(40);
        assert!(drive(&cut).is_err());
        // A stream that is neither Opus nor Vorbis.
        let mut flac_in_ogg = ogg_page(BEGINNING_OF_STREAM, 0, 1, &[b"\x7fFLAC\x01\x00"]);
        flac_in_ogg.extend(ogg_page(0, 0, 1, &[b"x"]));
        assert_eq!(drive(&flac_in_ogg), Err(TagError::Unsupported));
        // No beginning-of-stream flag.
        let mut no_bos = file;
        no_bos[5] = 0;
        assert!(drive(&no_bos).is_err());
    }
}
