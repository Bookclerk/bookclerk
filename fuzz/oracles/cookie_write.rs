//! Shared oracle for the `cookie_write` fuzz target and the
//! `bookclerk-config` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a request says about where it comes from, which
//! decides whether a session cookie may change something
//! ([`CookieWrite::allowed`]). The invariant: a write with a session cookie,
//! to a route that takes one, passes only when a browser would read the
//! library's host from its `Origin`, or from its `Referer` when it has no
//! `Origin`; an ordinary origin of that host always passes; and with neither
//! header it passes only when no address is configured. The library's host is
//! the configured one, and also the `Host` asked for when that is a loopback
//! address or none is configured.
//!
//! An input is a byte that picks the method, a byte that says which headers
//! are there (bits 0 to 3: `Cookie`, `Host`, `Origin`, `Referer`) and which
//! address is configured (bits 4 and 5), then the path, `Cookie`, `Host`,
//! `Origin` and `Referer`, a line each.

use bookclerk_config::{cookie_write_exempt, CookieWrite, LibraryAddress};

/// The methods an input picks from; the first four change something.
const METHODS: [&str; 7] = ["POST", "PUT", "PATCH", "DELETE", "GET", "HEAD", "OPTIONS"];

/// The configured addresses an input picks from, each with its host.
const ADDRESSES: [(LibraryAddress<'static>, Option<&str>); 4] = [
    (LibraryAddress::Unknown, None),
    (
        LibraryAddress::Public("https://bookclerk.example"),
        Some("bookclerk.example"),
    ),
    (
        LibraryAddress::Loopback("http://127.0.0.1:8787/"),
        Some("127.0.0.1:8787"),
    ),
    (
        LibraryAddress::Public("https://[::1]:8443/library"),
        Some("[::1]:8443"),
    ),
];

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The request, as the module says.
///
/// # Returns
///
/// True when the request may go on to its route.
///
/// # Panics
///
/// When the decision breaks the invariant.
pub fn check(data: &[u8]) -> bool {
    let [method, there, rest @ ..] = data else {
        return false;
    };
    let method = METHODS[usize::from(*method) % METHODS.len()];
    let (library, configured) = ADDRESSES[usize::from(there >> 4 & 3)];
    let mut lines = rest.split(|byte| *byte == b'\n');
    let mut line = || lines.next().unwrap_or_default();
    let Ok(path) = std::str::from_utf8(line()) else {
        return false;
    };
    let cookies = std::str::from_utf8(line()).ok().filter(|_| there & 1 != 0);
    let host = std::str::from_utf8(line()).ok().filter(|_| there & 2 != 0);
    let (origin, referer) = (line(), line());
    let origin = (there & 4 != 0).then_some(origin);
    let referer = (there & 8 != 0).then_some(referer);
    let allowed = CookieWrite {
        method,
        path,
        cookies,
        origin,
        referer,
        host,
        library,
    }
    .allowed();

    let exempt = takes_no_session(method, path);
    assert_eq!(cookie_write_exempt(method, path), exempt, "{method} {path}");
    let changes = METHODS[..4].contains(&method);
    if !changes || exempt || !cookies.is_some_and(names_a_session) {
        assert!(allowed, "{method} {path} {cookies:?}");
        return allowed;
    }

    let Some(from) = origin.or(referer) else {
        assert_eq!(allowed, configured.is_none(), "neither Origin nor Referer");
        return allowed;
    };
    let Ok(from) = std::str::from_utf8(from) else {
        assert!(!allowed, "an unreadable origin was taken: {from:?}");
        return allowed;
    };
    let asked_for = host.filter(|_| !matches!(library, LibraryAddress::Public(_)));
    let hosts: Vec<&str> = configured.into_iter().chain(asked_for).collect();
    if hosts.iter().all(|host| is_plain_host(host)) {
        let read = browser_host(from);
        assert!(
            !allowed || hosts.iter().any(|host| host.eq_ignore_ascii_case(read)),
            "{from:?} was taken for {hosts:?}"
        );
    }
    let ordinary = from
        .strip_prefix("https://")
        .or_else(|| from.strip_prefix("http://"))
        .is_some_and(|from| {
            is_plain_host(from) && hosts.iter().any(|host| host.eq_ignore_ascii_case(from))
        });
    assert!(allowed || !ordinary, "{from:?} was refused for {hosts:?}");
    allowed
}

/// The routes that take no session cookie, by path segment.
fn takes_no_session(method: &str, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    match segments.as_slice() {
        ["", "unsubscribe" | "hooks" | "player", _, ..]
        | ["", "api", "portal", "sign-in", _, ..]
        | ["", "oidc", "token" | "revoke"]
        | ["", "api", "portal", "redeem"]
        | ["", "api", "portal", "login", "integration"]
        | ["", "api", "auth", "login" | "bootstrap" | "tray-handoff"]
        | ["", "api", "auth", "tray-handoff", "prepare"]
        | ["", "api", "auth", "oidc", "callback"]
        | ["", "api", "auth", "totp", "login"]
        | ["", "api", "auth", "passkeys", "login", "begin" | "finish"] => true,
        ["", "api", "auth", "password"] => method == "POST",
        _ => false,
    }
}

/// True when a cookie of either session name starts the header or follows a
/// semicolon, whitespace aside.
fn names_a_session(cookies: &str) -> bool {
    ["bookclerk_operator_session=", "bookclerk_portal_session="]
        .iter()
        .any(|name| {
            cookies.match_indices(name).any(|(at, _)| {
                let before = cookies[..at].trim_end();
                before.is_empty() || before.ends_with(';')
            })
        })
}

/// The host and port a browser reads from an address: what stands between
/// the scheme and the first `/`, `\`, `?` or `#`, without a user name.
fn browser_host(address: &str) -> &str {
    let address = address.trim();
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

/// True for a host and port of the letters a browser sends in one.
fn is_plain_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-:[]".contains(&byte))
}
