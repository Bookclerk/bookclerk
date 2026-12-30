//! Coverage-guided check of the outside service a storefront's `fetchTitle`
//! error asks an account's owner to allow
//! (`bookclerk-plugin-abi::PluginError::needed_account_permission`). The
//! host stores it and shows it on the Accounts page. The oracle in
//! `fuzz/oracles/account_permission.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/account_permission.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
