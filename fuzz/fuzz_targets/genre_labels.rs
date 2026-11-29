//! Coverage-guided genre labels from plugins and stores
//! (`bookclerk-plugin-abi::genre_labels` and `bookclerk-genres`): bounding,
//! the stored text and its read-back, and matching against the bundled
//! vocabulary. The oracle in `fuzz/oracles/genre_labels.rs` is shared with
//! the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/genre_labels.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
