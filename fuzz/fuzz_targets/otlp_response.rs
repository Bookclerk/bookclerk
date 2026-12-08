//! Coverage-guided checks of an OTLP/HTTP receiver's answer to an
//! observability destination (`bookclerk-plugin-sdk::otlp`): the status,
//! `Retry-After`, content type and body the receiver picks, read into the
//! outcome that decides whether the host retries, drops or counts a batch
//! as partly refused. The oracle in `fuzz/oracles/otlp_response.rs` is
//! shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/otlp_response.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
