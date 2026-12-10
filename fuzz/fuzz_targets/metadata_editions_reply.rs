//! Coverage-guided validation of metadata providers' `editions` replies
//! (`bookclerk-plugin-abi::validate_metadata_editions`). The reply is a
//! jailed guest's `MetadataProvider.editions` answer, and the host
//! validates it before recording a work or its editions. The oracle in
//! `fuzz/oracles/metadata_editions_reply.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/metadata_editions_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
