//! Coverage-guided checks of what a plugin writes on a
//! `[[metrics.datasets]]` binding (`bookclerk-workerd::granted_metrics` and
//! `bookclerk-plugin-abi::metrics_datasets`): the `/metrics/write` body and
//! the points a native guest's `writeDataPoints` call carries. The oracle in
//! `fuzz/oracles/metrics_data_point.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/metrics_data_point.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
