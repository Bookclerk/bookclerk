//! Coverage-guided parsing of a workerd isolate's `env.ACTIVITY` and
//! `env.PATRONS` calls on the granted reverse channel
//! (`bookclerk-workerd::granted_activity`): the `POST /activity/<op>` and
//! `POST /patrons/<op>` JSON bodies, every byte of which a plugin isolate
//! controls. The oracle in `fuzz/oracles/activity_route.rs` is shared with
//! the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/activity_route.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
