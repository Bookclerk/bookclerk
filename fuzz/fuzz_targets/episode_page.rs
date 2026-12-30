//! Coverage-guided validation of a show's episode pages
//! (`bookclerk-plugin-abi::validate_episode_page`). A page is a jailed
//! guest's `ContentSource.listEpisodes` answer, taken from a feed anyone may
//! have written, and the host validates it before it keeps the show or an
//! episode. The oracle in `fuzz/oracles/episode_page.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/episode_page.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
