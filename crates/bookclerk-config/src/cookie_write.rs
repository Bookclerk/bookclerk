//! The cross-site check of a state-changing request that carries a session
//! cookie: which routes it covers, and which `Origin` or `Referer` it takes.
//!
//! The decision reads only what the request says, so the fuzz target
//! `cookie_write` and the daemon's middleware run the same code.

/// Cookie holding an operator's session id.
pub const OPERATOR_SESSION_COOKIE: &str = "bookclerk_operator_session";

/// Cookie holding a signed-in person's session token.
pub const PORTAL_SESSION_COOKIE: &str = "bookclerk_portal_session";

/// Prefixes of routes that never act on a session cookie: the token in an
/// unsubscribe, webhook or store sign-in address is its whole credential
/// (the unsubscribe page withholds its address, so its own form names no
/// origin, and a store's sign-in page never sees the library's cookies),
/// and a player app sends its card's token.
const COOKIELESS_PREFIXES: &[&str] = &[
    "/unsubscribe/",
    "/hooks/",
    "/player/",
    "/api/portal/sign-in/",
];

/// The address people reach the library at, as far as it is configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryAddress<'a> {
    /// None is configured: a page is the library's own when it is on the
    /// `Host` it calls.
    Unknown,
    /// An `http` address of this computer itself, which has several names, so
    /// a page on the `Host` it calls is the library's own too.
    Loopback(&'a str),
    /// Any other address, the only one whose pages are the library's own.
    Public(&'a str),
}

/// What the cross-site check reads of one request.
#[derive(Debug, Clone, Copy)]
pub struct CookieWrite<'a> {
    /// The method, in capitals as it was sent.
    pub method: &'a str,
    /// The path, percent-encoded as it was sent.
    pub path: &'a str,
    /// The `Cookie` header the session is read from; `None` when there is
    /// none or it is not text, because no session is read from it then.
    pub cookies: Option<&'a str>,
    /// The `Origin` header.
    pub origin: Option<&'a [u8]>,
    /// The `Referer` header, read when there is no `Origin`.
    pub referer: Option<&'a [u8]>,
    /// The `Host` header.
    pub host: Option<&'a str>,
    /// The address people reach the library at.
    pub library: LibraryAddress<'a>,
}

impl CookieWrite<'_> {
    /// Whether the request may go on to its route.
    ///
    /// Requests that change nothing, routes that take no session cookie
    /// ([`cookie_write_exempt`]) and requests without one always may. Any
    /// other has to come from the library's own origin.
    #[must_use]
    pub fn allowed(&self) -> bool {
        !matches!(self.method, "POST" | "PUT" | "PATCH" | "DELETE")
            || cookie_write_exempt(self.method, self.path)
            || !self.has_session()
            || self.same_origin()
    }

    /// True when the request carries an operator's or a person's session
    /// cookie.
    fn has_session(&self) -> bool {
        self.cookies.is_some_and(|cookies| {
            cookies.split(';').any(|part| {
                part.trim().split_once('=').is_some_and(|(name, _)| {
                    name == OPERATOR_SESSION_COOKIE || name == PORTAL_SESSION_COOKIE
                })
            })
        })
    }

    /// True when `Origin`, or else `Referer`, names the library's host, or the
    /// `Host` asked for unless the library has a public address.
    ///
    /// A header that is there but cannot be read names no origin. With
    /// neither header, the request passes only when no address is
    /// configured: local tools send `Host` alone.
    fn same_origin(&self) -> bool {
        let Some(from) = self.origin.or(self.referer) else {
            return self.library == LibraryAddress::Unknown;
        };
        let Some(from) = std::str::from_utf8(from).ok().and_then(host_from_url) else {
            return false;
        };
        let asked_for = self
            .host
            .is_some_and(|host| from.eq_ignore_ascii_case(host));
        let is = |address| host_from_url(address).map(|host| host == from);
        match self.library {
            LibraryAddress::Unknown => asked_for,
            LibraryAddress::Loopback(address) => asked_for || is(address) == Some(true),
            // An address without a readable host says nothing.
            LibraryAddress::Public(address) => is(address).unwrap_or(asked_for),
        }
    }
}

/// True for login, redeem, bootstrap, and identity provider callback paths,
/// which cannot send an `Origin` or start without a session, and for routes
/// that never act on a session cookie (among them the OpenID token
/// endpoints, which authenticate the client).
///
/// # Arguments
///
/// * `method` - The method, in capitals.
/// * `path` - The path, percent-encoded.
#[must_use]
pub fn cookie_write_exempt(method: &str, path: &str) -> bool {
    // The sign-in shares its path with the route that sets a password, which
    // acts on the session and is checked.
    if path == "/api/auth/password" {
        return method == "POST";
    }
    COOKIELESS_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || matches!(
            path,
            "/api/auth/login"
                | "/api/auth/bootstrap"
                | "/api/auth/tray-handoff"
                | "/api/auth/tray-handoff/prepare"
                | "/api/portal/redeem"
                | "/api/portal/login/integration"
                | "/api/auth/oidc/callback"
                | "/api/auth/passkeys/login/begin"
                | "/api/auth/passkeys/login/finish"
                | "/api/auth/totp/login"
                | "/oidc/token"
                | "/oidc/revoke"
        )
}

/// Host\[:port\], in lower case, of an http(s) URL or a bare host; `None` for
/// other schemes and when there is no host.
fn host_from_url(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = match url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        Some(rest) => rest,
        None if url.contains("://") => return None,
        None => url,
    };
    let host = rest.split(['/', '?']).next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write with a session cookie, sent to `bookclerk.example`.
    fn write<'a>(origin: Option<&'a [u8]>, library: LibraryAddress<'a>) -> CookieWrite<'a> {
        CookieWrite {
            method: "POST",
            path: "/scan",
            cookies: Some("theme=dark; bookclerk_portal_session=abc"),
            origin,
            referer: None,
            host: Some("bookclerk.example"),
            library,
        }
    }

    #[test]
    fn public_origin_requires_matching_origin() {
        let public = LibraryAddress::Public("https://bookclerk.example");
        assert!(!write(Some(b"https://evil.example"), public).allowed());
        assert!(write(Some(b"https://bookclerk.example"), public).allowed());
        assert!(!write(None, public).allowed());
    }

    #[test]
    fn unset_public_origin_allows_same_host() {
        assert!(write(Some(b"http://bookclerk.example"), LibraryAddress::Unknown).allowed());
        assert!(!write(Some(b"http://evil.example"), LibraryAddress::Unknown).allowed());
        assert!(write(None, LibraryAddress::Unknown).allowed());
    }

    #[test]
    fn an_origin_that_cannot_be_read_is_refused() {
        for origin in [&b"https://bookclerk.example\xff"[..], b"null", b""] {
            assert!(
                !write(Some(origin), LibraryAddress::Unknown).allowed(),
                "{origin:?}"
            );
        }
        // Nor does the Referer stand in for it.
        let sent = CookieWrite {
            referer: Some(b"https://bookclerk.example/app"),
            ..write(
                Some(b"\xff"),
                LibraryAddress::Public("https://bookclerk.example"),
            )
        };
        assert!(!sent.allowed());
    }

    #[test]
    fn oidc_callback_is_exempt() {
        let post = |path: &str| cookie_write_exempt("POST", path);
        assert!(post("/api/auth/oidc/callback"));
        assert!(post("/api/auth/tray-handoff"));
        assert!(post("/api/auth/tray-handoff/prepare"));
        assert!(!post("/api/auth/logout"));
        // Signing in, but not setting a password.
        assert!(post("/api/auth/password"));
        assert!(!cookie_write_exempt("PUT", "/api/auth/password"));
    }

    #[test]
    fn only_routes_without_cookies_are_exempt_outside_the_api() {
        for path in [
            "/unsubscribe/token",
            "/hooks/token/name",
            "/player/login",
            "/oidc/token",
            "/oidc/revoke",
        ] {
            assert!(cookie_write_exempt("POST", path), "{path}");
        }
        for path in [
            "/scan",
            "/acquire",
            "/jobs/1/cancel",
            "/integrations/audiobookshelf/scan",
            "/oidc/authorize",
        ] {
            assert!(!cookie_write_exempt("POST", path), "{path}");
        }
    }
}
