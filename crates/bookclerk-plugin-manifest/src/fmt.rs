//! Canonical `plugin.toml` formatting for SDK `fmt` / `fmt --check`.
//!
//! Serializes a validated [`crate::PluginManifest`] with `toml::to_string_pretty`,
//! rewrites every string as a TOML basic string, and ensures a trailing newline
//! so `fmt --check` diffs stay stable across tools.
//!
//! The `toml` crate picks a literal (`'...'`) or multi-line string when the
//! text holds `"`, `\` or a newline. The TypeScript and Python SDK formatters
//! always write basic strings (double-quoted, escaped), so the Rust formatter
//! does too: one file passes `fmt --check` in every SDK.

use crate::error::{Error, Result};
use crate::types::PluginManifest;

/// Serializes a validated manifest to canonical TOML.
///
/// The output is suitable for rewriting `plugin.toml` on disk or comparing
/// against the on-disk file in `fmt --check`. Field order and pretty-print
/// style follow `toml` crate defaults, except that every string value and
/// quoted key is a basic string (double-quoted and escaped, as the SDK
/// formatters write it); a trailing `\n` is always present.
///
/// # Arguments
///
/// * `manifest` - Manifest that has already passed [`PluginManifest::validate`]
///   (typically from [`PluginManifest::parse`]).
///
/// # Returns
///
/// Pretty-printed TOML ending with a newline.
///
/// # Errors
///
/// Returns [`crate::Error::TomlSer`] when serialization fails, or
/// [`crate::Error::Message`] if a serialized string does not decode (which
/// would be a bug in the `toml` crate).
///
/// # Examples
///
/// ```
/// use bookclerk_plugin_manifest::{format_manifest, parse};
///
/// let m = parse(r#"
/// api_version = 3
/// id = "echo"
/// runtime = "native"
/// command = "./echo"
/// entrypoints = ["cli"]
///
/// [capabilities.network]
/// mode = "deny"
/// "#).unwrap();
/// let formatted = format_manifest(&m).unwrap();
/// assert!(formatted.ends_with('\n'));
/// assert_eq!(parse(&formatted).unwrap(), m);
/// ```
pub fn format_manifest(manifest: &PluginManifest) -> Result<String> {
    let mut out = basic_strings_only(&toml::to_string_pretty(manifest)?)?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Quotes `s` as a TOML basic string, byte for byte as the SDK formatters do.
///
/// `"` and `\` are backslash-escaped; backspace, tab, newline, form feed and
/// carriage return use their short escapes; every other control character
/// (U+0000 to U+001F and U+007F) is written as `\uXXXX` with upper-case hex.
/// Everything else, non-ASCII included, is written as is.
///
/// # Arguments
///
/// * `s` - Decoded string value or key.
///
/// # Returns
///
/// The quoted, escaped TOML token.
fn basic_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if u32::from(c) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Rewrites every literal (`'...'`) and multi-line (`"""` / `\'\'\'`) string
/// token of `toml`-crate output as a basic string; basic strings and all other
/// text are copied through.
///
/// The input is the `toml` crate's own serialization, so it holds no comments
/// and every token is well formed. Each rewritten token is decoded by the
/// `toml` parser itself, so escapes and the multi-line rules (a newline right
/// after the opening quotes is dropped) are read exactly as TOML defines them.
///
/// # Arguments
///
/// * `pretty` - Output of `toml::to_string_pretty`.
///
/// # Returns
///
/// The same document with only basic strings.
///
/// # Errors
///
/// Returns [`Error::Message`] if a string token does not decode (which would
/// be a bug in the `toml` crate).
fn basic_strings_only(pretty: &str) -> Result<String> {
    let mut out = String::with_capacity(pretty.len());
    let mut rest = pretty;
    while let Some(at) = rest.find(['"', '\'']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let len = string_token_len(rest);
        let token = &rest[..len];
        if token.starts_with('"') && !token.starts_with("\"\"\"") {
            out.push_str(token);
        } else {
            out.push_str(&basic_string(&decode_string_token(token)?));
        }
        rest = &rest[len..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Length in bytes of the string token at the start of `text`.
///
/// # Arguments
///
/// * `text` - Text starting with `"` or `'`.
///
/// # Returns
///
/// The token's length, closing quotes included (the rest of `text` when the
/// token is unterminated).
fn string_token_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[0];
    let triple = bytes.len() >= 3 && bytes[1] == quote && bytes[2] == quote;
    let open = if triple { 3 } else { 1 };
    let mut i = open;
    while i < bytes.len() {
        if quote == b'"' && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote && (!triple || bytes[i..].starts_with(&[quote; 3])) {
            let mut end = i + open;
            // A multi-line string's text may end with up to two of its quotes.
            let mut extra = 0;
            while triple && extra < 2 && bytes.get(end) == Some(&quote) {
                end += 1;
                extra += 1;
            }
            return end;
        }
        i += 1;
    }
    bytes.len()
}

/// Decodes one TOML string token with the `toml` parser.
///
/// # Arguments
///
/// * `token` - A complete string token.
///
/// # Returns
///
/// The string it denotes.
///
/// # Errors
///
/// Returns [`Error::Message`] if the token does not parse as a string.
fn decode_string_token(token: &str) -> Result<String> {
    let table: toml::Table = toml::from_str(&format!("v = {token}"))
        .map_err(|e| Error::message(format!("plugin.toml: canonical string did not parse: {e}")))?;
    match table.get("v") {
        Some(toml::Value::String(s)) => Ok(s.clone()),
        _ => Err(Error::message(
            "plugin.toml: canonical string did not parse as a string",
        )),
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::PluginManifest;

    #[test]
    fn fmt_roundtrip_parse() {
        let raw = r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
"#;
        let m = PluginManifest::parse(raw).unwrap();
        let formatted = format_manifest(&m).unwrap();
        let again = PluginManifest::parse(&formatted).unwrap();
        assert_eq!(m, again);
    }

    #[test]
    fn queues_round_trip_through_format() {
        let raw = r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["cli"]

[[queues.producers]]
queue = "jobs"
binding = "MY_QUEUE"

[[queues.consumers]]
queue = "jobs"
max_retries = 5
dead_letter_queue = "jobs-dlq"

[capabilities.network]
mode = "deny"
"#;
        let manifest = PluginManifest::parse(raw).unwrap();
        let formatted = format_manifest(&manifest).unwrap();
        assert!(formatted.contains("[[queues.producers]]"), "{formatted}");
        assert!(formatted.contains("[[queues.consumers]]"), "{formatted}");
        assert!(
            formatted.contains("dead_letter_queue = \"jobs-dlq\""),
            "{formatted}"
        );
        assert_eq!(PluginManifest::parse(&formatted).unwrap(), manifest);
    }

    #[test]
    fn basic_string_escapes_as_the_sdks_do() {
        assert_eq!(basic_string("Say \"hi\" \\ bye"), r#""Say \"hi\" \\ bye""#);
        assert_eq!(
            basic_string("\u{8}\t\n\u{c}\r\u{1}\u{7f} é"),
            r#""\b\t\n\f\r\u0001\u007F é""#
        );
    }

    #[test]
    fn strings_and_keys_are_always_basic() {
        let raw = r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"
entrypoints = ["cli"]

[vars]
quoted = 'Say "hi" \ bye'
lines = """
one
two"""
'we"ird' = 'C:\dir'
list = ['a"b', 'c\d']

[vars.'"nested"']
inner = { 'k"ey' = 'v\al' }

[capabilities.network]
mode = "deny"
"#;
        let m = PluginManifest::parse(raw).unwrap();
        let formatted = format_manifest(&m).unwrap();
        assert!(!formatted.contains('\''), "{formatted}");
        assert!(!formatted.contains("\"\"\""), "{formatted}");
        assert!(
            formatted.contains(r#"quoted = "Say \"hi\" \\ bye""#),
            "{formatted}"
        );
        assert!(formatted.contains(r#"lines = "one\ntwo""#), "{formatted}");
        assert!(
            formatted.contains(r#""we\"ird" = "C:\\dir""#),
            "{formatted}"
        );
        assert_eq!(PluginManifest::parse(&formatted).unwrap(), m);
        assert_eq!(
            format_manifest(&PluginManifest::parse(&formatted).unwrap()).unwrap(),
            formatted
        );
    }
}
