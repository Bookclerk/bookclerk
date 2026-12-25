//! Coverage-guided fuzzing of the embedder plugin's tokenizer
//! (`bookclerk-sentencepiece`): the model file and the texts. The oracle in
//! `fuzz/oracles/sentencepiece_model.rs` is shared with the crate's corpus
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/sentencepiece_model.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
