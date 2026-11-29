//! Coverage-guided checks of the streamed body resume and length rules
//! (`bookclerk-plugin-abi::check_resume_start` and `BodyLength`): where a
//! guest says a fetched file resumes and how many bytes it sends.
//! The oracle in `fuzz/oracles/fetch_resume.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/fetch_resume.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
