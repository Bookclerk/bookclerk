//! Book samples: whole and ranged answers, and the routes through the
//! daemon's router. The cache, the start rule and the locks are tested in
//! `bookclerkd-core`.

use axum::http::{header, Method, StatusCode};
use bookclerk_library::{AcquireStatus, FileRole, LibraryStore, NewBook};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;

/// The operator token of these tests' daemon.
const TOKEN: &str = "op-token-samples";

/// Destination key of the edition's audio. The name says M4B, which makes
/// it a track; the worker reads the bytes (a WAV) by their content.
const KEY: &str = "Ann Author/First/First.m4b";

/// Reads a response's status, headers and body.
async fn read(response: Response) -> (StatusCode, HeaderMap, Vec<u8>) {
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

#[tokio::test]
async fn a_sample_is_served_whole_or_by_range() {
    let bytes: Vec<u8> = (0..10u8).collect();
    let (status, headers, body) =
        read(mp3_response(bytes.clone(), None, STORE_CACHE_CONTROL)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "audio/mpeg");
    assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
    assert_eq!(body, bytes);
    let range = HeaderValue::from_static("bytes=2-4");
    let (status, headers, body) = read(mp3_response(
        bytes.clone(),
        Some(&range),
        STORE_CACHE_CONTROL,
    ))
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 2-4/10");
    assert_eq!(body, vec![2, 3, 4]);
    let past = HeaderValue::from_static("bytes=10-");
    let (status, headers, _) = read(mp3_response(bytes, Some(&past), STORE_CACHE_CONTROL)).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(headers[header::CONTENT_RANGE], "bytes */10");
}

/// A daemon with one output destination and one member.
struct World {
    /// The daemon's router.
    app: axum::Router,
    /// Its library.
    store: LibraryStore,
    /// Riley's session cookie.
    riley: String,
    /// The output destination's folder.
    out: tempfile::TempDir,
    /// The daemon's files folder; removed when the test ends.
    _files: tempfile::TempDir,
}

/// Builds the daemon and signs Riley in.
async fn world() -> World {
    let files = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let (state, store) = crate::node_api::tests::test_state(&files).await;
    *state.auth.write().await = Arc::new(crate::auth::OperatorAuthState::new(
        TOKEN.into(),
        1,
        true,
        5,
        30,
    ));
    crate::node_api::uploads::set_test_destination(files.path(), out.path());
    store
        .upsert_portal_identity("test", "riley-ext", Some("riley-ext"))
        .await
        .unwrap();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    World {
        app: crate::api::router(Arc::clone(&state), None),
        riley: crate::auth::tests::portal_cookie_for(&store, "test", "riley-ext").await,
        store,
        out,
        _files: files,
    }
}

/// Scans a title onto `acct`; with `audio`, stores it at [`KEY`] and
/// records the edition as acquired. Answers the edition's id.
async fn edition(world: &World, asin: &str, audio: Option<&[u8]>) -> String {
    let mut book = NewBook::minimal(asin, "acct", "us", "First");
    book.authors = Some("Ann Author".into());
    book.length_minutes = Some(600);
    let saved = world.store.upsert_book(&book).await.unwrap();
    if let Some(audio) = audio {
        let path = world.out.path().join(KEY);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, audio).unwrap();
        world
            .store
            .set_acquire_status(asin, "acct", AcquireStatus::Acquired, Some(KEY), None)
            .await
            .unwrap();
        let owner = world
            .store
            .file_owner_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert!(world
            .store
            .record_edition_file("local", KEY, &owner, FileRole::Audio)
            .await
            .unwrap());
    }
    let work = world
        .store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .expect("a work");
    world.store.refresh_library_works(&[work]).await.unwrap();
    world
        .store
        .edition_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .expect("an edition")
}

/// Ten seconds of 8 kHz mono WAV.
fn wav() -> Vec<u8> {
    let frames = 80_000u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    for value in [16u32, 0x0001_0001, 8_000, 16_000, 0x0010_0002] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(frames * 2).to_le_bytes());
    for frame in 0..frames {
        out.extend_from_slice(&i16::try_from(frame % 100).unwrap().to_le_bytes());
    }
    out
}

/// Sends one request as `cookie`, or as the operator without one.
async fn send(
    world: &World,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "library.test");
    request = match cookie {
        Some(cookie) => request
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, "http://library.test"),
        None => request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}")),
    };
    let body = match body {
        Some(body) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            axum::body::Body::from(body.to_string())
        }
        None => axum::body::Body::empty(),
    };
    let response = world
        .app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    read(response).await
}

/// The title-sample answer for edition `id` of the title "First", asked
/// as `cookie` (or the operator).
async fn title_sample(world: &World, cookie: Option<&str>, id: &str) -> Value {
    let (status, _, body) = send(
        world,
        Method::POST,
        "/api/discover/title-sample",
        cookie,
        Some(json!({"title": "First", "edition_id": id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).unwrap()
}

/// A member hears a sample of an edition this node holds, re-encoded as
/// MP3; it records no progress and opens no session. What is not theirs to
/// hear, or not here, is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_hears_a_sample_that_is_not_listening() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let held = edition(&world, "B0SAMP0001", Some(&wav())).await;
    let unheld = edition(&world, "B0SAMP0002", None).await;
    let riley = Some(world.riley.as_str());

    let uri = |id: &str| format!("/api/library/editions/{id}/sample");
    let (status, _, _) = send(&world, Method::GET, &uri(&held), None, None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the operator has no library user"
    );
    let (status, _, body) = send(&world, Method::GET, &uri(&unheld), riley, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "no_sample"
    );
    let (status, _, _) = send(&world, Method::GET, &uri("nope"), riley, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Which sample the details may offer: the held edition's own, for a
    // caller who may hear it, and nothing for an edition this node holds no
    // audio of (no store here offers one either).
    let isolated = bookclerk_media::pool().is_isolated();
    assert_eq!(
        title_sample(&world, riley, &held).await,
        if isolated {
            json!({"edition_sample_path": uri(&held)})
        } else {
            json!({})
        },
    );
    assert_eq!(title_sample(&world, riley, &unheld).await, json!({}));
    assert_eq!(title_sample(&world, riley, "nope").await, json!({}));
    assert_eq!(
        title_sample(&world, None, &held).await,
        json!({}),
        "the operator has no library user to hear it"
    );

    if bookclerk_media::pool().is_isolated() {
        let (status, headers, body) = send(&world, Method::GET, &uri(&held), riley, None).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        assert_eq!(headers[header::CONTENT_TYPE], "audio/mpeg");
        assert_eq!(headers[header::CACHE_CONTROL], EDITION_CACHE_CONTROL);
        assert_eq!(body[0], 0xff, "an MPEG audio frame, not the WAV");
        // Asked again under a query the route ignores (the player bar's
        // length probe), the sample is the kept copy: the same bytes, whole,
        // with their length and byte ranges, so a player reads its duration.
        let kept_uri = format!("{}?kept=1", uri(&held));
        let (status, kept, again) = send(&world, Method::GET, &kept_uri, riley, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again, body, "the kept copy is the sample streamed");
        assert_eq!(
            kept[header::CONTENT_LENGTH],
            body.len().to_string().as_str()
        );
        assert_eq!(kept[header::ACCEPT_RANGES], "bytes");
    } else {
        assert!(
            std::env::var_os("BOOKCLERK_REQUIRE_TEST_GUESTS").is_none(),
            "the media worker is not built"
        );
        let (status, _, _) = send(&world, Method::GET, &uri(&held), riley, None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    // Nothing of it is listening state: no play session was opened, not
    // even one closed straight away, so listening stats see nothing.
    {
        use sea_orm::{EntityTrait, PaginatorTrait};
        let sessions = bookclerk_library::entities::playback_sessions::Entity::find()
            .count(world.store.db())
            .await
            .unwrap();
        assert_eq!(sessions, 0, "a sample opens no play session");
    }
    let (status, _, body) = send(
        &world,
        Method::GET,
        "/api/playback/progress?include_finished=true",
        riley,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page["items"], json!([]));
    let (status, _, body) = send(
        &world,
        Method::GET,
        &format!("/api/library/editions/{held}/playback"),
        riley,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        manifest.get("progress"),
        Some(&Value::Null),
        "the manifest states no progress"
    );
}

/// A store sample path this node did not issue is refused, and a title no
/// store offers a sample of gets no path.
#[tokio::test]
async fn store_samples_need_a_path_this_node_issued() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let riley = Some(world.riley.as_str());
    let foreign = SampleService::detached()
        .path_for("https://samples.example/a.mp3")
        .unwrap();
    let (status, _, body) = send(&world, Method::GET, &foreign, riley, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "unknown_sample"
    );
    let (status, _, body) = send(
        &world,
        Method::POST,
        "/api/discover/title-sample",
        riley,
        Some(json!({"title": "First", "store_editions": [{"source": "libro", "product_id": "9780000000001"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({}));
    let (status, _, _) = send(
        &world,
        Method::POST,
        "/api/discover/title-sample",
        riley,
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
