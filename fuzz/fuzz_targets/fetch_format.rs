//! Coverage-guided checks of how the host names a streamed file's format
//! (`bookclerk-plugin-abi::extension_for` and `sniff_extension`): from the
//! guest's `contentType` and from the file's own first bytes.
//! The oracle in `fuzz/oracles/fetch_format.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/fetch_format.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
