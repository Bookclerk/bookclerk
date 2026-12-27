//! Shared oracle for the `artifact_url` fuzz target and the
//! `bookclerk-plugin-catalog` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A registry's package manifest names the URL its archive is fetched
//! from, and the host makes that request itself, outside any jail. The
//! first input byte picks what the rest, as UTF-8 text, is read as:
//!
//! - `0`: a URL. The rules are read here from the text alone, never from
//!   the crate's parsed URL. An accepted URL was written with the scheme
//!   `https:` or `http:` and without a user name or password, and the
//!   address the host then requests is `https://`, or `http://` to
//!   `127.0.0.1`, `[::1]` or `localhost` exactly. A plainly written
//!   `https://` URL is accepted and goes to the host it names.
//! - anything else: a recorded package coordinate. Only a local archive or
//!   a registry index that is itself a file may name files on this host;
//!   an index the host would fetch over the network never may.

use bookclerk_plugin_catalog::{check_owner_artifact_url, check_remote_url, ArtifactSource};

/// Largest input worth checking, in bytes.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// The text a URL parser reads: no spaces or control characters around it,
/// and no tabs or line breaks inside it.
fn cleaned(text: &str) -> String {
    text.trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

/// Splits `text` into its lowercased scheme and its authority: what stands
/// between the slashes after the scheme, however many and whichever way
/// they lean, and the next slash, `?` or `#`.
fn scheme_and_authority(text: &str) -> Option<(String, String)> {
    let text = cleaned(text);
    let (scheme, rest) = text.split_once(':')?;
    let rest = rest.trim_start_matches(['/', '\\']);
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    Some((scheme.to_ascii_lowercase(), rest[..end].to_owned()))
}

/// Whether `authority` holds a user name or password.
fn has_credentials(authority: &str) -> bool {
    authority
        .rsplit_once('@')
        .is_some_and(|(user, _)| !matches!(user, "" | ":"))
}

/// The host of a URL written without anything a parser would rewrite:
/// `https://`, a lowercase host name, then nothing or a path of plain
/// characters.
fn plain_https_host(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let label = |label: &str| {
        label.len() <= 63
            && label.starts_with(|c: char| c.is_ascii_lowercase())
            && !label.ends_with('-')
            && !label.contains("--")
            && label
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let plain_path = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c));
    (host.len() <= 253 && host.split('.').all(label) && plain_path).then_some(host)
}

/// Checks the text of the address the host requests: where a client that
/// reads it literally would connect.
fn check_requested(requested: &str) {
    assert!(
        !requested
            .chars()
            .any(|c| c.is_control() || c == ' ' || !c.is_ascii()),
        "{requested:?} holds characters a request may not"
    );
    let (secure, rest) = if let Some(rest) = requested.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = requested.strip_prefix("http://") {
        (false, rest)
    } else {
        panic!("{requested:?} is neither https nor http");
    };
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    assert!(!authority.is_empty(), "{requested:?} names no host");
    assert!(
        !authority.contains('@'),
        "{requested:?} carries credentials"
    );
    if !secure {
        // `rsplit_once` would cut inside `[::1]`, which has no port.
        let local = ["127.0.0.1", "[::1]", "localhost"].iter().any(|host| {
            authority.strip_prefix(host).is_some_and(|port| {
                port.is_empty()
                    || port
                        .strip_prefix(':')
                        .is_some_and(|port| port.parse::<u16>().is_ok())
            })
        });
        assert!(local, "{requested:?} is http to another host");
    }
}

/// Checks a URL a package manifest names.
fn check_url(text: &str) {
    let accepted = check_remote_url(text).ok();
    if let Some(url) = &accepted {
        check_requested(url.as_str());
        let (scheme, authority) = scheme_and_authority(text)
            .unwrap_or_else(|| panic!("{text:?} was accepted without a scheme"));
        assert!(
            matches!(scheme.as_str(), "https" | "http"),
            "{text:?} was accepted with scheme {scheme:?}"
        );
        assert!(
            url.as_str().starts_with(&format!("{scheme}://")),
            "{text:?} is requested over another scheme"
        );
        assert!(
            !has_credentials(&authority),
            "{text:?} was accepted with credentials"
        );
        let again = check_remote_url(url.as_str()).ok();
        assert_eq!(again.as_ref(), Some(url), "{text:?} does not read back");
    }
    if let Some(host) = plain_https_host(text) {
        let url = accepted
            .as_ref()
            .unwrap_or_else(|| panic!("plain {text:?} was refused"));
        let rest = url.as_str().strip_prefix("https://").unwrap_or_default();
        assert_eq!(
            rest.split('/').next(),
            Some(host),
            "{text:?} goes to another host"
        );
    }
    // A library's check is the stricter one: it accepts nothing this one
    // refuses, and no `http:` at all.
    if let Ok(url) = check_owner_artifact_url(text) {
        assert_eq!(
            accepted.as_ref(),
            Some(&url),
            "{text:?} passes the stricter check only"
        );
        assert!(
            url.as_str().starts_with("https://"),
            "{text:?} is not https"
        );
    }
}

/// Checks who a recorded coordinate says named the package's URL.
fn check_coordinate(text: &str) {
    let source = ArtifactSource::of_coordinate(text);
    let trimmed = text.trim();
    let index = trimmed
        .strip_prefix("registry:")
        .and_then(|rest| rest.split_once('#'))
        .map(|(index, _)| index);
    match source {
        ArtifactSource::LocalFiles => {
            if text.is_empty() || trimmed.starts_with("local:") {
                return;
            }
            let index =
                index.unwrap_or_else(|| panic!("{text:?} may name files without a local index"));
            assert!(
                index.starts_with("file://") || !index.contains("://"),
                "{text:?}: an index at an address may name files"
            );
            assert!(
                check_remote_url(index).is_err(),
                "{text:?}: a fetched index may name files"
            );
        }
        ArtifactSource::Registry => {
            assert!(
                !text.is_empty() && !trimmed.starts_with("local:"),
                "{text:?}: the operator's own archive counts as a registry's"
            );
        }
    }
    if index.is_some_and(|index| plain_https_host(index).is_some()) {
        assert_eq!(
            source,
            ArtifactSource::Registry,
            "{text:?}: a fetched index may name files"
        );
    }
}

/// Runs the oracle on one input.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((kind, rest)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(rest) else {
        return;
    };
    if *kind == 0 {
        check_url(text);
    } else {
        check_coordinate(text);
    }
}
