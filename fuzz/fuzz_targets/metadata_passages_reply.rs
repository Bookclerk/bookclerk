//! Coverage-guided validation of metadata providers' `passages` replies
//! (`bookclerk-plugin-abi::validate_metadata_passages`). The reply is a
//! jailed guest's `MetadataProvider.passages` answer, and the host
//! validates it before embedding any passage. The oracle in
//! `fuzz/oracles/metadata_passages_reply.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/metadata_passages_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
