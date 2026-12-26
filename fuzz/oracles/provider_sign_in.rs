//! Shared oracle for the `provider_sign_in` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the claims of a provider's ID token, which decide whether
//! an Owner gets operator access ([`signed_in_since`]). The invariant: they
//! show a fresh sign-in exactly when they are an object whose `auth_time` is
//! written as a whole number of seconds from a minute before the request
//! started to a minute after now. Claims that are absent never do.
//!
//! An input is one byte, a third of the seconds since the request started,
//! then the claims as JSON.

use bookclerk_library::signed_in_since;
use chrono::DateTime;
use serde_json::Value;

/// When the request started, in Unix seconds.
const STARTED: i64 = 1_900_000_000;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The elapsed time and the claims, as the module says.
///
/// # Returns
///
/// True when the claims show a fresh sign-in.
///
/// # Panics
///
/// When the decision disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let Some((elapsed, claims)) = data.split_first() else {
        return false;
    };
    let now = STARTED + i64::from(*elapsed) * 3;
    let (Some(started), Some(at)) = (
        DateTime::from_timestamp(STARTED, 0),
        DateTime::from_timestamp(now, 0),
    ) else {
        return false;
    };
    assert!(!signed_in_since(None, started, at));
    let Ok(claims) = serde_json::from_slice::<Value>(claims) else {
        return false;
    };
    // The number as it is written, so the check does not lean on the
    // conversion it checks.
    let want = match &claims {
        Value::Object(fields) => match fields.get("auth_time") {
            Some(Value::Number(time)) => time
                .to_string()
                .parse::<i128>()
                .is_ok_and(|time| time >= i128::from(STARTED) - 60 && time <= i128::from(now) + 60),
            _ => false,
        },
        _ => false,
    };
    assert_eq!(
        signed_in_since(Some(&claims), started, at),
        want,
        "{claims} {elapsed}"
    );
    want
}
