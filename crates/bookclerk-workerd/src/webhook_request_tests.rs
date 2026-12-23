//! Checks of the public webhook route's request rules.

use super::*;

/// The clock the checks run at.
const NOW_MS: i64 = 1_700_000_000_500;

fn row(signature: WebhookSignature) -> WebhookManifest {
    WebhookManifest {
        name: "events".into(),
        max_body_bytes: 64,
        rate_per_minute: 2,
        retention_secs: 3600,
        respond: false,
        response_timeout_ms: 2500,
        headers: vec!["x-bz-event-notification-timestamp".into()],
        signature,
    }
}

fn signed(encoding: SignatureEncoding, prefix: &str) -> WebhookManifest {
    row(WebhookSignature::HmacSha256(HmacSignature {
        header: "x-bz-event-notification-signature".into(),
        prefix: prefix.into(),
        encoding,
        secret_setting: "signing_secret".into(),
    }))
}

/// A fresh random signing key, so no test key is a literal in the source.
fn random_key() -> [u8; 32] {
    rand::random()
}

fn sign(secret: &[u8], body: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret).unwrap();
    mac.update(body);
    mac.finalize().into_bytes().to_vec()
}

fn header(name: &str, value: &str) -> (String, Vec<u8>) {
    (name.to_string(), value.as_bytes().to_vec())
}

#[test]
fn the_head_refuses_other_methods_and_declared_oversize() {
    let row = row(WebhookSignature::None);
    assert_eq!(check_webhook_head(&row, "POST", Some(64)), Ok(()));
    assert_eq!(check_webhook_head(&row, "POST", None), Ok(()));
    assert_eq!(
        check_webhook_head(&row, "GET", None),
        Err(WebhookRefusal::MethodNotAllowed)
    );
    assert_eq!(
        check_webhook_head(&row, "POST", Some(65)),
        Err(WebhookRefusal::PayloadTooLarge)
    );
}

#[test]
fn unsigned_rows_keep_the_listed_headers() {
    let row = row(WebhookSignature::None);
    let kept = verify_webhook_request(
        &row,
        None,
        &[
            header("Content-Type", "application/json"),
            header("X-Bz-Event-Notification-Timestamp", "1700000000"),
            header("Authorization", "Bearer nope"),
        ],
        b"{}",
        NOW_MS,
    )
    .unwrap();
    assert_eq!(
        kept,
        vec![
            WebhookHeader {
                name: "content-type".into(),
                value: "application/json".into(),
            },
            WebhookHeader {
                name: "x-bz-event-notification-timestamp".into(),
                value: "1700000000".into(),
            },
        ]
    );
    assert_eq!(
        verify_webhook_request(&row, None, &[], &[0; 65], NOW_MS),
        Err(WebhookRefusal::PayloadTooLarge)
    );
    assert_eq!(
        verify_webhook_request(
            &row,
            None,
            &[header("content-type", "a"), header("content-type", "b")],
            b"{}",
            NOW_MS
        ),
        Err(WebhookRefusal::BadRequest)
    );
    assert_eq!(
        verify_webhook_request(
            &row,
            None,
            &[header("content-type", "a\u{1}b")],
            b"{}",
            NOW_MS
        ),
        Err(WebhookRefusal::BadRequest)
    );
}

#[test]
fn hmac_signatures_are_checked_in_both_encodings() {
    let key = random_key();
    let secret = &key[..];
    let body = br#"{"events":[]}"#;
    let digest = sign(secret, body);
    let hex_row = signed(SignatureEncoding::Hex, "v1=");
    let good = format!("v1={}", hex::encode_upper(&digest));
    assert!(verify_webhook_request(
        &hex_row,
        Some(secret),
        &[header("x-bz-event-notification-signature", &good)],
        body,
        NOW_MS,
    )
    .is_ok());
    let b64_row = signed(SignatureEncoding::Base64, "");
    let good = base64::engine::general_purpose::STANDARD.encode(&digest);
    assert!(verify_webhook_request(
        &b64_row,
        Some(secret),
        &[header("x-bz-event-notification-signature", &good)],
        body,
        NOW_MS,
    )
    .is_ok());

    for (value, refusal) in [
        (hex::encode(&digest), WebhookRefusal::BadSignature),
        (
            format!("v1={}", hex::encode(sign(&random_key(), body))),
            WebhookRefusal::BadSignature,
        ),
        ("v1=zz".to_string(), WebhookRefusal::BadSignature),
        (
            format!("v1={}", hex::encode(&digest[..16])),
            WebhookRefusal::BadSignature,
        ),
    ] {
        assert_eq!(
            verify_webhook_request(
                &hex_row,
                Some(secret),
                &[header("x-bz-event-notification-signature", &value)],
                body,
                NOW_MS,
            ),
            Err(refusal),
            "{value}"
        );
    }
    assert_eq!(
        verify_webhook_request(&hex_row, Some(secret), &[], body, NOW_MS),
        Err(WebhookRefusal::BadSignature)
    );
    assert_eq!(
        verify_webhook_request(&hex_row, None, &[], body, NOW_MS),
        Err(WebhookRefusal::Unavailable)
    );
    let good = format!("v1={}", hex::encode(&digest));
    assert_eq!(
        verify_webhook_request(
            &hex_row,
            Some(secret),
            &[
                header("x-bz-event-notification-signature", &good),
                header("X-Bz-Event-Notification-Signature", &good),
            ],
            body,
            NOW_MS,
        ),
        Err(WebhookRefusal::BadRequest)
    );
}

/// An Ed25519 row that signs `x-timestamp` ahead of the body.
fn ed25519_row() -> WebhookManifest {
    row(WebhookSignature::Ed25519(Ed25519Signature {
        header: "x-signature".into(),
        prefix: String::new(),
        encoding: SignatureEncoding::Hex,
        timestamp_header: Some("x-timestamp".into()),
        timestamp_tolerance_secs: 300,
        public_key_setting: "public_key".into(),
    }))
}

#[test]
fn ed25519_signatures_cover_the_timestamp_and_the_body() {
    use ed25519_dalek::Signer as _;
    let signer = ed25519_dalek::SigningKey::from_bytes(&random_key());
    let public = signer.verifying_key().to_bytes();
    let hex_key = hex::encode(public);
    let base64_key = base64::engine::general_purpose::STANDARD.encode(public);
    let row = ed25519_row();
    let body = br#"{"kind":"ping"}"#;
    let send = |key: Option<&str>, stamp: &str, signed: &[u8], body: &[u8]| {
        let signature = hex::encode(signer.sign(signed).to_bytes());
        verify_webhook_request(
            &row,
            key.map(str::as_bytes),
            &[
                header("X-Signature", &signature),
                header("X-Timestamp", stamp),
            ],
            body,
            NOW_MS,
        )
    };
    let signed = |stamp: &str| [stamp.as_bytes(), body].concat();
    let now = "1700000000";
    for key in [&hex_key, &format!(" {base64_key}\n")] {
        assert!(send(Some(key), now, &signed(now), body).is_ok(), "{key}");
    }
    for edge in ["1699999700", "1700000300"] {
        assert!(send(Some(&hex_key), edge, &signed(edge), body).is_ok());
    }
    for stale in ["1699999699", "1700000301", "", "+1700000000", "1700000000 "] {
        assert_eq!(
            send(Some(&hex_key), stale, &signed(stale), body),
            Err(WebhookRefusal::BadSignature),
            "{stale:?}"
        );
    }
    assert_eq!(
        send(Some(&hex_key), now, body, body),
        Err(WebhookRefusal::BadSignature),
        "the timestamp is signed"
    );
    assert_eq!(
        send(Some(&hex_key), now, &signed(now), b"{}"),
        Err(WebhookRefusal::BadSignature),
        "the body is signed"
    );
    let other = ed25519_dalek::SigningKey::from_bytes(&random_key());
    assert_eq!(
        send(
            Some(&hex::encode(other.verifying_key().to_bytes())),
            now,
            &signed(now),
            body
        ),
        Err(WebhookRefusal::BadSignature)
    );
    // The identity point, under which one signature fits every message.
    let weak = format!("01{}", "0".repeat(62));
    for unusable in [None, Some(""), Some("abc"), Some(weak.as_str())] {
        assert_eq!(
            send(unusable, now, &signed(now), body),
            Err(WebhookRefusal::Unavailable),
            "{unusable:?}"
        );
    }
}

#[test]
fn the_rate_limiter_refills_over_a_minute() {
    let mut limiter = WebhookRateLimiter::default();
    assert!(limiter.take("i", "events", 2, 0).is_ok());
    assert!(limiter.take("i", "events", 2, 0).is_ok());
    assert_eq!(
        limiter.take("i", "events", 2, 1),
        Err(WebhookRefusal::RateLimited)
    );
    assert!(
        limiter.take("other", "events", 2, 1).is_ok(),
        "buckets are per instance"
    );
    assert!(limiter.take("i", "events", 2, 30_000).is_ok());
    assert_eq!(
        limiter.take("i", "events", 2, 30_001),
        Err(WebhookRefusal::RateLimited)
    );
    // A clock that steps back never refills.
    assert_eq!(
        limiter.take("i", "events", 2, 0),
        Err(WebhookRefusal::RateLimited)
    );
}

#[test]
fn every_refusal_has_its_status() {
    for (refusal, status) in [
        (WebhookRefusal::MethodNotAllowed, 405),
        (WebhookRefusal::NotFound, 404),
        (WebhookRefusal::RateLimited, 429),
        (WebhookRefusal::PayloadTooLarge, 413),
        (WebhookRefusal::BadRequest, 400),
        (WebhookRefusal::BadSignature, 401),
        (WebhookRefusal::Unavailable, 503),
        (WebhookRefusal::TimedOut, 504),
    ] {
        assert_eq!(refusal.status(), status);
    }
}
