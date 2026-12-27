//! Who counts as being on this computer, and who may take a recovery copy.
//!
//! Some answers are only for whoever is on the computer that holds the
//! library key: the daemon's proof of itself ([`crate::local_identity`]), a
//! sign-in link, and a recovery copy of a key no password protects. A
//! connection from a loopback address is not enough, because a reverse proxy
//! on the same computer makes those for everybody, so the request's headers
//! count too ([`is_direct_loopback`]).
//!
//! The rules read a request without any I/O, so the daemon, its tests and
//! the `local_access` fuzz target run the same code.

use std::net::{Ipv6Addr, SocketAddr};

/// Whether a request comes straight from a program on this computer, and not
/// through a proxy on it.
///
/// # Arguments
///
/// * `peer` - The address the connection came from.
/// * `headers` - The request's header lines, as names and values.
///
/// # Returns
///
/// True when the peer is a loopback address, no header is one a proxy adds
/// (`Forwarded`, `Via`, `X-Real-IP` or any `X-Forwarded-*`, whatever its
/// value), and the one `Host` names this computer.
pub fn is_direct_loopback<'a>(
    peer: SocketAddr,
    headers: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> bool {
    if !peer.ip().is_loopback() {
        return false;
    }
    let mut host = None;
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        let forwarded = matches!(name.as_str(), "forwarded" | "via" | "x-real-ip")
            || name.starts_with("x-forwarded-");
        if forwarded || (name == "host" && host.replace(value).is_some()) {
            return false;
        }
    }
    host.and_then(|host| std::str::from_utf8(host).ok())
        .is_some_and(|host| is_loopback_authority(host.trim_matches([' ', '\t'])))
}

/// Whether an authority is `localhost`, `127.0.0.1` or a bracketed IPv6
/// loopback address, alone or with a port.
fn is_loopback_authority(authority: &str) -> bool {
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split_once(']').is_some_and(|(address, port)| {
            address
                .parse::<Ipv6Addr>()
                .is_ok_and(|address| address.is_loopback())
                && port.strip_prefix(':').map_or(port.is_empty(), is_port)
        });
    }
    let (name, port) = match authority.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (authority, None),
    };
    (name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1") && port.is_none_or(is_port)
}

/// Whether `text` is a port: digits alone, up to 65535.
fn is_port(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit()) && text.parse::<u16>().is_ok()
}

/// What a caller has to show for a recovery copy of the library key, beside
/// being the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryCopyRule {
    /// Nothing: the caller is on the computer that holds the key.
    Nothing,
    /// The auth password that wraps `master.key`.
    AuthPassword,
    /// To be on the computer that holds the key; this caller is not.
    ThisComputer,
}

impl RecoveryCopyRule {
    /// The rule for one caller.
    ///
    /// # Arguments
    ///
    /// * `wrapped` - Whether the auth password wraps `master.key`.
    /// * `here` - Whether the caller is on the computer that holds it.
    #[must_use]
    pub fn of(wrapped: bool, here: bool) -> Self {
        match (wrapped, here) {
            (true, _) => Self::AuthPassword,
            (false, true) => Self::Nothing,
            (false, false) => Self::ThisComputer,
        }
    }

    /// Decides whether the caller may have the copy.
    ///
    /// # Arguments
    ///
    /// * `given` - The auth password the caller sent, if any.
    /// * `in_use` - The auth password in use, if there is one.
    ///
    /// # Errors
    ///
    /// Why the caller may not. Without a password in use every password is
    /// wrong.
    pub fn check(
        self,
        given: Option<&str>,
        in_use: Option<&str>,
    ) -> Result<(), RecoveryCopyRefusal> {
        match self {
            Self::Nothing => Ok(()),
            Self::ThisComputer => Err(RecoveryCopyRefusal::NotHere),
            Self::AuthPassword => {
                let given = given
                    .filter(|given| !given.is_empty())
                    .ok_or(RecoveryCopyRefusal::PasswordMissing)?;
                if in_use
                    .is_some_and(|in_use| constant_time_eq(given.as_bytes(), in_use.as_bytes()))
                {
                    Ok(())
                } else {
                    Err(RecoveryCopyRefusal::PasswordWrong)
                }
            }
        }
    }
}

/// Why a caller may not have a recovery copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryCopyRefusal {
    /// The caller is not on the computer that holds the key.
    NotHere,
    /// The auth password is needed, and none was sent.
    PasswordMissing,
    /// The auth password that was sent is not the one in use.
    PasswordWrong,
}

/// Length-checked XOR compare so secret checks do not leak via timing.
#[must_use]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a loopback caller whose `Host` headers are `hosts` counts.
    fn hosts_count(hosts: &[&str]) -> bool {
        let peer = "127.0.0.1:9".parse().unwrap();
        is_direct_loopback(peer, hosts.iter().map(|host| ("host", host.as_bytes())))
    }

    #[test]
    fn a_host_that_names_this_computer_counts() {
        for host in [
            "localhost",
            "LocalHost:8787",
            "127.0.0.1",
            "127.0.0.1:8787",
            "[::1]",
            "[::1]:8787",
        ] {
            assert!(hosts_count(&[host]), "{host}");
        }
    }

    #[test]
    fn any_other_host_does_not_count() {
        for host in [
            "",
            "evil.example",
            "localhost.evil.example",
            "localhost:",
            "localhost:+80",
            "localhost:65536",
            "user@localhost",
            "127.0.0.1:8787/x",
            "::1",
            "[::1]evil",
            "[::1]:8787evil",
            "[::1]:+80",
            "[::2]",
        ] {
            assert!(!hosts_count(&[host]), "{host}");
        }
        assert!(!hosts_count(&[]));
        assert!(!hosts_count(&["localhost", "evil.example"]));
    }

    #[test]
    fn the_auth_password_is_checked_only_for_a_wrapped_key() {
        let wrapped = RecoveryCopyRule::of(true, true);
        assert_eq!(wrapped.check(Some("right"), Some("right")), Ok(()));
        assert_eq!(
            wrapped.check(Some("wrong"), Some("right")),
            Err(RecoveryCopyRefusal::PasswordWrong)
        );
        assert_eq!(
            wrapped.check(Some("right"), None),
            Err(RecoveryCopyRefusal::PasswordWrong)
        );
        for missing in [None, Some("")] {
            assert_eq!(
                wrapped.check(missing, Some("right")),
                Err(RecoveryCopyRefusal::PasswordMissing)
            );
        }
        assert_eq!(RecoveryCopyRule::of(false, true).check(None, None), Ok(()));
        assert_eq!(
            RecoveryCopyRule::of(false, false).check(Some("right"), Some("right")),
            Err(RecoveryCopyRefusal::NotHere)
        );
    }
}
