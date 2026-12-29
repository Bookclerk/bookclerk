//! Coverage-guided parsing of Audible's signed personal-state replies
//! (`bookclerk-audible-catalog::personal`): last positions, finished marks,
//! the wishlist, the account holder's own review and the review-save answer,
//! and the wishlist cursor that carries Audible's token back. The store
//! controls these bytes, and the positions, marks, ratings and review text
//! they carry are merged into the patron's own state. The oracle in
//! `fuzz/oracles/audible_personal.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/audible_personal.rs"]
mod oracle;

/// Largest input worth parsing; a reply for one batch of fifty titles is a
/// few tens of KiB, and one review at most a few.
const MAX_INPUT_BYTES: usize = 64 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
