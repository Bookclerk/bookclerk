//! Whether an identity provider shows that a person just signed in there.
//!
//! An Owner confirms operator access through a provider by signing in again.
//! `prompt=login` and `max_age=0` only ask the provider for that;
//! `auth_time` in its ID token is what says it happened (OpenID Connect Core
//! section 3.1.2.1). The caller verifies the token first.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

/// How far the provider's clock may differ from this one.
const PROVIDER_CLOCK_SKEW: Duration = Duration::minutes(1);

/// Whether verified ID token claims show a sign-in made for this request.
///
/// A provider that sends no `auth_time` has not confirmed anything.
///
/// # Arguments
///
/// * `claims` - The verified claims, if the provider issued an ID token.
/// * `started_at` - When the person was sent to the provider.
/// * `now` - The current time.
///
/// # Returns
///
/// True when `auth_time` is neither before `started_at` nor in the future,
/// each give or take a minute of clock difference.
#[must_use]
pub fn signed_in_since(
    claims: Option<&Value>,
    started_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> bool {
    let Some(at) = claims
        .and_then(|claims| claims.get("auth_time"))
        .and_then(Value::as_i64)
    else {
        return false;
    };
    let earliest = (started_at - PROVIDER_CLOCK_SKEW).timestamp();
    let latest = (now + PROVIDER_CLOCK_SKEW).timestamp();
    (earliest..=latest).contains(&at)
}
