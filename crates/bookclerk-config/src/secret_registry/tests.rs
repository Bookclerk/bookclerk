//! Tests of claims, encoded forms and credential parsing.

use super::*;
use crate::redact::{redact_str, secrets_registry_test_lock, REDACTED};

/// Runs `test` alone on an empty registry, and empties it afterwards.
fn alone(test: impl FnOnce()) {
    let _lock = secrets_registry_test_lock();
    clear_registered_secrets();
    test();
    clear_registered_secrets();
}

/// Moves the registry's clock forward by `by`.
fn sweep_after(by: Duration) {
    with_registry(|registry| registry.sweep(Instant::now() + by));
}

/// How many registered values start with `prefix`. Tests elsewhere in the
/// crate may register values of their own meanwhile, so totals say nothing.
fn registered(registry: &Registry, prefix: &str) -> usize {
    registry
        .values
        .keys()
        .filter(|value| value.starts_with(prefix))
        .count()
}

/// Standard base64 with padding, independent of the registry's encoder's
/// offsets.
fn padded_base64(text: &str) -> String {
    let mut out = base64(text.as_bytes(), BASE64);
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

#[test]
fn escaped_forms_are_scrubbed() {
    alone(|| {
        let secret = "pa\"ss\\word-77\u{7}é";
        register_secret(secret);
        let json = serde_json::json!({ "m": secret }).to_string();
        for (form, line) in [
            ("JSON", json.clone()),
            ("debug", format!("{secret:?}")),
            (
                "JSON in JSON",
                serde_json::json!({ "outer": json }).to_string(),
            ),
            ("debug of JSON", format!("{json:?}")),
            (
                "debug in JSON",
                serde_json::json!({ "debug": format!("{secret:?}") }).to_string(),
            ),
        ] {
            assert!(contains_registered_secret(&line), "{form}");
            let out = redact_str(&line);
            assert!(!out.contains("word-77"), "{form}");
            assert!(!contains_registered_secret(&out), "{form}");
        }
    });
}

#[test]
fn base64_is_scrubbed_at_every_offset() {
    alone(|| {
        assert_eq!(padded_base64("user:pw"), "dXNlcjpwdw==");
        register_secret("hunter2-hunter2");
        for user in ["a", "ab", "abc", "abcd"] {
            for tail in ["", "x", "xy"] {
                let encoded = padded_base64(&format!("{user}:hunter2-hunter2{tail}"));
                let out = redact_str(&format!("header {encoded} sent"));
                // What may stay is the user name and at most one character
                // that mixes it with the first bits of the secret.
                assert!(out.contains(REDACTED), "{user} {tail}: {out}");
                assert!(!out.contains("dW50ZXIy"), "{out}");
                assert!(!out.contains("bnRlcj"), "{out}");
            }
        }
    });
}

#[test]
fn percent_encodings_are_scrubbed() {
    alone(|| {
        register_secret("p@ss w!rd/é$1");
        for form in [
            "p%40ss%20w%21rd%2F%C3%A9%241",
            "p%40ss%20w%21rd%2f%c3%a9%241",
            "p%40ss%20w!rd%2F%C3%A9%241",
            "p%40ss%20w!rd%2F%C3%A9$1",
            "p@ss%20w!rd/%C3%A9$1",
            "p@ss+w!rd/é$1",
            "p%40ss+w%21rd%2F%C3%A9%241",
        ] {
            assert_eq!(redact_str(&format!("q={form}&x=1")), "q=[REDACTED]&x=1");
        }
    });
}

#[test]
fn a_connection_url_also_registers_its_password() {
    alone(|| {
        register_secret_url("postgres://book:s3cr%2Ft-pw@db.example/library");
        for line in ["auth failed for s3cr/t-pw", "auth failed for s3cr%2Ft-pw"] {
            assert_eq!(redact_str(line), "auth failed for [REDACTED]");
        }
    });
}

#[test]
fn an_unescaped_password_in_a_url_is_registered() {
    for (url, passwords) in [
        ("postgres://u:pa/ss@h/db", vec!["pa/ss"]),
        ("postgres://u:p?a#b@h/db", vec!["p?a#b"]),
        ("postgres://u:p@ss/w@h/db", vec!["p", "p@ss/w"]),
        (
            "postgres://u:pw@h/db?application_name=a@b",
            vec!["pw", "pw@h/db?application_name=a"],
        ),
        ("postgres://u:@h/db", vec![]),
        ("postgres://u@h:5432/db?application_name=a@b", vec![]),
        ("https://h:8080/a?mail=x@example.com", vec![]),
        ("https://[::1]:8080/a?mail=x@example.com", vec![]),
        ("https://[::1]/a?mail=x@example.com", vec![]),
        (
            "https://u:pw@[::1]:8080/a?mail=x@example.com",
            vec!["pw", "pw@[::1]:8080/a?mail=x"],
        ),
        ("https://[:pw@h/", vec!["pw"]),
        ("no url", vec![]),
    ] {
        assert_eq!(url_passwords(url), passwords, "{url}");
    }
    alone(|| {
        register_secret_url("postgres://book:hunter/2-pw@db.example/library");
        assert_eq!(redact_str("for hunter/2-pw"), "for [REDACTED]");
    });
}

#[test]
fn an_everyday_url_password_is_not_blanked_everywhere() {
    alone(|| {
        for url in [
            "postgres://bookclerk:bookclerk@db/library",
            "postgres://reader:library@db/library",
            "postgres://reader:Database@db/library",
        ] {
            register_secret_url(url);
            assert!(!redact_str(&format!("connect {url}")).contains("reader:"));
        }
        let line = "bookclerk opened the library database";
        assert_eq!(redact_str(line), line);
    });
}

#[test]
fn hexadecimal_is_scrubbed_in_both_cases() {
    alone(|| {
        register_secret("s3cr3t");
        assert_eq!(redact_str("got 733363723374"), "got [REDACTED]");
        register_secret("m/ne-key");
        assert_eq!(redact_str("got 6D2F6E652D6B6579"), "got [REDACTED]");
    });
}

#[test]
fn every_line_of_a_multi_line_secret_is_scrubbed() {
    alone(|| {
        register_secret("-----BEGIN X-----\nMIIEvQIBADANBgkqhkiG9w0B\nshort\n-----END X-----");
        assert_eq!(redact_str("key MIIEvQIBADANBgkqhkiG9w0B"), "key [REDACTED]");
        assert_eq!(redact_str("a short line"), "a short line");
    });
}

#[test]
fn overlapping_secrets_leave_no_part_of_either() {
    alone(|| {
        register_secrets(["abcdefgh", "efghijkl", "abcdefghijk"]);
        assert_eq!(redact_str("<abcdefghijkl>"), "<[REDACTED]>");
        assert_eq!(
            redact_str("<abcdefgh><efghijkl>"),
            "<[REDACTED]><[REDACTED]>"
        );
    });
}

#[test]
fn a_typed_value_leaves_a_minute_after_its_hold() {
    alone(|| {
        let first = hold_secret("user_id=42");
        let second = hold_secret("user_id=42");
        assert!(!format!("{first:?}").contains("user_id"));
        drop(first);
        sweep_after(HOLD_LINGER * 2);
        assert!(contains_registered_secret("user_id=42"), "one hold left");
        drop(second);
        assert!(contains_registered_secret("user_id=42"), "late lines");
        sweep_after(HOLD_LINGER * 2);
        assert_eq!(redact_str("scan user_id=42"), "scan user_id=42");
    });
}

#[test]
fn letting_go_of_a_typed_value_keeps_a_registered_one() {
    alone(|| {
        register_secret("p@ss word/leak");
        drop(hold_secret("p@ss word/leak"));
        sweep_after(HOLD_LINGER * 2);
        assert!(contains_registered_secret("q=p%40ss%20word%2Fleak"));
    });
}

#[test]
fn a_short_typed_value_is_not_held() {
    alone(|| {
        let _hold = hold_secret("GET");
        assert_eq!(redact_str("GET /"), "GET /");
    });
}

#[test]
fn temporary_values_end_and_stay_within_their_budget() {
    alone(|| {
        register_secret("permanent-value");
        for n in 0..MAX_TEMPORARY + 10 {
            register_temporary_secret(format!("temporary-{n:06}"));
        }
        with_registry(|registry| {
            assert_eq!(registry.temporary, MAX_TEMPORARY);
            assert_eq!(registered(registry, "temporary-"), MAX_TEMPORARY);
        });
        assert!(!contains_registered_secret("temporary-000000"));
        let newest = format!("temporary-{:06}", MAX_TEMPORARY + 9);
        assert!(contains_registered_secret(&newest));

        sweep_after(TEMPORARY_LIFE * 2);
        assert!(!contains_registered_secret(&newest));
        assert!(contains_registered_secret("permanent-value"));
        unregister_secret("permanent-value");
        with_registry(|registry| {
            assert_eq!(registry.temporary_bytes, 0);
            assert_eq!(registered(registry, "permanent-value"), 0);
            assert!(!registry.index.any("temporary-000100 permanent-value"));
        });
    });
}

#[test]
fn large_temporary_values_share_a_byte_budget() {
    alone(|| {
        let big = |n: u8| format!("{n}{}", "x".repeat(MAX_TEMPORARY_BYTES / 2));
        for n in 0..3 {
            register_temporary_secret(big(n));
        }
        with_registry(|registry| assert!(registry.temporary_bytes <= MAX_TEMPORARY_BYTES));
        assert!(contains_registered_secret(&big(2)));
    });
}

#[test]
fn a_sealed_row_keeps_its_current_and_previous_plaintext() {
    alone(|| {
        for token in ["token-one", "token-two", "token-three", "token-three"] {
            register_sealed_secret(
                "row",
                SealedContent::Credential,
                format!(r#"{{"access_token":"{token}"}}"#).as_bytes(),
            );
        }
        sweep_after(SEALED_LINGER * 2);
        assert!(!contains_registered_secret("token-one"));
        assert!(contains_registered_secret("token-two"));
        assert!(contains_registered_secret("token-three"));

        retire_sealed_secrets(|row| row == "other");
        sweep_after(SEALED_LINGER * 2);
        assert!(contains_registered_secret("token-three"));
        retire_sealed_secrets(|row| row == "row");
        assert!(contains_registered_secret("token-three"), "late lines");
        sweep_after(SEALED_LINGER * 2);
        assert!(!contains_registered_secret("token-three"));
        with_registry(|registry| assert_eq!(registered(registry, "token-"), 0));
    });
}

#[test]
fn rows_nobody_retires_stay_bounded() {
    alone(|| {
        for n in 0..=MAX_SEALED_ROWS {
            register_sealed_secret(
                &format!("row {n}"),
                SealedContent::Setting,
                format!("row-secret-{n:06}").as_bytes(),
            );
        }
        sweep_after(SEALED_LINGER * 2);
        with_registry(|registry| assert_eq!(registry.sealed.len(), MAX_SEALED_ROWS));
        assert!(!contains_registered_secret("row-secret-000000"));
        assert!(contains_registered_secret("row-secret-000001"));
    });
}

#[test]
fn two_rows_with_one_secret_are_counted() {
    alone(|| {
        register_sealed_secret("a", SealedContent::Setting, b"shared-secret");
        register_sealed_secret("b", SealedContent::Setting, b"shared-secret");
        // A caller that forgets its own registration takes neither away.
        unregister_secret("shared-secret");
        retire_sealed_secrets(|row| row == "a");
        sweep_after(SEALED_LINGER * 2);
        assert!(contains_registered_secret("shared-secret"));
        retire_sealed_secrets(|row| row == "b");
        sweep_after(SEALED_LINGER * 2);
        assert!(!contains_registered_secret("shared-secret"));
    });
}

/// The secrets of a store's credential.
fn of_credential(value: &[u8]) -> Vec<String> {
    secret_values(value, SealedContent::Credential)
}

#[test]
fn everything_in_a_secret_setting_is_scrubbed() {
    alone(|| {
        let setting = r#"{"value":"correct horse battery staple","region":"us-east-1"}"#;
        register_sealed_secret("row", SealedContent::Setting, setting.as_bytes());
        assert_eq!(redact_str(&format!("got {setting}")), "got [REDACTED]");
        assert_eq!(
            redact_str("got correct horse battery staple"),
            "got [REDACTED]"
        );
        assert_eq!(redact_str("in us-east-1"), "in us-east-1");
    });
}

#[test]
fn a_credential_registers_its_secrets_and_not_its_labels() {
    let values = of_credential(
        br#"{"access_token":"tok-7f3a","email":"reader@example.com","marketplace":"amazon.com",
            "expires_at":"2026-12-25T00:00:00Z","device":{"serial":"a1b2c3d4e5f6a7b8c9d0"},
            "cookies":[{"value":"plain-words","n":5}],"note":"two words","ok":true,
            "activation_bytes":"1a2b3c4d","state":"active","contact":"a.b@example.com",
            "home":"https://www.example.com/x","feed":"https://example.com/f?k=abc"}"#,
    );
    assert_eq!(
        values,
        [
            "1a2b3c4d",
            "a1b2c3d4e5f6a7b8c9d0",
            "https://example.com/f?k=abc",
            "plain-words",
            "tok-7f3a",
        ]
    );
}

#[test]
fn other_plaintexts_are_one_secret() {
    assert_eq!(of_credential(b"plain-secret"), ["plain-secret"]);
    assert_eq!(of_credential(b"12345678"), ["12345678"]);
    assert_eq!(
        of_credential(b"\"in quotes\""),
        ["\"in quotes\"", "in quotes"]
    );
    // Bytes that are not text: hex in both cases, base64 in both alphabets.
    assert_eq!(
        of_credential(&[0xfb, 0xff, 0xfe, 0x01]),
        ["+//+AQ", "-__-AQ", "FBFFFE01", "fbfffe01"]
    );
    assert!(of_credential(b"").is_empty());
}

#[test]
fn registering_a_token_again_renews_its_week() {
    alone(|| {
        let token = "renewed-token-4f1b";
        let end = || with_registry(|registry| registry.claims(token).until);
        register_temporary_secret(token);
        let first = end();
        // Just registered: nothing to renew.
        register_temporary_secret(token);
        assert_eq!(end(), first);
        // Two hours of the week are gone.
        with_registry(|registry| {
            let claims = registry.claims(token);
            claims.until = claims.until.map(|until| until - 2 * TEMPORARY_SLACK);
        });
        register_temporary_secret(token);
        assert!(end() >= first);
    });
}
