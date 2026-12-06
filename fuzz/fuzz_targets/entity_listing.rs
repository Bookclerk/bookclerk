//! Coverage-guided validation of storefront entity listings
//! (`bookclerk-plugin-abi::validate_entity_listing`). A listing is a jailed
//! guest's `ContentSource.listSeries` / `listContributor` reply, and the
//! host validates it before pooling its books or storing the profile. The
//! oracle in `fuzz/oracles/entity_listing.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/entity_listing.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
