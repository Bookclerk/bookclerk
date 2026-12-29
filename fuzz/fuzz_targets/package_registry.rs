//! Coverage-guided checks of package registry answers
//! (`bookclerk-plugin-catalog`): crates.io, npm, PyPI and static index
//! documents that say what a plugin package is and where its archive is.
//! The oracle in `fuzz/oracles/package_registry.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/package_registry.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
