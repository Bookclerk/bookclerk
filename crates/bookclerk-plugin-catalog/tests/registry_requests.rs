//! What each registry adapter asks its registry for, against a loopback
//! server. Reading the answers is covered by the unit tests and the
//! `package_registry` corpus.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use bookclerk_plugin_catalog::{
    CargoAdapter, NpmAdapter, PackageCoordinate, PypiAdapter, RegistryAdapter, RegistrySource,
    SearchQuery,
};

/// The request targets a [`registry`] was asked for, oldest first.
type Seen = Arc<Mutex<Vec<String>>>;

/// Serves `status` and `body` for every request, on loopback.
#[allow(clippy::expect_used)] // Test support: a failure fails the test.
fn registry(status: &'static str, body: &'static str) -> (String, Seen) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}/", listener.local_addr().expect("addr"));
    let seen = Seen::default();
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { return };
            let mut request = Vec::new();
            let mut buf = [0u8; 2048];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                match socket.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(&buf[..read]),
                }
            }
            let text = String::from_utf8_lossy(&request);
            let target = text.split(' ').nth(1).unwrap_or_default().to_owned();
            log.lock().expect("log").push(target);
            let _ = write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, seen)
}

/// The requests so far.
#[allow(clippy::expect_used)] // Test support: a failure fails the test.
fn asked(seen: &Seen) -> Vec<String> {
    seen.lock().expect("log").clone()
}

/// A search for `text`.
fn query(text: &str) -> SearchQuery {
    SearchQuery {
        text: Some(text.to_owned()),
        limit: 5,
    }
}

/// Version 1.0.0 of `name`.
fn package(name: &str) -> PackageCoordinate {
    PackageCoordinate {
        source: RegistrySource::Pypi {
            simple_url: String::new(),
        },
        name: name.to_owned(),
        version: "1.0.0".to_owned(),
    }
}

#[test]
fn crates_io_is_asked_for_searches_versions_and_the_crate() {
    let (registry_url, seen) = registry(
        "200 OK",
        r#"{"crates":[{"name":"bookclerk-plugin-source-demo","max_version":"1.0.0"},
            {"name":"unrelated"}],"versions":[{"num":"1.0.0"},{"num":"0.9.0"}]}"#,
    );
    let adapter = CargoAdapter { registry_url };
    let hits = adapter.search(&query("a b")).expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].package_name, "bookclerk-plugin-source-demo");
    assert_eq!(
        adapter.list_versions("demo").expect("versions"),
        ["1.0.0", "0.9.0"]
    );
    adapter
        .fetch_manifest(&package("demo"))
        .expect_err("the answer is no .crate");
    assert_eq!(
        asked(&seen),
        [
            "/api/v1/crates?q=bookclerk-plugin+a+b&per_page=5&sort=downloads",
            "/api/v1/crates/demo",
            "/api/v1/crates/demo/1.0.0/download",
        ]
    );
}

#[test]
fn npm_is_asked_for_searches_versions_and_the_packument() {
    let (registry_url, seen) = registry(
        "200 OK",
        r#"{"objects":[{"package":{"name":"demo","version":"1.0.0",
            "links":{"homepage":"https://example.com"}}}],"versions":{"1.0.0":{}}}"#,
    );
    let adapter = NpmAdapter { registry_url };
    let hits = adapter.search(&query("demo")).expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].homepage.as_deref(), Some("https://example.com"));
    assert_eq!(adapter.list_versions("demo").expect("versions"), ["1.0.0"]);
    adapter
        .fetch_manifest(&package("demo"))
        .expect_err("the version has no bookclerk field");
    let asked = asked(&seen);
    assert!(
        asked[0].starts_with("/-/v1/search?text=keywords"),
        "{asked:?}"
    );
    assert!(asked[0].ends_with("&size=5"), "{asked:?}");
    assert_eq!(asked[1..], ["/demo", "/demo"]);
}

#[test]
fn pypi_is_asked_for_the_project_and_never_for_an_internal_manifest() {
    let (base_url, seen) = registry(
        "200 OK",
        r#"{"info":{"version":"1.0.0","summary":"A demo",
            "project_urls":{"Bookclerk-Manifest":"http://127.0.0.1:1/manifest.json"}},
            "releases":{"1.0.0":[]}}"#,
    );
    let adapter = PypiAdapter { base_url };
    let hits = adapter.search(&query("demo")).expect("lookup");
    assert_eq!(hits[0].description.as_deref(), Some("A demo"));
    assert_eq!(adapter.list_versions("demo").expect("versions"), ["1.0.0"]);
    adapter
        .fetch_manifest(&package("demo"))
        .expect_err("an internal address is refused");
    adapter
        .search(&query("two words"))
        .expect_err("PyPI has no full-text search");
    adapter
        .search(&SearchQuery::default())
        .expect_err("PyPI has no listing");
    assert_eq!(
        asked(&seen),
        [
            "/pypi/demo/json",
            "/pypi/demo/json",
            "/pypi/demo/1.0.0/json"
        ]
    );
}

#[test]
fn a_registry_that_fails_or_answers_nonsense_is_an_error() {
    let (registry_url, _) = registry("404 Not Found", "{}");
    let err = NpmAdapter { registry_url }
        .list_versions("demo")
        .expect_err("not found")
        .to_string();
    assert!(err.contains("404"), "{err}");

    let (registry_url, _) = registry("200 OK", "<html>");
    let err = CargoAdapter { registry_url }
        .list_versions("demo")
        .expect_err("not JSON")
        .to_string();
    assert!(err.contains("JSON"), "{err}");
}
