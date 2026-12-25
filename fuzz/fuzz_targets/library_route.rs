//! Coverage-guided parsing of a workerd isolate's `env.LIBRARY` and
//! `env.DISCOVER` calls on the granted reverse channel
//! (`bookclerk-workerd::granted_library`): the `POST /library/<op>` and
//! `POST /discover/<op>` JSON bodies, every byte of which a plugin isolate
//! controls. The oracle in `fuzz/oracles/library_route.rs` is shared with
//! the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/library_route.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
