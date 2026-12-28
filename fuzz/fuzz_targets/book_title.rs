//! Coverage-guided reading of which book of a series a store's title and
//! position name (`bookclerk_resolve::BookTitle` and `Place`), on which
//! maintenance joins two works. The oracle in `fuzz/oracles/book_title.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/book_title.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
