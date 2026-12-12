//! Coverage-guided parsing of the person records another library or branch
//! sends (`bookclerk-node-proto::parse_person_records`): a person's own
//! listening, bookmarks, ratings, tags, follows and taste exclusions, which
//! the receiver writes into its own tables. The oracle in
//! `fuzz/oracles/person_records.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/person_records.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
