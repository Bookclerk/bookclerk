//! Coverage-guided checks of the delivery reports a notifier sends on its
//! `NOTIFY` binding
//! (`bookclerk-plugin-abi::notifications::check_report_params`), as the workerd bridge's `/notify/report` JSON body and as the Cap'n Proto
//! message a native guest sends. The oracle in
//! `fuzz/oracles/notify_report.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/notify_report.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
