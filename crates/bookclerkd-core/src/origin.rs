//! Public origin used for OIDC issuer, SSO callbacks, and invite URLs.
//!
//! Prefers `integrations.public_origin`. When that pin is unset, only a
//! **bound loopback** `Origin` / `Host` (matching `daemon.listen` ports) is
//! accepted — never an arbitrary hostname, and never `X-Forwarded-*` /
//! `Forwarded` / `Via` / `X-Real-IP`. Non-loopback operation must set
//! `public_origin`; forwarded headers are for login throttling via
//! `daemon.trusted_proxies`, not for minting issuers.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

use axum::http::uri::Authority;
use axum::http::{header, HeaderMap};
use bookclerk_config::{Config, ListenAddrs};
use url::Url;

/// Trimmed configured origin with no trailing slash, or `None` when unset.
#[must_use]
pub fn configured_public_origin(public_origin: Option<&str>) -> Option<String> {
    public_origin
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_string())
}

/// Rewrite loopback IPs (`127.0.0.1`, `::1`) to `localhost`, keeping scheme/port.
#[must_use]
pub fn rewrite_loopback_host(origin: &str) -> String {
    let trimmed = origin.trim().trim_end_matches('/');
    let Ok(url) = Url::parse(trimmed) else {
        return trimmed.to_string();
    };
    let loopback = match url.host() {
        Some(url::Host::Ipv4(addr)) if addr.is_loopback() => true,
        Some(url::Host::Ipv6(addr)) if addr.is_loopback() => true,
        _ => false,
    };
    if !loopback {
        return trimmed.to_string();
    }
    match url.port() {
        Some(port) => format!("{}://localhost:{port}", url.scheme()),
        None => format!("{}://localhost", url.scheme()),
    }
}

/// Request `Origin` when it is a usable absolute origin (not `null`).
#[must_use]
pub fn request_origin(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::ORIGIN)?.to_str().ok()?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("null") {
        return None;
    }
    Some(raw.trim_end_matches('/').to_string())
}

/// True when a reverse-proxy forwarding header name is present, regardless of value.
fn has_forwarded_headers(headers: &HeaderMap) -> bool {
    headers.keys().any(|name| {
        let n = name.as_str();
        n == "forwarded" || n == "via" || n == "x-real-ip" || n.starts_with("x-forwarded-")
    })
}

/// Hostname is localhost / 127.0.0.1 / ::1 (no leftover suffix on the authority).
fn exact_host_is_loopback(raw: &str) -> bool {
    if let Some(rest) = raw.strip_prefix('[') {
        let Some((inside, after)) = rest.split_once(']') else {
            return false;
        };
        if !after.is_empty() {
            let Some(port) = after.strip_prefix(':') else {
                return false;
            };
            if port.parse::<u16>().is_err() {
                return false;
            }
        }
        return inside.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    }
    let Ok(authority) = Authority::from_str(raw) else {
        return false;
    };
    if authority.as_str() != raw {
        return false;
    }
    if raw.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty()) && authority.port_u16().is_none() {
        return false;
    }
    let hostname = authority.host();
    hostname.eq_ignore_ascii_case("localhost")
        || hostname == "127.0.0.1"
        || hostname.eq_ignore_ascii_case("::1")
}

/// Port from a loopback `Host` / origin authority (`80` when omitted).
fn loopback_port_from_authority(raw: &str) -> Option<u16> {
    if !exact_host_is_loopback(raw) {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let (_, after) = rest.split_once(']')?;
        return if after.is_empty() {
            Some(80)
        } else {
            after.strip_prefix(':')?.parse().ok()
        };
    }
    let authority = Authority::from_str(raw).ok()?;
    Some(authority.port_u16().unwrap_or(80))
}

/// `http://localhost:<port>` when `authority` is loopback on a bound listen port.
fn bound_loopback_http_origin(authority: &str, listen: &ListenAddrs) -> Option<String> {
    let port = loopback_port_from_authority(authority)?;
    if !listen.ports().contains(&port) {
        return None;
    }
    Some(format!("http://localhost:{port}"))
}

/// Bound-loopback origin from `Origin`, if it is `http` and matches `daemon.listen`.
fn origin_header_if_bound_loopback(headers: &HeaderMap, listen: &ListenAddrs) -> Option<String> {
    let raw = request_origin(headers)?;
    let url = Url::parse(&raw).ok()?;
    if url.scheme() != "http" {
        return None;
    }
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    bound_loopback_http_origin(&authority, listen)
}

/// Bound-loopback origin from a single well-formed `Host` header.
fn host_header_if_bound_loopback(headers: &HeaderMap, listen: &ListenAddrs) -> Option<String> {
    let mut hosts = headers.get_all(header::HOST).iter();
    let host = hosts.next()?;
    if hosts.next().is_some() {
        return None;
    }
    let raw = host.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    bound_loopback_http_origin(raw, listen)
}

/// Loopback issuer when nothing is configured or detected, on the port of the
/// loopback bind ([`ListenAddrs::localhost_origin`]).
#[must_use]
pub fn loopback_fallback(listen: &ListenAddrs) -> String {
    listen.localhost_origin()
}

/// Where a browser on this computer opens a one-time sign-in link.
///
/// `http://localhost:<port>` is the origin passkeys need, but a browser tries
/// both `::1` and `127.0.0.1` for it, and another user's program may listen
/// on whichever the daemon does not hold. So the link names `localhost` only
/// when the daemon holds both, or the other does not exist here; otherwise it
/// names the address the daemon does hold.
///
/// # Arguments
///
/// * `bound` - The addresses the daemon's web listeners hold.
///
/// # Returns
///
/// The origin, or `None` when the daemon holds no loopback address.
#[must_use]
pub fn sign_in_origin(bound: &[SocketAddr]) -> Option<String> {
    sign_in_origin_where(bound, |missing, held| {
        // Port 0 asks for any free port, so it fails only without the address.
        std::net::TcpListener::bind((held, 0)).is_ok()
            && std::net::TcpListener::bind((missing, 0)).is_err()
    })
}

/// [`sign_in_origin`], with `is_absent(missing, held)` saying whether this
/// computer has no address `missing` while it has `held`.
fn sign_in_origin_where(
    bound: &[SocketAddr],
    is_absent: impl Fn(IpAddr, IpAddr) -> bool,
) -> Option<String> {
    let loopbacks = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    let holds = |ip: IpAddr, port: u16| {
        bound.iter().any(|addr| {
            addr.port() == port
                && (addr.ip() == ip
                    || (addr.ip().is_unspecified() && addr.is_ipv4() == ip.is_ipv4()))
        })
    };
    let mut literal = None;
    for port in bound.iter().map(SocketAddr::port) {
        let [v4, v6] = loopbacks.map(|ip| holds(ip, port));
        let held = match (v4, v6) {
            (true, true) => return Some(format!("http://localhost:{port}")),
            (true, false) => 0,
            (false, true) => 1,
            (false, false) => continue,
        };
        if is_absent(loopbacks[1 - held], loopbacks[held]) {
            return Some(format!("http://localhost:{port}"));
        }
        literal.get_or_insert_with(|| format!("http://{}", SocketAddr::new(loopbacks[held], port)));
    }
    literal
}

/// Origin detected from this request, rewritten to `localhost` on loopback IPs.
///
/// Ignores `Origin` / `Host` when any forwarding header is present, or when the
/// authority is not a bound loopback listen port.
#[must_use]
pub fn detected_origin(headers: &HeaderMap, listen: &ListenAddrs) -> String {
    if has_forwarded_headers(headers) {
        return loopback_fallback(listen);
    }
    origin_header_if_bound_loopback(headers, listen)
        .or_else(|| host_header_if_bound_loopback(headers, listen))
        .unwrap_or_else(|| loopback_fallback(listen))
}

/// Effective public origin: pinned config, else bound loopback request, else localhost.
#[must_use]
pub fn effective_public_origin(
    public_origin: Option<&str>,
    headers: Option<&HeaderMap>,
    listen: &ListenAddrs,
) -> String {
    if let Some(configured) = configured_public_origin(public_origin) {
        return rewrite_loopback_host(&configured);
    }
    if let Some(headers) = headers {
        return detected_origin(headers, listen);
    }
    loopback_fallback(listen)
}

/// True when `integrations.public_origin` is unset or an `http` address of this
/// computer itself, so a page served to another loopback name of the daemon is as much
/// its own as one on the configured address.
#[must_use]
pub fn serves_loopback_only(public_origin: Option<&str>) -> bool {
    configured_public_origin(public_origin).is_none_or(|configured| {
        Url::parse(&rewrite_loopback_host(&configured))
            .is_ok_and(|url| url.scheme() == "http" && url.host_str() == Some("localhost"))
    })
}

/// Origin an identity provider sends the browser back to.
///
/// The sign-in's transaction cookie belongs to the host the browser started
/// on, and a sign-in link may name a loopback address (see
/// [`sign_in_origin`]), so there the browser returns to that address rather
/// than to `localhost`. Everywhere else this is
/// [`effective_origin_from_config`].
///
/// # Arguments
///
/// * `cfg` - The live configuration.
/// * `headers` - The browser's request, or `None` outside one.
#[must_use]
pub fn sign_in_return_origin(cfg: &Config, headers: Option<&HeaderMap>) -> String {
    headers
        .filter(|headers| {
            serves_loopback_only(cfg.integrations.effective_public_origin())
                && !has_forwarded_headers(headers)
                && host_header_if_bound_loopback(headers, &cfg.daemon.listen).is_some()
        })
        .and_then(|headers| headers.get(header::HOST)?.to_str().ok())
        .map(|host| format!("http://{}", host.trim().to_ascii_lowercase()))
        .unwrap_or_else(|| effective_origin_from_config(cfg, headers))
}

/// Effective origin from a live [`Config`] plus optional request headers.
#[must_use]
pub fn effective_origin_from_config(cfg: &Config, headers: Option<&HeaderMap>) -> String {
    effective_public_origin(
        cfg.integrations.effective_public_origin(),
        headers,
        &cfg.daemon.listen,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_link_never_points_where_another_program_could_listen() {
        let origin = |bound: &[&str], other_exists: bool| {
            let bound: Vec<SocketAddr> = bound.iter().map(|a| a.parse().unwrap()).collect();
            sign_in_origin_where(&bound, |_, _| !other_exists)
        };
        let localhost = Some(String::from("http://localhost:8787"));
        assert_eq!(origin(&["127.0.0.1:8787", "[::1]:8787"], true), localhost);
        assert_eq!(origin(&["0.0.0.0:8787", "[::]:8787"], true), localhost);
        // `[::1]:8787` was taken when the daemon started, or is not configured.
        let v4 = origin(&["127.0.0.1:8787"], true);
        assert_eq!(v4.as_deref(), Some("http://127.0.0.1:8787"));
        let v6 = origin(&["[::1]:8787", "127.0.0.1:9000"], true);
        assert_eq!(v6.as_deref(), Some("http://[::1]:8787"));
        // A computer without IPv6.
        assert_eq!(origin(&["127.0.0.1:8787"], false), localhost);
        assert_eq!(origin(&["192.0.2.7:8787"], true), None);
        assert_eq!(origin(&[], true), None);
    }

    #[test]
    fn a_sign_in_returns_to_the_loopback_host_it_started_on() {
        let origin = |public: Option<&str>, headers: &[(&'static str, &str)]| {
            let mut cfg = Config::default();
            cfg.daemon.listen = listen_8787();
            cfg.integrations.public_origin = public.map(str::to_owned);
            let mut map = HeaderMap::new();
            for (name, value) in headers {
                map.append(*name, HeaderValue::from_str(value).unwrap());
            }
            sign_in_return_origin(&cfg, Some(&map))
        };
        let (localhost, literal) = ("http://localhost:8787", "http://127.0.0.1:8787");
        let on_literal = ("host", "127.0.0.1:8787");
        for public in [None, Some(localhost), Some(literal)] {
            assert_eq!(origin(public, &[on_literal]), literal);
            assert_eq!(origin(public, &[("host", "LOCALHOST:8787")]), localhost);
            assert_eq!(
                origin(public, &[("host", "[::1]:8787")]),
                "http://[::1]:8787"
            );
            // A foreign name, an unbound port, a proxy, two hosts, none.
            assert_eq!(origin(public, &[("host", "evil.example")]), localhost);
            assert_eq!(origin(public, &[("host", "127.0.0.1:9000")]), localhost);
            let proxied = [on_literal, ("x-forwarded-for", "192.0.2.7")];
            assert_eq!(origin(public, &proxied), localhost);
            assert_eq!(origin(public, &[on_literal, on_literal]), localhost);
            assert_eq!(origin(public, &[]), localhost);
        }
        let tls = "https://localhost:8787";
        assert_eq!(origin(Some(tls), &[on_literal]), tls);
        let pinned = Some("https://books.example.com");
        assert_eq!(origin(pinned, &[on_literal]), "https://books.example.com");
    }

    use axum::http::HeaderValue;

    fn listen_8787() -> ListenAddrs {
        ListenAddrs::parse_list("127.0.0.1:8787").unwrap()
    }

    #[test]
    fn the_fallback_names_the_loopback_binds_port() {
        let listen = ListenAddrs::parse_list("192.168.1.5:9000,127.0.0.1:8787").unwrap();
        assert_eq!(
            effective_public_origin(None, None, &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn rewrites_loopback_ip_to_localhost() {
        assert_eq!(
            rewrite_loopback_host("http://127.0.0.1:8787"),
            "http://localhost:8787"
        );
        assert_eq!(
            rewrite_loopback_host("http://[::1]:8787"),
            "http://localhost:8787"
        );
        assert_eq!(
            rewrite_loopback_host("https://bookclerk.example.com"),
            "https://bookclerk.example.com"
        );
    }

    #[test]
    fn pinned_origin_wins_over_request() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://localhost:5173"),
        );
        let listen = listen_8787();
        assert_eq!(
            effective_public_origin(
                Some("https://bookclerk.example.com"),
                Some(&headers),
                &listen
            ),
            "https://bookclerk.example.com"
        );
    }

    #[test]
    fn unset_origin_uses_bound_loopback_then_localhost() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:8787"),
        );
        let listen = listen_8787();
        assert_eq!(
            effective_public_origin(None, Some(&headers), &listen),
            "http://localhost:8787"
        );
        assert_eq!(
            effective_public_origin(None, None, &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn hostile_origin_does_not_become_issuer() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        let listen = listen_8787();
        assert_eq!(
            effective_public_origin(None, Some(&headers), &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn hostile_host_does_not_become_issuer() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("evil.example"));
        let listen = listen_8787();
        assert_eq!(
            effective_public_origin(None, Some(&headers), &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn forwarded_headers_are_ignored_even_with_loopback_host() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        let listen = listen_8787();
        assert_eq!(
            effective_public_origin(None, Some(&headers), &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn unbound_loopback_port_is_ignored() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://localhost:5173"),
        );
        let listen = listen_8787();
        assert_eq!(
            effective_public_origin(None, Some(&headers), &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn x_forwarded_host_does_not_override_fallback() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("bookclerk.example.com"),
        );
        let listen = listen_8787();
        assert_eq!(
            effective_public_origin(None, Some(&headers), &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn via_and_x_real_ip_are_ignored() {
        let listen = listen_8787();
        let mut via = HeaderMap::new();
        via.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
        via.insert(header::VIA, HeaderValue::from_static("1.1 evil.example"));
        assert_eq!(
            effective_public_origin(None, Some(&via), &listen),
            "http://localhost:8787"
        );

        let mut real_ip = HeaderMap::new();
        real_ip.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://localhost:8787"),
        );
        real_ip.insert("x-real-ip", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(
            effective_public_origin(None, Some(&real_ip), &listen),
            "http://localhost:8787"
        );
    }

    #[test]
    fn duplicate_host_and_https_loopback_are_ignored() {
        let listen = listen_8787();
        let mut dup = HeaderMap::new();
        dup.append(header::HOST, HeaderValue::from_static("localhost:8787"));
        dup.append(header::HOST, HeaderValue::from_static("evil.example"));
        assert_eq!(
            effective_public_origin(None, Some(&dup), &listen),
            "http://localhost:8787"
        );

        let mut https = HeaderMap::new();
        https.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://localhost:8787"),
        );
        assert_eq!(
            effective_public_origin(None, Some(&https), &listen),
            "http://localhost:8787"
        );
    }
}
