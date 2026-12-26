//! Coverage-guided fuzzing of a theme plugin's files (`bookclerk-theme`):
//! its `theme.json`, its logos, and the frozen document the library stores.
//! The oracle in `fuzz/oracles/theme_package.rs` is shared with the crate's
//! corpus replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/theme_package.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
