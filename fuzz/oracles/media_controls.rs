//! Shared oracle for the `media_controls` fuzz target and its replay test
//! (`crates/bookclerk-window-policy/tests/fuzz_corpus.rs`).
//!
//! Any program on the desktop user's session bus can ask the window's media
//! controls to seek or to go to a position. The first byte says what is
//! loaded (bit 0: something, bit 1: its length is known, bit 2: the request
//! names the loaded track). Eight bytes each for the length in nanoseconds
//! and the request's signed microseconds follow, little-endian, and the
//! rest is the track named when bit 2 is clear.

use std::time::Duration;

use bookclerk_window_policy::media_controls::{seek, set_position, Loaded, Seek};

/// Reads the next eight bytes, padded with zeros past the end.
fn eight(data: &mut &[u8]) -> [u8; 8] {
    let (head, rest) = data.split_at(data.len().min(8));
    let mut bytes = [0; 8];
    bytes[..head.len()].copy_from_slice(head);
    *data = rest;
    bytes
}

/// Reads one input and checks both requests it makes.
///
/// # Returns
///
/// Whether the request for a position reached the player.
pub fn check(data: &[u8]) -> bool {
    let (flags, mut rest) = data.split_first().map_or((0, data), |(n, rest)| (*n, rest));
    let length_ns = u64::from_le_bytes(eight(&mut rest));
    let micros = i64::from_le_bytes(eight(&mut rest));
    let named = String::from_utf8_lossy(rest);
    let track = if flags & 4 == 0 {
        &*named
    } else {
        "/app/bookclerk/track"
    };

    // A seek keeps its size and its sign, over the whole range.
    let (sign, by) = match seek(micros) {
        Seek::Forward(by) => (1, by),
        Seek::Backward(by) => (-1, by),
    };
    assert_eq!(by.as_nanos() % 1_000, 0);
    assert_eq!(
        i128::try_from(by.as_micros()),
        Ok(sign * i128::from(micros))
    );
    assert_eq!(sign < 0, micros < 0);

    let loaded = (flags & 1 != 0).then(|| Loaded {
        length: (flags & 2 != 0).then(|| Duration::from_nanos(length_ns)),
    });
    let nanos = i128::from(micros) * 1_000;
    let reaches = flags & 1 != 0
        && track == "/app/bookclerk/track"
        && nanos >= 0
        && (flags & 2 == 0 || nanos <= i128::from(length_ns));
    let at = set_position(loaded, track, micros);
    assert_eq!(at.is_some(), reaches, "{loaded:?} {track:?} {micros}");
    if let Some(at) = at {
        assert_eq!(i128::try_from(at.as_nanos()), Ok(nanos));
    }
    reaches
}
