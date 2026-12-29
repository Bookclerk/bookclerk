//! Writes the tiny test model and the vectors it must give, for the
//! Worker's tests (`tools/search-words`).
//!
//! ```bash
//! cargo run -p bookclerk-search-words --example tiny_model -- <directory>
//! ```
//!
//! The expected vectors come from the test model's formula, not from the
//! code under test.

// A tool for tests: a failure to write is the build failing.
#![allow(clippy::expect_used)]

use bookclerk_model_pack::Pooling;

#[path = "../../bookclerk-plugins/platform/ai-embedder/tests/support/tiny_model.rs"]
mod tiny_model;

/// Search words the tests ask for.
const TEXTS: [&str; 4] = [
    "a ring",
    "é ü",
    "",
    "x y z and a very long run of words that goes past the limit of this model",
];

/// Writes the model under the directory named by the first argument.
fn main() {
    let out = std::path::PathBuf::from(std::env::args_os().nth(1).expect("a directory"));
    tiny_model::write_whole_model(&out, "tiny", Pooling::Mean, "");
    let expected: Vec<(&str, Vec<f32>)> = TEXTS
        .into_iter()
        .map(|text| (text, tiny_model::expected(&tiny_model::framed(text))))
        .collect();
    let json = serde_json::to_vec(&expected).expect("JSON");
    std::fs::write(out.join("expected.json"), json).expect("write");
}
