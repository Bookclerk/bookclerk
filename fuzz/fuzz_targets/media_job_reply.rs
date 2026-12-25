//! Coverage-guided fuzzing of a media worker's reply to one job
//! (`bookclerk-media::parse_reply`). The oracle in
//! `fuzz/oracles/media_job_reply.rs` is shared with the crate's corpus
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/media_job_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
