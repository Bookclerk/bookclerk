//! `/api/live` checks that need no running daemon: exact Origin match
//! and which session refusals keep the socket open. The socket and feed
//! tests drive the daemon's router and live in `bookclerkd`.

use axum::http::{HeaderMap, HeaderValue};

use super::*;

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in pairs {
        out.append(
            axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    out
}

#[test]
fn origin_must_match_the_public_origin_exactly() {
    let public = Some("https://books.example");
    let ok = headers(&[
        ("origin", "https://books.example"),
        ("host", "books.example"),
    ]);
    assert!(origin_allowed(&ok, public));
    let trailing = Some("https://books.example/");
    assert!(
        origin_allowed(&ok, trailing),
        "a configured trailing slash is not part of the origin"
    );
    for bad in [
        "http://books.example",
        "https://books.example:8443",
        "https://evil.example",
        "https://books.example.evil.example",
        "null",
        "",
    ] {
        let h = headers(&[("origin", bad), ("host", "books.example")]);
        assert!(!origin_allowed(&h, public), "{bad:?}");
    }
    assert!(
        !origin_allowed(&headers(&[("host", "books.example")]), public),
        "no Origin"
    );
    let twice = headers(&[
        ("origin", "https://books.example"),
        ("origin", "https://books.example"),
    ]);
    assert!(!origin_allowed(&twice, public), "a repeated Origin");
}

#[test]
fn without_a_public_origin_only_the_loopback_host_itself_matches() {
    for host in [
        "127.0.0.1:8787",
        "localhost:5173",
        "[::1]:8787",
        "localhost",
    ] {
        let h = headers(&[("origin", &format!("http://{host}")), ("host", host)]);
        assert!(origin_allowed(&h, None), "{host}");
        assert!(origin_allowed(&h, Some("http://localhost:8787")), "{host}");
        assert!(!origin_allowed(&h, Some("https://books.example")), "{host}");
    }
    let cases: &[&[(&str, &str)]] = &[
        // Another site's page dialing the loopback daemon.
        &[
            ("origin", "https://evil.example"),
            ("host", "127.0.0.1:8787"),
        ],
        // A port that is not the page's.
        &[
            ("origin", "http://127.0.0.1:9999"),
            ("host", "127.0.0.1:8787"),
        ],
        // https against a plain listener's Host.
        &[
            ("origin", "https://127.0.0.1:8787"),
            ("host", "127.0.0.1:8787"),
        ],
        // DNS rebinding: the names agree, but the host is not loopback.
        &[
            ("origin", "http://evil.example:8787"),
            ("host", "evil.example:8787"),
        ],
        &[
            ("origin", "http://192.168.1.4:8787"),
            ("host", "192.168.1.4:8787"),
        ],
        // Behind a proxy without a configured public origin.
        &[
            ("origin", "http://127.0.0.1:8787"),
            ("host", "127.0.0.1:8787"),
            ("x-forwarded-proto", "https"),
        ],
        // No Host.
        &[("origin", "http://127.0.0.1:8787")],
    ];
    for case in cases {
        for public in [None, Some("http://[::1]:9")] {
            assert!(!origin_allowed(&headers(case), public), "{case:?}");
        }
    }
}

#[test]
fn only_an_unchecked_session_keeps_the_socket_open() {
    use axum::response::IntoResponse;
    assert!(session_check_unavailable(&UserCallerRefusal::Response(
        crate::auth::session_check_unavailable()
    )));
    assert!(!session_check_unavailable(&UserCallerRefusal::Response(
        axum::http::StatusCode::FORBIDDEN.into_response()
    )));
    assert!(!session_check_unavailable(&UserCallerRefusal::Status(
        axum::http::StatusCode::UNAUTHORIZED
    )));
}
