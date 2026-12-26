//! Coverage-guided checks of the cross-site gate on requests that change
//! something and carry a session cookie (`bookclerk-config::CookieWrite`).
//! The oracle in `fuzz/oracles/cookie_write.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/cookie_write.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
