//! The order the audio files of one stored copy play in.
//!
//! A copy held as several files (a store's parts, a split by chapter) plays
//! in the order its writer laid them out, which storage keys do not say:
//! by key, `Part 10` comes before `Part 2`, and names may carry no number
//! at all. The writer therefore records each file's [`PlayingPosition`]
//! (`edition_files.play_order`), and every reader that lists a copy's files
//! (a copy offer, a grant, playback, a fill of another destination) puts
//! them in order here.

use std::cmp::Ordering;
use std::num::NonZeroU32;

/// Where an audio file plays among the files its writer wrote for one
/// destination, from 1.
///
/// Only the order of positions means anything: a copy's first file need
/// not be 1 (each language of a copy made once per language continues the
/// count of the one before).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlayingPosition(NonZeroU32);

impl PlayingPosition {
    /// The position of the file at `index`, counted from 0, in a list in
    /// playing order; `None` past what a row can hold.
    #[must_use]
    pub fn from_index(index: usize) -> Option<Self> {
        u32::try_from(index)
            .ok()?
            .checked_add(1)
            .and_then(NonZeroU32::new)
            .map(Self)
    }

    /// The position a row holds; `None` when it holds none, or a value no
    /// writer stores.
    #[must_use]
    pub fn from_stored(stored: Option<i64>) -> Option<Self> {
        u32::try_from(stored?)
            .ok()
            .and_then(NonZeroU32::new)
            .map(Self)
    }

    /// The position as a row holds it.
    pub(crate) fn to_stored(self) -> i64 {
        i64::from(self.0.get())
    }
}

/// True when every file of one copy has a recorded position and no two
/// share one, so the positions alone say how it plays.
///
/// # Arguments
///
/// * `positions` - Each file's recorded position.
#[must_use]
pub fn order_is_recorded(positions: impl IntoIterator<Item = Option<PlayingPosition>>) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    positions
        .into_iter()
        .all(|position| position.is_some_and(|position| seen.insert(position)))
}

/// Puts the audio files of one copy on one destination in playing order:
/// by recorded position when every file has its own
/// ([`order_is_recorded`]), else by storage key with runs of digits
/// compared as numbers ([`compare_numbered`]).
///
/// # Arguments
///
/// * `files` - The copy's audio files, in any order.
/// * `position` - A file's recorded position.
/// * `key` - A file's storage key.
pub fn sort_in_playing_order<T>(
    files: &mut [T],
    position: impl Fn(&T) -> Option<PlayingPosition>,
    key: impl Fn(&T) -> &str,
) {
    if order_is_recorded(files.iter().map(&position)) {
        files.sort_by_key(|file| position(file));
    } else {
        files.sort_by(|a, b| compare_numbered(key(a), key(b)));
    }
}

/// Where two names first differ, digits compared by value.
enum Difference {
    /// In a run of digits both have there: the order of their values.
    Number(Ordering),
    /// In anything else: the order of the bytes there, a name that ends
    /// there first.
    Text(Ordering),
    /// Nowhere, though digits may be written differently (`01`, `1`).
    Nowhere,
}

/// Finds where `a` and `b` first differ.
fn first_difference(a: &str, b: &str) -> Difference {
    let (mut left, mut right) = (a.as_bytes(), b.as_bytes());
    loop {
        match (left.first(), right.first()) {
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, left_rest) = split_digits(left);
                let (y, right_rest) = split_digits(right);
                let (x, y) = (trim_zeros(x), trim_zeros(y));
                let by_value = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
                if by_value.is_ne() {
                    return Difference::Number(by_value);
                }
                (left, right) = (left_rest, right_rest);
            }
            (Some(x), Some(y)) if x == y => (left, right) = (&left[1..], &right[1..]),
            (None, None) => return Difference::Nowhere,
            (x, y) => return Difference::Text(x.cmp(&y)),
        }
    }
}

/// Compares two names as a person reads them: a run of ASCII digits in
/// both is compared by its value, everything else byte by byte, so
/// `Part 2` comes before `Part 10`. Names equal that way (`01`, `1`) are
/// compared byte by byte, so only equal names compare equal.
#[must_use]
pub fn compare_numbered(a: &str, b: &str) -> Ordering {
    match first_difference(a, b) {
        Difference::Number(order) | Difference::Text(order) => order,
        Difference::Nowhere => a.cmp(b),
    }
}

/// True when `b` follows `a` by a number: the first place the two names
/// differ is a run of digits in both, and `b`'s is the larger value. False
/// when they differ first in anything else, which says nothing of the order
/// they play in.
#[must_use]
pub fn numbered_before(a: &str, b: &str) -> bool {
    match first_difference(a, b) {
        Difference::Number(order) => order.is_lt(),
        Difference::Text(_) | Difference::Nowhere => false,
    }
}

/// `bytes` split after its leading run of ASCII digits: the digits, then
/// the rest.
fn split_digits(bytes: &[u8]) -> (&[u8], &[u8]) {
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(bytes.len());
    bytes.split_at(end)
}

/// The same number's digits with no leading zero; empty for zero.
fn trim_zeros(digits: &[u8]) -> &[u8] {
    let start = digits
        .iter()
        .position(|byte| *byte != b'0')
        .unwrap_or(digits.len());
    &digits[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `files` (`(position, key)`) in playing order, by key.
    fn ordered<'a>(files: &[(Option<usize>, &'a str)]) -> Vec<&'a str> {
        let mut files: Vec<_> = files
            .iter()
            .map(|(index, key)| (index.and_then(PlayingPosition::from_index), *key))
            .collect();
        sort_in_playing_order(&mut files, |file| file.0, |file| file.1);
        files.into_iter().map(|(_, key)| key).collect()
    }

    #[test]
    fn recorded_positions_beat_names() {
        assert_eq!(
            ordered(&[(Some(1), "Alpha"), (Some(0), "Zebra"), (Some(7), "Beta")]),
            ["Zebra", "Alpha", "Beta"]
        );
    }

    #[test]
    fn a_position_missing_or_shared_leaves_the_order_to_the_names() {
        let names = ["Part 1", "Part 2", "Part 10"];
        assert_eq!(
            ordered(&[(Some(0), "Part 10"), (None, "Part 1"), (Some(1), "Part 2")]),
            names
        );
        assert_eq!(
            ordered(&[
                (Some(0), "Part 10"),
                (Some(0), "Part 1"),
                (Some(1), "Part 2")
            ]),
            names
        );
    }

    #[test]
    fn digits_compare_by_value_and_only_equal_names_are_equal() {
        use Ordering::{Equal, Greater, Less};
        for (a, b, want) in [
            ("a2", "a10", Less),
            ("a010", "a9", Greater),
            ("a1", "a1x", Less),
            ("a01b", "a1a", Greater),
            ("a01", "a1", Less),
            ("a00", "a0", Greater),
            ("a", "b", Less),
            ("a1", "a1", Equal),
            ("", "a", Less),
        ] {
            assert_eq!(compare_numbered(a, b), want, "{a} {b}");
            assert_eq!(compare_numbered(b, a), want.reverse(), "{b} {a}");
        }
        // Longer than any integer type.
        let long = "9".repeat(40);
        assert_eq!(compare_numbered(&long, &format!("1{long}")), Less);
    }

    #[test]
    fn a_name_follows_another_only_by_a_number() {
        assert!(numbered_before("a2", "a10"));
        assert!(numbered_before("a-p009", "a-p010"));
        assert!(!numbered_before("a010", "a9"));
        assert!(!numbered_before("a01", "a1"), "the same number");
        assert!(!numbered_before("a1", "a1x"), "differ after the number");
        assert!(!numbered_before("a", "b"), "differ in text");
        assert!(!numbered_before("a1", "b2"), "text decides first");
    }

    #[test]
    fn a_stored_position_reads_back_and_nonsense_reads_as_none() {
        let third = PlayingPosition::from_index(2).unwrap();
        assert_eq!(third.to_stored(), 3);
        assert_eq!(PlayingPosition::from_stored(Some(3)), Some(third));
        for stored in [None, Some(0), Some(-1), Some(i64::MAX)] {
            assert_eq!(PlayingPosition::from_stored(stored), None);
        }
    }
}
