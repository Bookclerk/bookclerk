//! Coverage-guided validation of storefront feed replies
//! (`bookclerk-plugin-abi::validate_feed_list` / `validate_feed_page`). A
//! feed reply is a jailed guest's `ContentSource.listFeeds` or `readFeed`
//! answer, and the host validates it before storing feeds or entries. The
//! oracle in `fuzz/oracles/feed_reply.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/feed_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
