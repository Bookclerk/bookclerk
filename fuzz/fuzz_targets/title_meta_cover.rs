//! Coverage-guided checks of where a title-meta answer's cover is kept
//! (`bookclerk-discover::title_meta_products` and `plan_found_cover`). The
//! oracle in `fuzz/oracles/title_meta_cover.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/title_meta_cover.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
