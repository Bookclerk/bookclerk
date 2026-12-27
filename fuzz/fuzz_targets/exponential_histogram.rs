//! Coverage-guided checks of the histograms the host builds from the
//! doubles a plugin writes to its metrics datasets
//! (`bookclerk-observability::exponential` and
//! `bookclerk-observability::datasets`). The oracle in
//! `fuzz/oracles/exponential_histogram.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/exponential_histogram.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
