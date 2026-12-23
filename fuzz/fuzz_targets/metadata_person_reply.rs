//! Coverage-guided validation of metadata providers' `person` replies
//! (`bookclerk-plugin-abi::validate_metadata_person`). The reply is a
//! jailed guest's `MetadataProvider.person` answer, and the host
//! validates it before keeping any biography or picture. The oracle in
//! `fuzz/oracles/metadata_person_reply.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/metadata_person_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
