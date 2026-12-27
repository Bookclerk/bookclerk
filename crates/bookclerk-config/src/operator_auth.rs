//! Operator API token helpers for the daemon HTTP control plane / GUI.
//!
//! Durable storage lives in `encrypted_secrets` (see `bookclerk-library::operator_token`).
//! This module owns validation, generation, and reading the optional
//! `BOOKCLERK_OPERATOR_TOKEN` env override.

use crate::error::{ConfigError, Result};
use crate::redact::register_secret;

/// Shortest operator token accepted, in bytes. The token opens everything,
/// so it has to be out of reach of guessing. Generated tokens are 64 bytes
/// of hex.
pub const MIN_OPERATOR_TOKEN_BYTES: usize = 32;

/// How an operator token was resolved from env (config-layer only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveOperatorTokenEnv {
    /// Value from `BOOKCLERK_OPERATOR_TOKEN`.
    Env,
}

/// Read `BOOKCLERK_OPERATOR_TOKEN` when set and non-empty.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn read_operator_token_env() -> Result<Option<(String, ResolveOperatorTokenEnv)>> {
    if let Some(v) = crate::secret_var("BOOKCLERK_OPERATOR_TOKEN") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            let token = validate_operator_token(trimmed, "BOOKCLERK_OPERATOR_TOKEN")?;
            register_secret(&token);
            return Ok(Some((token, ResolveOperatorTokenEnv::Env)));
        }
    }
    Ok(None)
}

/// Reject tokens short enough to guess, and ones that can break URL
/// fragments, HTTP headers, or shell pastes.
///
/// Generated tokens are hex. Env overrides must stay printable single-line and
/// free of whitespace / control characters so they cannot inject into
/// `Authorization` headers.
///
/// # Errors
///
/// Returns an error, naming `source` and never the token, for a token
/// shorter than [`MIN_OPERATOR_TOKEN_BYTES`], longer than 512 bytes, or with
/// a character that is not allowed.
pub fn validate_operator_token(token: &str, source: &str) -> Result<String> {
    if token.is_empty() {
        return Err(ConfigError::Invalid(format!("{source} is empty")));
    }
    if token.len() < MIN_OPERATOR_TOKEN_BYTES {
        return Err(ConfigError::Invalid(format!(
            "{source} is too short: use at least {MIN_OPERATOR_TOKEN_BYTES} random characters \
             (`openssl rand -hex 32` makes a good one)"
        )));
    }
    if token.len() > 512 {
        return Err(ConfigError::Invalid(format!(
            "{source} is too long (max 512 bytes)"
        )));
    }
    if !token
        .chars()
        .all(|c| c.is_ascii_graphic() && c != '"' && c != '\'' && c != '`' && c != '\\')
    {
        return Err(ConfigError::Invalid(format!(
            "{source} contains whitespace, quotes, or non-printable characters; \
             use a single-line URL-safe secret"
        )));
    }
    Ok(token.to_string())
}

/// Generate a 32-byte hex operator token.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn generate_operator_token() -> Result<String> {
    let mut bytes = [std::mem::MaybeUninit::<u8>::uninit(); 32];
    let bytes = getrandom::fill_uninit(&mut bytes)
        .map_err(|err| ConfigError::Invalid(format!("failed to generate operator token: {err}")))?;
    Ok(encode_hex(bytes))
}

/// Encodes random token bytes as lowercase hex for the operator API secret.
fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn rejects_env_token_with_injection_chars() {
        let _guard = ENV_LOCK.lock().unwrap();
        let prev = std::env::var_os("BOOKCLERK_OPERATOR_TOKEN");
        std::env::set_var(
            "BOOKCLERK_OPERATOR_TOKEN",
            "bad token with spaces, long enough otherwise",
        );
        let err = read_operator_token_env().unwrap_err().to_string();
        assert!(err.contains("whitespace") || err.contains("non-printable"));
        match prev {
            Some(v) => std::env::set_var("BOOKCLERK_OPERATOR_TOKEN", v),
            None => std::env::remove_var("BOOKCLERK_OPERATOR_TOKEN"),
        }
    }

    #[test]
    fn a_token_short_enough_to_guess_is_refused() {
        let short = "a".repeat(MIN_OPERATOR_TOKEN_BYTES - 1);
        let err = validate_operator_token(&short, "BOOKCLERK_OPERATOR_TOKEN")
            .unwrap_err()
            .to_string();
        assert!(err.contains("too short"), "{err}");
        assert!(!err.contains(&short), "{err}");
        let enough = "a".repeat(MIN_OPERATOR_TOKEN_BYTES);
        assert_eq!(validate_operator_token(&enough, "x").unwrap(), enough);
    }

    #[test]
    fn generate_is_64_hex_chars() {
        let token = generate_operator_token().unwrap();
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
