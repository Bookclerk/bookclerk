//! Coverage-guided reading of listening history pages
//! (`bookclerk-plugin-abi::read_listening_history`): a jailed guest's
//! `RemoteLibrary.listeningSessions` answer, which the host counts as
//! patrons' hours. The oracle in `fuzz/oracles/listening_history_reply.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/listening_history_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
