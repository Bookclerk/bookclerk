//! Coverage-guided checks of the body that asks for a free title
//! (`bookclerk-control-plane::parse_take_title`,
//! `POST /api/store-books/take`). The oracle in
//! `fuzz/oracles/take_title_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/take_title_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
