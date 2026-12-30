//! Shared oracle for the `sign_in_profile` fuzz target and the
//! `bookclerk-oidc` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! After a sign-in the provider describes the person in JSON: ID token
//! claims, a userinfo or `/user` answer, GitHub's list of addresses, and the
//! form field Apple posts through the browser unsigned. A verified address
//! can link the sign-in to an existing patron, and role claims can make one
//! an administrator, so what counts as either is checked here against this
//! file's own reading of the documents.
//!
//! The first byte picks the provider; the three lines after it are the
//! documents (claims, userinfo and Apple's field; `/user` and
//! `/user/emails`; `/users/@me`), each read as JSON, or as `null`.
//!
//! - The person's id is the token's when it has one, never empty.
//! - An address counts as verified exactly when the document it came from
//!   says it is, and Apple's unsigned field changes nothing but a missing
//!   name.
//! - A picture is an `https` address of at most 2048 bytes, and a Discord
//!   one is on Discord's own image host.
//! - The roles are exactly the strings of the claim asked for, and of the
//!   token's `realm_access.roles`.

use bookclerk_oidc::{collect_role_claims, github_verified_email, UpstreamProfile};
use serde_json::Value;

/// Largest input worth checking, in bytes.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// `value` as text with something in it.
fn text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    }
}

/// `value` as an account id: text, or a number written out.
fn id(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::Number(number)) => Some(number.to_string()),
        other => text(other),
    }
}

/// Whether a provider's flag says yes: `true`, `"true"` in any case, or `1`.
fn yes(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(flag)) => flag.eq_ignore_ascii_case("true"),
        Some(Value::Number(flag)) => flag.as_i64() == Some(1),
        Some(Value::Null | Value::Array(_) | Value::Object(_)) | None => false,
    }
}

/// Checks the picture and the id of `profile`.
fn check_shape(profile: &UpstreamProfile) {
    assert!(!profile.sub.trim().is_empty(), "a person has an id");
    if let Some(picture) = &profile.picture_url {
        assert!(picture.len() <= 2048, "a short picture address");
        let scheme = picture.get(..8).map(str::to_ascii_lowercase);
        assert_eq!(scheme.as_deref(), Some("https://"), "{picture:?}");
    }
}

/// The address a document gives, when that document says it is verified.
fn vouched(document: &Value, flag: &str) -> Option<String> {
    text(document.get("email")).filter(|_| yes(document.get(flag)))
}

/// The roles `claims` and `userinfo` give under `claim`.
fn roles(claims: &Value, userinfo: &Value, claim: &str) -> Vec<String> {
    let mut found = Vec::new();
    let realm = claims
        .get("realm_access")
        .and_then(|realm| realm.get("roles"))
        .filter(|roles| roles.is_array());
    for value in [userinfo.get(claim), claims.get(claim), realm]
        .into_iter()
        .flatten()
    {
        let list = match value {
            Value::Array(list) => list.as_slice(),
            one => std::slice::from_ref(one),
        };
        for role in list {
            if let Value::String(role) = role {
                found.push(role.clone());
            }
        }
    }
    found
}

/// Checks a sign-in with an ID token, Apple's form field included.
fn check_token(claims: &Value, userinfo: &Value, form: &str) -> bool {
    for claim in ["groups", "roles", "realm_access"] {
        assert_eq!(
            collect_role_claims(Some(claims), userinfo, claim),
            roles(claims, userinfo, claim),
            "{claim}"
        );
    }
    assert_eq!(
        collect_role_claims(None, userinfo, "groups"),
        roles(&Value::Null, userinfo, "groups")
    );
    let sub = id(claims.get("sub")).or_else(|| id(userinfo.get("sub")));
    let profile = UpstreamProfile::from_oidc(claims, userinfo);
    assert_eq!(profile.as_ref().map(|profile| profile.sub.clone()), sub);
    let Some(mut profile) = profile else {
        return false;
    };
    check_shape(&profile);
    // The userinfo answer is asked only when the token has no address.
    let source = if text(claims.get("email")).is_some() {
        claims
    } else {
        userinfo
    };
    let verified = vouched(source, "email_verified");
    assert_eq!(profile.verified_email(), verified.as_deref());

    let before = profile.clone();
    profile.merge_apple_user_json(form);
    if before.name.is_some() {
        assert_eq!(profile, before, "the form replaces nothing");
    }
    let named = UpstreamProfile {
        name: profile.name.clone(),
        ..before
    };
    assert_eq!(profile, named, "the form gives a name only");
    verified.is_some()
}

/// Checks a sign-in with GitHub.
fn check_github(user: &Value, emails: &Value) -> bool {
    let rows = emails.as_array().map(Vec::as_slice).unwrap_or_default();
    let good = |primary: bool| {
        rows.iter()
            .filter(|row| row.get("email").is_some_and(Value::is_string))
            .filter(|row| yes(row.get("verified")))
            .find(|row| !primary || yes(row.get("primary")))
    };
    let want = good(true)
        .or_else(|| good(false))
        .and_then(|row| row["email"].as_str());
    let found = github_verified_email(emails);
    assert_eq!(found.as_deref(), want);
    let Some(profile) = UpstreamProfile::from_github_user(user, found) else {
        assert!(id(user.get("id")).is_none() && id(user.get("login")).is_none());
        return false;
    };
    check_shape(&profile);
    let want = want.map(str::trim).filter(|email| !email.is_empty());
    assert_eq!(profile.verified_email(), want);
    want.is_some()
}

/// Checks a sign-in with Discord.
fn check_discord(user: &Value) -> bool {
    let profile = UpstreamProfile::from_discord(user);
    assert_eq!(
        profile.as_ref().map(|profile| profile.sub.clone()),
        id(user.get("id"))
    );
    let Some(profile) = profile else {
        return false;
    };
    check_shape(&profile);
    if let Some(picture) = &profile.picture_url {
        let host = url::Url::parse(picture)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned));
        assert_eq!(host.as_deref(), Some("cdn.discordapp.com"), "{picture:?}");
    }
    let verified = vouched(user, "verified");
    assert_eq!(profile.verified_email(), verified.as_deref());
    verified.is_some()
}

/// Checks one input; returns whether the person has a verified address.
///
/// # Panics
///
/// When an invariant above does not hold.
#[must_use]
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((mode, rest)) = data.split_first() else {
        return false;
    };
    let rest = String::from_utf8_lossy(rest);
    let mut lines = rest.splitn(3, '\n');
    let mut line = || lines.next().unwrap_or_default();
    let read = |text: &str| serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
    let first = read(line());
    let second = read(line());
    match mode % 3 {
        0 => check_token(&first, &second, line()),
        1 => check_github(&first, &second),
        _ => check_discord(&first),
    }
}
