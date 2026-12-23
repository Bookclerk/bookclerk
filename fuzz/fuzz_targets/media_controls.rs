//! Coverage-guided checks of the desktop window's media controls
//! (`bookclerk_window_policy::media_controls`): which seek and position
//! requests from the session bus reach the player. The oracle in
//! `fuzz/oracles/media_controls.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/media_controls.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
