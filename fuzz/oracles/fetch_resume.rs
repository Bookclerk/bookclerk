//! Shared oracle for the `fetch_resume` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input describes one streamed body of a storefront's `fetchTitle`
//! reply (where it starts, its validator and declared size), what the host
//! offered and held for that file, and the lengths of the chunks the body
//! sends. The invariants:
//!
//! - [`check_resume_start`] lets a body continue a held file exactly when the
//!   truth table below allows it: the body starts at 0, or it starts no
//!   further than its declared size, the host offered that very offset, holds a record of the file, and the validator (or,
//!   when the earlier file had none, a declared size) is unchanged; a
//!   refusal names the first condition that failed;
//! - [`BodyLength`] accepts a chunk exactly when the body's bytes, counted
//!   in 128-bit arithmetic from its start offset, stay within the declared
//!   size, never moves on a refused chunk, and reports a short body exactly
//!   when it ends before the size. So no guest byte is ever appended past
//!   the size the guest declared.

use bookclerk_plugin_abi::{
    check_resume_start, BodyLength, BodyStart, HeldFile, LengthBroken, StartRefused,
};

/// Largest input worth reading; a body's chunk list is short.
pub const MAX_INPUT_BYTES: usize = 4096;

/// Reads bytes off the front of the input, zero-filled once it runs out.
struct Input<'a>(&'a [u8]);

impl Input<'_> {
    /// The next byte, or 0.
    fn byte(&mut self) -> u8 {
        let (first, rest) = self.0.split_first().map_or((0, &[][..]), |(b, r)| (*b, r));
        self.0 = rest;
        first
    }

    /// A value whose first byte picks its scale, so small values and
    /// values near `u64::MAX` are both common.
    fn value(&mut self) -> u64 {
        let scale = self.byte();
        let mut value = 0u64;
        for _ in 0..(scale % 9) {
            value = (value << 8) | u64::from(self.byte());
        }
        if scale & 0x80 != 0 {
            u64::MAX - value
        } else {
            value
        }
    }
}

/// Validators drawn from a tiny alphabet, so equal ones are common.
const VALIDATORS: [&str; 4] = ["", "a", "b", "etag-1"];

/// Checks one input against both invariants.
///
/// # Panics
///
/// Panics when an invariant is broken.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let mut input = Input(data);
    let flags = input.byte();
    let picks = input.byte();
    let start_offset = input.value();
    let body_size = input.value();
    let held_size = if flags & 0x40 != 0 {
        body_size
    } else {
        input.value()
    };
    let offered = if flags & 0x80 != 0 {
        start_offset
    } else {
        input.value()
    };
    let pick = |shift: u8| VALIDATORS[usize::from((picks >> shift) & 3)];
    let body = BodyStart {
        start_offset,
        validator: (flags & 0x01 != 0).then(|| pick(0)),
        size: (flags & 0x02 != 0).then_some(body_size),
    };
    let offered = (flags & 0x04 != 0).then_some(offered);
    let held = (flags & 0x08 != 0).then(|| HeldFile {
        validator: (flags & 0x10 != 0).then(|| pick(2)),
        size: (flags & 0x20 != 0).then_some(held_size),
    });

    // The truth table, condition by condition.
    let expected = if start_offset == 0 {
        Ok(())
    } else if matches!(body.size, Some(size) if start_offset > size) {
        Err(StartRefused::PastSize)
    } else if offered.is_none() {
        Err(StartRefused::NotOffered)
    } else if offered != Some(start_offset) {
        Err(StartRefused::OtherOffset)
    } else if let Some(held) = held {
        let unchanged = if let Some(was) = held.validator {
            body.validator.is_some_and(|now| now == was)
        } else {
            matches!((held.size, body.size), (Some(a), Some(b)) if a == b)
        };
        if unchanged {
            Ok(())
        } else {
            Err(StartRefused::Changed)
        }
    } else {
        Err(StartRefused::NoRecord)
    };
    assert_eq!(
        check_resume_start(body, offered, held),
        expected,
        "start decision for {body:?}, offered {offered:?}, held {held:?}"
    );

    // The length tracker against a 128-bit recount.
    let mut length = BodyLength::new(start_offset, body.size);
    let mut position = u128::from(start_offset);
    while !input.0.is_empty() {
        let len = u64::from(u16::from_le_bytes([input.byte(), input.byte()]));
        let next = position + u128::from(len);
        let fits = body.size.is_none_or(|size| next <= u128::from(size));
        match length.push(len) {
            Ok(()) => {
                assert!(fits, "accepted {len} bytes at {position} past {body:?}");
                position = next.min(u128::from(u64::MAX));
            }
            Err(LengthBroken::Overrun { size }) => {
                assert!(!fits, "refused {len} bytes at {position} within {body:?}");
                assert_eq!(Some(size), body.size);
            }
            Err(other) => panic!("push reported {other:?}"),
        }
        assert_eq!(u128::from(length.position()), position);
    }
    let short = body.size.is_some_and(|size| position < u128::from(size));
    match length.finish() {
        Ok(()) => assert!(!short, "a body ending at {position} passed {body:?}"),
        Err(LengthBroken::Short { at, size }) => {
            assert!(short, "a body ending at {position} was short of {body:?}");
            assert_eq!((u128::from(at), Some(size)), (position, body.size));
        }
        Err(other) => panic!("finish reported {other:?}"),
    }
}
