//! Coverage-guided checking of the cover, picture and sample addresses a
//! plugin's reply names (`bookclerk-plugin-manifest::MediaAddresses`). The
//! oracle in `fuzz/oracles/media_address.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/media_address.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
