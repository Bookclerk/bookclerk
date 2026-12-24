//! Tests for [`super`]: the header checks and the packet search.

// Test code: a file that does not read is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor as Bytes;

use super::*;
use crate::fixtures;

/// Bytes per packet of [`file`].
const PACKET: u32 = 64;
/// Preroll of [`file`], in milliseconds.
const PREROLL: u32 = 3_000;

/// An ASF object.
fn boxed(id: [u8; 16], body: &[u8]) -> Vec<u8> {
    let mut object = id.to_vec();
    object.extend((24 + body.len() as u64).to_le_bytes());
    object.extend(body);
    object
}

/// File Properties with these fields.
fn properties(play_ms: u64, preroll_ms: u64, packet_size: u32) -> Vec<u8> {
    let mut body = vec![0u8; 80];
    body[40..48].copy_from_slice(&play_ms.wrapping_mul(10_000).to_le_bytes());
    body[56..64].copy_from_slice(&preroll_ms.to_le_bytes());
    body[72..76].copy_from_slice(&packet_size.to_le_bytes());
    boxed(FILE_PROPERTIES, &body)
}

/// A file with `objects` in its header and `data` as its packets.
fn with_header(objects: &[Vec<u8>], data: &[u8]) -> Vec<u8> {
    let mut body = vec![0u8; 6];
    objects.iter().for_each(|object| body.extend(object));
    let mut file = boxed(HEADER_OBJECT, &body);
    let mut contents = vec![0u8; 26];
    contents.extend(data);
    file.extend(boxed([7; 16], &contents));
    file
}

/// A packet of one payload: an object that starts at `ms`, or with `None`
/// the rest of an earlier one.
fn packet(ms: Option<u32>) -> Vec<u8> {
    // No optional lengths; an 8-byte replicated part, 32-bit offset.
    let mut packet = vec![0x00, 0x5D, 0, 0, 0, 0, 0, 0, 1, 0];
    packet.extend(if ms.is_some() { 0u32 } else { 500 }.to_le_bytes());
    packet.push(8);
    packet.extend(1_000u32.to_le_bytes());
    packet.extend((ms.unwrap_or(0) + PREROLL).to_le_bytes());
    packet.resize(PACKET as usize, 0);
    packet
}

/// A file whose packets start objects at `times`.
fn file(times: &[Option<u32>]) -> Vec<u8> {
    let data: Vec<u8> = times.iter().flat_map(|ms| packet(*ms)).collect();
    let last = times.iter().flatten().max().copied().unwrap_or(0);
    let play = u64::from(last + PREROLL + 100);
    with_header(&[properties(play, u64::from(PREROLL), PACKET)], &data)
}

/// Counts the reads that reach the file.
struct Counting<'a>(Bytes<&'a [u8]>, usize);

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.1 += 1;
        self.0.read(buf)
    }
}

impl Seek for Counting<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

/// The packet found for `ms` in `file`, whose objects start at `times`, starts at or before it and no more than
/// `slack` ms early, and few packets were read for it.
fn check(file: &[u8], times: &[Option<u32>], ms: u64, slack: u64) {
    let mut source = Counting(Bytes::new(file), 0);
    let layout = AsfLayout::read(&mut source).expect("layout");
    source.1 = 0;
    let found = layout.packet_before(&mut source, ms).expect("search");
    assert!(source.1 <= 80, "{} reads for {ms} ms", source.1);
    let start = found.map_or(0, |(index, start)| {
        let want = times[usize::try_from(index).unwrap()].expect("an object starts there");
        assert_eq!(start, u64::from(want));
        start
    });
    assert!(start <= ms, "{start} is after {ms}");
    let best = times.iter().flatten().map(|t| u64::from(*t));
    let best = best.filter(|t| *t <= ms).max().unwrap_or(0);
    assert!(best - start <= slack, "{start} for {ms}, could be {best}");
}

#[test]
fn a_search_finds_a_packet_close_before_the_time() {
    // Ten hours at a steady rate, then at one that changes tenfold.
    let steady: Vec<_> = (0..100_000u32).map(|n| Some(n * 360)).collect();
    let mut at = 0;
    let uneven: Vec<_> = (0..100_000u32)
        .map(|n| {
            at += if n < 80_000 { 60 } else { 600 };
            Some(at)
        })
        .collect();
    // Objects that span three packets.
    let long: Vec<_> = (0..9_000u32)
        .map(|n| (n % 3 == 0).then_some(n * 300))
        .collect();
    for (times, last) in [(&steady, 36_000_000), (&uneven, at), (&long, 2_700_000)] {
        let bytes = file(times);
        for part in 0..=20 {
            check(&bytes, times, u64::from(last) * part / 20, CLOSE_ENOUGH_MS);
        }
        check(&bytes, times, u64::MAX / 4, u64::MAX);
    }
}

#[test]
fn times_out_of_order_still_end_the_search() {
    let times: Vec<_> = (0..2_000u32)
        .map(|n| Some(n.wrapping_mul(2_654_435_761) % 1_000_000))
        .collect();
    let bytes = file(&times);
    for ms in [0, 1, 1_000, 500_000, 999_999] {
        check(&bytes, &times, ms, u64::MAX);
    }
}

#[test]
fn a_real_file_reads_and_searches() {
    let mut source = Bytes::new(fixtures::WMA_SWEEP.to_vec());
    let layout = AsfLayout::read(&mut source).expect("layout");
    assert!(layout.packets() > 5);
    let (packet, ms) = layout
        .packet_before(&mut source, 4_000)
        .expect("search")
        .expect("a later packet");
    assert!(packet > 0 && ms <= 4_000);
    let mut left = Vec::new();
    let mut from = AsfFrom::new(source, layout, packet);
    from.read_to_end(&mut left).expect("read");
    let (start, size) = (
        usize::try_from(layout.data_start).unwrap(),
        usize::try_from(packet * u64::from(layout.packet_size)).unwrap(),
    );
    assert_eq!(left[..start], fixtures::WMA_SWEEP[..start]);
    let end = usize::try_from(layout.data_end).unwrap();
    assert_eq!(left[start..], fixtures::WMA_SWEEP[start + size..end]);
    assert_eq!(from.seek(SeekFrom::End(0)).unwrap(), left.len() as u64);
    assert!(from.seek(SeekFrom::Current(i64::MIN)).is_err());
}

#[test]
fn headers_the_decoder_could_not_count_with_are_refused() {
    let good = properties(5_000, 1_000, PACKET);
    let data = packet(Some(0));
    let read = |objects: &[Vec<u8>]| AsfLayout::read(&mut Bytes::new(with_header(objects, &data)));
    assert!(read(std::slice::from_ref(&good)).is_ok());
    for objects in [
        vec![],
        vec![good.clone(), good.clone()],
        vec![properties(5_000, u64::MAX, PACKET)],
        vec![properties(u64::from(u32::MAX) + 1, 0, PACKET)],
        vec![properties(5_000, 0, 0)],
        vec![properties(5_000, 0, MAX_PACKET + 1)],
        // An object that says it is shorter than its own id and size.
        vec![
            [&[9u8; 16][..], &[3, 0, 0, 0, 0, 0, 0, 0][..]].concat(),
            good,
        ],
    ] {
        assert!(read(&objects).is_err());
    }
    let mut long = with_header(&[], &data);
    long[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(AsfLayout::read(&mut Bytes::new(long)).is_err());
    assert!(AsfLayout::read(&mut Bytes::new(Vec::new())).is_err());
}

#[test]
fn a_cut_packet_starts_nothing() {
    let whole = packet(Some(40));
    assert_eq!(first_start(&whole), Some(40 + PREROLL));
    for len in 0..23 {
        assert_eq!(first_start(&whole[..len]), None, "{len}");
    }
    assert_eq!(first_start(&packet(None)), None);
}
