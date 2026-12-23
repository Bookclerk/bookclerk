//! Coverage-guided genre lines as the taste radar reads them
//! (`bookclerk-discover::narrowest_genres` and `genre_paths`): the genres
//! a radar request sends and those of the caller's works, split into
//! ladders and rungs and matched by path. The oracle in
//! `fuzz/oracles/genre_ladders.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/genre_ladders.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
