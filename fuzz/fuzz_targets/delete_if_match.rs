//! Check conditional deletion request decoding against the exact wire fields.
#![no_main]

#[path = "../oracles/delete_if_match.rs"]
mod oracle;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
