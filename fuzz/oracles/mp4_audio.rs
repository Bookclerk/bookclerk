//! What an MP4's audio is, for the oracles of the targets that write into
//! one (`chapter_write`, `tag_fixup`): the boxes and tracks of a file, and
//! whether an edited copy still holds every audio sample of the original.

use bookclerk_mp4::{AudioTrack, Mp4File};

/// The whole boxes in `data`, as `(kind, body start, body end)`.
pub fn boxes(data: &[u8], mut at: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    while let Some(head) = data.get(at..end).and_then(|rest| rest.first_chunk::<8>()) {
        let [a, b, c, d, kind @ ..] = *head;
        let (size, header) = match u32::from_be_bytes([a, b, c, d]) {
            0 => (end - at, 8),
            1 => {
                let wide = data
                    .get(at + 8..end)
                    .and_then(|rest| rest.first_chunk::<8>());
                let size = wide.and_then(|size| usize::try_from(u64::from_be_bytes(*size)).ok());
                (size.unwrap_or(0), 16)
            }
            size => (usize::try_from(size).expect("a 32-bit size"), 8),
        };
        if size < header || size > end - at {
            break;
        }
        out.push((kind, at + header, at + size));
        at += size;
    }
    out
}

/// The body of the first `kind` box in `span` of `data`.
pub fn child(data: &[u8], span: (usize, usize), kind: &[u8; 4]) -> Option<(usize, usize)> {
    boxes(data, span.0, span.1)
        .into_iter()
        .find(|found| found.0 == *kind)
        .map(|(_, from, to)| (from, to))
}

/// The id and handler of every `trak` in `data`, with `None` for one that is
/// cut short.
pub fn tracks(data: &[u8]) -> Vec<(Option<u32>, Option<[u8; 4]>)> {
    let Some(moov) = child(data, (0, data.len()), b"moov") else {
        return Vec::new();
    };
    boxes(data, moov.0, moov.1)
        .into_iter()
        .filter(|(kind, ..)| kind == b"trak")
        .map(|(_, from, to)| {
            let id = child(data, (from, to), b"tkhd").and_then(|(from, to)| {
                let body = &data[from..to];
                let at = if *body.first()? == 0 { 12 } else { 20 };
                Some(u32::from_be_bytes(*body.get(at..)?.first_chunk()?))
            });
            let handler = child(data, (from, to), b"mdia")
                .and_then(|mdia| child(data, mdia, b"hdlr"))
                .and_then(|(from, to)| data[from..to].get(8..)?.first_chunk().copied());
            (id, handler)
        })
        .collect()
}

/// Every audio track of `file`.
pub fn audio(file: &Mp4File) -> impl Iterator<Item = &AudioTrack> {
    std::iter::once(&file.audio).chain(&file.more_audio)
}

/// For each `(offset, size)` in track order, its bytes when it lies inside
/// an `mdat` of `data`. A sample that directly follows another belongs with
/// it: when that one lies in another box, their chunk runs across boxes and
/// the bytes are not checked.
pub fn payloads(data: &[u8], samples: impl Iterator<Item = (u64, u32)>) -> Vec<Option<&[u8]>> {
    let media: Vec<_> = boxes(data, 0, data.len())
        .into_iter()
        .filter(|(kind, ..)| kind == b"mdat")
        .collect();
    let mut last_end = None;
    let mut home = None;
    samples
        .map(|(offset, size)| {
            let from = usize::try_from(offset).ok();
            let to = from.and_then(|from| from.checked_add(usize::try_from(size).ok()?));
            let inside = from.zip(to).and_then(|(from, to)| {
                media
                    .iter()
                    .position(|(_, start, end)| *start <= from && to <= *end)
            });
            if last_end != from {
                home = inside;
            }
            last_end = to;
            inside.filter(|_| inside == home)?;
            data.get(from?..to?)
        })
        .collect()
}

/// Checks that every audio track of the file `before` is in the file `after`
/// with its samples: their number, sizes and durations, and the bytes of each
/// one that lies inside an `mdat`. Tracks are matched by id.
///
/// # Arguments
///
/// * `before` - The file as it was, parsed, with its bytes.
/// * `after` - The edited file, parsed, with its bytes.
///
/// # Returns
///
/// False when the two cannot be compared: tracks share an id or have none,
/// or the parser leaves a damaged one out of the edited file.
///
/// # Panics
///
/// When a track or a sample is not the one it was.
#[must_use]
pub fn audio_kept(before: (&Mp4File, &[u8]), after: (&Mp4File, &[u8])) -> bool {
    let (source, source_bytes) = before;
    let (file, bytes) = after;
    let found = tracks(source_bytes);
    let mut ids: Vec<_> = found.iter().map(|(id, _)| *id).collect();
    ids.sort_unstable();
    if ids.first().is_none_or(Option::is_none) || ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return false;
    }
    let span = |track: &AudioTrack| {
        let samples = track.samples.iter();
        samples.map(|s| (s.offset, s.size)).collect::<Vec<_>>()
    };
    let copy_of = |track: &AudioTrack| audio(file).find(|copy| copy.track_id == track.track_id);
    for track in audio(source) {
        let want = payloads(source_bytes, span(track).into_iter());
        let Some(copy) = copy_of(track) else {
            // The parser leaves out a track with a sample past the end of
            // the file, which one that ran into the replaced list may have.
            assert!(want.contains(&None), "an audio track is kept");
            return false;
        };
        let shape = |track: &AudioTrack| {
            let samples = track.samples.iter();
            samples.map(|s| (s.size, s.duration)).collect::<Vec<_>>()
        };
        assert_eq!(shape(copy), shape(track), "a sample table is kept");
        for (index, (want, (offset, size))) in want.into_iter().zip(span(copy)).enumerate() {
            let Some(want) = want else { continue };
            let from = usize::try_from(offset).expect("an offset in memory");
            let got = bytes.get(from..from + usize::try_from(size).expect("a size in memory"));
            assert_eq!(got, Some(want), "audio sample {index} is untouched");
        }
    }
    true
}
