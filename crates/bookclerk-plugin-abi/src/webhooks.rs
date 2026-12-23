//! Sans-IO checks for host-served inbound webhooks (`Bindings.webhooks`).
//!
//! The guest SDK applies them before it calls, the host when it serves
//! `Webhooks`, and both sides before a delivery crosses the wire. Keeping
//! them over plain values lets the fuzz target and the unit tests drive the
//! code the host runs.

use crate::generated::{
    WebhookAckRequest, WebhookDelivered, WebhookDelivery, WebhookHeader, WebhookPullPage,
    WebhookPullRequest, WebhookRequest, WebhookResponse,
};
use crate::limits::{
    MAX_WEBHOOK_BODY_BYTES, MAX_WEBHOOK_HEADERS, MAX_WEBHOOK_HEADER_VALUE_BYTES,
    MAX_WEBHOOK_LEASE_ID_BYTES, MAX_WEBHOOK_NAME_BYTES, MAX_WEBHOOK_PULL_BATCH,
    MAX_WEBHOOK_RESPONSE_BYTES, MAX_WEBHOOK_VISIBILITY_MS,
};
use crate::{PluginError, Result};

/// Longest header name a delivery may carry, in bytes.
pub const MAX_WEBHOOK_HEADER_NAME_BYTES: usize = 64;

/// Visibility timeout a pull uses when the guest passes zero, in
/// milliseconds (one minute).
pub const DEFAULT_WEBHOOK_VISIBILITY_MS: u32 = 60_000;

/// True when `name` is a valid webhook name: `[a-z0-9][a-z0-9-]*`, at most
/// `maxWebhookNameBytes` bytes.
#[must_use]
pub fn is_valid_webhook_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_WEBHOOK_NAME_BYTES as usize
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// True when `name` is a lowercase HTTP header name: RFC 9110 token
/// characters, lowercase, at most [`MAX_WEBHOOK_HEADER_NAME_BYTES`] bytes.
#[must_use]
pub fn is_valid_webhook_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_WEBHOOK_HEADER_NAME_BYTES
        && name.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Fails closed on a malformed webhook name.
///
/// # Errors
///
/// Returns `invalid_params` when `name` is not a valid webhook name.
pub fn check_webhook_name(name: &str) -> Result<()> {
    if is_valid_webhook_name(name) {
        Ok(())
    } else {
        Err(PluginError::invalid_params("malformed webhook name"))
    }
}

/// Fails closed on a malformed lease id: 1 to `maxWebhookLeaseIdBytes`
/// bytes of ASCII letters, digits, `-` and `_`.
///
/// # Errors
///
/// Returns `invalid_params` for a malformed lease id.
pub fn check_webhook_lease_id(lease: &str) -> Result<()> {
    let ok = !lease.is_empty()
        && lease.len() <= MAX_WEBHOOK_LEASE_ID_BYTES as usize
        && lease
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(PluginError::invalid_params("malformed webhook lease id"))
    }
}

/// A pull request after its checks, with the visibility timeout resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebhookPull {
    /// Most deliveries to lease, 1 to `maxWebhookPullBatch`.
    pub batch_size: u32,
    /// How long leased deliveries stay hidden, in milliseconds, 1 to
    /// `maxWebhookVisibilityMs`.
    pub visibility_ms: u32,
}

/// Checks a `Webhooks.pull` request and resolves its visibility timeout.
///
/// # Arguments
///
/// * `request` - The guest's request.
///
/// # Returns
///
/// The batch size and the visibility timeout to use.
///
/// # Errors
///
/// Returns `invalid_params` for a malformed name, a batch size outside 1 to
/// `maxWebhookPullBatch`, or a visibility timeout above
/// `maxWebhookVisibilityMs`.
pub fn check_webhook_pull(request: &WebhookPullRequest) -> Result<WebhookPull> {
    check_webhook_name(&request.name)?;
    if request.batch_size == 0 || request.batch_size > MAX_WEBHOOK_PULL_BATCH {
        return Err(PluginError::invalid_params(format!(
            "webhook batch size must be 1..={MAX_WEBHOOK_PULL_BATCH}"
        )));
    }
    if request.visibility_timeout_ms > MAX_WEBHOOK_VISIBILITY_MS {
        return Err(PluginError::invalid_params(format!(
            "webhook visibility timeout must be at most {MAX_WEBHOOK_VISIBILITY_MS} ms"
        )));
    }
    let visibility_ms = if request.visibility_timeout_ms == 0 {
        DEFAULT_WEBHOOK_VISIBILITY_MS
    } else {
        request.visibility_timeout_ms
    };
    Ok(WebhookPull {
        batch_size: request.batch_size,
        visibility_ms,
    })
}

/// Checks a `Webhooks.ack` request.
///
/// # Errors
///
/// Returns `invalid_params` for a malformed name or lease id, more than
/// `maxWebhookPullBatch` leases in either list, or a lease named in both.
pub fn check_webhook_ack(request: &WebhookAckRequest) -> Result<()> {
    check_webhook_name(&request.name)?;
    let cap = MAX_WEBHOOK_PULL_BATCH as usize;
    if request.acks.len() > cap || request.retries.len() > cap {
        return Err(PluginError::invalid_params(format!(
            "a webhook ack names at most {cap} leases in each list"
        )));
    }
    for lease in request.acks.iter().chain(&request.retries) {
        check_webhook_lease_id(lease)?;
    }
    if request
        .retries
        .iter()
        .any(|lease| request.acks.contains(lease))
    {
        return Err(PluginError::invalid_params(
            "a webhook lease is both acknowledged and retried",
        ));
    }
    Ok(())
}

/// Checks one kept header.
///
/// # Errors
///
/// Returns `invalid_params` for a header name that is not lowercase token
/// characters or a value over `maxWebhookHeaderValueBytes` or holding a
/// control character other than tab.
fn check_webhook_header(header: &WebhookHeader) -> Result<()> {
    if !is_valid_webhook_header_name(&header.name) {
        return Err(PluginError::invalid_params("malformed webhook header name"));
    }
    if header.value.len() > MAX_WEBHOOK_HEADER_VALUE_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "webhook header value exceeds {MAX_WEBHOOK_HEADER_VALUE_BYTES} bytes"
        )));
    }
    if header
        .value
        .bytes()
        .any(|b| (b.is_ascii_control() && b != b'\t') || b == 0x7f)
    {
        return Err(PluginError::invalid_params(
            "webhook header value holds a control character",
        ));
    }
    Ok(())
}

/// Checks one delivery the host is about to hand a guest (or a guest
/// received).
///
/// # Errors
///
/// Returns `invalid_params` for a malformed lease id or header, or more
/// than `maxWebhookHeaders + 1` headers (the row's own plus
/// `content-type`); `payload_too_large` for a body over
/// `maxWebhookBodyBytes`.
pub fn check_webhook_delivery(delivery: &WebhookDelivery) -> Result<()> {
    check_webhook_lease_id(&delivery.lease_id)?;
    check_webhook_content(&delivery.headers, &delivery.body)
}

/// Checks the kept headers and body of one webhook request.
///
/// # Errors
///
/// Returns `invalid_params` for a malformed header or more than
/// `maxWebhookHeaders + 1` of them; `payload_too_large` for a body over
/// `maxWebhookBodyBytes`.
fn check_webhook_content(headers: &[WebhookHeader], body: &[u8]) -> Result<()> {
    let header_cap = MAX_WEBHOOK_HEADERS as usize + 1;
    if headers.len() > header_cap {
        return Err(PluginError::invalid_params(format!(
            "a webhook delivery carries at most {header_cap} headers"
        )));
    }
    for header in headers {
        check_webhook_header(header)?;
    }
    if body.len() > MAX_WEBHOOK_BODY_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "webhook body of {} bytes exceeds {MAX_WEBHOOK_BODY_BYTES}",
            body.len()
        )));
    }
    Ok(())
}

/// Checks a request the host is about to hand a guest to answer (or a guest
/// received).
///
/// # Errors
///
/// Returns `invalid_params` for a malformed name or header, or more than
/// `maxWebhookHeaders + 1` headers; `payload_too_large` for a body over
/// `maxWebhookBodyBytes`.
pub fn check_webhook_request(request: &WebhookRequest) -> Result<()> {
    check_webhook_name(&request.name)?;
    check_webhook_content(&request.headers, &request.body)
}

/// Media types a [`WebhookResponse`] may carry. HTML and SVG are left out
/// because the webhook route shares the library's origin. XML can still name
/// scripts, so the route must also send a policy that lets none run.
pub const WEBHOOK_RESPONSE_TYPES: [&str; 4] = [
    "application/json",
    "text/plain",
    "application/xml",
    "text/xml",
];

/// True when `value` is one of [`WEBHOOK_RESPONSE_TYPES`], alone or with a
/// `charset=utf-8` parameter; case does not matter.
fn is_webhook_response_type(value: &str) -> bool {
    let (essence, parameter) = match value.split_once(';') {
        Some((essence, parameter)) => (essence, Some(parameter)),
        None => (value, None),
    };
    WEBHOOK_RESPONSE_TYPES
        .iter()
        .any(|allowed| essence.eq_ignore_ascii_case(allowed))
        && parameter.is_none_or(|p| {
            p.trim_start_matches(' ')
                .eq_ignore_ascii_case("charset=utf-8")
        })
}

/// Checks the response a guest answers a webhook request with.
///
/// # Errors
///
/// Returns `invalid_params` for a status outside 200 to 299 and 400 to 599,
/// a body on status 204 or 205, a body without a content type, or a content
/// type outside [`WEBHOOK_RESPONSE_TYPES`]; `payload_too_large` for a body
/// over `maxWebhookResponseBytes`.
pub fn check_webhook_response(response: &WebhookResponse) -> Result<()> {
    if !matches!(response.status, 200..=299 | 400..=599) {
        return Err(PluginError::invalid_params(format!(
            "webhook response status {} is not 200 to 299 or 400 to 599",
            response.status
        )));
    }
    if response.body.len() > MAX_WEBHOOK_RESPONSE_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "webhook response of {} bytes exceeds {MAX_WEBHOOK_RESPONSE_BYTES}",
            response.body.len()
        )));
    }
    if matches!(response.status, 204 | 205) && !response.body.is_empty() {
        return Err(PluginError::invalid_params(format!(
            "webhook response status {} takes no body",
            response.status
        )));
    }
    match response.content_type.as_deref().filter(|t| !t.is_empty()) {
        None if response.body.is_empty() => Ok(()),
        None => Err(PluginError::invalid_params(
            "a webhook response body needs a content type",
        )),
        Some(value) if is_webhook_response_type(value) => Ok(()),
        Some(_) => Err(PluginError::invalid_params(format!(
            "a webhook response must be one of {}",
            WEBHOOK_RESPONSE_TYPES.join(", ")
        ))),
    }
}

/// Checks a pull page against the request it answers.
///
/// # Arguments
///
/// * `page` - The page the host returned.
/// * `batch_size` - The batch size the guest asked for.
///
/// # Errors
///
/// Returns `invalid_params` when the page holds more deliveries than asked
/// for, or any delivery fails [`check_webhook_delivery`].
pub fn check_webhook_page(page: &WebhookPullPage, batch_size: u32) -> Result<()> {
    let cap = batch_size.min(MAX_WEBHOOK_PULL_BATCH) as usize;
    if page.deliveries.len() > cap {
        return Err(PluginError::invalid_params(format!(
            "a webhook pull returned more than {cap} deliveries"
        )));
    }
    page.deliveries.iter().try_for_each(check_webhook_delivery)
}

/// Checks a `WebhookHandler.delivered` event.
///
/// # Errors
///
/// Returns `invalid_params` for a malformed name.
pub fn check_webhook_delivered(event: &WebhookDelivered) -> Result<()> {
    check_webhook_name(&event.name)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::missing_panics_doc)]
mod tests {
    use super::*;

    fn delivery() -> WebhookDelivery {
        WebhookDelivery {
            lease_id: "lease_1".into(),
            received_at_unix_ms: 1,
            attempt: 1,
            headers: vec![WebhookHeader {
                name: "content-type".into(),
                value: "application/json".into(),
            }],
            body: b"{}".to_vec(),
        }
    }

    #[test]
    fn names_follow_the_manifest_rule() {
        assert!(is_valid_webhook_name("events"));
        assert!(is_valid_webhook_name("b2-events"));
        assert!(!is_valid_webhook_name(""));
        assert!(!is_valid_webhook_name("-x"));
        assert!(!is_valid_webhook_name("Events"));
        assert!(!is_valid_webhook_name(&"a".repeat(33)));
    }

    #[test]
    fn pull_resolves_the_default_visibility() {
        let pull = check_webhook_pull(&WebhookPullRequest {
            name: "events".into(),
            batch_size: 10,
            visibility_timeout_ms: 0,
        })
        .expect("valid");
        assert_eq!(pull.visibility_ms, DEFAULT_WEBHOOK_VISIBILITY_MS);
        for (batch, vis) in [
            (0, 0),
            (MAX_WEBHOOK_PULL_BATCH + 1, 0),
            (1, MAX_WEBHOOK_VISIBILITY_MS + 1),
        ] {
            assert!(check_webhook_pull(&WebhookPullRequest {
                name: "events".into(),
                batch_size: batch,
                visibility_timeout_ms: vis,
            })
            .is_err());
        }
    }

    #[test]
    fn ack_refuses_overlap_and_bad_leases() {
        let ok = WebhookAckRequest {
            name: "events".into(),
            acks: vec!["a".into()],
            retries: vec!["b".into()],
        };
        assert!(check_webhook_ack(&ok).is_ok());
        let overlap = WebhookAckRequest {
            retries: vec!["a".into()],
            ..ok.clone()
        };
        assert!(check_webhook_ack(&overlap).is_err());
        let bad = WebhookAckRequest {
            acks: vec!["a b".into()],
            ..ok
        };
        assert!(check_webhook_ack(&bad).is_err());
    }

    #[test]
    fn deliveries_are_bounded() {
        assert!(check_webhook_delivery(&delivery()).is_ok());
        let mut big = delivery();
        big.body = vec![0; MAX_WEBHOOK_BODY_BYTES as usize + 1];
        assert!(check_webhook_delivery(&big).is_err());
        let mut ctl = delivery();
        ctl.headers[0].value = "a\r\nb".into();
        assert!(check_webhook_delivery(&ctl).is_err());
        let mut upper = delivery();
        upper.headers[0].name = "Content-Type".into();
        assert!(check_webhook_delivery(&upper).is_err());
        let page = WebhookPullPage {
            deliveries: vec![delivery(), delivery()],
            missed: false,
        };
        assert!(check_webhook_page(&page, 1).is_err());
        assert!(check_webhook_page(&page, 2).is_ok());
    }

    #[test]
    fn responses_cannot_redirect_or_carry_active_content() {
        let response = |status: u16, content_type: Option<&str>, body: &[u8]| WebhookResponse {
            status,
            content_type: content_type.map(str::to_string),
            body: body.to_vec(),
        };
        for ok in [
            response(200, Some("application/json"), b"{}"),
            response(401, Some("text/plain; charset=utf-8"), b"no"),
            response(202, None, b""),
            response(204, Some(""), b""),
            response(599, Some("Application/XML;charset=UTF-8"), b"<a/>"),
        ] {
            assert!(check_webhook_response(&ok).is_ok(), "{ok:?}");
        }
        for bad in [
            response(101, None, b""),
            response(302, None, b""),
            response(600, None, b""),
            response(204, Some("text/plain"), b"x"),
            response(200, None, b"x"),
            response(200, Some("text/html"), b"x"),
            response(200, Some("image/svg+xml"), b"x"),
            response(200, Some("text/plain; charset=utf-7"), b"x"),
            response(200, Some("text/plain\r\nset-cookie: a=b"), b"x"),
        ] {
            assert!(check_webhook_response(&bad).is_err(), "{bad:?}");
        }
        let big = response(
            200,
            Some("text/plain"),
            &vec![0; MAX_WEBHOOK_RESPONSE_BYTES as usize + 1],
        );
        assert!(check_webhook_response(&big).is_err());
    }
}
