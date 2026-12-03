//! Shared oracle for the `traceparent` fuzz target and the
//! `bookclerk-config` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A web request's `traceparent` header reaches [`TraceParent::parse`] as
//! the client sent it. The invariant, checked against an independent
//! reading written from the W3C Trace Context rules with string
//! operations: the parser accepts exactly the values whose dash-separated
//! fields are a two-digit version other than `ff`, a 32-digit trace id and
//! a 16-digit parent id that are not all zeros, and two flag digits, all
//! lowercase hex; version `00` has nothing after the flags and a later
//! version has nothing or a dash there. An accepted value formats back to
//! the same version-`00` fields.

use bookclerk_config::trace_context::TraceParent;

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 256;

/// Whether `field` is `len` lowercase hex digits.
fn lower_hex(field: &str, len: usize) -> bool {
    field.len() == len
        && field
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The oracle's reading: `(trace id, parent id, flags)` when valid.
fn expected(value: &[u8]) -> Option<(String, String, String)> {
    // A later version may carry any bytes after its dash; only the first
    // 55 bytes are fields.
    let head = std::str::from_utf8(value.get(..55)?).ok()?;
    let tail = &value[55..];
    let mut fields = head.split('-');
    let (version, trace, parent, flags) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    if fields.next().is_some() {
        return None;
    }
    if !(lower_hex(version, 2)
        && lower_hex(trace, 32)
        && lower_hex(parent, 16)
        && lower_hex(flags, 2))
    {
        return None;
    }
    if version == "ff" || trace.bytes().all(|b| b == b'0') || parent.bytes().all(|b| b == b'0') {
        return None;
    }
    let tail_ok = if version == "00" {
        tail.is_empty()
    } else {
        tail.is_empty() || tail.first() == Some(&b'-')
    };
    tail_ok.then(|| (trace.to_owned(), parent.to_owned(), flags.to_owned()))
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The header value's bytes.
///
/// # Panics
///
/// When the parser disagrees with the oracle.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let parsed = TraceParent::parse(data);
    match (parsed, expected(data)) {
        (None, None) => {}
        (Some(parsed), Some((trace, parent, flags))) => {
            assert_eq!(parsed.trace_id_hex(), trace);
            assert_eq!(parsed.parent_id_hex(), parent);
            let sampled = u8::from_str_radix(&flags, 16)
                .map(|f| f & 1 == 1)
                .unwrap_or(false);
            assert_eq!(parsed.sampled(), sampled);
            let round = parsed.to_string();
            assert_eq!(
                round,
                format!("00-{trace}-{parent}-{}", if sampled { "01" } else { "00" })
            );
            assert_eq!(TraceParent::parse(round.as_bytes()), Some(parsed));
        }
        (parsed, oracle) => panic!("parser {parsed:?} vs oracle {oracle:?} for {data:?}"),
    }
}
