//! Sans-IO checks for the `ORIGIN` binding and the `ingress` entrypoint.
//!
//! A relay `ingress` plugin hands the host the head of every public request it
//! carries ([`OriginRequest`]) and, when it starts, the public origin it serves
//! ([`IngressStarted`]). Both come from a guest, so the host checks them here
//! before anything reaches the router or the database; the host checks the
//! response head it sends back the same way. Keeping the rules over plain
//! values lets the fuzz target and the unit tests drive the code the host runs.

use std::net::IpAddr;

use crate::generated::{IngressStarted, OriginHeader, OriginRefusal, OriginRequest};
use crate::limits::{
    MAX_INGRESS_ORIGIN_BYTES, MAX_ORIGIN_HEADERS, MAX_ORIGIN_HEADER_BYTES,
    MAX_ORIGIN_REFUSAL_BODY_BYTES, MAX_ORIGIN_TARGET_BYTES,
};
use crate::sockets::is_token;
use crate::{PluginError, Result};

/// Longest request method, in bytes.
pub const MAX_ORIGIN_METHOD_BYTES: usize = 32;

/// Header fields that describe the connection rather than the request, or
/// that the host sets itself. Refused in either direction, compared
/// case-insensitively.
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Request header fields the host drops instead of passing on: the
/// authority is the library's own, and the client address comes from
/// [`OriginRequest::client_address`], never from a header.
const IGNORED_REQUEST_HEADERS: &[&str] = &[
    "host",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
];

/// A checked [`OriginRequest`]: what the host dispatches into the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedOriginRequest {
    /// Request method, an HTTP token, as sent.
    pub method: String,
    /// Path and query in origin form.
    pub target: String,
    /// Header fields in order, without the ignored ones.
    pub headers: Vec<OriginHeader>,
    /// The client's IP address, when the provider reported one.
    pub client: Option<IpAddr>,
}

/// The public origin an ingress plugin serves: `https://` and a lowercase
/// DNS host name, nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IngressOrigin(String);

impl IngressOrigin {
    /// The origin as text, `https://<host>`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The host name, without the scheme.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.0["https://".len()..]
    }
}

impl std::fmt::Display for IngressOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// True for a header field value: visible ASCII, spaces and tabs.
pub(crate) fn is_field_value(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b == b'\t' || (0x20..0x7f).contains(&b))
}

/// True when `name` is one of `list`, ignoring ASCII case.
pub(crate) fn named(name: &str, list: &[&str]) -> bool {
    list.iter().any(|entry| entry.eq_ignore_ascii_case(name))
}

/// Checks a header list against the count, size and syntax rules.
///
/// # Arguments
///
/// * `headers` - The fields, in order.
/// * `side` - `"request"` or `"response"`, for the error message.
///
/// # Errors
///
/// [`PluginError::invalid_params`] naming the first rule broken. Values
/// are never echoed: they may carry a credential.
fn check_headers(headers: &[OriginHeader], side: &str) -> Result<()> {
    if headers.len() > MAX_ORIGIN_HEADERS as usize {
        return Err(PluginError::invalid_params(format!(
            "{} {side} headers exceed {MAX_ORIGIN_HEADERS}",
            headers.len()
        )));
    }
    let mut total = 0usize;
    for header in headers {
        total = total
            .saturating_add(header.name.len())
            .saturating_add(header.value.len());
        if total > MAX_ORIGIN_HEADER_BYTES as usize {
            return Err(PluginError::invalid_params(format!(
                "{side} headers exceed {MAX_ORIGIN_HEADER_BYTES} bytes"
            )));
        }
        if !is_token(&header.name) {
            return Err(PluginError::invalid_params(format!(
                "a {side} header name is not an HTTP token"
            )));
        }
        if named(&header.name, HOP_BY_HOP) {
            return Err(PluginError::invalid_params(format!(
                "{side} header `{}` describes the connection",
                header.name.to_ascii_lowercase()
            )));
        }
        if !is_field_value(&header.value) {
            return Err(PluginError::invalid_params(format!(
                "{side} header `{}` has a value with control or non-ASCII bytes",
                header.name.to_ascii_lowercase()
            )));
        }
    }
    Ok(())
}

/// True for an origin-form request target: `/`, then visible ASCII with no
/// fragment.
pub(crate) fn is_origin_form(target: &str) -> bool {
    target.starts_with('/')
        && !target.starts_with("//")
        && target
            .bytes()
            .all(|b| (0x21..0x7f).contains(&b) && b != b'#')
}

/// Checks the head of one public request a relay plugin carries and keeps
/// what the host passes on.
///
/// # Arguments
///
/// * `request` - The head as the guest sent it.
///
/// # Returns
///
/// The method, target and client address as checked, and the headers
/// without `host` and forwarding fields.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the method is not a token, the
/// target is not origin form or too long, a header breaks a rule, or the
/// client address is not an IP address.
pub fn check_origin_request(request: &OriginRequest) -> Result<CheckedOriginRequest> {
    if request.method.len() > MAX_ORIGIN_METHOD_BYTES || !is_token(&request.method) {
        return Err(PluginError::invalid_params(
            "the request method is not an HTTP token",
        ));
    }
    if request.target.len() > MAX_ORIGIN_TARGET_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "the request target exceeds {MAX_ORIGIN_TARGET_BYTES} bytes"
        )));
    }
    if !is_origin_form(&request.target) {
        return Err(PluginError::invalid_params(
            "the request target is not a path and query",
        ));
    }
    check_headers(&request.headers, "request")?;
    let client =
        match request.client_address.as_deref() {
            None | Some("") => None,
            Some(text) => Some(text.parse::<IpAddr>().map_err(|_| {
                PluginError::invalid_params("the client address is not an IP address")
            })?),
        };
    let headers = request
        .headers
        .iter()
        .filter(|header| !named(&header.name, IGNORED_REQUEST_HEADERS))
        .cloned()
        .collect();
    Ok(CheckedOriginRequest {
        method: request.method.clone(),
        target: request.target.clone(),
        headers,
        client,
    })
}

/// WebSocket handshake fields the host writes itself on an
/// `Origin.connect`, so the guest's copies are dropped. The requested
/// subprotocols (`sec-websocket-protocol`) pass through.
const HANDSHAKE_REQUEST_HEADERS: &[&str] = &[
    "sec-websocket-key",
    "sec-websocket-version",
    "sec-websocket-extensions",
    "sec-websocket-accept",
];

/// Checks the head of one WebSocket upgrade a relay plugin carries
/// (`Origin.connect`) and keeps what the host passes on.
///
/// The guest sends the request without its connection fields (`upgrade`
/// and `connection` are hop-by-hop and refused as on `Origin.fetch`); the
/// host makes its own handshake to the library.
///
/// # Arguments
///
/// * `request` - The head as the guest sent it.
///
/// # Returns
///
/// The request as [`check_origin_request`] keeps it, without the
/// handshake fields the host writes itself.
///
/// # Errors
///
/// [`PluginError::invalid_params`] for anything [`check_origin_request`]
/// refuses, and for a method other than `GET`.
pub fn check_origin_connect(request: &OriginRequest) -> Result<CheckedOriginRequest> {
    let mut checked = check_origin_request(request)?;
    if checked.method != "GET" {
        return Err(PluginError::invalid_params(
            "a WebSocket upgrade must be a GET",
        ));
    }
    checked
        .headers
        .retain(|header| !named(&header.name, HANDSHAKE_REQUEST_HEADERS));
    Ok(checked)
}

/// Checks the library's answer to an upgrade it did not accept before it
/// goes back to a relay plugin.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the status is outside 200 to 599,
/// a header breaks a rule, or the body exceeds
/// [`MAX_ORIGIN_REFUSAL_BODY_BYTES`].
pub fn check_origin_refusal(refusal: &OriginRefusal) -> Result<()> {
    if !(200..=599).contains(&refusal.status) {
        return Err(PluginError::invalid_params(format!(
            "refusal status {} is not a final HTTP status",
            refusal.status
        )));
    }
    if refusal.body.len() > MAX_ORIGIN_REFUSAL_BODY_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "refusal body exceeds {MAX_ORIGIN_REFUSAL_BODY_BYTES} bytes"
        )));
    }
    check_headers(&refusal.headers, "response")
}

/// Checks the head of a response the host sends back to a relay plugin.
///
/// # Errors
///
/// [`PluginError::invalid_params`] when the status is outside 100 to 599
/// or a header breaks a rule.
pub fn check_origin_response(status: u16, headers: &[OriginHeader]) -> Result<()> {
    if !(100..=599).contains(&status) {
        return Err(PluginError::invalid_params(format!(
            "response status {status} is not an HTTP status"
        )));
    }
    check_headers(headers, "response")
}

/// True for one DNS label: 1 to 63 lowercase letters, digits and hyphens,
/// neither starting nor ending with a hyphen.
fn is_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parses the public origin an ingress plugin reports from `start`.
///
/// # Arguments
///
/// * `started` - The plugin's answer.
///
/// # Returns
///
/// The origin, `https://` and a lowercase host name of at least two labels,
/// at most `maxIngressOriginBytes`; the top label starts with a letter, so
/// nothing a URL parser reads as an IP address passes.
///
/// # Errors
///
/// [`PluginError::invalid_params`] for any other scheme, a port, path,
/// query, user info, trailing dot or slash, uppercase, or a host that is not
/// a DNS name.
pub fn parse_ingress_origin(started: &IngressStarted) -> Result<IngressOrigin> {
    let refuse = || {
        PluginError::invalid_params(
            "the ingress origin must be https:// and a lowercase host name, nothing else",
        )
    };
    let host = started.origin.strip_prefix("https://").ok_or_else(refuse)?;
    if host.len() > MAX_INGRESS_ORIGIN_BYTES as usize {
        return Err(refuse());
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|label| is_label(label)) {
        return Err(refuse());
    }
    // A top label that starts with a digit could read as an IPv4 address
    // (`10.0.0.1`, `a.0x7f`) to a URL parser; top-level domains start with
    // a letter.
    if !labels
        .last()
        .is_some_and(|top| top.starts_with(|c: char| c.is_ascii_lowercase()))
    {
        return Err(refuse());
    }
    Ok(IngressOrigin(started.origin.clone()))
}

/// The head of the library's response to one origin request, as the
/// isolate bridge frames it ([`encode_origin_frame`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OriginResponseHead {
    /// HTTP status code, 100 to 599.
    pub status: u16,
    /// Response header fields in order.
    pub headers: Vec<OriginHeader>,
}

/// Bytes of the length prefix in front of a framed head.
pub const ORIGIN_FRAME_PREFIX_BYTES: usize = 4;

/// Largest framed head on the isolate bridge's origin route: the JSON of a
/// head at its limits, with room for escaping every header byte and the
/// target.
pub const MAX_ORIGIN_FRAME_HEAD_BYTES: usize =
    2 * (MAX_ORIGIN_HEADER_BYTES as usize + MAX_ORIGIN_TARGET_BYTES as usize) + 16 * 1024;

/// Frames `head` for the isolate bridge: a 4-byte big-endian length, then
/// the head as JSON. The body follows the frame on the same stream.
///
/// # Errors
///
/// `internal` when the head does not encode or is larger than
/// [`MAX_ORIGIN_FRAME_HEAD_BYTES`].
pub fn encode_origin_frame<T: serde::Serialize>(head: &T) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(head)
        .map_err(|err| PluginError::internal(format!("origin head did not encode: {err}")))?;
    if json.len() > MAX_ORIGIN_FRAME_HEAD_BYTES {
        return Err(PluginError::internal("origin head is too large to frame"));
    }
    let len = u32::try_from(json.len())
        .map_err(|_| PluginError::internal("origin head is too large to frame"))?;
    let mut out = Vec::with_capacity(ORIGIN_FRAME_PREFIX_BYTES + json.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&json);
    Ok(out)
}

/// Splits a framed head off the front of `buf`.
///
/// # Returns
///
/// `Ok(None)` while `buf` holds less than the whole frame; otherwise the
/// head's JSON and the bytes after it (the start of the body).
///
/// # Errors
///
/// `invalid_params` when the declared length exceeds
/// [`MAX_ORIGIN_FRAME_HEAD_BYTES`], so a guest cannot make the host buffer
/// without bound.
pub fn split_origin_frame(buf: &[u8]) -> Result<Option<(&[u8], &[u8])>> {
    let Some(prefix) = buf.get(..ORIGIN_FRAME_PREFIX_BYTES) else {
        return Ok(None);
    };
    let mut len_bytes = [0u8; ORIGIN_FRAME_PREFIX_BYTES];
    len_bytes.copy_from_slice(prefix);
    let len = usize::try_from(u32::from_be_bytes(len_bytes))
        .map_err(|_| PluginError::invalid_params("origin head length does not fit"))?;
    if len > MAX_ORIGIN_FRAME_HEAD_BYTES {
        return Err(PluginError::invalid_params(format!(
            "origin head of {len} bytes exceeds {MAX_ORIGIN_FRAME_HEAD_BYTES}"
        )));
    }
    let end = ORIGIN_FRAME_PREFIX_BYTES + len;
    if buf.len() < end {
        return Ok(None);
    }
    Ok(Some((&buf[ORIGIN_FRAME_PREFIX_BYTES..end], &buf[end..])))
}

/// Decodes and checks a framed request head from an isolate.
///
/// # Errors
///
/// `invalid_params` when the JSON is not an [`OriginRequest`] or the head
/// fails [`check_origin_request`].
pub fn decode_origin_request_frame(json: &[u8]) -> Result<CheckedOriginRequest> {
    let request: OriginRequest = serde_json::from_slice(json)
        .map_err(|_| PluginError::invalid_params("origin request head is not valid JSON"))?;
    check_origin_request(&request)
}

/// The body of a `POST /origin/connect` on the isolate bridge: one
/// `env.ORIGIN.connect` call.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OriginConnectBody {
    /// The upgrade request's head.
    pub request: OriginRequest,
    /// The socket's initial attachment, base64 on the wire.
    #[serde(default, with = "crate::json_bytes::b64")]
    pub attachment: Vec<u8>,
}

/// Largest `POST /origin/connect` body the isolate bridge reads: a head at
/// its framed limit and an attachment at its limit in base64.
pub const MAX_ORIGIN_CONNECT_BODY_BYTES: usize =
    MAX_ORIGIN_FRAME_HEAD_BYTES + 2 * crate::limits::MAX_SOCKET_ATTACHMENT_BYTES as usize + 1024;

/// Decodes and checks a `POST /origin/connect` body from an isolate.
///
/// # Returns
///
/// The head as [`check_origin_connect`] keeps it, and the attachment.
///
/// # Errors
///
/// `invalid_params` when the JSON is not an [`OriginConnectBody`], the head
/// fails [`check_origin_connect`], or the attachment exceeds
/// `maxSocketAttachmentBytes`.
pub fn decode_origin_connect_body(json: &[u8]) -> Result<(CheckedOriginRequest, Vec<u8>)> {
    if json.len() > MAX_ORIGIN_CONNECT_BODY_BYTES {
        return Err(PluginError::invalid_params(format!(
            "origin connect body exceeds {MAX_ORIGIN_CONNECT_BODY_BYTES} bytes"
        )));
    }
    let body: OriginConnectBody = serde_json::from_slice(json)
        .map_err(|_| PluginError::invalid_params("origin connect body is not valid JSON"))?;
    let checked = check_origin_connect(&body.request)?;
    if body.attachment.len() > crate::limits::MAX_SOCKET_ATTACHMENT_BYTES as usize {
        return Err(PluginError::invalid_params(format!(
            "the attachment exceeds {} bytes",
            crate::limits::MAX_SOCKET_ATTACHMENT_BYTES
        )));
    }
    Ok((checked, body.attachment))
}

/// Decodes and checks a framed response head (the isolate side reads these;
/// the host only writes them, so this is for tests and fuzzing).
///
/// # Errors
///
/// `invalid_params` when the JSON is not a head or fails
/// [`check_origin_response`].
pub fn decode_origin_response_frame(json: &[u8]) -> Result<OriginResponseHead> {
    let head: OriginResponseHead = serde_json::from_slice(json)
        .map_err(|_| PluginError::invalid_params("origin response head is not valid JSON"))?;
    check_origin_response(head.status, &head.headers)?;
    Ok(head)
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
#[path = "origin_tests.rs"]
mod tests;
