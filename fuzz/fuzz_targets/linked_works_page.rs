//! Checks linked-work search, cursors, page ordering and exact attachment selection
//! against an independent oracle shared with the Library's corpus replay.
#![no_main]

#[path = "../oracles/linked_works_page.rs"]
mod oracle;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
