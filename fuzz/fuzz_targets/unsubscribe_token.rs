//! Coverage-guided checks of one-click unsubscribe tokens
//! (`bookclerk-library::unsubscribe::open`): the token in the unsigned
//! `/unsubscribe/{token}` routes. The oracle in
//! `fuzz/oracles/unsubscribe_token.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/unsubscribe_token.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
