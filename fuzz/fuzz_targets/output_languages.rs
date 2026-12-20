//! Coverage-guided reading of the languages a library keeps from a
//! delivery with several audio streams: the `languages` array of the
//! `core.output` document (`PUT /api/config/domains/core.output` and the
//! stored row) and the `output.languages` setting, with
//! `bookclerk-config::OutputLanguage`, `validate_output_languages` and
//! `parse_output_languages`. The oracle in
//! `fuzz/oracles/output_languages.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/output_languages.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
