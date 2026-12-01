//! Coverage-guided parsing of where an operator points a requested host file
//! (`bookclerk-plugin-manifest::HostPath::parse_target`), the text the
//! consent form sends before the host judges the resolved path. The oracle
//! in `fuzz/oracles/host_file_target.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/host_file_target.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
