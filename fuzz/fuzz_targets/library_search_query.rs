//! Reads and searches for any text typed into the Library's search, against an
//! independent oracle shared with the corpus replay.
#![no_main]

#[path = "../oracles/library_search_query.rs"]
mod oracle;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
