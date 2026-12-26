//! Coverage-guided decoding of one stored fingerprint segment
//! (`bookclerk-fingerprint::segment::decode`). Segments come back from the
//! database plugin, and later from other libraries and the catalog. The
//! oracle in `fuzz/oracles/fingerprint_segment.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/fingerprint_segment.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
