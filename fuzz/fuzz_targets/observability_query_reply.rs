//! Coverage-guided checks of what a local observability store hands back to
//! the host (`bookclerk-plugin-abi::observability`): a jailed guest's
//! `query` answer, which the host shows on the Observability page and in
//! `bookclerk observability query`. The oracle in
//! `fuzz/oracles/observability_query_reply.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_query_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
