//! Which user's program made a loopback connection, on Linux.
//!
//! The kernel lists every TCP socket with the id of the user that made it
//! in `/proc/net/tcp` and `/proc/net/tcp6`. The browser's socket is the row
//! whose own address is our peer and whose remote address is our end.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Whether the program at `peer` runs as the same user as this daemon.
///
/// # Arguments
///
/// * `peer` - The other end of an accepted loopback connection.
/// * `local` - The accepted socket's own address.
///
/// # Returns
///
/// `false` too when the kernel's list cannot be read or lacks the
/// connection.
pub(crate) fn is_own_user(peer: SocketAddr, local: SocketAddr) -> bool {
    let Some(own) = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| effective_uid(&status))
    else {
        return false;
    };
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|table| std::fs::read_to_string(table).ok())
        .find_map(|table| uid_of(&table, peer, local))
        == Some(own)
}

/// The effective user id in a `/proc/<pid>/status` text: the second number
/// of its `Uid:` line.
fn effective_uid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// The user id of the socket that is bound to `own` and connected to
/// `remote` in a `/proc/net/tcp` or `/proc/net/tcp6` text.
fn uid_of(table: &str, own: SocketAddr, remote: SocketAddr) -> Option<u32> {
    table.lines().skip(1).find_map(|row| {
        // sl, local address, remote address, state, queues, timer,
        // retransmits, uid, …
        let mut fields = row.split_whitespace().skip(1);
        let is_it = same(address(fields.next()?)?, own) && same(address(fields.next()?)?, remote);
        is_it.then(|| fields.nth(4)?.parse().ok()).flatten()
    })
}

/// Whether two socket addresses are the same endpoint, with an IPv4 address
/// equal to its IPv6-mapped form.
fn same(a: SocketAddr, b: SocketAddr) -> bool {
    a.port() == b.port() && a.ip().to_canonical() == b.ip().to_canonical()
}

/// Reads `0100007F:2253`: the address as 32-bit words in this machine's byte
/// order, and the port, in hex.
fn address(text: &str) -> Option<SocketAddr> {
    let (ip, port) = text.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let mut octets = [0u8; 16];
    let words = ip.len() / 8;
    if !ip.is_ascii() || ip.len() % 8 != 0 {
        return None;
    }
    for word in 0..words {
        let value = u32::from_str_radix(ip.get(word * 8..word * 8 + 8)?, 16).ok()?;
        octets
            .get_mut(word * 4..word * 4 + 4)?
            .copy_from_slice(&value.to_ne_bytes());
    }
    let ip = match words {
        1 => IpAddr::V4(Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3])),
        4 => IpAddr::V6(Ipv6Addr::from(octets)),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    /// One row as the kernel prints it.
    fn row(own: SocketAddr, remote: SocketAddr, uid: u32) -> String {
        let hex = |addr: SocketAddr| {
            let octets = match addr.ip() {
                IpAddr::V4(ip) => ip.octets().to_vec(),
                IpAddr::V6(ip) => ip.octets().to_vec(),
            };
            let words: String = octets
                .chunks(4)
                .map(|w| format!("{:08X}", u32::from_ne_bytes(w.try_into().unwrap())))
                .collect();
            format!("{words}:{:04X}", addr.port())
        };
        format!(
            "   0: {} {} 01 00000000:00000000 00:00000000 00000000  {uid}        0 1234 1",
            hex(own),
            hex(remote)
        )
    }

    #[test]
    fn the_browsers_end_names_the_user() {
        let daemon: SocketAddr = "127.0.0.1:8787".parse().unwrap();
        let browser: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        let other: SocketAddr = "127.0.0.1:50001".parse().unwrap();
        // The daemon's own end of the same connection is not the answer.
        let table = [
            "  sl  local_address rem_address   st".to_owned(),
            row(daemon, browser, 0),
            row(other, daemon, 1002),
            row(browser, daemon, 1001),
        ]
        .join("\n");
        assert_eq!(uid_of(&table, browser, daemon), Some(1001));
        assert_eq!(uid_of(&table, other, daemon), Some(1002));
        let missing = "127.0.0.1:50002".parse().unwrap();
        assert_eq!(uid_of(&table, missing, daemon), None);

        // An IPv4 browser of a dual-stack socket.
        let mapped: SocketAddr = "[::ffff:127.0.0.1]:8787".parse().unwrap();
        assert_eq!(uid_of(&table, browser, mapped), Some(1001));
        let six: SocketAddr = "[::1]:8787".parse().unwrap();
        let six_browser: SocketAddr = "[::1]:50000".parse().unwrap();
        let table = format!("head\n{}", row(six_browser, six, 7));
        assert_eq!(uid_of(&table, six_browser, six), Some(7));
        assert_eq!(uid_of(&table, browser, daemon), None);
    }

    #[test]
    fn rows_that_are_not_understood_match_nothing() {
        let at: SocketAddr = "127.0.0.1:8787".parse().unwrap();
        for bad in [
            "",
            "x",
            "0: zz:1 zz:1",
            "0: 0100007F 0100007F",
            "0: 0100007F:2253",
        ] {
            assert_eq!(uid_of(&format!("head\n{bad}"), at, at), None, "{bad}");
        }
        assert_eq!(effective_uid("Name:\tx\nUid:\t1\t2\t3\t4\n"), Some(2));
        assert_eq!(effective_uid("Uid:\t1\n"), None);
    }

    #[test]
    fn this_programs_own_connection_is_its_users() {
        for bind in ["127.0.0.1:0", "[::1]:0"] {
            let Ok(listener) = TcpListener::bind(bind) else {
                continue;
            };
            let browser = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (accepted, peer) = listener.accept().unwrap();
            assert!(is_own_user(peer, accepted.local_addr().unwrap()));
            drop(browser);
        }
        let nobody = "127.0.0.1:1".parse().unwrap();
        assert!(!is_own_user(nobody, nobody));
    }
}
