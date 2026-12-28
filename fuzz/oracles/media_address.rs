//! Shared oracle for the `media_address` fuzz target and the
//! `bookclerk-plugin-manifest` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A plugin names covers, pictures and samples that another plugin with a
//! grant for every public host fetches later. The input is text: lines
//! `d:<domain>`, `t:<tcp host>` and `m:<media host>` build the naming
//! plugin's approval, and everything from the first other line on is the
//! address. The invariants on an accepted address, read here by hand rather
//! than with a URL parser:
//!
//! - it starts with `https://`, and its authority is only a host: no
//!   credentials, port, brackets, percent signs, spaces or controls;
//! - the host is a name, not an address (its last label is not a number)
//!   and not a loopback name;
//! - some approved pattern covers the host, compared label by label, and
//!   with no approval nothing is accepted;
//! - checking the accepted form again gives it back unchanged, so what was
//!   checked is what is fetched.

use bookclerk_plugin_manifest::{
    normalize_domain_pattern, normalize_media_host, normalize_tcp_host, split_domain_entry,
    EgressPolicy, MediaAddresses, NetworkMode, TcpGrant,
};

/// Whether `pattern` (normalized, without a port) covers `host`, by labels.
fn covers(pattern: &str, host: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let host: Vec<&str> = host.split('.').collect();
    match pattern.strip_prefix("*.") {
        Some(suffix) => host.ends_with(&suffix.split('.').collect::<Vec<_>>()),
        None => host == pattern.split('.').collect::<Vec<_>>(),
    }
}

/// Runs every invariant on one input.
pub fn check(data: &[u8]) {
    let Ok(mut rest) = std::str::from_utf8(data) else {
        return;
    };
    let mut egress = EgressPolicy {
        mode: NetworkMode::Outbound,
        ..EgressPolicy::deny()
    };
    let mut media = Vec::new();
    // The normalized patterns that may cover an https address.
    let mut approved: Vec<String> = Vec::new();
    while let Some((line, after)) = rest.split_once('\n') {
        if let Some(domain) = line.strip_prefix("d:") {
            egress.domains.extend(normalize_domain_pattern(domain));
            if let Some(entry) = normalize_domain_pattern(domain) {
                if let Some((host, None | Some(443))) = split_domain_entry(&entry) {
                    approved.push(host.to_string());
                }
            }
        } else if let Some(host) = line.strip_prefix("t:") {
            if let Some(host) = normalize_tcp_host(host) {
                approved.push(host.clone());
                egress.tcp.push(TcpGrant {
                    host,
                    ports: vec![443],
                });
            }
        } else if let Some(host) = line.strip_prefix("m:") {
            approved.extend(normalize_media_host(host));
            media.push(host.to_string());
        } else {
            break;
        }
        rest = after;
    }
    let addresses = MediaAddresses::new(egress, media);
    let Some(kept) = addresses.accept(rest) else {
        return;
    };
    let after_scheme = kept.strip_prefix("https://").expect("an https address");
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    assert!(
        !authority.is_empty()
            && !authority.contains(|c: char| {
                matches!(c, '@' | ':' | '[' | ']' | '%' | '\\')
                    || c.is_whitespace()
                    || c.is_control()
            }),
        "more than a host in {kept:?}"
    );
    let host = authority.trim_end_matches('.');
    let last = host.rsplit('.').next().unwrap_or("");
    assert!(
        !last.is_empty() && !last.bytes().all(|b| b.is_ascii_digit()),
        "an address, not a name, in {kept:?}"
    );
    assert!(
        host != "localhost" && !host.ends_with(".localhost"),
        "a loopback name in {kept:?}"
    );
    assert!(
        approved.iter().any(|pattern| covers(pattern, host)),
        "{kept:?} is outside {approved:?}"
    );
    assert_eq!(
        addresses.accept(&kept).as_deref(),
        Some(kept.as_str()),
        "not a fixed point"
    );
}
