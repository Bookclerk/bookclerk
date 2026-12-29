//! Coverage-guided checks of the client address read from a reverse proxy's headers
//! (`bookclerk-config::client_address_key`), which failed sign-ins are
//! counted per.
//! The oracle in `fuzz/oracles/client_address.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/client_address.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
