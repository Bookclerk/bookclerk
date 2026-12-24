//! Coverage-guided parsing of Audible's catalog reply for an author
//! (`bookclerk-audible-catalog::parse_contributor`). The store controls
//! these bytes, and the biography and photo they name are what an author's
//! page shows. The oracle in `fuzz/oracles/audible_contributor.rs` is shared
//! with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/audible_contributor.rs"]
mod oracle;

/// Largest input worth parsing; a long biography is a few KiB.
const MAX_INPUT_BYTES: usize = 64 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
