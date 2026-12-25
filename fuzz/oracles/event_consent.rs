//! Shared oracle for what an approved plugin receives of an event, run by the
//! `event_consent` fuzz target and the `bookclerk-plugin-host` corpus replay
//! test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A case is text: the event type, the publisher's plugin key, the account on
//! the envelope, the approved scopes and the asked ones (`<scope>=<event>,…`),
//! one line each and separated by spaces, then the payload. A plugin writes
//! the payload of its own events, so every byte of it is untrusted.
//!
//! The model here works on the names of the scopes alone and never calls the
//! host's scope types to reach a verdict:
//!
//! - an event passes only when the approval spells its area, or, for a
//!   plugin's event, its name with or without that publisher;
//! - it names someone only when the `.identity` spelling is approved too and
//!   a row of the manifest asked for it for that very event;
//! - without it, the payload has none of the keys that name someone, free
//!   text does not contain the account, and every other key is unchanged.

use std::collections::BTreeSet;

use bookclerk_library::host_events::payload_without_identity;
use bookclerk_plugin_manifest::{
    event_access, is_host_event_type, EventAccess, Scope, ScopeRequest,
};
use serde_json::{Map, Value};

/// The scope area of a host event and the payload keys that name someone in
/// it, read from the documented tables rather than the code's.
fn host_event(event: &str) -> (&'static str, &'static [&'static str]) {
    let topic = event.split('_').next().unwrap_or_default();
    match (topic, event) {
        ("edition", _) => ("library.books", &[]),
        ("ingest", _) => ("library.downloads", &[]),
        ("book", _) => ("library.downloads", &["accountId"]),
        ("holding", _) => ("library.holdings", &["holder", "holdingId"]),
        ("wishlist", _) => ("activity.wishlist", &["identityId", "userId"]),
        ("follow", _) => ("activity.follows", &["subjectKey"]),
        (_, "progress_synced") => ("activity.progress", &["identityIds"]),
        ("progress" | "reading", _) => ("activity.progress", &["userId"]),
        ("rating", _) => ("activity.ratings", &["userId"]),
        ("review", _) => ("activity.reviews", &["userId"]),
        _ => panic!("the model does not know the host event `{event}`"),
    }
}

/// Whether two JSON values are the same, allowing a float the last digit it
/// can lose when it is read and written again.
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => {
            left == right
                || match (left.as_f64(), right.as_f64()) {
                    (Some(a), Some(b)) => (a - b).abs() <= a.abs().max(b.abs()) * 1e-12,
                    _ => false,
                }
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(a, b)| same(a, b))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, a)| right.get(key).is_some_and(|b| same(a, b)))
        }
        _ => left == right,
    }
}

/// Checks a payload that was handed on without who it is about.
fn check_reduced(event: &str, account: &str, payload: &str, naming: &[&str]) {
    let reduced = payload_without_identity(event, account, payload);
    let before: Map<String, Value> = match serde_json::from_str(payload) {
        Ok(Value::Object(fields)) => fields,
        Ok(_) if !is_host_event_type(event) => {
            assert_eq!(reduced, payload, "a payload without keys changed");
            return;
        }
        Ok(_) | Err(_) => {
            assert_eq!(reduced, "{}", "an unreadable payload was handed on");
            return;
        }
    };
    let Ok(Value::Object(after)) = serde_json::from_str(&reduced) else {
        panic!("the reduced payload is no object");
    };
    for key in naming {
        assert!(!after.contains_key(*key), "`{key}` still names someone");
    }
    for (key, value) in &before {
        if naming.contains(&key.as_str()) {
            continue;
        }
        let kept = after
            .get(key)
            .unwrap_or_else(|| panic!("`{key}` names nobody and is gone"));
        match (key.as_str(), value) {
            ("reason" | "detail", Value::String(text))
                if !account.is_empty() && text.contains(account) =>
            {
                let shown = kept.as_str().expect("free text stays text");
                assert!(
                    shown.split("[account]").all(|part| !part.contains(account)),
                    "`{key}` still mentions the account"
                );
            }
            _ => assert!(same(value, kept), "`{key}` names nobody and changed"),
        }
    }
    assert!(
        after.keys().all(|key| before.contains_key(key)),
        "a key appeared"
    );
}

/// Runs every invariant on one case.
pub fn check(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let lines: Vec<&str> = text.splitn(6, '\n').collect();
    let [event, source, account, approved, asked, payload] = lines[..] else {
        return;
    };
    let is_event_name = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
    };
    if !is_event_name(event) {
        return;
    }

    let mut names = BTreeSet::new();
    let mut scopes = BTreeSet::new();
    for name in approved.split_ascii_whitespace() {
        if let Ok(scope) = name.parse::<Scope>() {
            names.insert(name);
            scopes.insert(scope);
        }
    }
    let mut rows = Vec::new();
    let mut requests = Vec::new();
    for row in asked.split_ascii_whitespace() {
        let Some((name, events)) = row.rsplit_once('=') else {
            continue;
        };
        let Ok(scope) = name.parse::<Scope>() else {
            continue;
        };
        let events: BTreeSet<String> = events.split(',').map(str::to_string).collect();
        rows.push((name, events.clone()));
        requests.push(ScopeRequest {
            scope,
            required: false,
            reasons: Vec::new(),
            events,
        });
    }

    let own;
    let (area, naming): (&str, &[&str]) = if is_host_event_type(event) {
        host_event(event)
    } else {
        own = format!("plugins.{event}");
        (&own, &["identity"])
    };
    let is_approved = |area: &str| {
        names.contains(format!("{area}:read").as_str())
            || (!is_host_event_type(event)
                && !source.is_empty()
                && names.contains(format!("{area}@{source}:read").as_str()))
    };
    let named = format!("{area}.identity");
    let asked_for_it = rows.iter().any(|(name, events)| {
        name.split(['@', ':']).next() == Some(named.as_str()) && events.contains(event)
    });
    let expected = is_approved(area).then(|| {
        if is_approved(&named) && asked_for_it {
            EventAccess::WithIdentity
        } else {
            EventAccess::WithoutIdentity
        }
    });
    assert_eq!(
        event_access(&scopes, &requests, event, source),
        expected,
        "the approval `{approved}` decides wrongly on `{event}` from `{source}`"
    );
    check_reduced(event, account, payload, naming);
}
