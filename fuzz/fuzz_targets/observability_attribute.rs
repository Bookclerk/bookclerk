//! Coverage-guided checks of the observability store's
//! `attribute(attributes, key)` SQL function
//! (`bookclerk-plugin-observability-store`'s
//! `functions::attribute_value`), which reads whatever JSON text a query
//! hands it. The oracle in `fuzz/oracles/observability_attribute.rs` is
//! shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_attribute.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
