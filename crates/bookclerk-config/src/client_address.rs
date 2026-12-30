//! Which client a request came from, as sign-in throttling counts it.
//!
//! The daemon sees the address a connection came from. Behind a reverse
//! proxy that is the proxy, so when the operator names the proxy in
//! `daemon.trusted_proxies` the client is read from the headers the proxy
//! adds. Those headers also carry whatever the client itself sent, so the
//! functions here are sans-IO and are fuzzed (`client_address`).

use std::net::IpAddr;

/// Whether an address matches a trusted-proxy entry (exact address or CIDR).
///
/// # Arguments
///
/// * `peer` - The address to look for.
/// * `trusted_proxies` - `daemon.trusted_proxies` entries. An entry that is
///   neither an address nor a CIDR matches nothing.
#[must_use]
pub fn peer_is_trusted(peer: IpAddr, trusted_proxies: &[String]) -> bool {
    trusted_proxies.iter().any(|entry| {
        let entry = entry.trim();
        if entry.is_empty() {
            return false;
        }
        if let Ok(cidr_ip) = entry.parse::<IpAddr>() {
            return cidr_ip == peer;
        }
        // Prefix match for CIDR forms like `10.0.0.0/8`.
        if let Some((base, bits)) = entry.split_once('/') {
            if let (Ok(base_ip), Ok(prefix)) = (base.parse::<IpAddr>(), bits.parse::<u8>()) {
                return ip_in_prefix(peer, base_ip, prefix);
            }
        }
        false
    })
}

/// Whether `ip` falls in the IPv4/IPv6 prefix; mixed families and oversized prefixes fail closed.
fn ip_in_prefix(ip: IpAddr, base: IpAddr, prefix: u8) -> bool {
    match (ip, base) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            if prefix > 32 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            if prefix > 128 {
                return false;
            }
            let a = u128::from(a);
            let b = u128::from(b);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            (a & mask) == (b & mask)
        }
        _ => false,
    }
}

/// The key a request's client is counted under when sign-ins are throttled.
///
/// # Arguments
///
/// * `peer` - The address the connection came from, when known.
/// * `headers` - The request's header names and values, in order. Read only
///   when `peer` is a trusted proxy.
/// * `trusted_proxies` - `daemon.trusted_proxies` entries (addresses or CIDRs).
///
/// # Returns
///
/// The client's IPv4 address or IPv6 `/64` network, or `"unknown"` without a
/// peer.
#[must_use]
pub fn client_address_key<'h>(
    peer: Option<IpAddr>,
    headers: impl IntoIterator<Item = (&'h str, &'h [u8])>,
    trusted_proxies: &[String],
) -> String {
    let Some(peer) = peer else {
        return String::from("unknown");
    };
    if peer_is_trusted(peer, trusted_proxies) {
        if let Some(client) = forwarded_client_ip(headers, trusted_proxies) {
            return client_network(client);
        }
    }
    client_network(peer)
}

/// The throttle key of a client address.
///
/// A provider gives one customer at least an IPv6 `/64`, whose hosts can use
/// any of its 2^64 addresses, so the whole network is one client. An IPv4
/// client of a dual-stack socket (`::ffff:a.b.c.d`) is keyed as IPv4, and
/// loopback as itself.
fn client_network(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V6(v6) if !v6.is_loopback() => {
            let network = u128::from(v6) & !u128::from(u64::MAX);
            format!("{}/64", std::net::Ipv6Addr::from(network))
        }
        ip @ (IpAddr::V4(_) | IpAddr::V6(_)) => ip.to_string(),
    }
}

/// Client IP a chain of trusted reverse proxies reports, read from
/// `X-Forwarded-For` (preferred) or RFC 7239 `Forwarded`.
///
/// Each proxy appends the address it received the request from, so only the
/// right-hand end of the chain was written by proxies the operator trusts;
/// anything to the left of that came from the client and may be forged. The
/// hops are therefore read from right to left, skipping every hop that is
/// itself a trusted proxy, and the first hop that is not is the client.
///
/// # Arguments
///
/// * `headers` - request header names and values; every `X-Forwarded-For` (or `Forwarded`)
///   line counts, in order, as one chain.
/// * `trusted_proxies` - `daemon.trusted_proxies` entries (addresses or CIDRs).
///
/// # Returns
///
/// The client address, the leftmost hop when every hop is a trusted proxy, or
/// `None` when the header is absent, not text, or a hop that would have to be
/// read is not an IP address (the caller then keys on the peer).
fn forwarded_client_ip<'h>(
    headers: impl IntoIterator<Item = (&'h str, &'h [u8])>,
    trusted_proxies: &[String],
) -> Option<IpAddr> {
    let (mut x_forwarded_for, mut forwarded) = (Vec::new(), Vec::new());
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("x-forwarded-for") {
            x_forwarded_for.push(value);
        } else if name.eq_ignore_ascii_case("forwarded") {
            forwarded.push(value);
        }
    }
    let text = |lines: Vec<&'h [u8]>| -> Option<Vec<&'h str>> {
        lines.into_iter().map(header_text).collect()
    };
    if !x_forwarded_for.is_empty() {
        let lines = text(x_forwarded_for)?;
        return client_from_hops(
            lines.iter().flat_map(|line| line.split(',')),
            trusted_proxies,
        );
    }
    let hops: Vec<&str> = text(forwarded)?
        .into_iter()
        .flat_map(|line| line.split(','))
        .map(forwarded_element_for)
        .collect::<Option<_>>()?;
    client_from_hops(hops.into_iter(), trusted_proxies)
}

/// A header value as text: visible ASCII, spaces and tabs, or `None`.
fn header_text(value: &[u8]) -> Option<&str> {
    value
        .iter()
        .all(|byte| matches!(byte, b'\t' | b' '..=b'~'))
        .then(|| std::str::from_utf8(value).ok())?
}

/// The node of one RFC 7239 `Forwarded` element's first `for=` parameter,
/// with any quotes, IPv6 brackets and port removed; `None` when the element
/// has none, or its bracket is never closed.
fn forwarded_element_for(element: &str) -> Option<&str> {
    let value = element.split(';').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("for")
            .then(|| value.trim().trim_matches('"'))
    })?;
    if let Some(rest) = value.strip_prefix('[') {
        return rest.split_once(']').map(|(inside, _)| inside);
    }
    // An IPv4 node may carry `:port`; a bare IPv6 node is not allowed
    // unbracketed, so a value with more than one `:` is left whole and
    // fails to parse as an address.
    match value.split_once(':') {
        Some((host, port)) if !port.contains(':') => Some(host),
        _ => Some(value),
    }
}

/// Walk proxy hops (leftmost first) from the right and return the first
/// address that is not a trusted proxy.
///
/// # Arguments
///
/// * `hops` - one entry per hop, leftmost (claimed client) first.
/// * `trusted_proxies` - `daemon.trusted_proxies` entries.
///
/// # Returns
///
/// The rightmost untrusted address; the leftmost address when every hop is
/// trusted; `None` when there are no hops or a hop reached before an
/// untrusted address is not an IP address.
fn client_from_hops<'a>(
    hops: impl DoubleEndedIterator<Item = &'a str>,
    trusted_proxies: &[String],
) -> Option<IpAddr> {
    let mut leftmost = None;
    for hop in hops.rev() {
        let ip = hop.trim().parse::<IpAddr>().ok()?;
        if !peer_is_trusted(ip, trusted_proxies) {
            return Some(ip);
        }
        leftmost = Some(ip);
    }
    leftmost
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Headers holding one line per value of `name`, in order.
    fn header_lines<'h>(name: &'h str, lines: &[&'h str]) -> Vec<(&'h str, &'h [u8])> {
        lines.iter().map(|line| (name, line.as_bytes())).collect()
    }

    #[test]
    fn spoofed_leftmost_forwarded_for_is_ignored() {
        // nginx's `$proxy_add_x_forwarded_for` appends the real client to
        // whatever the client sent, so the forged value is on the left.
        let headers = header_lines("x-forwarded-for", &["198.51.100.7, 203.0.113.10"]);
        let peer = "10.0.0.1".parse().unwrap();
        let key = client_address_key(Some(peer), headers.iter().copied(), &["10.0.0.1".into()]);
        assert_eq!(key, "203.0.113.10");
    }

    #[test]
    fn forwarded_for_skips_every_trusted_hop() {
        let headers = header_lines(
            "x-forwarded-for",
            &["198.51.100.7, 203.0.113.10", "10.0.0.2"],
        );
        let peer = "10.0.0.1".parse().unwrap();
        let trusted = ["10.0.0.0/24".to_string()];
        assert_eq!(
            client_address_key(Some(peer), headers.iter().copied(), &trusted),
            "203.0.113.10"
        );
        let all_trusted = header_lines("x-forwarded-for", &["10.0.0.9, 10.0.0.2"]);
        assert_eq!(
            client_address_key(Some(peer), all_trusted.iter().copied(), &trusted),
            "10.0.0.9"
        );
    }

    #[test]
    fn unreadable_forwarded_for_hop_falls_back_to_the_peer() {
        let peer = "10.0.0.1".parse().unwrap();
        let trusted = ["10.0.0.1".to_string()];
        let garbage = header_lines("x-forwarded-for", &["203.0.113.10, unknown"]);
        assert_eq!(
            client_address_key(Some(peer), garbage.iter().copied(), &trusted),
            "10.0.0.1"
        );
        // A bad hop left of the client is never read.
        let left_garbage = header_lines("x-forwarded-for", &["unknown, 203.0.113.10"]);
        assert_eq!(
            client_address_key(Some(peer), left_garbage.iter().copied(), &trusted),
            "203.0.113.10"
        );
        let empty = header_lines("x-forwarded-for", &[""]);
        assert_eq!(
            client_address_key(Some(peer), empty.iter().copied(), &trusted),
            "10.0.0.1"
        );
    }

    #[test]
    fn rfc7239_forwarded_uses_rightmost_untrusted_for() {
        let peer = "10.0.0.1".parse().unwrap();
        let trusted = ["10.0.0.0/24".to_string()];
        let headers = header_lines(
            "forwarded",
            &[
                "for=198.51.100.7;proto=https, For=\"[2001:db8::5]:4711\"",
                "for=10.0.0.2:80;by=10.0.0.1",
            ],
        );
        assert_eq!(
            client_address_key(Some(peer), headers.iter().copied(), &trusted),
            "2001:db8::/64"
        );
        let v4 = header_lines("forwarded", &["for=198.51.100.7, for=203.0.113.10:443"]);
        assert_eq!(
            client_address_key(Some(peer), v4.iter().copied(), &trusted),
            "203.0.113.10"
        );
        let obfuscated = header_lines("forwarded", &["for=203.0.113.10, for=_hidden"]);
        assert_eq!(
            client_address_key(Some(peer), obfuscated.iter().copied(), &trusted),
            "10.0.0.1"
        );
        // A broken address does not make a later one in the element count.
        let unclosed = header_lines("forwarded", &["for=\"[2001:db8::5;for=203.0.113.10"]);
        assert_eq!(
            client_address_key(Some(peer), unclosed.iter().copied(), &trusted),
            "10.0.0.1"
        );
        let no_for = header_lines("forwarded", &["proto=https"]);
        assert_eq!(
            client_address_key(Some(peer), no_for.iter().copied(), &trusted),
            "10.0.0.1"
        );
    }

    #[test]
    fn x_forwarded_for_wins_over_forwarded() {
        let peer = "10.0.0.1".parse().unwrap();
        let mut headers = header_lines("x-forwarded-for", &["203.0.113.10"]);
        headers.push(("forwarded", b"for=198.51.100.7"));
        assert_eq!(
            client_address_key(Some(peer), headers.iter().copied(), &["10.0.0.1".into()]),
            "203.0.113.10"
        );
    }
}
