//! Coverage-guided W3C `traceparent` parsing
//! (`bookclerk-config::trace_context::TraceParent::parse`). The value comes
//! from a web request's header. The oracle in `fuzz/oracles/traceparent.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/traceparent.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
