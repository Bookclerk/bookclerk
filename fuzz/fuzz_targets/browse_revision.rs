//! Checks Library browse revision tokens and retained change descriptions.
#![no_main]

#[path = "../oracles/browse_revision.rs"]
mod oracle;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
