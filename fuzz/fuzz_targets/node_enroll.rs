//! Coverage-guided checks of what a library and a joining install send each
//! other before either knows the other: the invite token, the bodies of
//! `POST /api/node/v1/enroll` and `/enroll/oauth`, the library's `info` and
//! its signed answer (`bookclerk-node-proto`). The oracle in
//! `fuzz/oracles/node_enroll.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/node_enroll.rs"]
mod oracle;

#[path = "../oracles/plain_object.rs"]
mod plain_object;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
