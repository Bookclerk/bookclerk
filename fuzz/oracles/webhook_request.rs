//! Shared oracle for the `webhook_request` fuzz target and the
//! `bookclerk-workerd` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one request on the public webhook route
//! (`POST /hooks/<token>/<name>`), from anyone on the Internet. The first
//! byte picks the row's signature rule (bits 0-1: none, hex, `v1=`-prefixed
//! hex, base64) and whether the oracle adds a correct signature header
//! itself (bit 2). With bit 3 the rule is Ed25519 instead: bit 0 picks
//! base64 with the prefix `v1,` over plain hex, bit 1 signs `x-timestamp`
//! ahead of the body, bit 4 writes the public key as base64 rather than
//! hex, and bit 5 passes the secret itself as the key's text. The rest
//! splits on `0xff` into the signing secret (hashed into the Ed25519 seed),
//! the body, and header pairs (`name`, `0x00`, `value`). The clock stands
//! still.
//!
//! [`verify_webhook_request`] must:
//!
//! - never panic;
//! - refuse a body over the row's `max_body_bytes` with 413, before
//!   anything else;
//! - refuse a signed row with no key, or an Ed25519 one whose key is not 32
//!   bytes of hex or base64, with 503;
//! - accept a signed request only when its one signature header carries
//!   the HMAC-SHA256 of the body under the secret, computed here from
//!   SHA-256 alone (RFC 2104), not with the `hmac` crate the route uses;
//! - accept an Ed25519 request only when its one signature header verifies
//!   under aws-lc, not the crate the route uses, over the timestamp and
//!   the body, and its one timestamp is digits within the tolerance;
//! - accept the correct signature it was given unless a header repeats or
//!   a kept value is malformed;
//! - keep exactly the headers it was given among `content-type` and the
//!   row's list, lowercase, `content-type` first, values unchanged, and
//!   only values of at most `maxWebhookHeaderValueBytes` of UTF-8 with no
//!   control character but tab.

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _, UnparsedPublicKey, ED25519};
use base64::Engine as _;
use bookclerk_plugin_abi::MAX_WEBHOOK_HEADER_VALUE_BYTES;
use bookclerk_plugin_manifest::{
    Ed25519Signature, HmacSignature, SignatureEncoding, WebhookManifest, WebhookSignature,
};
use bookclerk_workerd::webhook_request::{verify_webhook_request, WebhookRefusal};
use sha2::{Digest, Sha256};

/// Body cap of the row under test, small so the fuzzer reaches it.
const MAX_BODY: u32 = 256;

/// Header the row signs with.
const SIGNATURE_HEADER: &str = "x-signature";

/// Header an Ed25519 rule may sign ahead of the body.
const TIMESTAMP_HEADER: &str = "x-timestamp";

/// The route's clock, in Unix seconds.
const NOW_SECS: i64 = 1_700_000_000;

/// Seconds a signed timestamp may be from [`NOW_SECS`].
const TOLERANCE_SECS: u32 = 300;

/// Headers the row keeps besides `content-type`.
const KEPT: [&str; 2] = ["x-event", "x-timestamp"];

/// HMAC-SHA256 from SHA-256 alone (RFC 2104, 64-byte blocks).
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| block.map(|b| b ^ byte);
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

/// The row under test for `mode`.
fn row(mode: u8) -> WebhookManifest {
    let rule = |encoding, prefix: &str| {
        WebhookSignature::HmacSha256(HmacSignature {
            header: SIGNATURE_HEADER.into(),
            prefix: prefix.into(),
            encoding,
            secret_setting: "secret".into(),
        })
    };
    WebhookManifest {
        name: "events".into(),
        max_body_bytes: MAX_BODY,
        rate_per_minute: 60,
        retention_secs: 3600,
        respond: false,
        response_timeout_ms: 2500,
        headers: KEPT.iter().map(|name| (*name).to_string()).collect(),
        signature: match mode & 3 {
            _ if mode & 8 != 0 => WebhookSignature::Ed25519(Ed25519Signature {
                header: SIGNATURE_HEADER.into(),
                prefix: if mode & 1 == 0 { "" } else { "v1," }.into(),
                encoding: if mode & 1 == 0 {
                    SignatureEncoding::Hex
                } else {
                    SignatureEncoding::Base64
                },
                timestamp_header: (mode & 2 != 0).then(|| TIMESTAMP_HEADER.into()),
                timestamp_tolerance_secs: TOLERANCE_SECS,
                public_key_setting: "key".into(),
            }),
            0 => WebhookSignature::None,
            1 => rule(SignatureEncoding::Hex, ""),
            2 => rule(SignatureEncoding::Hex, "v1="),
            _ => rule(SignatureEncoding::Base64, ""),
        },
    }
}

/// The prefix and encoding a signed row writes its header with.
fn written(row: &WebhookManifest) -> Option<(&str, SignatureEncoding)> {
    match &row.signature {
        WebhookSignature::None => None,
        WebhookSignature::HmacSha256(rule) => Some((&rule.prefix, rule.encoding)),
        WebhookSignature::Ed25519(rule) => Some((&rule.prefix, rule.encoding)),
    }
}

/// The header value carrying `digest` under `row`'s rule.
fn encode(row: &WebhookManifest, digest: &[u8]) -> Option<String> {
    let (prefix, encoding) = written(row)?;
    Some(match encoding {
        SignatureEncoding::Hex => format!("{prefix}{}", hex_lower(digest)),
        SignatureEncoding::Base64 => format!(
            "{prefix}{}",
            base64::engine::general_purpose::STANDARD.encode(digest)
        ),
    })
}

/// Lowercase hex, restated.
fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Decodes hex in either case, restated.
fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Decodes a signature value the way the rule says (prefix, then hex in
/// either case or standard base64), restated.
fn decode(row: &WebhookManifest, value: &[u8]) -> Option<Vec<u8>> {
    let (prefix, encoding) = written(row)?;
    let text = std::str::from_utf8(value).ok()?.trim();
    let digest = text.strip_prefix(prefix)?;
    match encoding {
        SignatureEncoding::Hex => hex_decode(digest),
        SignatureEncoding::Base64 => base64::engine::general_purpose::STANDARD
            .decode(digest)
            .ok(),
    }
}

/// The 32 key bytes in a key setting's text, restated.
fn key_bytes(text: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(text).ok()?.trim();
    let bytes = if text.len() == 64 {
        hex_decode(text)?
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .ok()?
    };
    (bytes.len() == 32).then_some(bytes)
}

/// Whether a signed timestamp is digits within the tolerance, restated.
fn timestamp_ok(value: &[u8]) -> bool {
    let digits = std::str::from_utf8(value)
        .ok()
        .filter(|text| text.bytes().all(|b| b.is_ascii_digit()));
    digits
        .and_then(|text| text.parse::<i64>().ok())
        .is_some_and(|secs| (secs - NOW_SECS).abs() <= i64::from(TOLERANCE_SECS))
        && value.len() <= 12
}

/// A kept value the route may accept, restated.
fn value_ok(value: &[u8]) -> bool {
    let cap = usize::try_from(MAX_WEBHOOK_HEADER_VALUE_BYTES).unwrap_or(usize::MAX);
    value.len() <= cap
        && std::str::from_utf8(value)
            .is_ok_and(|text| !text.chars().any(|c| c.is_control() && c != '\t'))
}

/// Checks the route's request invariants for one input.
///
/// # Panics
///
/// Panics when an invariant fails.
pub fn check(data: &[u8]) {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let mut parts = rest.split(|b| *b == 0xff);
    let secret = parts.next().unwrap_or_default();
    let body = parts.next().unwrap_or_default();
    let mut headers: Vec<(String, Vec<u8>)> = parts
        .filter_map(|pair| {
            let at = pair.iter().position(|b| *b == 0)?;
            let name = std::str::from_utf8(&pair[..at]).ok()?;
            Some((name.to_string(), pair[at + 1..].to_vec()))
        })
        .collect();
    let row = row(mode);
    let first = |headers: &[(String, Vec<u8>)], name: &str| {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    // What an Ed25519 sender signs: the timestamp, when the rule has one,
    // then the body.
    let mut message = match &row.signature {
        WebhookSignature::Ed25519(rule) if rule.timestamp_header.is_some() => {
            first(&headers, TIMESTAMP_HEADER)
        }
        WebhookSignature::Ed25519(_) | WebhookSignature::None | WebhookSignature::HmacSha256(_) => {
            Vec::new()
        }
    };
    message.extend_from_slice(body);
    let pair = match Ed25519KeyPair::from_seed_unchecked(&Sha256::digest(secret)) {
        Ok(pair) => pair,
        Err(err) => panic!("a 32-byte seed makes a key: {err}"),
    };
    let ed25519 = matches!(row.signature, WebhookSignature::Ed25519(_));
    let raw_key = ed25519 && mode & 32 != 0;
    let correct = if ed25519 {
        pair.sign(&message).as_ref().to_vec()
    } else {
        hmac_sha256(secret, body).to_vec()
    };
    let key: Vec<u8> = match (ed25519 && !raw_key && !secret.is_empty(), mode & 16) {
        (true, 0) => hex_lower(pair.public_key().as_ref()).into_bytes(),
        (true, _) => base64::engine::general_purpose::STANDARD
            .encode(pair.public_key().as_ref())
            .into_bytes(),
        (false, _) => secret.to_vec(),
    };
    let injected = mode & 4 != 0;
    if injected {
        if let Some(value) = encode(&row, &correct) {
            headers.push((SIGNATURE_HEADER.to_string(), value.into_bytes()));
        }
    }
    let key = (!key.is_empty()).then_some(key.as_slice());
    let result = verify_webhook_request(&row, key, &headers, body, NOW_SECS * 1000);

    let over = body.len() > usize::try_from(MAX_BODY).unwrap_or(usize::MAX);
    if over {
        assert_eq!(
            result,
            Err(WebhookRefusal::PayloadTooLarge),
            "oversize body"
        );
        return;
    }
    assert_ne!(
        result,
        Err(WebhookRefusal::PayloadTooLarge),
        "a body within the cap refused as too large"
    );
    let matching = |name: &str| {
        headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_slice())
            .collect::<Vec<_>>()
    };
    let values = matching(SIGNATURE_HEADER);
    match &row.signature {
        WebhookSignature::None => assert!(
            !matches!(
                result,
                Err(WebhookRefusal::BadSignature | WebhookRefusal::Unavailable)
            ),
            "an unsigned row refused as {result:?}"
        ),
        WebhookSignature::HmacSha256(_) => {
            if key.is_none() {
                assert_eq!(result, Err(WebhookRefusal::Unavailable), "no secret");
                return;
            }
            if result.is_ok() {
                assert_eq!(values.len(), 1, "accepted without exactly one signature");
                assert_eq!(
                    decode(&row, values[0]).as_deref(),
                    Some(&correct[..]),
                    "accepted a wrong signature"
                );
            }
            if injected && values.len() == 1 {
                assert_ne!(
                    result,
                    Err(WebhookRefusal::BadSignature),
                    "refused the correct signature"
                );
            }
        }
        WebhookSignature::Ed25519(rule) => {
            let Some(public) = key.and_then(key_bytes) else {
                assert_eq!(result, Err(WebhookRefusal::Unavailable), "no usable key");
                return;
            };
            let stamps = matching(TIMESTAMP_HEADER);
            let stamped = rule.timestamp_header.is_some();
            if result.is_ok() {
                assert_eq!(values.len(), 1, "accepted without exactly one signature");
                if stamped {
                    assert_eq!(stamps.len(), 1, "accepted without exactly one timestamp");
                    assert!(timestamp_ok(stamps[0]), "accepted a stale timestamp");
                }
                let signature = decode(&row, values[0]).unwrap_or_default();
                assert!(
                    UnparsedPublicKey::new(&ED25519, &public)
                        .verify(&message, &signature)
                        .is_ok(),
                    "accepted a wrong signature"
                );
            }
            let fresh = !stamped || (stamps.len() == 1 && timestamp_ok(stamps[0]));
            if injected && !raw_key && values.len() == 1 && fresh {
                assert!(
                    !matches!(
                        result,
                        Err(WebhookRefusal::BadSignature | WebhookRefusal::Unavailable)
                    ),
                    "refused the correct signature"
                );
            }
        }
    }
    let names = std::iter::once("content-type").chain(KEPT);
    match &result {
        Ok(kept) => {
            let mut expected = Vec::new();
            for name in names {
                let values = matching(name);
                assert!(values.len() <= 1, "accepted a repeated {name}");
                if let Some(value) = values.first() {
                    assert!(value_ok(value), "kept a malformed {name}");
                    expected.push((name.to_string(), value.to_vec()));
                }
            }
            let got: Vec<(String, Vec<u8>)> = kept
                .iter()
                .map(|header| (header.name.clone(), header.value.clone().into_bytes()))
                .collect();
            assert_eq!(got, expected, "kept headers");
        }
        Err(WebhookRefusal::BadRequest) => {
            let signature_repeats =
                !matches!(row.signature, WebhookSignature::None) && values.len() > 1;
            let kept_bad = names.into_iter().any(|name| {
                let values = matching(name);
                values.len() > 1 || values.iter().any(|value| !value_ok(value))
            });
            assert!(
                signature_repeats || kept_bad,
                "refused a well-formed request"
            );
        }
        Err(
            WebhookRefusal::BadSignature
            | WebhookRefusal::Unavailable
            | WebhookRefusal::PayloadTooLarge,
        ) => {}
        Err(
            refusal @ (WebhookRefusal::MethodNotAllowed
            | WebhookRefusal::NotFound
            | WebhookRefusal::RateLimited
            | WebhookRefusal::TimedOut),
        ) => panic!("verify answered a route-level refusal {refusal:?}"),
    }
}
