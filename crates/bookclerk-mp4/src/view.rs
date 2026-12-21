//! A single-stream view of a multi-stream MP4: what a browser plays when a
//! listener picks one language of a file that carries several
//! (`docs/adr/audio-streams.md`, decision 4).
//!
//! Only Safari lets a page choose between a media element's audio
//! tracks, so the host serves each stream as an MP4 of its own. The view
//! is a new header (`ftyp`, a `moov` holding the movie header and the one
//! audio track, and an `mdat` header) followed by one byte range of the
//! stored file: from the stream's first chunk to the end of its last. The
//! track's chunk offsets shift by one constant, so serving a byte range of
//! the view is arithmetic over the stored file, which is never copied.
//! Bookclerk writes each stream's samples contiguously, so the range holds
//! that stream alone; in a file whose streams interleave it also carries
//! the other streams' bytes, which the view's tables never point at.
//!
//! Everything here is sans-IO over the bytes of the file's `ftyp` and
//! `moov` boxes, which come from an untrusted file: every size and count
//! is checked, and nothing indexes past what was given
//! (`fuzz/fuzz_targets/mp4_stream_view.rs`).

use crate::error::{Mp4Error, Result};
use crate::remux::{one_enabled_track_in_one_group, patch_duration};

/// Most child boxes read from one parent; a real `moov` has a handful.
const MAX_CHILDREN: usize = 4096;

/// Most top-level boxes [`TopLevelBox::parse`] callers should walk before
/// giving up on finding `moov`.
pub const MAX_TOP_LEVEL_BOXES: usize = 64;

/// Bytes a caller reads at a top-level box's start to know its kind and
/// size: a 64-bit size takes 16.
pub const TOP_LEVEL_HEADER_BYTES: usize = 16;

/// The single-stream view of one audio track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamView {
    /// The view's first bytes: `ftyp`, the rebuilt `moov` and the `mdat`
    /// header.
    pub header: Vec<u8>,
    /// Where in the stored file the view's media begins: the stream's
    /// first chunk.
    pub source_start: u64,
    /// How many bytes of the stored file follow the header: up to the end
    /// of the stream's last chunk.
    pub source_len: u64,
}

impl StreamView {
    /// The view's whole length in bytes, header and media.
    #[must_use]
    pub fn len(&self) -> u64 {
        u64::try_from(self.header.len())
            .unwrap_or(u64::MAX)
            .saturating_add(self.source_len)
    }

    /// Whether the view holds no bytes at all (never true for a view
    /// [`stream_view`] built: it has a header).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.header.is_empty() && self.source_len == 0
    }
}

/// One top-level box of a file, as its header states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopLevelBox {
    /// The box type.
    pub kind: [u8; 4],
    /// Where the box starts in the file.
    pub offset: u64,
    /// The box's whole length, header included.
    pub len: u64,
}

impl TopLevelBox {
    /// Reads the header of the top-level box at `offset` of a file of
    /// `file_size` bytes from `header`, the file's bytes from `offset` on
    /// (at least [`TOP_LEVEL_HEADER_BYTES`] of them, or up to the end).
    ///
    /// # Errors
    ///
    /// A header that is cut short, states a length under its own size, or
    /// runs past the end of the file.
    pub fn parse(header: &[u8], offset: u64, file_size: u64) -> Result<Self> {
        let left = file_size
            .checked_sub(offset)
            .ok_or_else(|| Mp4Error::container("box starts past the end"))?;
        let (kind, len) = box_header(header, left)?;
        Ok(Self { kind, offset, len })
    }

    /// Where the next top-level box starts.
    #[must_use]
    pub fn end(&self) -> u64 {
        self.offset.saturating_add(self.len)
    }
}

/// One box inside a buffer.
#[derive(Debug, Clone, Copy)]
struct Child {
    /// The box type.
    kind: [u8; 4],
    /// Where the box starts in the buffer.
    start: usize,
    /// Where its body starts (after the 8- or 16-byte header).
    body: usize,
    /// Where it ends.
    end: usize,
}

/// The type and whole length a box header at the start of `bytes` states,
/// for a box that may run at most `room` bytes.
fn box_header(bytes: &[u8], room: u64) -> Result<([u8; 4], u64)> {
    let short = || Mp4Error::container("box header is cut short");
    let size = u32::from_be_bytes(
        bytes
            .get(0..4)
            .ok_or_else(short)?
            .try_into()
            .map_err(|_| short())?,
    );
    let kind: [u8; 4] = bytes
        .get(4..8)
        .ok_or_else(short)?
        .try_into()
        .map_err(|_| short())?;
    let (len, header) = match size {
        0 => (room, 8),
        1 => {
            let large = bytes.get(8..16).ok_or_else(short)?;
            (
                u64::from_be_bytes(large.try_into().map_err(|_| short())?),
                16,
            )
        }
        n => (u64::from(n), 8),
    };
    if len < header || len > room {
        return Err(Mp4Error::container("box size is out of range"));
    }
    Ok((kind, len))
}

/// The boxes laid out in `buf[from..to]`, in order.
fn children(buf: &[u8], from: usize, to: usize) -> Result<Vec<Child>> {
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        if out.len() >= MAX_CHILDREN {
            return Err(Mp4Error::container("too many boxes"));
        }
        let room = u64::try_from(to - at).map_err(|_| Mp4Error::container("box too large"))?;
        let bytes = buf
            .get(at..to)
            .ok_or_else(|| Mp4Error::container("box past the end"))?;
        let (kind, len) = box_header(bytes, room)?;
        let len = usize::try_from(len).map_err(|_| Mp4Error::container("box too large"))?;
        let header = if bytes.get(0..4) == Some(&[0, 0, 0, 1]) {
            16
        } else {
            8
        };
        out.push(Child {
            kind,
            start: at,
            body: at + header,
            end: at + len,
        });
        at += len;
    }
    Ok(out)
}

/// The one box of `kind` that `buf` holds whole.
fn whole_box(buf: &[u8], kind: &[u8; 4]) -> Result<Child> {
    match children(buf, 0, buf.len())?.as_slice() {
        [only] if &only.kind == kind => Ok(*only),
        _ => Err(Mp4Error::container(format!(
            "expected one {} box",
            String::from_utf8_lossy(kind)
        ))),
    }
}

/// The first child of `kind` among `buf[parent.body..parent.end]`.
fn child(buf: &[u8], parent: &Child, kind: &[u8; 4]) -> Result<Option<Child>> {
    Ok(children(buf, parent.body, parent.end)?
        .into_iter()
        .find(|c| &c.kind == kind))
}

/// The child of `kind` under `parent`, or an error naming what is missing.
fn need(buf: &[u8], parent: &Child, kind: &[u8; 4]) -> Result<Child> {
    child(buf, parent, kind)?
        .ok_or_else(|| Mp4Error::container(format!("no {} box", String::from_utf8_lossy(kind))))
}

/// A big-endian `u32` at `at`.
fn u32_at(buf: &[u8], at: usize) -> Result<u32> {
    let bytes = at
        .checked_add(4)
        .and_then(|end| buf.get(at..end))
        .ok_or_else(|| Mp4Error::container("table is cut short"))?;
    Ok(u32::from_be_bytes(
        bytes
            .try_into()
            .map_err(|_| Mp4Error::container("table is cut short"))?,
    ))
}

/// A big-endian `u64` at `at`.
fn u64_at(buf: &[u8], at: usize) -> Result<u64> {
    let bytes = at
        .checked_add(8)
        .and_then(|end| buf.get(at..end))
        .ok_or_else(|| Mp4Error::container("table is cut short"))?;
    Ok(u64::from_be_bytes(
        bytes
            .try_into()
            .map_err(|_| Mp4Error::container("table is cut short"))?,
    ))
}

/// The track id a `tkhd` box states.
fn track_id(buf: &[u8], tkhd: &Child) -> Result<u32> {
    let version = *buf
        .get(tkhd.body)
        .ok_or_else(|| Mp4Error::container("tkhd is cut short"))?;
    // Version and flags, then two creation and modification times of 4 or
    // 8 bytes each.
    let at = tkhd.body + if version == 1 { 20 } else { 12 };
    if at + 4 > tkhd.end {
        return Err(Mp4Error::container("tkhd is cut short"));
    }
    u32_at(buf, at)
}

/// A table box's entry count and where its entries start, checked to fit
/// `entry` bytes each inside the box.
fn table(buf: &[u8], table: &Child, skip: usize, entry: usize) -> Result<(usize, usize)> {
    let count_at = table.body + 4 + skip;
    let count = usize::try_from(u32_at(buf, count_at)?)
        .map_err(|_| Mp4Error::container("table too large"))?;
    let first = count_at + 4;
    let bytes = count
        .checked_mul(entry)
        .and_then(|n| n.checked_add(first))
        .ok_or_else(|| Mp4Error::container("table too large"))?;
    if bytes > table.end {
        return Err(Mp4Error::container("table runs past its box"));
    }
    Ok((count, first))
}

/// The byte span `(start, end)` the track's chunks cover in the stored
/// file, from its `stbl`.
fn chunk_span(buf: &[u8], stbl: &Child) -> Result<(u64, u64)> {
    let (offsets, wide) = match (child(buf, stbl, b"stco")?, child(buf, stbl, b"co64")?) {
        (Some(stco), _) => (stco, false),
        (None, Some(co64)) => (co64, true),
        (None, None) => return Err(Mp4Error::container("no chunk offsets")),
    };
    let (chunks, first_offset) = table(buf, &offsets, 0, if wide { 8 } else { 4 })?;
    let stsc = need(buf, stbl, b"stsc")?;
    let (runs, first_run) = table(buf, &stsc, 0, 12)?;
    let stsz = need(buf, stbl, b"stsz")?;
    let uniform = u32_at(buf, stsz.body + 4)?;
    let (samples, first_size) = table(buf, &stsz, 4, if uniform == 0 { 4 } else { 0 })?;

    let mut run = 0;
    let mut sample = 0usize;
    let mut span: Option<(u64, u64)> = None;
    for chunk in 0..chunks {
        let number =
            u32::try_from(chunk + 1).map_err(|_| Mp4Error::container("too many chunks"))?;
        // The run that covers this chunk: the last whose first chunk is at
        // or before it.
        while run + 1 < runs && u32_at(buf, first_run + (run + 1) * 12)? <= number {
            run += 1;
        }
        if runs == 0 || u32_at(buf, first_run + run * 12)? > number {
            return Err(Mp4Error::container("a chunk has no sample-to-chunk entry"));
        }
        let per_chunk = usize::try_from(u32_at(buf, first_run + run * 12 + 4)?)
            .map_err(|_| Mp4Error::container("chunk too large"))?;
        let offset = if wide {
            u64_at(buf, first_offset + chunk * 8)?
        } else {
            u64::from(u32_at(buf, first_offset + chunk * 4)?)
        };
        let next = sample
            .checked_add(per_chunk)
            .filter(|next| *next <= samples)
            .ok_or_else(|| Mp4Error::container("chunks hold more samples than stsz"))?;
        // One size for every sample: the chunk's length in one step, so a
        // declared count costs nothing to walk.
        let bytes = if uniform == 0 {
            (sample..next).try_fold(0u64, |bytes, at| {
                bytes
                    .checked_add(u64::from(u32_at(buf, first_size + at * 4)?))
                    .ok_or_else(|| Mp4Error::container("chunk too large"))
            })?
        } else {
            u64::try_from(per_chunk)
                .ok()
                .and_then(|count| count.checked_mul(u64::from(uniform)))
                .ok_or_else(|| Mp4Error::container("chunk too large"))?
        };
        sample = next;
        if bytes == 0 {
            continue;
        }
        let end = offset
            .checked_add(bytes)
            .ok_or_else(|| Mp4Error::container("chunk runs past the end"))?;
        span = Some(match span {
            None => (offset, end),
            Some((start, last)) => (start.min(offset), last.max(end)),
        });
    }
    span.ok_or_else(|| Mp4Error::container("the track holds no media"))
}

/// A box of `kind` holding `body`, with a 32-bit size.
fn boxed(kind: &[u8; 4], body: &[u8]) -> Result<Vec<u8>> {
    let size = u32::try_from(body.len() + 8).map_err(|_| Mp4Error::container("box too large"))?;
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    Ok(out)
}

/// Builds the single-stream view of the audio track `track_id`.
///
/// # Arguments
///
/// * `ftyp` - The stored file's `ftyp` box, whole.
/// * `moov` - Its `moov` box, whole.
/// * `track` - The `tkhd` id of the audio track to keep (the tag
///   reader's `track_ref`).
///
/// # Returns
///
/// The view: its header, then the range of the stored file to append.
/// The movie header, the file's tags and the one track are kept; every
/// other track (other streams and chapter text tracks) is left out, and
/// so is the kept track's `tref`, which names them. The kept track is
/// enabled (a remux leaves every alternate but one disabled) and the
/// movie header's duration becomes the track's own.
///
/// # Errors
///
/// [`Mp4Error::Container`] when a box is malformed, the track is missing
/// or not audio, its tables disagree, or its rebuilt offsets do not fit
/// their 32-bit table.
pub fn stream_view(ftyp: &[u8], moov: &[u8], track: u32) -> Result<StreamView> {
    whole_box(ftyp, b"ftyp")?;
    let moov_box = whole_box(moov, b"moov")?;
    let mut kept: Vec<Vec<u8>> = Vec::new();
    let mut found = None;
    for item in children(moov, moov_box.body, moov_box.end)? {
        match &item.kind {
            b"trak" => {
                let tkhd = need(moov, &item, b"tkhd")?;
                if track_id(moov, &tkhd)? != track || found.is_some() {
                    continue;
                }
                let mdia = need(moov, &item, b"mdia")?;
                let hdlr = need(moov, &mdia, b"hdlr")?;
                let handler = moov.get(hdlr.body + 8..hdlr.body + 12);
                if hdlr.body + 12 > hdlr.end || handler != Some(b"soun".as_slice()) {
                    return Err(Mp4Error::container("the track is not audio"));
                }
                let stbl = need(moov, &need(moov, &mdia, b"minf")?, b"stbl")?;
                let span = chunk_span(moov, &stbl)?;
                let mut body = Vec::new();
                for part in children(moov, item.body, item.end)? {
                    if &part.kind != b"tref" {
                        body.extend_from_slice(&moov[part.start..part.end]);
                    }
                }
                found = Some(span);
                kept.push(boxed(b"trak", &body)?);
            }
            b"iods" => {}
            _ => kept.push(moov[item.start..item.end].to_vec()),
        }
    }
    let (source_start, source_end) =
        found.ok_or_else(|| Mp4Error::container("no audio track with that id"))?;
    let source_len = source_end - source_start;
    let mut new_moov = boxed(b"moov", &kept.concat())?;
    // The kept stream may be an alternate the remux disabled, and the movie
    // lasts as long as the longest stream: a view of one stream enables it
    // and lasts as long as it does.
    one_enabled_track_in_one_group(&mut new_moov, false)?;
    movie_lasts_as_long_as_its_track(&mut new_moov)?;
    let mdat_header: Vec<u8> = match source_len.checked_add(8).map(u32::try_from) {
        Some(Ok(size)) => [&size.to_be_bytes()[..], b"mdat"].concat(),
        _ => {
            let size = source_len
                .checked_add(16)
                .ok_or_else(|| Mp4Error::container("the track's media is too long"))?;
            [&1u32.to_be_bytes()[..], b"mdat", &size.to_be_bytes()[..]].concat()
        }
    };
    let header_len = u64::try_from(ftyp.len() + new_moov.len() + mdat_header.len())
        .map_err(|_| Mp4Error::container("header too large"))?;
    shift_offsets(&mut new_moov, source_start, header_len)?;
    Ok(StreamView {
        header: [ftyp, &new_moov, &mdat_header].concat(),
        source_start,
        source_len,
    })
}

/// Gives the view's `mvhd` the duration of its one track, from the
/// track's `tkhd` (already in the movie timescale).
///
/// # Errors
///
/// [`Mp4Error::Container`] when `moov` has no `mvhd`, `trak` or `tkhd`, or
/// the `tkhd` is too short for its duration.
fn movie_lasts_as_long_as_its_track(moov: &mut [u8]) -> Result<()> {
    let moov_box = whole_box(moov, b"moov")?;
    let mvhd = need(moov, &moov_box, b"mvhd")?;
    let tkhd = need(moov, &need(moov, &moov_box, b"trak")?, b"tkhd")?;
    // Version and flags 4, then two times (32 or 64-bit), the track id and
    // a reserved word, then the duration (32 or 64-bit).
    let version = *moov
        .get(tkhd.body)
        .ok_or_else(|| Mp4Error::container("tkhd too short"))?;
    let duration = if version == 1 {
        let at = tkhd.body + 4 + 16 + 8;
        if at + 8 > tkhd.end {
            return Err(Mp4Error::container("tkhd too short"));
        }
        u64_at(moov, at)?
    } else {
        let at = tkhd.body + 4 + 8 + 8;
        if at + 4 > tkhd.end {
            return Err(Mp4Error::container("tkhd too short"));
        }
        u64::from(u32_at(moov, at)?)
    };
    patch_duration(moov, mvhd.start, mvhd.end, duration);
    Ok(())
}

/// Moves every chunk offset of the one track in `moov` from the stored
/// file to the view: `offset - source_start + header_len`.
fn shift_offsets(moov: &mut [u8], source_start: u64, header_len: u64) -> Result<()> {
    let moov_box = whole_box(moov, b"moov")?;
    let trak = need(moov, &moov_box, b"trak")?;
    let stbl = need(
        moov,
        &need(moov, &need(moov, &trak, b"mdia")?, b"minf")?,
        b"stbl",
    )?;
    let moved = |offset: u64| {
        offset
            .checked_sub(source_start)
            .and_then(|o| o.checked_add(header_len))
            .ok_or_else(|| Mp4Error::container("chunk offset out of range"))
    };
    if let Some(stco) = child(moov, &stbl, b"stco")? {
        let (count, first) = table(moov, &stco, 0, 4)?;
        for at in (0..count).map(|i| first + i * 4) {
            let offset = moved(u64::from(u32_at(moov, at)?))?;
            let offset = u32::try_from(offset)
                .map_err(|_| Mp4Error::container("view offset does not fit stco"))?;
            moov[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
    } else if let Some(co64) = child(moov, &stbl, b"co64")? {
        let (count, first) = table(moov, &co64, 0, 8)?;
        for at in (0..count).map(|i| first + i * 8) {
            let offset = moved(u64_at(moov, at)?)?;
            moov[at..at + 8].copy_from_slice(&offset.to_be_bytes());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_top_level_header_states_its_box() {
        let mut header = 24u32.to_be_bytes().to_vec();
        header.extend_from_slice(b"ftyp");
        let parsed = TopLevelBox::parse(&header, 0, 100).expect("header");
        assert_eq!((parsed.kind, parsed.len, parsed.end()), (*b"ftyp", 24, 24));
        // A 64-bit size, and a box that runs to the end of the file.
        let mut large = 1u32.to_be_bytes().to_vec();
        large.extend_from_slice(b"mdat");
        large.extend_from_slice(&40u64.to_be_bytes());
        assert_eq!(TopLevelBox::parse(&large, 10, 100).expect("large").len, 40);
        let mut open = 0u32.to_be_bytes().to_vec();
        open.extend_from_slice(b"mdat");
        assert_eq!(TopLevelBox::parse(&open, 30, 100).expect("open").len, 70);
        // Too short, too long, or cut off.
        let mut tiny = 4u32.to_be_bytes().to_vec();
        tiny.extend_from_slice(b"free");
        assert!(TopLevelBox::parse(&tiny, 0, 100).is_err());
        assert!(TopLevelBox::parse(&header, 90, 100).is_err());
        assert!(TopLevelBox::parse(&header[..6], 0, 100).is_err());
        assert!(TopLevelBox::parse(&header, 200, 100).is_err());
    }

    /// A full box: version 0 and no flags, then `body`.
    fn full(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        boxed(kind, &[&[0u8; 4][..], body].concat()).expect("box")
    }

    /// A `moov` holding one audio track (id 1) whose `stbl` holds
    /// `tables`.
    fn moov_with(tables: &[Vec<u8>]) -> Vec<u8> {
        let mvhd = full(b"mvhd", &[0u8; 96]);
        let mut tkhd = vec![0u8; 80];
        tkhd[8..12].copy_from_slice(&1u32.to_be_bytes());
        let tkhd = full(b"tkhd", &tkhd);
        let hdlr = full(b"hdlr", &[&[0u8; 4][..], b"soun", &[0u8; 13]].concat());
        let stbl = boxed(b"stbl", &tables.concat()).expect("stbl");
        let minf = boxed(b"minf", &stbl).expect("minf");
        let mdia = boxed(b"mdia", &[hdlr, minf].concat()).expect("mdia");
        let trak = boxed(b"trak", &[tkhd, mdia].concat()).expect("trak");
        boxed(b"moov", &[mvhd, trak].concat()).expect("moov")
    }

    /// A table box: its count, then its entries.
    fn table_box(kind: &[u8; 4], lead: &[u8], count: u32, entries: &[u8]) -> Vec<u8> {
        full(kind, &[lead, &count.to_be_bytes()[..], entries].concat())
    }

    #[test]
    fn a_declared_sample_count_costs_nothing_to_walk() {
        let ftyp = boxed(b"ftyp", b"M4B \0\0\0\0").expect("ftyp");
        // Four billion one-byte samples in one chunk, sized by one field.
        let moov = moov_with(&[
            table_box(b"stco", &[], 1, &1000u32.to_be_bytes()),
            table_box(
                b"stsc",
                &[],
                1,
                &[1u32, u32::MAX, 1].map(u32::to_be_bytes).concat(),
            ),
            table_box(b"stsz", &1u32.to_be_bytes(), u32::MAX, &[]),
        ]);
        let view = stream_view(&ftyp, &moov, 1).expect("view");
        assert_eq!(
            (view.source_start, view.source_len),
            (1000, u64::from(u32::MAX))
        );
        // Past 4 GiB the mdat header takes a 64-bit size.
        let mdat = &view.header[view.header.len() - 16..];
        assert_eq!(&mdat[4..8], b"mdat");
        assert_eq!(
            u64::from_be_bytes(mdat[8..16].try_into().expect("size")),
            u64::from(u32::MAX) + 16
        );
    }

    #[test]
    fn media_too_long_for_an_mdat_is_refused() {
        let ftyp = boxed(b"ftyp", b"M4B \0\0\0\0").expect("ftyp");
        let offsets = [0u64, u64::MAX - 1].map(u64::to_be_bytes).concat();
        let moov = moov_with(&[
            table_box(b"co64", &[], 2, &offsets),
            table_box(
                b"stsc",
                &[],
                1,
                &[1u32, 1, 1].map(u32::to_be_bytes).concat(),
            ),
            table_box(b"stsz", &1u32.to_be_bytes(), 2, &[]),
        ]);
        assert!(stream_view(&ftyp, &moov, 1).is_err());
    }

    #[test]
    fn garbage_is_refused() {
        assert!(stream_view(b"", b"", 1).is_err());
        let ftyp = boxed(b"ftyp", b"M4B \0\0\0\0").expect("ftyp");
        let empty_moov = boxed(b"moov", b"").expect("moov");
        assert!(stream_view(&ftyp, &empty_moov, 1).is_err());
        assert!(stream_view(&empty_moov, &ftyp, 1).is_err());
    }
}
