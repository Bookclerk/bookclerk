//! Shared oracle for the `local_access` fuzz target and the
//! `bookclerk-secrets` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a caller sends with `POST
//! /api/config/master-key/recovery-copy`: the headers that show whether it
//! reached the daemon directly, and the auth password. The input is one byte
//! for the peer's address, header lines (`name:value`), an empty line and the
//! password.
//!
//! The invariants: a caller is on this computer exactly when it connects from
//! a loopback address, sends no header a proxy adds, and sends one `Host`
//! that is, byte for byte, one of the names of this computer with or without
//! a port. The copy of a key the auth password wraps is given exactly for
//! that password, wherever the caller is; the copy of any other key exactly
//! on this computer, whatever password came along.

use std::net::SocketAddr;

use bookclerk_secrets::local_access::{is_direct_loopback, RecoveryCopyRefusal, RecoveryCopyRule};

/// The auth password in use.
const IN_USE: &str = "correct horse";

/// The peers an input can choose, and whether each is a loopback address.
const PEERS: [(&str, bool); 6] = [
    ("127.0.0.1:50000", true),
    ("[::1]:50000", true),
    ("127.8.9.10:50000", true),
    ("192.0.2.7:50000", false),
    ("[2001:db8::7]:50000", false),
    ("0.0.0.0:50000", false),
];

/// What an input was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowed {
    /// The caller counts as being on this computer.
    pub here: bool,
    /// The caller knew the auth password.
    pub password: bool,
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The peer's number, header lines, an empty line and the password.
///
/// # Returns
///
/// What the caller was given.
///
/// # Panics
///
/// When the boundary disagrees with the oracle.
pub fn check(data: &[u8]) -> Allowed {
    let (number, rest) = data.split_first().unwrap_or((&b'0', &[]));
    let (peer, loopback) = PEERS[usize::from(*number) % PEERS.len()];
    let peer: SocketAddr = peer.parse().expect("a socket address");
    let end = rest.windows(2).position(|pair| pair == b"\n\n");
    let (head, password) = match end {
        Some(end) => (&rest[..end], Some(&rest[end + 2..])),
        None => (rest, None),
    };
    let headers: Vec<(String, &[u8])> = head
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let colon = line.iter().position(|byte| *byte == b':')?;
            Some((
                String::from_utf8_lossy(&line[..colon]).into_owned(),
                &line[colon + 1..],
            ))
        })
        .collect();

    let here = loopback && no_proxy(&headers) && one_local_host(&headers);
    assert_eq!(
        is_direct_loopback(peer, headers.iter().map(|(name, value)| (&**name, *value))),
        here,
        "{peer} {headers:?}"
    );

    // A password arrives as a JSON string, so as text.
    let given = password.map(String::from_utf8_lossy);
    let given = given.as_deref();
    let right = given == Some(IN_USE);
    let wrapped = RecoveryCopyRule::of(true, here).check(given, Some(IN_USE));
    assert_eq!(wrapped.is_ok(), right, "{given:?}");
    assert_eq!(
        wrapped == Err(RecoveryCopyRefusal::PasswordMissing),
        given.is_none_or(str::is_empty)
    );
    // With no password in use, none is right.
    assert!(RecoveryCopyRule::of(true, here).check(given, None).is_err());
    for in_use in [None, Some(IN_USE)] {
        let unwrapped = RecoveryCopyRule::of(false, here).check(given, in_use);
        let expected = if here {
            Ok(())
        } else {
            Err(RecoveryCopyRefusal::NotHere)
        };
        assert_eq!(unwrapped, expected);
    }
    Allowed {
        here,
        password: right,
    }
}

/// Whether no header is one a reverse proxy adds.
fn no_proxy(headers: &[(String, &[u8])]) -> bool {
    headers.iter().all(|(name, _)| {
        let starts = |prefix: &str| {
            name.get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        };
        !["forwarded", "via", "x-real-ip"]
            .iter()
            .any(|proxy| name.eq_ignore_ascii_case(proxy))
            && !starts("x-forwarded-")
    })
}

/// Whether there is one `Host`, and it names this computer.
fn one_local_host(headers: &[(String, &[u8])]) -> bool {
    let hosts: Vec<&[u8]> = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| *value)
        .collect();
    let [host] = hosts[..] else { return false };
    let blank = |byte: &u8| *byte == b' ' || *byte == b'\t';
    let start = host.iter().take_while(|byte| blank(byte)).count();
    let end = host.iter().rev().take_while(|byte| blank(byte)).count();
    let host = host.get(start..host.len() - end).unwrap_or_default();
    // The name ends at the last `]`, or else at the first colon.
    let name_end = match host.iter().rposition(|byte| *byte == b']') {
        Some(bracket) => bracket + 1,
        None => host
            .iter()
            .position(|byte| *byte == b':')
            .unwrap_or(host.len()),
    };
    let (name, port) = host.split_at(name_end);
    is_local_name(name) && (port.is_empty() || is_colon_and_port(port))
}

/// Whether `name` is a name of this computer.
fn is_local_name(name: &[u8]) -> bool {
    if name.eq_ignore_ascii_case(b"localhost") || name == b"127.0.0.1" {
        return true;
    }
    // An IPv6 literal, as the standard library reads a socket address.
    name.starts_with(b"[")
        && std::str::from_utf8(name)
            .ok()
            .filter(|name| !name.contains('%'))
            .and_then(|name| format!("{name}:1").parse::<std::net::SocketAddrV6>().ok())
            .is_some_and(|address| address.ip().octets() == LOOPBACK)
}

/// The IPv6 loopback address.
const LOOPBACK: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

/// Whether `text` is a colon and a decimal number up to 65535.
fn is_colon_and_port(text: &[u8]) -> bool {
    let digits = &text[1..];
    text[0] == b':'
        && !digits.is_empty()
        && digits.iter().all(u8::is_ascii_digit)
        && digits.iter().fold(0u32, |port, digit| {
            (port * 10 + u32::from(digit - b'0')).min(100_000)
        }) <= 65_535
}
