//! Tests for [`super`]: the headers of the sample files, and changes.

// Test code: a sample file that does not read is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor;

use super::*;
use crate::fixtures;

/// The frames of a raw stream.
fn frames(stream: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    let mut rest = stream;
    while !rest.is_empty() {
        let header = Header::at(rest).expect("a header where the frame before ends");
        let (frame, after) = rest.split_at(header.len);
        frames.push(frame);
        rest = after;
    }
    frames
}

/// What the watch says of `stream`, read in pieces of `size` bytes.
fn watch(stream: &[u8], size: usize) -> Result<(), Changed> {
    let mut watch = Watch::default();
    stream.chunks(size).try_for_each(|piece| watch.feed(piece))
}

#[test]
fn the_sample_files_read_header_by_header() {
    for (stream, enhanced, channels) in [
        (fixtures::AC3, false, 2 << 1),
        (fixtures::EAC3, true, 2 << 1),
        (fixtures::AC3_SURROUND, false, 7 << 1 | 1),
    ] {
        let frames = frames(stream);
        assert!(frames.len() > 3);
        for frame in frames {
            let header = Header::at(frame).unwrap();
            assert_eq!(header.enhanced, enhanced);
            assert_eq!(header.role, Role::Main);
            assert_eq!(header.rate, 48_000);
            assert_eq!(header.channels, channels);
        }
    }
}

/// Each mode names a speaker for each of its channels (table 4.3).
#[test]
fn a_header_says_where_its_speakers_are() {
    let mut frame = fixtures::EAC3[..HEADER_LEN].to_vec();
    for (mode, count) in (0u8..).zip([2, 1, 2, 3, 3, 4, 4, 5]) {
        for lfe in [0, 1] {
            frame[4] = frame[4] & 0xF0 | mode << 1 | lfe;
            let speakers = speakers(&frame).unwrap();
            assert_eq!(speakers.bits().count_ones(), count + u32::from(lfe));
            assert_eq!(speakers.contains(Position::LFE1), lfe == 1);
            assert_eq!(speakers.contains(Position::SIDE_LEFT), mode >= 6);
            assert_eq!(
                speakers.contains(Position::REAR_CENTER),
                [4, 5].contains(&mode)
            );
        }
    }
    let quad = speakers(fixtures::AC3_QUAD).unwrap();
    assert!(quad.contains(Position::SIDE_RIGHT) && !quad.contains(Position::FRONT_CENTER));
    assert_eq!(speakers(&frame[1..]), None);
}

#[test]
fn a_stream_that_keeps_its_layout_passes_whatever_the_damage() {
    for stream in [fixtures::AC3, fixtures::EAC3, fixtures::AC3_SURROUND] {
        for size in [1, 7, 8, 1_000, stream.len()] {
            assert_eq!(watch(stream, size), Ok(()));
        }
        // Every bit of a header flipped, a frame dropped, bytes put between.
        let frames = frames(stream);
        let (start, second) = (frames[0].len(), frames[1].len());
        for bit in 0..HEADER_LEN * 8 {
            let mut damaged = stream.to_vec();
            damaged[start + bit / 8] ^= 1 << (bit % 8);
            assert_eq!(watch(&damaged, 512), Ok(()), "bit {bit}");
        }
        let dropped = [&stream[..start], &stream[start + second..]].concat();
        assert_eq!(watch(&dropped, 512), Ok(()));
        let stray = [&stream[..start], &[0x0B, 0x0B, 0x77, 1], &stream[start..]].concat();
        assert_eq!(watch(&stray, 512), Ok(()));
    }
}

#[test]
fn a_change_of_channels_or_rate_is_seen() {
    let to_44_100: Vec<u8> = frames(fixtures::EAC3)
        .into_iter()
        .flat_map(|frame| {
            let mut frame = frame.to_vec();
            frame[4] = frame[4] & 0x3F | 1 << 6;
            frame
        })
        .collect();
    for (first, then) in [
        (fixtures::AC3, fixtures::AC3_SURROUND),
        (fixtures::AC3_SURROUND, fixtures::AC3),
        (fixtures::EAC3, &to_44_100[..]),
    ] {
        let both = [first, then].concat();
        for size in [1, 512, both.len()] {
            assert_eq!(watch(&both, size), Err(Changed));
        }
        let err =
            std::io::copy(&mut Watched::new(Cursor::new(&both)), &mut std::io::sink()).unwrap_err();
        assert!(Changed::is(&err));
        // Also when the reader goes elsewhere between the two.
        let mut watched = Watched::new(Cursor::new(&both));
        let mut start = vec![0; first.len()];
        watched.read_exact(&mut start).unwrap();
        watched.seek(SeekFrom::Start(first.len() as u64)).unwrap();
        assert!(watched.read_to_end(&mut Vec::new()).is_err());
    }
}

/// Channels added by dependent frames count, those of another program do not.
#[test]
fn only_the_program_heard_is_watched() {
    let frames = frames(fixtures::EAC3);
    // `kind` is the stream type and the substream's number.
    let with = |kind: u8| -> Vec<u8> {
        let mut extra = frames[0].to_vec();
        extra[2] = extra[2] & 7 | kind;
        frames
            .iter()
            .flat_map(|frame| [frame, &extra[..]].concat())
            .collect()
    };
    let more_channels = [fixtures::EAC3, &with(1 << 6)].concat();
    assert_eq!(watch(&more_channels, 512), Err(Changed));
    let other_program = [fixtures::EAC3, &with(1 << 3)].concat();
    assert_eq!(watch(&other_program, 512), Ok(()));
}

#[test]
fn a_clean_start_is_told_from_a_damaged_one() {
    assert_eq!(starts_cleanly(&[]), None);
    assert_eq!(starts_cleanly(&fixtures::AC3[..7]), None);
    assert_eq!(starts_cleanly(&fixtures::AC3[..8]), Some(true));
    let lens: Vec<usize> = frames(fixtures::EAC3).iter().map(|f| f.len()).collect();
    let third = lens[0] + lens[1];
    assert_eq!(starts_cleanly(&fixtures::EAC3[..third + 7]), None);
    assert_eq!(starts_cleanly(&fixtures::EAC3[..third + 8]), Some(true));
    for frame in [0, lens[0], third] {
        let mut damaged = fixtures::EAC3.to_vec();
        damaged[frame] ^= 0xFF;
        assert_eq!(starts_cleanly(&damaged), Some(false));
    }
}
