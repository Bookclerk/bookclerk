//! Coverage-guided checks of the request-queue entry a wish names
//! (`bookclerk-library::QueueEntryRef`): the `queue_entry` field of
//! `POST /api/wishlist`. The oracle in `fuzz/oracles/queue_entry_request.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/queue_entry_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
