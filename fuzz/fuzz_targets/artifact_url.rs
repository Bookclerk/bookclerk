//! Coverage-guided fuzzing of the addresses the host may fetch a plugin
//! package or registry index from
//! (`bookclerk-plugin-catalog::check_remote_url`,
//! `ArtifactSource::of_coordinate`). The oracle in
//! `fuzz/oracles/artifact_url.rs` is shared with the crate's corpus replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/artifact_url.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
