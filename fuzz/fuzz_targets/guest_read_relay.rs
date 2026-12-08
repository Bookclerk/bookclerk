//! Coverage-guided check of a plugin binding read relayed frame by frame
//! (`bookclerk-library::GuestReadRelay`) against the inline validation of
//! the same reply. The oracle in `fuzz/oracles/guest_read_relay.rs` is
//! shared with the `bookclerk-library` corpus replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/guest_read_relay.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
