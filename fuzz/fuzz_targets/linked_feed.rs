//! Coverage-guided parsing of the recommendation cards another library or
//! branch sends (`bookclerk-node-proto::parse_linked_feed`): a person's
//! Discover picks from that install's stores, which the receiver stores as
//! listings in its catalog pool. The oracle in `fuzz/oracles/linked_feed.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/linked_feed.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
