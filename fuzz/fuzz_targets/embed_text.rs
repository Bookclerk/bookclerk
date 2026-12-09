//! Coverage-guided checks of the text a book is embedded from
//! (`bookclerk-discover::embed_text` and `KindPlan`): a store's title,
//! genre line and description, cut into pieces at sentence ends. The
//! oracle in `fuzz/oracles/embed_text.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/embed_text.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
