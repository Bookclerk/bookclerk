//! Tests of the library's look through the router: who may choose it, what
//! a page gets before and after, and what happens when a package is broken,
//! changed or gone.

use std::path::Path;
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::connected_services::{call, patron, TOKEN};

/// The repository's example theme with a logo.
const READING_ROOM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/plugins-theme-reading-room"
);

/// The repository's example theme without one.
const HARBOR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/plugins-theme-harbor"
);

/// Copies the theme package at `from` into the plugin folder `files` has.
fn place(from: &str, files: &Path, folder: &str) {
    let to = files.join("plugins").join(folder);
    std::fs::create_dir_all(to.join("assets")).unwrap();
    for file in [
        "plugin.toml",
        "theme.json",
        "assets/logo.png",
        "assets/logo-dark.png",
    ] {
        let source = Path::new(from).join(file);
        if source.is_file() {
            std::fs::copy(source, to.join(file)).unwrap();
        }
    }
}

/// The router over a library whose plugin folder is under `files`.
async fn served(
    files: &tempfile::TempDir,
) -> (
    Arc<crate::api::AppState>,
    axum::Router,
    bookclerk_library::LibraryStore,
) {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    state.config.write().await.paths = Some(bookclerk_config::Paths::from_files_dir(
        files.path().to_path_buf(),
    ));
    (state, app, library)
}

/// Reads `uri` with no credentials: status, headers and body.
async fn open(
    app: &axum::Router,
    uri: &str,
    etag: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut request = Request::builder().uri(uri);
    if let Some(etag) = etag {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, 1 << 20).await.unwrap().to_vec();
    (parts.status, parts.headers, body)
}

/// The list as the operator sees it.
async fn list(app: &axum::Router) -> Value {
    let (status, body) = call(app, None, "GET", "/api/config/themes", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// The listed theme called `name`.
fn named<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|theme| theme["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {list}"))
}

/// The request body that chooses a listed theme.
fn choice(theme: &Value) -> Value {
    json!({ "theme": { "key": theme["key"], "version": theme["version"] } })
}

/// Every page gets the chosen look, with no sign-in, and the classic one
/// again after a reset.
#[tokio::test]
async fn a_chosen_theme_reaches_every_page_and_can_be_undone() {
    let files = tempfile::tempdir().unwrap();
    place(READING_ROOM, files.path(), "reading-room");
    place(HARBOR, files.path(), "harbor");
    let (_state, app, library) = served(&files).await;

    let (status, headers, css) = open(&app, "/api/theme.css", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/css; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    let classic_tag = headers[header::ETAG].to_str().unwrap().to_string();
    let (status, _, body) = open(&app, "/api/theme.css", Some(&classic_tag)).await;
    assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0));
    let (_, _, body) = open(&app, "/api/theme", None).await;
    let look: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        (&look["classic"], &look["logos"]),
        (&json!(true), &Value::Null)
    );
    let marker = |look: &Value| {
        let revision = look["revision"].as_str().unwrap();
        format!(":root {{\n  --library-theme: \"{revision}\";\n}}\n")
    };
    assert_eq!(
        String::from_utf8(css).unwrap(),
        marker(&look),
        "classic is built in"
    );

    let listed = list(&app).await;
    assert_eq!(listed["selected"], Value::Null);
    assert_eq!(listed["themes"].as_array().unwrap().len(), 2);
    assert_eq!(named(&listed, "Harbor")["logo"], Value::Null);
    let room = named(&listed, "Reading Room");
    assert_eq!(room["problem"], Value::Null);
    let (status, after) = call(&app, None, "PUT", "/api/config/themes", Some(choice(room))).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["selected"]["name"], "Reading Room");
    assert_eq!(named(&after, "Reading Room")["in_use"], true);

    let (_, headers, css) = open(&app, "/api/theme.css", Some(&classic_tag)).await;
    let css = String::from_utf8(css).unwrap();
    assert!(css.contains("--color-paper: #f4f1e6;"), "{css}");
    assert_ne!(headers[header::ETAG], classic_tag.as_str());
    let (_, _, body) = open(&app, "/api/theme", None).await;
    let look: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(look["name"], "Reading Room");
    assert!(css.starts_with(&marker(&look)), "{css}");
    assert_eq!(look["document"]["light"]["page"], "#f4f1e6");
    for slot in ["light", "dark"] {
        let url = look["logos"][slot]["url"].as_str().unwrap();
        let (status, headers, png) = open(&app, url, None).await;
        assert_eq!(
            (status, &headers[header::CONTENT_TYPE]),
            (StatusCode::OK, &"image/png".parse().unwrap())
        );
        assert!(png.starts_with(b"\x89PNG"));
    }

    // Removing the folder changes nothing: the library has its own copy.
    std::fs::remove_dir_all(files.path().join("plugins/reading-room")).unwrap();
    let (_, _, still) = open(&app, "/api/theme.css", None).await;
    assert_eq!(String::from_utf8(still).unwrap(), css);

    let (status, after) = call(
        &app,
        None,
        "PUT",
        "/api/config/themes",
        Some(json!({"theme": null})),
    )
    .await;
    assert_eq!((status, &after["selected"]), (StatusCode::OK, &Value::Null));
    let (_, headers, _) = open(&app, "/api/theme.css", None).await;
    assert_eq!(headers[header::ETAG], classic_tag.as_str());
    let audit = library.list_security_audit_events(10).await.unwrap();
    let changes = audit.iter().filter(|event| event.action == "library_theme");
    assert_eq!(changes.count(), 2);
}

/// Only an Owner, an Administrator or the operator sees the list and
/// chooses.
#[tokio::test]
async fn patrons_neither_list_nor_choose() {
    let files = tempfile::tempdir().unwrap();
    place(HARBOR, files.path(), "harbor");
    let (_state, app, library) = served(&files).await;
    let member = patron(&library, "riley-ext").await;
    let body = choice(named(&list(&app).await, "Harbor"));
    for (method, body) in [("GET", None), ("PUT", Some(body))] {
        let (status, _) = call(&app, Some(&member), method, "/api/config/themes", body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method}");
    }
    assert_eq!(list(&app).await["selected"], Value::Null);
}

/// A broken package is listed with its reason and refused; a package that
/// changed since it was shown is refused; an unknown one is not found.
#[tokio::test]
async fn a_broken_changed_or_unknown_theme_is_refused() {
    let files = tempfile::tempdir().unwrap();
    place(HARBOR, files.path(), "harbor");
    let (_state, app, _library) = served(&files).await;
    let good = choice(named(&list(&app).await, "Harbor"));
    let put = |body: Value| call(&app, None, "PUT", "/api/config/themes", Some(body));

    let mut stale = good.clone();
    stale["theme"]["version"] = json!("0.9.0");
    assert_eq!(put(stale).await.0, StatusCode::CONFLICT);
    let unknown = json!({ "theme": { "key": "path:/nowhere#x", "version": "1.0.0" } });
    assert_eq!(put(unknown).await.0, StatusCode::NOT_FOUND);
    assert_eq!(put(json!({})).await.0, StatusCode::UNPROCESSABLE_ENTITY);

    let theme = files.path().join("plugins/harbor/theme.json");
    std::fs::write(
        &theme,
        r##"{"schemaVersion":1,"light":{"text":"#eeeeee"}}"##,
    )
    .unwrap();
    let listed = list(&app).await;
    let broken = named(&listed, "Harbor");
    assert!(
        broken["problem"].as_str().unwrap().contains("light."),
        "{broken}"
    );
    assert_eq!(broken["document"], Value::Null);
    assert_eq!(put(good).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(list(&app).await["selected"], Value::Null);
}

/// Logo addresses serve stored logos only.
#[tokio::test]
async fn a_logo_address_names_a_stored_theme_or_nothing() {
    let files = tempfile::tempdir().unwrap();
    let (_state, app, _library) = served(&files).await;
    let digest = "ab".repeat(32);
    for (path, expected) in [
        (format!("{digest}/light"), StatusCode::NOT_FOUND),
        ("..%2F..%2Fmaster.key/light".into(), StatusCode::NOT_FOUND),
        (format!("{digest}/wide"), StatusCode::BAD_REQUEST),
    ] {
        let (status, _, _) = open(&app, &format!("/api/theme/logos/{path}"), None).await;
        assert_eq!(status, expected, "{path}");
    }
}
