//! Secret / sensitive-data redaction for log sinks and diagnostics uploads.
//!
//! Redaction applies to **every** sink (stderr, journald, upload payloads). It is
//! not configurable — secrets must never leave the process in cleartext logs.
//!
//! Strategy (strongest first):
//! 1. **Exact values** registered from config/env/auth (passwords, OAuth tokens, AWS keys)
//! 2. Sensitive **field-name** denylist
//! 3. **Pattern** matching for shapes we know even when not yet registered

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::sync::{Mutex, OnceLock};

use regex::Regex;
use tracing::field::{Field, Visit};

/// Replacement token used wherever a secret or sensitive value is scrubbed.
pub const REDACTED: &str = "[REDACTED]";

/// Minimum length for exact-value registration (avoids wiping short common strings).
const MIN_SECRET_LEN: usize = 6;

/// Process-wide set of registered secret strings (and encoded variants).
fn exact_secrets() -> &'static Mutex<BTreeSet<String>> {
    static CELL: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Register a known secret so it is always scrubbed from logs and diagnostics.
///
/// Call this whenever a passphrase, OAuth token, AWS key, etc. enters process
/// memory. Values shorter than 6 characters are ignored.
///
/// Also registers common encodings (percent-encoding, `+` for spaces) so a secret
/// cannot slip through via URL/query embedding.
pub fn register_secret(value: impl AsRef<str>) {
    let trimmed = value.as_ref().trim();
    if trimmed.len() < MIN_SECRET_LEN {
        return;
    }
    let Ok(mut guard) = exact_secrets().lock() else {
        return;
    };
    insert_secret_variants(&mut guard, trimmed);
}

/// Registers one secret value given as bytes, when it is UTF-8 text.
///
/// A JSON credential (a token bundle) also registers each string inside
/// it, at any depth, since a log quotes the token field rather than the
/// whole document. Bytes that are not UTF-8 register nothing: the text
/// scrubber can never see them in a log line.
pub fn register_secret_bytes(value: &[u8]) {
    let Ok(text) = std::str::from_utf8(value) else {
        return;
    };
    register_secret(text);
    if let Ok(document) = serde_json::from_str::<serde_json::Value>(text) {
        register_json_strings(&document);
    }
}

/// Registers every string in `value`, at any depth.
fn register_json_strings(value: &serde_json::Value) {
    match value {
        serde_json::Value::String(text) => register_secret(text),
        serde_json::Value::Array(items) => items.iter().for_each(register_json_strings),
        serde_json::Value::Object(fields) => fields.values().for_each(register_json_strings),
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

/// Forget a secret [`register_secret`] registered, with its encoded forms,
/// once nothing in the process holds it any more (a short-lived bearer
/// token whose holder was dropped), so per-request credentials do not pile
/// up in the registry every log line is checked against. Lines captured
/// while it was registered were scrubbed then. Only for values unique to
/// one holder: the registry keeps no count, so a value two holders share
/// would stop being scrubbed for both.
pub fn unregister_secret(value: impl AsRef<str>) {
    let trimmed = value.as_ref().trim();
    if trimmed.len() < MIN_SECRET_LEN {
        return;
    }
    let mut variants = BTreeSet::new();
    insert_secret_variants(&mut variants, trimmed);
    let Ok(mut guard) = exact_secrets().lock() else {
        return;
    };
    guard.retain(|secret| !variants.contains(secret));
}

/// Secrets scrubbed only while someone holds them ([`hold_secret`]), encoded
/// variants included, with how many holders each has.
fn held_secrets() -> &'static Mutex<BTreeMap<String, usize>> {
    static CELL: OnceLock<Mutex<BTreeMap<String, usize>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// A secret that is scrubbed from logs and diagnostics until this is
/// dropped; made by [`hold_secret`].
#[must_use = "the secret is scrubbed only while this is held"]
pub struct HeldSecret {
    /// The value and its encoded forms; empty for one too short to scrub.
    variants: BTreeSet<String>,
}

impl fmt::Debug for HeldSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HeldSecret(..)")
    }
}

impl Drop for HeldSecret {
    fn drop(&mut self) {
        let Ok(mut held) = held_secrets().lock() else {
            return;
        };
        for variant in &self.variants {
            if let Some(holders) = held.get_mut(variant) {
                *holders = holders.saturating_sub(1);
                if *holders == 0 {
                    held.remove(variant);
                }
            }
        }
    }
}

/// Scrubs `value` like [`register_secret`], but only until the answer is
/// dropped. For a value that anyone can send, such as the password of a
/// sign-in attempt: registered for good, those would pile up, and a stranger
/// could choose words to blank out of the logs. Holders are counted, and a
/// value that is also registered stays so.
///
/// # Arguments
///
/// * `value` - The secret. Fewer than 6 characters are not scrubbed.
pub fn hold_secret(value: impl AsRef<str>) -> HeldSecret {
    let trimmed = value.as_ref().trim();
    let mut variants = BTreeSet::new();
    if trimmed.len() >= MIN_SECRET_LEN {
        insert_secret_variants(&mut variants, trimmed);
    }
    if let Ok(mut held) = held_secrets().lock() {
        for variant in &variants {
            *held.entry(variant.clone()).or_default() += 1;
        }
    }
    HeldSecret { variants }
}

/// Inserts `raw` plus percent-encoded and `+`-for-space forms into the set.
fn insert_secret_variants(guard: &mut BTreeSet<String>, raw: &str) {
    guard.insert(raw.to_string());
    // Percent-encode (keep unreserved chars) — catches query-string embedding.
    let pct = percent_encode_minimal(raw);
    if pct.len() >= MIN_SECRET_LEN && pct != raw {
        guard.insert(pct);
    }
    // Form-encoding often uses + for spaces.
    if raw.contains(' ') {
        let plus = raw.replace(' ', "+");
        if plus.len() >= MIN_SECRET_LEN {
            guard.insert(plus.clone());
            let pct_plus = percent_encode_minimal(&plus);
            if pct_plus.len() >= MIN_SECRET_LEN {
                guard.insert(pct_plus);
            }
        }
    }
}

/// Percent-encodes bytes that are not RFC 3986 unreserved (query-safe form).
fn percent_encode_minimal(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

/// True if `haystack` still contains any registered exact secret (post-redaction check).
#[must_use]
pub fn contains_registered_secret(haystack: &str) -> bool {
    let registered = exact_secrets()
        .lock()
        .is_ok_and(|secrets| secrets.iter().any(|s| haystack.contains(s.as_str())));
    registered
        || held_secrets()
            .lock()
            .is_ok_and(|secrets| secrets.keys().any(|s| haystack.contains(s.as_str())))
}

/// Register several secrets at once.
pub fn register_secrets<I, S>(values: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for v in values {
        register_secret(v);
    }
}

/// Register secrets commonly present in the process environment / config.
///
/// Safe to call multiple times. Does not log values.
pub fn register_secrets_from_env() {
    const KEYS: &[&str] = &[
        "BOOKCLERK_AUTH_PASSWORD",
        "BOOKCLERK_OPERATOR_TOKEN",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "BOOKCLERK_AWS_ACCESS_KEY_ID",
        "BOOKCLERK_AWS_SECRET_ACCESS_KEY",
        "BOOKCLERK_AWS_SESSION_TOKEN",
        "BOOKCLERK_DIAGNOSTICS_GITHUB_TOKEN",
        "GITHUB_TOKEN",
    ];
    for key in KEYS {
        if let Some(v) = crate::secret_var(key) {
            register_secret(v);
        }
    }
}

/// Test helper: clear the exact-secret registry.
#[cfg(test)]
pub fn clear_registered_secrets() {
    if let Ok(mut guard) = exact_secrets().lock() {
        guard.clear();
    }
}

/// Serialize tests that mutate the process-wide exact-secret registry.
///
/// Registration is global so parallel tests that `clear`/`register` can race;
/// hold this guard for the full arrange/act/assert window.
#[doc(hidden)]
pub fn secrets_registry_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Replaces registered secrets with [`REDACTED`], longest match first.
fn redact_exact_values(input: &str) -> String {
    // Always locked in this order.
    let registered = exact_secrets().lock().ok();
    let held = held_secrets().lock().ok();
    // Longest first so a token that is a prefix of another still fully redacts.
    let mut secrets: Vec<&str> = registered
        .iter()
        .flat_map(|secrets| secrets.iter())
        .chain(held.iter().flat_map(|secrets| secrets.keys()))
        .map(String::as_str)
        .collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = input.to_string();
    for secret in secrets {
        if out.contains(secret) {
            out = out.replace(secret, REDACTED);
        }
    }
    out
}

/// Field names that end like a secret's (`_key`) but name a public
/// identifier, so they stay readable in logs and reports.
const PUBLIC_ID_FIELDS: [&str; 1] = [
    // A plugin's install identity (`pk-<hex>` or a provenance URL), already
    // shown in plugin paths and the plugins page.
    "plugin_key",
];

/// Returns true when a tracing field name should never be logged in cleartext.
#[must_use]
pub fn is_sensitive_field(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    if PUBLIC_ID_FIELDS.contains(&n.as_str()) {
        return false;
    }
    matches!(
        n.as_str(),
        "password"
            | "passwd"
            | "passphrase"
            | "secret"
            | "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "authorization"
            | "cookie"
            | "set_cookie"
            | "api_key"
            | "apikey"
            | "client_secret"
            | "private_key"
            | "aws_secret_access_key"
            | "aws_access_key_id"
            | "secret_access_key"
            | "access_key"
            | "otp"
            | "totp"
            | "mfa_code"
            | "adrm_key"
            | "aax_key"
            | "voucher"
            | "license"
            | "license_response"
            | "widevine_key"
            | "widevine"
            | "cdm"
            | "wvd"
            | "github_token"
            | "gh_token"
            | "adp_token"
            | "device_private_key"
    ) || n.contains("password")
        || n.contains("passwd")
        || n.contains("secret")
        || n.ends_with("_token")
        || n.ends_with("_key")
        || n.contains("authorization")
        || n.contains("cookie")
        || n.contains("voucher")
        || n.contains("license")
}

/// Field names scrubbed from **remote** diagnostics uploads
/// in addition to [`is_sensitive_field`]. Local journal/stderr may still show them.
#[must_use]
pub fn is_upload_identifying_field(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    matches!(
        n.as_str(),
        "title"
            | "subtitle"
            | "author"
            | "authors"
            | "narrator"
            | "narrators"
            | "path"
            | "dest"
            | "password_file"
            | "account"
            | "email"
            | "username"
            | "user"
    ) || n.contains("password_file")
        || n.ends_with("_path")
}

/// Scrub known secrets: exact registered values, then pattern matches.
#[must_use]
pub fn redact_str(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut out = redact_exact_values(input);
    for re in secret_patterns() {
        out = re.replace_all(&out, REDACTED).into_owned();
    }
    out
}

/// Redact a field value: sensitive names are fully replaced; others are scrubbed.
#[must_use]
pub fn redact_field_value(name: &str, value: &str) -> String {
    if is_sensitive_field(name) {
        REDACTED.to_string()
    } else {
        redact_str(value)
    }
}

/// Extra sanitization for payloads that leave the machine (collector / B2).
///
/// Emails are **partially** masked (local-part truncated) so triage can still see
/// rough account shape without shipping a clear address. Other identifying
/// fields (title, path, account, …) remain fully [`REDACTED`].
#[must_use]
pub fn sanitize_for_remote_upload(name: &str, value: &str) -> String {
    if is_sensitive_field(name) {
        return REDACTED.to_string();
    }
    let n = name.trim().to_ascii_lowercase();
    if n == "email" {
        return mask_email(value);
    }
    if is_upload_identifying_field(name) {
        return REDACTED.to_string();
    }
    let mut out = redact_str(value);
    out = redact_emails_in_text(&out);
    out = redact_home_paths(&out);
    out = redact_auth_paths(&out);
    truncate_for_upload(&out, MAX_UPLOAD_FIELD_CHARS)
}

/// Partial email mask for remote uploads.
///
/// Example: `address@sub.domain.tld` → `a*****s@***.d****n.tld`
///
/// - Local part: keep first and last character; middle replaced with `*`.
/// - Domain: fully mask every label except the registrable name (second-to-last)
///   and the final TLD. The registrable label keeps ends; the TLD is unchanged.
/// - Values that are not `local@domain` become [`REDACTED`].
#[must_use]
pub fn mask_email(email: &str) -> String {
    let trimmed = email.trim();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return REDACTED.to_string();
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return REDACTED.to_string();
    }
    let labels: Vec<&str> = domain.split('.').filter(|l| !l.is_empty()).collect();
    if labels.is_empty() {
        return REDACTED.to_string();
    }
    format!("{}@{}", mask_keep_ends(local), mask_domain_labels(&labels))
}

/// Masks the middle of a label, keeping the first and last character.
fn mask_keep_ends(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    match chars.len() {
        0 => String::new(),
        1 => "*".to_string(),
        2 => format!("{}*", chars[0]),
        n => {
            let middle = "*".repeat(n - 2);
            format!("{}{}{}", chars[0], middle, chars[n - 1])
        }
    }
}

/// Masks domain labels except the registrable name (ends kept) and TLD.
fn mask_domain_labels(labels: &[&str]) -> String {
    match labels.len() {
        0 => REDACTED.to_string(),
        1 => mask_keep_ends(labels[0]),
        2 => format!("{}.{}", mask_keep_ends(labels[0]), labels[1]),
        n => {
            let mut parts: Vec<String> =
                labels[..n - 2].iter().map(|_| "***".to_string()).collect();
            parts.push(mask_keep_ends(labels[n - 2]));
            parts.push(labels[n - 1].to_string());
            parts.join(".")
        }
    }
}

/// Replaces inline `local@domain` addresses with [`mask_email`] forms.
///
/// # Panics
///
/// If the compiled email regex is invalid (static pattern).
fn redact_emails_in_text(input: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)\b[A-Z0-9._%+\-]+@[A-Z0-9.\-]+\.[A-Z]{2,}\b").expect("email regex")
    });
    re.replace_all(input, |caps: &regex::Captures| mask_email(&caps[0]))
        .into_owned()
}

/// Max characters kept for one remote-upload field after sanitization.
const MAX_UPLOAD_FIELD_CHARS: usize = 2_000;
/// Max characters kept for a remote-upload event message.
const MAX_UPLOAD_MESSAGE_CHARS: usize = 4_000;

/// Truncates `input` to `max_chars` Unicode scalars and appends `…` when cut.
fn truncate_for_upload(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let truncated: String = input.chars().take(max_chars).collect();
    format!("{truncated}…")
}

/// Cap message length used in remote diagnostics events.
#[must_use]
pub fn truncate_upload_message(message: &str) -> String {
    truncate_for_upload(message, MAX_UPLOAD_MESSAGE_CHARS)
}

/// Replaces `/home/`, `/Users/`, and `\\Users\\` usernames with [`REDACTED`].
///
/// # Panics
///
/// If the compiled home-path regex is invalid (static pattern).
fn redact_home_paths(input: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)(/home/|/Users/|\\Users\\)([^/\\]+)").expect("home path regex")
    });
    re.replace_all(input, |caps: &regex::Captures| {
        format!("{}{}", &caps[1], REDACTED)
    })
    .into_owned()
}

/// Masks account file stems in `Accounts/*.auth` and `Accounts/*.wvd` paths.
///
/// # Panics
///
/// If the compiled auth-path regex is invalid (static pattern).
fn redact_auth_paths(input: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)(Accounts[/\\])([^/\\]+)(\.auth|\.wvd)").expect("auth path regex")
    });
    re.replace_all(input, |caps: &regex::Captures| {
        format!("{}{}{}", &caps[1], REDACTED, &caps[3])
    })
    .into_owned()
}

/// Compiled regexes for token/key shapes that may not be registered yet.
///
/// # Panics
///
/// If any compiled redaction regex is invalid (static pattern).
fn secret_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        const SOURCES: &[&str] = &[
            r"(?i)\bAtna\|[A-Za-z0-9._\-+/=]+",
            r"(?i)\bAtnr\|[A-Za-z0-9._\-+/=]+",
            r"(?i)\bBearer\s+[A-Za-z0-9._\-+/=]+",
            // A clerk's library card (`Authorization: Bookclerk-Clerk`).
            r"(?i)\bBookclerk-Clerk\s+[A-Za-z0-9_\-]+",
            // The refresh token of an app signed in with the library's OpenID
            // provider: a grant id and a secret, both UUIDs in hex.
            r"\b[0-9a-f]{32}(?:\.|(?i:%2E))[0-9a-f]{32}\b",
            // A copy token (`Authorization: Bookclerk-Copy`).
            r"(?i)\bBookclerk-Copy\s+[A-Za-z0-9_\-]+",
            // A one-click unsubscribe link's token (`/unsubscribe/{token}`,
            // base64url), or any cut-off prefix of one, wherever the link is
            // quoted: the host's own logs or a notifier echoing the URL,
            // also percent-encoded.
            r"(?i:/|%2F)unsubscribe(?i:/|%2F)[A-Za-z0-9_\-]+",
            // An inbound webhook URL's token (`/hooks/{token}/{name}`), a
            // capability anyone holding it can post with.
            r"(?i:/|%2F)hooks(?i:/|%2F)[A-Za-z0-9_\-]+",
            // A Discord webhook link's token
            // (`/api/webhooks/{id}/{token}`), or any cut-off prefix of one.
            r"(?i:/|%2F)webhooks(?i:/|%2F)[0-9]+(?i:/|%2F)[A-Za-z0-9_\-]+",
            // The token of an address that links an outside account to the
            // patron who opens it (`/connected-services/approve#{token}`).
            r"(?i:/|%2F)connected-services(?i:/|%2F)approve(?i:/|%2F)?(?i:#|%23)[A-Za-z0-9_\-]+",
            r"\bAKIA[0-9A-Z]{16}\b",
            r"(?i)(aws_secret_access_key\s*[=:]\s*)\S+",
            r"\bgh[pousr]_[A-Za-z0-9_]{20,}\b",
            r"\bgithub_pat_[A-Za-z0-9_]{20,}\b",
            r"(?i)([?&](?:password|passwd|token|access_token|refresh_token|api_key|key|secret|code|code_verifier)=)[^&\s]+",
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
            r"(?i)(otp|totp|mfa)([=: ])\S+",
        ];
        SOURCES
            .iter()
            .map(|s| Regex::new(s).expect("static redaction regex"))
            .collect()
    })
}

/// Collects event fields into a map while applying redaction.
#[derive(Default)]
pub struct RedactingVisitor {
    /// Redacted tracing `message` field, when present.
    pub message: Option<String>,
    /// Other redacted field name/value pairs from the event.
    pub fields: Vec<(String, String)>,
}

impl Visit for RedactingVisitor {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.record_display(field, &value);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record_display(field, &value);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record_display(field, &value);
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.record_display(field, &value);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        let name = field.name();
        let redacted = redact_field_value(name, value);
        if name == "message" {
            self.message = Some(redacted);
        } else {
            self.fields.push((name.to_string(), redacted));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let mut raw = String::new();
        let _ = write!(raw, "{value:?}");
        let name = field.name();
        let redacted = redact_field_value(name, &raw);
        if name == "message" {
            self.message = Some(redacted);
        } else {
            self.fields.push((name.to_string(), redacted));
        }
    }
}

impl RedactingVisitor {
    /// Records a Display value after applying [`redact_field_value`].
    fn record_display(&mut self, field: &Field, value: &dyn fmt::Display) {
        let raw = value.to_string();
        let name = field.name();
        let redacted = redact_field_value(name, &raw);
        if name == "message" {
            self.message = Some(redacted);
        } else {
            self.fields.push((name.to_string(), redacted));
        }
    }
}

/// [`std::io::Write`] wrapper that runs [`redact_str`] before forwarding.
///
/// Bytes are buffered until a newline (or flush/drop) so a secret split across
/// multiple `write()` calls is still scrubbed as one unit. Pending data is also
/// flushed if the buffer exceeds [`MAX_PENDING_LINE`] to bound memory.
pub struct RedactingWriter<W: std::io::Write> {
    /// Downstream writer that receives already-redacted UTF-8 (or [`REDACTED`]).
    inner: W,
    /// Incomplete line buffered so secrets split across `write` calls still match.
    pending: Vec<u8>,
}

/// Cap for incomplete-line buffering (tracing events are usually one short line).
const MAX_PENDING_LINE: usize = 64 * 1024;

impl<W: std::io::Write> RedactingWriter<W> {
    /// Wraps `inner`; redaction runs on each complete line (and on flush/drop).
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            pending: Vec::new(),
        }
    }

    /// Writes a complete chunk after [`redact_str`]; non-UTF-8 becomes [`REDACTED`].
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the inner writer fails.
    fn write_redacted_chunk(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        match std::str::from_utf8(chunk) {
            Ok(s) => self.inner.write_all(redact_str(s).as_bytes()),
            Err(_) => self.inner.write_all(REDACTED.as_bytes()),
        }
    }

    /// Redacts and writes the incomplete-line buffer (flush, drop, or size cap).
    ///
    /// # Errors
    ///
    /// Returns an I/O error when redacted output cannot be written.
    fn flush_pending(&mut self) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::take(&mut self.pending);
        self.write_redacted_chunk(&chunk)
    }

    /// Redacts every newline-terminated line; flushes if the buffer exceeds the cap.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when a complete line cannot be written.
    fn drain_complete_lines(&mut self) -> std::io::Result<()> {
        while let Some(nl) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=nl).collect();
            self.write_redacted_chunk(&line)?;
        }
        if self.pending.len() > MAX_PENDING_LINE {
            self.flush_pending()?;
        }
        Ok(())
    }
}

impl<W: std::io::Write> std::io::Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let len = buf.len();
        self.pending.extend_from_slice(buf);
        self.drain_complete_lines()?;
        Ok(len)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flush_pending()?;
        self.inner.flush()
    }
}

impl<W: std::io::Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush_pending();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_field_names() {
        assert!(is_sensitive_field("password"));
        assert!(is_sensitive_field("refresh_token"));
        assert!(is_sensitive_field("AWS_SECRET_ACCESS_KEY"));
        assert!(is_sensitive_field("client_secret"));
        assert!(is_sensitive_field("apple_private_key"));
        assert!(is_sensitive_field("private_key"));
        assert!(!is_sensitive_field("asin"));
        assert!(!is_sensitive_field("title"));
        assert!(!is_sensitive_field("plugin_key"));
        assert!(is_sensitive_field("signing_key"));
    }

    #[test]
    fn exact_registered_secret_is_redacted() {
        let _lock = secrets_registry_test_lock();
        clear_registered_secrets();
        register_secret("super-unique-passphrase-xyz");
        let out = redact_str("using super-unique-passphrase-xyz for auth");
        assert!(!out.contains("super-unique-passphrase-xyz"));
        assert!(out.contains(REDACTED));
        clear_registered_secrets();
    }

    #[test]
    fn a_held_secret_is_redacted_until_its_last_holder_drops_it() {
        let _lock = secrets_registry_test_lock();
        clear_registered_secrets();
        let line = "refused: p@ss word/leak and p%40ss%20word%2Fleak";
        let clean = format!("refused: {REDACTED} and {REDACTED}");
        let one = hold_secret("p@ss word/leak");
        let other = hold_secret("p@ss word/leak");
        assert_eq!(redact_str(line), clean);
        assert!(contains_registered_secret(line));
        drop(one);
        assert_eq!(redact_str(line), clean);
        drop(other);
        assert_eq!(redact_str(line), line);
        assert!(!contains_registered_secret(line));

        // Letting go of a value does not forget one that is registered.
        register_secret("p@ss word/leak");
        drop(hold_secret("p@ss word/leak"));
        assert_eq!(redact_str(line), clean);
        clear_registered_secrets();
    }

    #[test]
    fn percent_encoded_secret_is_also_redacted() {
        let _lock = secrets_registry_test_lock();
        clear_registered_secrets();
        register_secret("p@ss word/leak");
        let encoded = "p%40ss%20word%2Fleak";
        let out = redact_str(&format!("q={encoded}"));
        assert!(!out.to_ascii_lowercase().contains("p%40ss"));
        assert!(out.contains(REDACTED));
        clear_registered_secrets();
    }

    #[test]
    fn contains_registered_secret_detects_leaks() {
        let _lock = secrets_registry_test_lock();
        clear_registered_secrets();
        register_secret("detect-me-secret-value");
        assert!(contains_registered_secret("x detect-me-secret-value y"));
        assert!(!contains_registered_secret(&redact_str(
            "x detect-me-secret-value y"
        )));
        clear_registered_secrets();
    }

    #[test]
    fn redacts_audible_tokens_in_message() {
        let s = "login failed token=Atna|abcDEF123 refresh=Atnr|xyz";
        let out = redact_str(s);
        assert!(!out.contains("Atna|abcDEF123"));
        assert!(!out.contains("Atnr|xyz"));
        assert!(out.contains(REDACTED));
    }

    #[test]
    fn redacts_openid_refresh_tokens() {
        let (grant, secret) = ("0123456789abcdef".repeat(2), "fedcba9876543210".repeat(2));
        for dot in [".", "%2E", "%2e"] {
            let out = redact_str(&format!("refused \"{grant}{dot}{secret}\" from app"));
            assert_eq!(out, format!("refused \"{REDACTED}\" from app"));
        }
        // One digest alone is no credential.
        assert_eq!(redact_str(&grant), grant);
    }

    #[test]
    fn redacts_copy_tokens() {
        let s = "authorization: bookclerk-copy q8Zl0m3VnS2xR7bW4cYd1eTf6gUh9iJk5LoNpQrStUv range=bytes=0-";
        let out = redact_str(s);
        assert!(!out.contains("q8Zl0m3VnS2xR7bW"), "{out}");
        assert!(out.contains("range=bytes=0-"), "{out}");
    }

    #[test]
    fn redacts_library_cards_and_authorization_codes() {
        let s = "Authorization: Bookclerk-Clerk Zm9vYmFyYmF6cXV4cXV1eGNvcmdlZ3JhdWx0Z2FycGx \
                 GET /clerk/callback?code=q8Zl0m3VnS2xR7bW4cYd1eTf6gUh9iJk5LoNpQrStUv&state=s1";
        let out = redact_str(s);
        assert!(!out.contains("Zm9vYmFyYmF6cXV4"), "{out}");
        assert!(!out.contains("q8Zl0m3VnS2xR7bW"), "{out}");
        assert!(out.contains("state=s1"), "{out}");
    }

    #[test]
    fn redacts_unsubscribe_tokens() {
        let token = "AQAAAABnAAAAAAAAAAAAAAcS3jVVVVVVVVVVVVVVVVVVVVVVYm9va19yZWFkeR-_xyz0123456789";
        let s = format!("sending https://library.example/unsubscribe/{token} done=1");
        let out = redact_str(&s);
        assert!(!out.contains(token), "{out}");
        assert!(out.contains("done=1"), "{out}");
        let encoded = format!("next=https%3A%2F%2Flibrary.example%2funsubscribe%2F{token}&x=1");
        let out = redact_str(&encoded);
        assert!(!out.contains(token), "{out}");
        assert!(out.contains("&x=1"), "{out}");
        // A reason cut off mid-token keeps none of the token either.
        let out = redact_str("rejected https://library.example/unsubscribe/AQAAAABnAAAA");
        assert!(!out.contains("AQAAAABn"), "{out}");
        // The bare route, as request spans log it, stays readable.
        assert_eq!(
            redact_str("POST /unsubscribe/{token}"),
            "POST /unsubscribe/{token}"
        );
    }

    #[test]
    fn redacts_webhook_tokens() {
        let token = "q3J9Xb2LmN8vR4tY7wZ1aC5dE0fG6hJ2kL9mN3pQ7rS";
        let out = redact_str(&format!("POST /hooks/{token}/events"));
        assert!(!out.contains(token), "{out}");
        assert!(out.contains("/events"), "{out}");
        // The route template stays readable.
        assert_eq!(
            redact_str("POST /hooks/{token}/{name}"),
            "POST /hooks/{token}/{name}"
        );
    }

    #[test]
    fn redacts_discord_webhook_tokens() {
        for link in [
            "https://discord.com/api/webhooks/1234/not-a-real-webhook-token",
            "https%3A%2F%2Fdiscord.com%2Fapi%2Fv10%2Fwebhooks%2F1234%2Fnot-a-real-webhook-token",
            "https://discord.com/api/webhooks/1234/not-a-",
        ] {
            let out = redact_str(&format!("rejected {link} done=1"));
            assert!(!out.contains("not-a-"), "{out}");
            assert!(out.contains("done=1"), "{out}");
        }
        assert_eq!(redact_str("/api/webhooks/1234"), "/api/webhooks/1234");
    }

    #[test]
    fn redacts_account_link_tokens() {
        let token = "q3J9Xb2LmN8vR4tY7wZ1aC5dE0fG6hJ2kL9mN3pQ7rT";
        for address in [
            format!("https://library.example/connected-services/approve#{token}"),
            format!("https%3A%2F%2Flibrary.example%2Fconnected-services%2Fapprove%23{token}"),
        ] {
            let out = redact_str(&format!("sent {address} done=1"));
            assert!(!out.contains(token), "{out}");
            assert!(out.contains("done=1"), "{out}");
        }
        // The page's own path stays readable.
        assert_eq!(
            redact_str("GET /connected-services/approve"),
            "GET /connected-services/approve"
        );
    }

    #[test]
    fn redacts_bearer_and_aws() {
        let s = "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.xx AWS=AKIAIOSFODNN7EXAMPLE";
        let out = redact_str(s);
        assert!(!out.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!out.contains("AKIAIOSFODNN7EXAMPLE"));
    }

    #[test]
    fn sensitive_field_fully_redacted() {
        assert_eq!(
            redact_field_value("refresh_token", "Atnr|not-a-real-token"),
            REDACTED
        );
        assert_eq!(
            redact_field_value("asin", "B00TEST123"),
            "B00TEST123".to_string()
        );
    }

    #[test]
    fn writer_scrubs_secrets() {
        let mut buf = Vec::new();
        {
            let mut w = RedactingWriter::new(&mut buf);
            use std::io::Write;
            writeln!(w, "got Bearer super-secret-token-value ok").unwrap();
        }
        let s = String::from_utf8(buf).unwrap();
        assert!(!s.contains("super-secret-token-value"));
        assert!(s.contains(REDACTED));
    }

    #[test]
    fn writer_scrubs_secret_split_across_writes() {
        let _lock = secrets_registry_test_lock();
        clear_registered_secrets();
        register_secret("split-secret-value-xyz");
        let mut buf = Vec::new();
        {
            let mut w = RedactingWriter::new(&mut buf);
            use std::io::Write;
            w.write_all(b"prefix split-secret").unwrap();
            w.write_all(b"-value-xyz suffix\n").unwrap();
        }
        let s = String::from_utf8(buf).unwrap();
        assert!(!s.contains("split-secret-value-xyz"));
        assert!(s.contains(REDACTED));
        clear_registered_secrets();
    }

    #[test]
    fn sanitize_strips_titles_and_home_paths() {
        assert_eq!(sanitize_for_remote_upload("title", "My Book"), REDACTED);
        let path = sanitize_for_remote_upload("message", "/home/alice/Accounts/bob.audible.auth");
        assert!(!path.contains("alice"));
        assert!(path.contains(REDACTED));
    }

    #[test]
    fn mask_email_matches_documented_shape() {
        assert_eq!(
            mask_email("address@sub.domain.tld"),
            "a*****s@***.d****n.tld"
        );
        assert_eq!(mask_email("user@example.com"), "u**r@e*****e.com");
        assert_eq!(mask_email("ab@cd.io"), "a*@c*.io");
        assert_eq!(mask_email("a@b.co"), "*@*.co");
        assert_eq!(mask_email("not-an-email"), REDACTED);
        assert_eq!(mask_email("missing-domain@"), REDACTED);
    }

    #[test]
    fn sanitize_partially_masks_email_field_and_inline() {
        assert_eq!(
            sanitize_for_remote_upload("email", "address@sub.domain.tld"),
            "a*****s@***.d****n.tld"
        );
        let msg = sanitize_for_remote_upload("message", "login failed for address@sub.domain.tld");
        assert!(msg.contains("a*****s@***.d****n.tld"));
        assert!(!msg.contains("address@sub.domain.tld"));
        // Non-email identifying fields stay fully redacted.
        assert_eq!(
            sanitize_for_remote_upload("account", "alice@example.com"),
            REDACTED
        );
    }
}
