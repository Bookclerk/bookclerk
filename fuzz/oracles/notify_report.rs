//! Shared oracle for the `notify_report` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A report call is what a notifier sends on its `NOTIFY` binding about
//! messages its service had accepted. Byte 0 modulo 2 picks the form the
//! rest is in: the JSON body the workerd bridge's `/notify/report` route
//! reads (0), or an unpacked `NotifyReportParams` message, the form a native
//! guest's reports cross the plugin connection in (1). The invariants:
//!
//! - decoding and checking never panic;
//! - [`check_report_params`] accepts the call exactly when the independent
//!   restatement below finds every rule kept: 1 to 100 reports, each with
//!   one-line event and message ids within the field cap, a recipient key of
//!   printable ASCII, and a code of the short machine alphabet, so no
//!   address and no provider text reaches the delivery log;
//! - an accepted call round-trips through the codec and is accepted again.

use bookclerk_plugin_abi::notifications::{
    check_report_params, decode_notify_report_params_bytes, encode_notify_report_params_bytes,
};
use bookclerk_plugin_abi::{NotifyDeliveryReport, NotifyReportParams};

/// Largest input worth decoding; the bridge caps a report body at 256 KiB.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// Field value cap in bytes (`maxNotificationFieldBytes`).
const FIELD: usize = 1_024;

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((selector, rest)) = data.split_first() else {
        return;
    };
    let params: NotifyReportParams = if selector % 2 == 0 {
        match serde_json::from_slice(rest) {
            Ok(params) => params,
            Err(_) => return,
        }
    } else {
        match decode_notify_report_params_bytes(rest) {
            Ok(params) => params,
            Err(_) => return,
        }
    };
    let accepted = check_report_params(&params).is_ok();
    let expected = (1..=100).contains(&params.reports.len()) && params.reports.iter().all(ok);
    assert_eq!(accepted, expected, "report {params:?}");
    if !accepted {
        return;
    }
    let bytes = encode_notify_report_params_bytes(&params)
        .unwrap_or_else(|err| panic!("encode accepted reports: {err}"));
    let again = decode_notify_report_params_bytes(&bytes)
        .unwrap_or_else(|err| panic!("decode encoded reports: {err}"));
    assert!(check_report_params(&again).is_ok(), "round trip refused");
    // Absent and empty optional texts are the same on the wire.
    let norm = |report: &NotifyDeliveryReport| NotifyDeliveryReport {
        recipient: report.recipient.clone().filter(|v| !v.is_empty()),
        code: report.code.clone().filter(|v| !v.is_empty()),
        ..report.clone()
    };
    assert_eq!(
        again.reports.iter().map(norm).collect::<Vec<_>>(),
        params.reports.iter().map(norm).collect::<Vec<_>>(),
        "reports do not round-trip"
    );
}

/// The independent restatement of one report's rules.
fn ok(report: &NotifyDeliveryReport) -> bool {
    let id = |v: &str| (1..=FIELD).contains(&v.len()) && v.chars().all(plain);
    let recipient = report.recipient.as_deref().unwrap_or("");
    let code = report.code.as_deref().unwrap_or("");
    let separator = |c: char| [' ', '.', '_', '-'].contains(&c);
    id(&report.event_id)
        && id(&report.message)
        && recipient.len() <= 64
        && recipient.bytes().all(|b| (0x21..=0x7e).contains(&b))
        && code.len() <= 32
        && code
            .chars()
            .all(|c| matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9') || separator(c))
        && !code.starts_with(separator)
        && !code.ends_with(separator)
}

/// Neither a control character nor one that breaks a line or reorders text,
/// restated as a list.
fn plain(c: char) -> bool {
    const LAYOUT: [u32; 14] = [
        0x2028, 0x2029, 0x061C, 0x200E, 0x200F, 0x202A, 0x202B, 0x202C, 0x202D, 0x202E, 0x2066,
        0x2067, 0x2068, 0x2069,
    ];
    !c.is_control() && !LAYOUT.contains(&u32::from(c))
}
