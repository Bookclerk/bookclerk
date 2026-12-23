//! `[[webhooks]]`: inbound HTTP endpoints the host serves for a plugin.
//!
//! The host serves each declared webhook at a secret per-instance URL under
//! the library's public origin, outside operator auth. Before anything else
//! happens it enforces the row's body cap, rate limit and signature rule. A
//! verified request is stored and answered at once, and the plugin reads
//! stored deliveries through its `WEBHOOKS` binding (see
//! `docs/adr/storage-destinations.md`, decision 6). A row with
//! `respond = true` is for senders that read the answer: the host stores
//! nothing, starts the plugin when it sleeps, and returns what its
//! `webhookHandler` answers.
//!
//! Every limit has a hard ceiling here, and the signature rule is required:
//! a plugin that takes unsigned requests says `scheme = "none"`.

use bookclerk_plugin_abi::SettingKind;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The binding name a plugin with `[[webhooks]]` receives; fixed, so no
/// other binding may take it.
pub const WEBHOOKS_BINDING: &str = "WEBHOOKS";

/// Most `[[webhooks]]` rows one plugin may declare.
pub const MAX_WEBHOOKS: usize = 8;

/// Longest webhook name in bytes.
pub const MAX_WEBHOOK_NAME_LEN: usize = bookclerk_plugin_abi::MAX_WEBHOOK_NAME_BYTES as usize;

/// Default body cap in bytes (64 KiB).
pub const DEFAULT_WEBHOOK_MAX_BODY_BYTES: u32 = 64 * 1024;

/// Largest body cap a row may declare, in bytes (1 MiB).
pub const MAX_WEBHOOK_BODY_BYTES: u32 = bookclerk_plugin_abi::MAX_WEBHOOK_BODY_BYTES;

/// Default request rate per minute for one instance's webhook.
pub const DEFAULT_WEBHOOK_RATE_PER_MINUTE: u32 = 60;

/// Highest request rate per minute a row may declare.
pub const MAX_WEBHOOK_RATE_PER_MINUTE: u32 = 600;

/// Default time a stored delivery waits for the plugin, in seconds (1 day).
pub const DEFAULT_WEBHOOK_RETENTION_SECS: u32 = 86_400;

/// Longest time a stored delivery may wait, in seconds (7 days).
pub const MAX_WEBHOOK_RETENTION_SECS: u32 = 7 * 86_400;

/// Default time a `respond` row gives its plugin to answer, in milliseconds,
/// counting the start of a sleeping plugin.
pub const DEFAULT_WEBHOOK_RESPONSE_MS: u32 = 2_500;

/// Shortest time a `respond` row may give its plugin, in milliseconds.
pub const MIN_WEBHOOK_RESPONSE_MS: u32 = 100;

/// Longest time a `respond` row may give its plugin, in milliseconds.
pub const MAX_WEBHOOK_RESPONSE_MS: u32 = bookclerk_plugin_abi::MAX_WEBHOOK_RESPONSE_MS;

/// Default distance a signed timestamp may be from the host's clock, in
/// seconds (5 minutes).
pub const DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS: u32 = 300;

/// Largest distance a rule may allow a signed timestamp, in seconds (1
/// hour).
pub const MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS: u32 = 3_600;

/// Most request headers a row may keep with each delivery.
pub const MAX_WEBHOOK_HEADERS: usize = bookclerk_plugin_abi::MAX_WEBHOOK_HEADERS as usize;

/// Longest header name a row may name, in bytes.
pub const MAX_WEBHOOK_HEADER_NAME_LEN: usize =
    bookclerk_plugin_abi::webhooks::MAX_WEBHOOK_HEADER_NAME_BYTES;

/// Longest signature prefix, in bytes.
pub const MAX_WEBHOOK_SIGNATURE_PREFIX_LEN: usize = 16;

/// Headers a row may never keep: they carry credentials or describe the
/// hop rather than the request.
const FORBIDDEN_HEADERS: &[&str] = &[
    "authorization",
    "connection",
    "cookie",
    "forwarded",
    "host",
    "keep-alive",
    "proxy-authorization",
    "set-cookie",
    "transfer-encoding",
    "upgrade",
    "x-forwarded-for",
    "x-real-ip",
];

/// One `[[webhooks]]` row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WebhookManifest {
    /// URL path segment and the name the binding uses
    /// (`[a-z0-9][a-z0-9-]*`, at most [`MAX_WEBHOOK_NAME_LEN`] bytes),
    /// unique within the plugin.
    pub name: String,
    /// Largest body the host accepts, in bytes (default
    /// [`DEFAULT_WEBHOOK_MAX_BODY_BYTES`], at most
    /// [`MAX_WEBHOOK_BODY_BYTES`]); a larger one is refused with 413.
    #[serde(
        default = "default_max_body_bytes",
        skip_serializing_if = "is_default_max_body_bytes"
    )]
    pub max_body_bytes: u32,
    /// Requests per minute the host accepts for one instance (default
    /// [`DEFAULT_WEBHOOK_RATE_PER_MINUTE`], at most
    /// [`MAX_WEBHOOK_RATE_PER_MINUTE`]); more are refused with 429.
    #[serde(
        default = "default_rate_per_minute",
        skip_serializing_if = "is_default_rate_per_minute"
    )]
    pub rate_per_minute: u32,
    /// Seconds a stored delivery waits for the plugin before it is dropped
    /// and counted as missed (default [`DEFAULT_WEBHOOK_RETENTION_SECS`], at
    /// most [`MAX_WEBHOOK_RETENTION_SECS`]).
    #[serde(
        default = "default_retention_secs",
        skip_serializing_if = "is_default_retention_secs"
    )]
    pub retention_secs: u32,
    /// Lowercase request header names kept with each delivery, besides
    /// `content-type`, which is always kept. Credential and hop headers are
    /// refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<String>,
    /// Whether the sender gets the plugin's own answer: the host stores
    /// nothing, starts the plugin when it sleeps, and returns what
    /// `webhookHandler.respond` answers. Needs a signature rule, so only
    /// verified requests start the plugin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub respond: bool,
    /// Milliseconds a `respond` row's plugin has to answer, its start
    /// included, before the sender gets 504 (default
    /// [`DEFAULT_WEBHOOK_RESPONSE_MS`], from [`MIN_WEBHOOK_RESPONSE_MS`] to
    /// [`MAX_WEBHOOK_RESPONSE_MS`]).
    #[serde(
        default = "default_response_timeout_ms",
        skip_serializing_if = "is_default_response_timeout_ms"
    )]
    pub response_timeout_ms: u32,
    /// The check the host runs before storing or answering a request.
    pub signature: WebhookSignature,
}

/// How the host checks that a request came from the sender.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "scheme", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WebhookSignature {
    /// No check: every request within the caps is stored. The plugin must
    /// treat deliveries as untrusted hints.
    None,
    /// HMAC-SHA256 of the raw body under a sealed plugin setting, carried in
    /// one header as `<prefix><digest>`.
    HmacSha256(HmacSignature),
    /// Ed25519 signature of the raw body, or of a timestamp header followed
    /// by the raw body, under a public key kept in a plugin setting.
    Ed25519(Ed25519Signature),
}

/// An HMAC-SHA256 signature rule.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HmacSignature {
    /// Lowercase header that carries the signature.
    pub header: String,
    /// Text before the digest in the header value (for example `v1=`);
    /// empty when the value is the digest alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    /// How the digest is written.
    #[serde(default)]
    pub encoding: SignatureEncoding,
    /// Key of a `type = "secret"` `[[settings]]` entry holding the shared
    /// key. The host reads it; the plugin never needs it.
    pub secret_setting: String,
}

/// An Ed25519 signature rule.
///
/// The signed message is the value of `timestamp_header`, when the rule
/// names one, followed directly by the raw body.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Ed25519Signature {
    /// Lowercase header that carries the signature.
    pub header: String,
    /// Text before the signature in the header value; empty when the value
    /// is the signature alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    /// How the signature is written.
    #[serde(default)]
    pub encoding: SignatureEncoding,
    /// Lowercase header whose value, a decimal Unix time in seconds, is
    /// signed ahead of the body. Without one only the body is signed and a
    /// captured request can be sent again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_header: Option<String>,
    /// Seconds the signed timestamp may be from the host's clock, either
    /// way (default [`DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS`], at most
    /// [`MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS`]).
    #[serde(
        default = "default_timestamp_tolerance_secs",
        skip_serializing_if = "is_default_timestamp_tolerance_secs"
    )]
    pub timestamp_tolerance_secs: u32,
    /// Key of a `type = "string"` `[[settings]]` entry holding the sender's
    /// 32-byte public key, as 64 hex digits or standard base64.
    pub public_key_setting: String,
}

/// How a signature digest is written in its header.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SignatureEncoding {
    /// Lowercase or uppercase hexadecimal.
    #[default]
    Hex,
    /// Standard base64 with padding.
    Base64,
}

/// Serde default for [`WebhookManifest::max_body_bytes`].
fn default_max_body_bytes() -> u32 {
    DEFAULT_WEBHOOK_MAX_BODY_BYTES
}

/// Serde skip check for [`WebhookManifest::max_body_bytes`].
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
fn is_default_max_body_bytes(value: &u32) -> bool {
    *value == DEFAULT_WEBHOOK_MAX_BODY_BYTES
}

/// Serde default for [`WebhookManifest::rate_per_minute`].
fn default_rate_per_minute() -> u32 {
    DEFAULT_WEBHOOK_RATE_PER_MINUTE
}

/// Serde skip check for [`WebhookManifest::rate_per_minute`].
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
fn is_default_rate_per_minute(value: &u32) -> bool {
    *value == DEFAULT_WEBHOOK_RATE_PER_MINUTE
}

/// Serde default for [`WebhookManifest::retention_secs`].
fn default_retention_secs() -> u32 {
    DEFAULT_WEBHOOK_RETENTION_SECS
}

/// Serde skip check for [`WebhookManifest::retention_secs`].
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
fn is_default_retention_secs(value: &u32) -> bool {
    *value == DEFAULT_WEBHOOK_RETENTION_SECS
}

/// Serde default for [`WebhookManifest::response_timeout_ms`].
fn default_response_timeout_ms() -> u32 {
    DEFAULT_WEBHOOK_RESPONSE_MS
}

/// Serde skip check for [`WebhookManifest::response_timeout_ms`].
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
fn is_default_response_timeout_ms(value: &u32) -> bool {
    *value == DEFAULT_WEBHOOK_RESPONSE_MS
}

/// Serde default for [`Ed25519Signature::timestamp_tolerance_secs`].
fn default_timestamp_tolerance_secs() -> u32 {
    DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS
}

/// Serde skip check for [`Ed25519Signature::timestamp_tolerance_secs`].
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
fn is_default_timestamp_tolerance_secs(value: &u32) -> bool {
    *value == DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS
}

pub use bookclerk_plugin_abi::webhooks::{
    is_valid_webhook_header_name as is_valid_header_name, is_valid_webhook_name,
};

/// Checks every `[[webhooks]]` row.
///
/// # Arguments
///
/// * `rows` - the declared webhooks.
/// * `setting_kind` - the type of the `[[settings]]` entry with a key, or
///   `None` when there is none.
///
/// # Errors
///
/// Names the first row with a bad name, an out-of-range limit, a header the
/// host cannot keep, a `respond` row without a signature rule, or a
/// signature rule that does not resolve.
pub fn validate_webhooks(
    rows: &[WebhookManifest],
    setting_kind: impl Fn(&str) -> Option<SettingKind>,
) -> Result<()> {
    if rows.len() > MAX_WEBHOOKS {
        return Err(Error::message(format!(
            "plugin.toml: at most {MAX_WEBHOOKS} [[webhooks]] rows"
        )));
    }
    let mut names = std::collections::BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        if !is_valid_webhook_name(&row.name) {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{i}].name must be `[a-z0-9][a-z0-9-]*` and at most \
                 {MAX_WEBHOOK_NAME_LEN} chars"
            )));
        }
        if !names.insert(row.name.as_str()) {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{i}].name repeats an earlier row"
            )));
        }
        if row.max_body_bytes == 0 || row.max_body_bytes > MAX_WEBHOOK_BODY_BYTES {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{i}].max_body_bytes must be 1..={MAX_WEBHOOK_BODY_BYTES}"
            )));
        }
        if row.rate_per_minute == 0 || row.rate_per_minute > MAX_WEBHOOK_RATE_PER_MINUTE {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{i}].rate_per_minute must be \
                 1..={MAX_WEBHOOK_RATE_PER_MINUTE}"
            )));
        }
        if row.retention_secs < 60 || row.retention_secs > MAX_WEBHOOK_RETENTION_SECS {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{i}].retention_secs must be \
                 60..={MAX_WEBHOOK_RETENTION_SECS}"
            )));
        }
        validate_headers(i, &row.headers)?;
        validate_response(i, row)?;
        match &row.signature {
            WebhookSignature::None => {}
            WebhookSignature::HmacSha256(rule) => {
                validate_signature_header(i, &rule.header, &rule.prefix)?;
                if setting_kind(&rule.secret_setting) != Some(SettingKind::Secret) {
                    return Err(Error::message(format!(
                        "plugin.toml: webhooks[{i}].signature.secret_setting must name a \
                         `type = \"secret\"` entry in [[settings]]"
                    )));
                }
            }
            WebhookSignature::Ed25519(rule) => {
                validate_ed25519(i, rule)?;
                if setting_kind(&rule.public_key_setting) != Some(SettingKind::String) {
                    return Err(Error::message(format!(
                        "plugin.toml: webhooks[{i}].signature.public_key_setting must name a \
                         `type = \"string\"` entry in [[settings]]"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Checks one row's `respond` fields.
///
/// # Errors
///
/// Names the row when its response time is out of range or set without
/// `respond`, or when a `respond` row takes unsigned requests or sets a
/// retention nothing is stored for.
fn validate_response(row: usize, webhook: &WebhookManifest) -> Result<()> {
    if !(MIN_WEBHOOK_RESPONSE_MS..=MAX_WEBHOOK_RESPONSE_MS).contains(&webhook.response_timeout_ms) {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].response_timeout_ms must be \
             {MIN_WEBHOOK_RESPONSE_MS}..={MAX_WEBHOOK_RESPONSE_MS}"
        )));
    }
    if !webhook.respond {
        if webhook.response_timeout_ms != DEFAULT_WEBHOOK_RESPONSE_MS {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{row}].response_timeout_ms needs `respond = true`"
            )));
        }
        return Ok(());
    }
    if webhook.signature == WebhookSignature::None {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].respond needs a signature scheme other than `none`"
        )));
    }
    if webhook.retention_secs != DEFAULT_WEBHOOK_RETENTION_SECS {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].retention_secs has no effect with `respond = true`"
        )));
    }
    Ok(())
}

/// Checks the header a signature arrives in and the text before it.
///
/// # Errors
///
/// Names the row when the host may not read the header or the prefix is too
/// long or not visible ASCII.
fn validate_signature_header(row: usize, header: &str, prefix: &str) -> Result<()> {
    if !is_valid_header_name(header) || FORBIDDEN_HEADERS.contains(&header) {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].signature.header must be a lowercase header name \
             the host may read"
        )));
    }
    if prefix.len() > MAX_WEBHOOK_SIGNATURE_PREFIX_LEN
        || !prefix.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].signature.prefix must be at most \
             {MAX_WEBHOOK_SIGNATURE_PREFIX_LEN} visible ASCII characters"
        )));
    }
    Ok(())
}

/// Checks an Ed25519 rule apart from the setting it names.
///
/// # Errors
///
/// Names the row when a header is one the host may not read, the timestamp
/// header is the signature header, or the tolerance is out of range or set
/// without a timestamp header.
fn validate_ed25519(row: usize, rule: &Ed25519Signature) -> Result<()> {
    validate_signature_header(row, &rule.header, &rule.prefix)?;
    if let Some(header) = &rule.timestamp_header {
        if !is_valid_header_name(header)
            || FORBIDDEN_HEADERS.contains(&header.as_str())
            || *header == rule.header
        {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{row}].signature.timestamp_header must be another \
                 lowercase header name the host may read"
            )));
        }
    }
    let tolerance = rule.timestamp_tolerance_secs;
    if tolerance == 0 || tolerance > MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].signature.timestamp_tolerance_secs must be \
             1..={MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS}"
        )));
    }
    if rule.timestamp_header.is_none() && tolerance != DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].signature.timestamp_tolerance_secs needs a \
             `timestamp_header`"
        )));
    }
    Ok(())
}

/// Checks one row's kept headers.
///
/// # Errors
///
/// Names the row when a header is malformed, repeated, forbidden or one too
/// many.
fn validate_headers(row: usize, headers: &[String]) -> Result<()> {
    if headers.len() > MAX_WEBHOOK_HEADERS {
        return Err(Error::message(format!(
            "plugin.toml: webhooks[{row}].headers lists more than {MAX_WEBHOOK_HEADERS} names"
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for header in headers {
        if !is_valid_header_name(header) {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{row}].headers entries must be lowercase header names"
            )));
        }
        if FORBIDDEN_HEADERS.contains(&header.as_str()) {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{row}].headers may not keep `{header}`"
            )));
        }
        if !seen.insert(header.as_str()) {
            return Err(Error::message(format!(
                "plugin.toml: webhooks[{row}].headers repeats `{header}`"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]
mod tests {
    use super::*;

    fn parse(text: &str) -> std::result::Result<Vec<WebhookManifest>, String> {
        #[derive(Deserialize)]
        struct Doc {
            webhooks: Vec<WebhookManifest>,
        }
        toml::from_str::<Doc>(text)
            .map(|d| d.webhooks)
            .map_err(|e| e.to_string())
    }

    fn secret(key: &str) -> Option<SettingKind> {
        match key {
            "webhook_secret" => Some(SettingKind::Secret),
            "public_key" => Some(SettingKind::String),
            _ => None,
        }
    }

    const ANSWERED: &str = r#"
[[webhooks]]
name = "calls"
respond = true
response_timeout_ms = 2000
[webhooks.signature]
scheme = "ed25519"
header = "x-signature"
timestamp_header = "x-timestamp"
public_key_setting = "public_key"
"#;

    #[test]
    fn an_answered_ed25519_row_parses_and_round_trips() {
        let rows = parse(ANSWERED).expect("parse");
        validate_webhooks(&rows, secret).expect("valid");
        assert!(rows[0].respond);
        assert_eq!(rows[0].response_timeout_ms, 2_000);
        let WebhookSignature::Ed25519(rule) = &rows[0].signature else {
            panic!("ed25519 rule");
        };
        assert_eq!(rule.encoding, SignatureEncoding::Hex);
        assert_eq!(rule.timestamp_header.as_deref(), Some("x-timestamp"));
        assert_eq!(
            rule.timestamp_tolerance_secs,
            DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS
        );
        let json = serde_json::to_string(&rows[0]).expect("json");
        assert_eq!(
            serde_json::from_str::<WebhookManifest>(&json).expect("back"),
            rows[0]
        );
    }

    #[test]
    fn answered_and_ed25519_rows_are_checked() {
        let bad = |from: &str, to: &str| {
            assert!(ANSWERED.contains(from), "{from}");
            let rows = parse(&ANSWERED.replace(from, to)).expect("parse");
            validate_webhooks(&rows, secret).expect_err(to).to_string()
        };
        let time = "response_timeout_ms = 2000";
        assert!(bad(time, "response_timeout_ms = 99").contains("100..=10000"));
        assert!(bad(time, "response_timeout_ms = 10001").contains("100..=10000"));
        assert!(bad(time, "retention_secs = 60").contains("retention_secs has no effect"));
        assert!(bad("respond = true\n", "").contains("needs `respond = true`"));
        let stamp = "timestamp_header = \"x-timestamp\"";
        assert!(bad(stamp, "timestamp_header = \"x-signature\"").contains("timestamp_header"));
        assert!(bad(stamp, "timestamp_header = \"cookie\"").contains("timestamp_header"));
        assert!(bad(stamp, "timestamp_tolerance_secs = 60").contains("needs a"));
        let with = |secs: u32| format!("{stamp}\ntimestamp_tolerance_secs = {secs}");
        assert!(bad(stamp, &with(0)).contains("1..=3600"));
        assert!(bad(stamp, &with(3601)).contains("1..=3600"));
        assert!(bad("\"public_key\"", "\"webhook_secret\"").contains("public_key_setting"));
        assert!(bad("\"public_key\"", "\"absent\"").contains("public_key_setting"));
        let rows = parse(
            "[[webhooks]]\nname = \"a\"\nrespond = true\nsignature = { scheme = \"none\" }\n",
        )
        .expect("parse");
        assert!(validate_webhooks(&rows, secret)
            .expect_err("unsigned")
            .to_string()
            .contains("respond needs a signature"));
    }

    const B2: &str = r#"
[[webhooks]]
name = "b2-events"
headers = ["x-bz-event-notification-signature"]
[webhooks.signature]
scheme = "hmac-sha256"
header = "x-bz-event-notification-signature"
prefix = "v1="
secret_setting = "webhook_secret"
"#;

    #[test]
    fn a_signed_row_parses_with_defaults() {
        let rows = parse(B2).expect("parse");
        validate_webhooks(&rows, secret).expect("valid");
        let row = &rows[0];
        assert_eq!(row.max_body_bytes, DEFAULT_WEBHOOK_MAX_BODY_BYTES);
        assert_eq!(row.rate_per_minute, DEFAULT_WEBHOOK_RATE_PER_MINUTE);
        assert_eq!(row.retention_secs, DEFAULT_WEBHOOK_RETENTION_SECS);
        let WebhookSignature::HmacSha256(rule) = &row.signature else {
            panic!("hmac rule");
        };
        assert_eq!(rule.encoding, SignatureEncoding::Hex);
        assert_eq!(rule.prefix, "v1=");
    }

    #[test]
    fn the_signature_rule_is_required() {
        let err = parse("[[webhooks]]\nname = \"a\"\n").expect_err("missing signature");
        assert!(err.contains("signature"), "{err}");
        let rows = parse("[[webhooks]]\nname = \"a\"\nsignature = { scheme = \"none\" }\n")
            .expect("none parses");
        validate_webhooks(&rows, secret).expect("none is valid");
    }

    #[test]
    fn limits_and_names_are_checked() {
        let bad = |edit: &str| {
            let text = B2.replace("name = \"b2-events\"", edit);
            let rows = parse(&text).expect("parse");
            validate_webhooks(&rows, secret)
                .expect_err(edit)
                .to_string()
        };
        assert!(bad("name = \"B2\"").contains("name"));
        assert!(bad("name = \"a\"\nmax_body_bytes = 0").contains("max_body_bytes"));
        assert!(bad("name = \"a\"\nmax_body_bytes = 2000000").contains("max_body_bytes"));
        assert!(bad("name = \"a\"\nrate_per_minute = 601").contains("rate_per_minute"));
        assert!(bad("name = \"a\"\nretention_secs = 10").contains("retention_secs"));
        assert!(bad("name = \"a\"\nretention_secs = 700000").contains("retention_secs"));
    }

    #[test]
    fn headers_are_checked() {
        let with_headers = |list: &str| {
            let text = B2.replace(
                "headers = [\"x-bz-event-notification-signature\"]",
                &format!("headers = {list}"),
            );
            let rows = parse(&text).expect("parse");
            validate_webhooks(&rows, secret)
        };
        assert!(with_headers("[\"Authorization\"]").is_err());
        assert!(with_headers("[\"authorization\"]").is_err());
        assert!(with_headers("[\"x-a\", \"x-a\"]").is_err());
        assert!(with_headers("[\"x a\"]").is_err());
        let many: Vec<String> = (0..17).map(|i| format!("\"x-{i}\"")).collect();
        assert!(with_headers(&format!("[{}]", many.join(","))).is_err());
        assert!(with_headers("[\"x-event\", \"user-agent\"]").is_ok());
    }

    #[test]
    fn the_signature_must_resolve() {
        let rows = parse(B2).expect("parse");
        assert!(validate_webhooks(&rows, |_| None).is_err());
        let text = B2.replace(
            "header = \"x-bz-event-notification-signature\"",
            "header = \"cookie\"",
        );
        let rows = parse(&text).expect("parse");
        assert!(validate_webhooks(&rows, secret).is_err());
        let text = B2.replace("prefix = \"v1=\"", "prefix = \"v1 =\"");
        let rows = parse(&text).expect("parse");
        assert!(validate_webhooks(&rows, secret).is_err());
        let text = B2.replace("scheme = \"hmac-sha256\"", "scheme = \"md5\"");
        assert!(parse(&text).is_err());
    }

    #[test]
    fn names_are_unique_and_rows_are_capped() {
        let two = format!("{B2}{B2}");
        let rows = parse(&two).expect("parse");
        assert!(validate_webhooks(&rows, secret).is_err());
        let many: String = (0..9)
            .map(|i| B2.replace("b2-events", &format!("w{i}")))
            .collect();
        let rows = parse(&many).expect("parse");
        assert!(validate_webhooks(&rows, secret).is_err());
    }
}
