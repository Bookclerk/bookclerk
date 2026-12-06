//! Coverage-guided checks of what a patron sends
//! `GET /api/discover/shelves/{shelf_id}`
//! (`bookclerk-discover::parse_shelf_page_request`): the shelf id path part
//! and the `offset`, `limit` and `sort` query parameters. The oracle in
//! `fuzz/oracles/shelf_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/shelf_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
