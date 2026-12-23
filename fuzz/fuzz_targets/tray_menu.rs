//! Coverage-guided checks of the Linux tray's menu (`bookclerk-tray`): what
//! it answers to the menu requests any program on the session bus can send,
//! and which of them count as a click. The oracle in
//! `fuzz/oracles/tray_menu.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/tray_menu.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
