//! Coverage-guided reading of one Audible library item into the row a scan
//! answers with (`bookclerk-plugin-source-audible`: `item_to_scan_book`). The
//! store controls these bytes, and the host joins a library's people by the
//! contributor ids they carry. The oracle in
//! `fuzz/oracles/audible_library_item.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/audible_library_item.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    if data.len() > oracle::MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
