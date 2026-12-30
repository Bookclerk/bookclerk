//! Shared oracle for the `client_address` fuzz target and the
//! `bookclerk-config` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Failed sign-ins are counted per client address. Behind a reverse proxy
//! the daemon reads that address from `X-Forwarded-For` or `Forwarded`,
//! headers a client can send as well, so a client that could choose what is
//! read could count its guesses as someone else's, or as a new client each
//! time. The input's first line is the address the connection came from, the
//! second the trusted proxies separated by commas, and each line after that
//! one header.
//!
//! `bookclerk_config::client_address_key` is checked against this file's own
//! reading of the lines, and:
//!
//! - a connection from anything but a trusted proxy counts as itself,
//!   whatever its headers say;
//! - headers put in front of the ones that decided change nothing;
//! - the address a trusted proxy adds last is the client, whatever text came
//!   before it.

use std::net::IpAddr;

use bookclerk_config::{client_address_key, peer_is_trusted};

/// Largest input worth checking, in bytes.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// An address from the documentation range, standing for a client.
const CLIENT: &str = "198.51.100.9";

/// The bits of an address, most significant first.
fn bits(ip: IpAddr) -> Vec<bool> {
    let octets = match ip {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    };
    octets
        .into_iter()
        .flat_map(|octet| (0..8).rev().map(move |bit| octet >> bit & 1 == 1))
        .collect()
}

/// Whether `ip` is one of `trusted`: an address, or a network and how many
/// leading bits name it.
fn trusts(ip: IpAddr, trusted: &[String]) -> bool {
    trusted.iter().any(|entry| {
        let entry = entry.trim();
        let (base, length) = match entry.split_once('/') {
            Some((base, length)) => match length.parse::<u8>() {
                Ok(length) => (base, Some(usize::from(length))),
                Err(_) => return false,
            },
            None => (entry, None),
        };
        let Ok(base) = base.parse::<IpAddr>() else {
            return false;
        };
        let (base, ip) = (bits(base), bits(ip));
        let length = length.unwrap_or(base.len());
        base.len() == ip.len() && length <= base.len() && base[..length] == ip[..length]
    })
}

/// The key `ip` is counted under: an IPv4 address (also one written inside an
/// IPv6 one) and loopback as themselves, else the IPv6 network's first half.
fn key_of(ip: IpAddr) -> String {
    let v6 = match ip {
        IpAddr::V4(ip) => return ip.to_string(),
        IpAddr::V6(ip) => ip,
    };
    if let Some(ip) = v6.to_ipv4_mapped() {
        return ip.to_string();
    }
    if v6 == std::net::Ipv6Addr::LOCALHOST {
        return v6.to_string();
    }
    let [a, b, c, d, ..] = v6.segments();
    format!("{}/64", std::net::Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
}

/// The values of the headers called `name`, or `None` when one is not
/// printable text.
fn values(headers: &[(String, Vec<u8>)], name: &str) -> Option<Vec<String>> {
    let named = headers
        .iter()
        .filter(|(header, _)| header.to_ascii_lowercase() == name);
    named
        .map(|(_, value)| {
            let printable = value.iter().all(|b| *b == b'\t' || (32..127).contains(b));
            String::from_utf8(value.clone()).ok().filter(|_| printable)
        })
        .collect()
}

/// The address text of a `Forwarded` element: its first `for`, without
/// quotes, and without the brackets or port around an address.
fn forwarded_for(element: &str) -> Option<String> {
    let value = element
        .split(';')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("for"))
        .map(|(_, value)| value.trim().trim_matches('"').to_owned())?;
    if let Some(inside) = value.strip_prefix('[') {
        return inside.find(']').map(|end| inside[..end].to_owned());
    }
    if value.matches(':').count() == 1 {
        return value.split(':').next().map(str::to_owned);
    }
    Some(value)
}

/// The client the headers name, read from the end the proxies wrote.
fn named(headers: &[(String, Vec<u8>)], trusted: &[String]) -> Option<IpAddr> {
    let split = |lines: Vec<String>| -> Vec<String> {
        let hops = lines.iter().flat_map(|line| line.split(','));
        hops.map(str::to_owned).collect()
    };
    let has = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("x-forwarded-for"));
    let mut hops = if has {
        split(values(headers, "x-forwarded-for")?)
    } else {
        split(values(headers, "forwarded")?)
            .iter()
            .map(|element| forwarded_for(element))
            .collect::<Option<_>>()?
    };
    let mut last = None;
    while let Some(hop) = hops.pop() {
        let ip = hop.trim().parse().ok()?;
        last = Some(ip);
        if !trusts(ip, trusted) {
            break;
        }
    }
    last
}

/// The key the daemon counts a request with these headers under.
fn key(peer: Option<IpAddr>, headers: &[(String, Vec<u8>)], trusted: &[String]) -> String {
    let headers = headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_slice()));
    client_address_key(peer, headers, trusted)
}

/// Checks one input; returns whether the headers named the client.
///
/// # Panics
///
/// When an invariant above does not hold.
#[must_use]
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let mut lines = data.split(|b| *b == b'\n');
    let mut text = || String::from_utf8_lossy(lines.next().unwrap_or_default()).into_owned();
    let peer = text().trim().parse::<IpAddr>().ok();
    let trusted: Vec<String> = text().split(',').map(str::to_owned).collect();
    let headers: Vec<(String, Vec<u8>)> = lines
        .map(|line| {
            let at = line.iter().position(|b| *b == b':').unwrap_or(line.len());
            let value = line.get(at + 1..).unwrap_or_default();
            (
                String::from_utf8_lossy(&line[..at]).into_owned(),
                value.to_vec(),
            )
        })
        .collect();

    let got = key(peer, &headers, &trusted);
    let Some(peer) = peer else {
        assert_eq!(got, "unknown");
        return false;
    };
    let from_proxy = trusts(peer, &trusted);
    assert_eq!(peer_is_trusted(peer, &trusted), from_proxy, "{peer}");
    let client = named(&headers, &trusted).filter(|_| from_proxy);
    assert_eq!(got, key_of(client.unwrap_or(peer)), "{headers:?}");
    if !from_proxy {
        return false;
    }

    let header = |name: &str, value: &str| (name.to_owned(), value.as_bytes().to_vec());
    // A client sends these; the proxy's own follow.
    if client.is_some_and(|ip| !trusts(ip, &trusted)) {
        let mut forged = vec![
            header("X-Forwarded-For", "203.0.113.1, 203.0.113.2"),
            header("Forwarded", "for=203.0.113.1"),
        ];
        let by_list = headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("x-forwarded-for"));
        if !by_list {
            // Only `X-Forwarded-For` is read when both are there.
            forged.remove(0);
        }
        forged.extend(headers.iter().cloned());
        assert_eq!(key(Some(peer), &forged, &trusted), got, "forged in front");
    }
    if values(&headers, "x-forwarded-for").is_some()
        && CLIENT.parse().is_ok_and(|client| !trusts(client, &trusted))
    {
        let mut added = headers.clone();
        added.push(header("x-forwarded-for", CLIENT));
        assert_eq!(key(Some(peer), &added, &trusted), CLIENT, "added last");
    }
    client.is_some()
}
