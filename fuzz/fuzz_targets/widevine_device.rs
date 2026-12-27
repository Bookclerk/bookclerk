//! Coverage-guided check of Widevine device files (`.wvd`)
//! (`bookclerk-plugin-source-audible::check_wvd`). A third-party service
//! answers them, and an accepted one is sealed with the account and used for
//! every later Widevine download. An operator's own file comes as base64 text
//! in a plugin setting (`OwnDevice::check`), which is tried too. The oracle in
//! `fuzz/oracles/widevine_device.rs` is shared with the plugin's replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/widevine_device.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    if data.len() > oracle::MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
