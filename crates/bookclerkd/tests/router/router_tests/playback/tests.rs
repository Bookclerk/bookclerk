//! The playback routes through the daemon's router, as a signed-in member
//! and as the operator.

use std::sync::Arc;

use axum::http::{header, Method, StatusCode};
use bookclerk_library::{AcquireStatus, FileRole, LibraryStore, NewBook};
use bookclerkd_core::embedded::as_window;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;

/// The captions route, which stands behind a session's checks.
mod captions;
/// The ebook route, which reads the copy a session would play.
mod ebook;
/// The stats routes, which read what these routes record.
mod stats;

/// The operator token of these tests' daemon.
const TOKEN: &str = "op-token-playback";

/// Destination key of the first edition's audio.
const KEY: &str = "Ann Author/First/First.m4b";

/// A daemon with one output destination and two members.
struct World {
    /// The daemon's router.
    app: axum::Router,
    /// Its library.
    store: LibraryStore,
    /// Riley's session cookie.
    riley: String,
    /// Sam's session cookie.
    sam: String,
    /// Riley's user id.
    riley_id: i64,
    /// The output destination's folder.
    out: tempfile::TempDir,
    /// The daemon's files folder; removed when the test ends.
    _files: tempfile::TempDir,
}

/// Builds the daemon, signs both members in and connects Riley's store
/// account `acct`.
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
    let mut ids = Vec::new();
    for external in ["riley-ext", "sam-ext"] {
        let identity = store
            .upsert_portal_identity("test", external, Some(external))
            .await
            .unwrap();
        ids.push(identity.user_id.expect("a bridged user"));
    }
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    World {
        app: crate::api::router(Arc::clone(&state), None),
        riley: crate::auth::tests::portal_cookie_for(&store, "test", "riley-ext").await,
        sam: crate::auth::tests::portal_cookie_for(&store, "test", "sam-ext").await,
        riley_id: ids[0],
        store,
        out,
        _files: files,
    }
}

/// Scans `title` by `author` (product `asin`) onto `acct`; when `key` is
/// given, writes `audio` there on the destination and records the edition
/// as acquired with that file. Answers the edition's id.
async fn edition(
    world: &World,
    asin: &str,
    title: &str,
    author: &str,
    key: Option<(&str, &[u8])>,
) -> String {
    let mut book = NewBook::minimal(asin, "acct", "us", title);
    book.authors = Some(author.into());
    book.length_minutes = Some(600);
    let saved = world.store.upsert_book(&book).await.unwrap();
    if let Some((key, audio)) = key {
        let path = world.out.path().join(key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, audio).unwrap();
        world
            .store
            .set_acquire_status(asin, "acct", AcquireStatus::Acquired, Some(key), None)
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
            .record_edition_file("local", key, &owner, FileRole::Audio)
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

/// 100 kB of audio-shaped bytes.
fn audio() -> Vec<u8> {
    (0..100_000u32)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect()
}

/// What a request answered.
struct Answer {
    /// The status.
    status: StatusCode,
    /// The response headers.
    headers: axum::http::HeaderMap,
    /// The body's bytes.
    bytes: Vec<u8>,
}

impl Answer {
    /// The body as JSON, `null` when it is not JSON.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }
}

/// Sends one request through the router. `cookie` signs a member in;
/// without one the operator token is sent. A member's request states the
/// app's own origin, as the browser does.
async fn send(
    world: &World,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
    range: Option<&str>,
) -> Answer {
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
    if let Some(range) = range {
        request = request.header(header::RANGE, range);
    }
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
    Answer {
        status: response.status(),
        headers: response.headers().clone(),
        bytes: response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    }
}

/// Sends `body` as it is, as JSON from `cookie`: for bodies the JSON
/// writer would not produce.
async fn send_text(world: &World, method: Method, uri: &str, cookie: &str, body: String) -> Answer {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "library.test")
        .header(header::COOKIE, cookie)
        .header(header::ORIGIN, "http://library.test")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body))
        .unwrap();
    let response = world.app.clone().oneshot(request).await.unwrap();
    Answer {
        status: response.status(),
        headers: response.headers().clone(),
        bytes: response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    }
}
/// `GET uri` as `cookie`.
async fn get(world: &World, uri: &str, cookie: Option<&str>) -> Answer {
    send(world, Method::GET, uri, cookie, None, None).await
}

/// `POST uri` with `body` as `cookie`.
async fn post(world: &World, uri: &str, cookie: Option<&str>, body: Value) -> Answer {
    send(world, Method::POST, uri, cookie, Some(body), None).await
}

/// Opens a session on `edition` as `cookie` and answers its JSON.
async fn open(world: &World, cookie: &str, edition: &str) -> Value {
    let answer = post(
        world,
        "/api/playback/sessions",
        Some(cookie),
        json!({"edition_id": edition, "player_name": "Firefox on Linux"}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    answer.json()
}

/// A member opens a session, streams the file whole and by range, reports
/// progress, and closes at the end: the edition is finished, the session
/// streams no more, and the next session starts over.
#[tokio::test]
async fn a_member_plays_an_edition_from_open_to_close() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let bytes = audio();
    let id = edition(
        &world,
        "B0PLAY0001",
        "First",
        "Ann Author",
        Some((KEY, &bytes)),
    )
    .await;
    let riley = world.riley.as_str();

    let manifest = get(
        &world,
        &format!("/api/library/editions/{id}/playback"),
        Some(riley),
    )
    .await;
    assert_eq!(manifest.status, StatusCode::OK, "{}", manifest.json());
    let manifest = manifest.json();
    assert_eq!(manifest["playable"], true);
    assert_eq!(manifest["title"], "First");
    // The catalog's ten hours, until a player reports its own.
    assert_eq!(manifest["duration_ms"], 36_000_000);
    assert_eq!(manifest["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["tracks"][0]["content_type"], "audio/mp4");
    assert!(manifest["tracks"][0].get("path").is_none());
    assert_eq!(manifest["progress"], Value::Null);

    let session = open(&world, riley, &id).await;
    assert_eq!(session["position_ms"], 0);
    assert_eq!(session["edition_id"], id.as_str());
    assert_eq!(session["idle_secs"], STREAM_IDLE_SECS);
    let session_id = session["session_id"].as_str().unwrap().to_string();
    let track = session["tracks"][0]["path"].as_str().unwrap().to_string();
    assert_eq!(
        track,
        format!("/api/playback/sessions/{session_id}/tracks/0")
    );

    let whole = get(&world, &track, Some(riley)).await;
    assert_eq!(whole.status, StatusCode::OK);
    assert_eq!(whole.headers[header::CONTENT_TYPE], "audio/mp4");
    assert_eq!(whole.headers[header::ACCEPT_RANGES], "bytes");
    assert_eq!(whole.bytes, bytes);
    let part = send(
        &world,
        Method::GET,
        &track,
        Some(riley),
        None,
        Some("bytes=1000-1999"),
    )
    .await;
    assert_eq!(part.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        part.headers[header::CONTENT_RANGE],
        "bytes 1000-1999/100000"
    );
    assert_eq!(part.bytes, &bytes[1000..2000]);
    let tail = send(
        &world,
        Method::GET,
        &track,
        Some(riley),
        None,
        Some("bytes=-10"),
    )
    .await;
    assert_eq!(tail.bytes, &bytes[99_990..]);

    let sync = format!("/api/playback/sessions/{session_id}/sync");
    let close = format!("/api/playback/sessions/{session_id}/close");
    let answer = post(
        &world,
        &sync,
        Some(riley),
        json!({"position_ms": 754_000, "listened_ms": 15_000, "duration_ms": 41_400_000}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let synced = answer.json();
    assert_eq!(synced["finished_now"], false);
    assert_eq!(synced["progress"]["position_ms"], 754_000);
    assert_eq!(synced["progress"]["duration_ms"], 41_400_000);
    assert_eq!(synced["progress"]["is_finished"], false);
    assert!(synced["progress"]["work_id"].is_string());

    // Continue listening lists it; the manifest now carries the player's
    // own runtime.
    let shelf = get(&world, "/api/playback/progress", Some(riley))
        .await
        .json();
    assert_eq!(shelf["items"].as_array().unwrap().len(), 1);
    assert_eq!(shelf["items"][0]["edition_id"], id.as_str());
    let manifest = get(
        &world,
        &format!("/api/library/editions/{id}/playback"),
        Some(riley),
    )
    .await
    .json();
    assert_eq!(manifest["duration_ms"], 41_400_000);
    assert_eq!(manifest["progress"]["position_ms"], 754_000);

    // Progress forgotten while the session plays starts again with the
    // next report.
    let forgotten = send(
        &world,
        Method::DELETE,
        &format!("/api/playback/progress/{id}"),
        Some(riley),
        None,
        None,
    )
    .await;
    assert_eq!(forgotten.status, StatusCode::NO_CONTENT);
    let answer = post(
        &world,
        &sync,
        Some(riley),
        json!({"position_ms": 760_000, "duration_ms": 41_400_000}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json()["progress"]["position_ms"], 760_000);

    // The last report lands inside the final half minute.
    let answer = post(
        &world,
        &close,
        Some(riley),
        json!({"position_ms": 41_390_000, "listened_ms": 5_000}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json()["finished_now"], true);
    assert_eq!(answer.json()["progress"]["is_finished"], true);

    // A closed session neither streams nor takes reports.
    let after = get(&world, &track, Some(riley)).await;
    assert_eq!(after.status, StatusCode::CONFLICT);
    assert_eq!(after.json()["error"], "session_ended");
    let after = post(&world, &sync, Some(riley), json!({"position_ms": 1})).await;
    assert_eq!(after.status, StatusCode::CONFLICT);
    assert_eq!(after.json()["error"], "session_ended");

    // Finished editions leave the shelf unless asked for.
    let shelf = get(&world, "/api/playback/progress", Some(riley))
        .await
        .json();
    assert_eq!(shelf["items"].as_array().unwrap().len(), 0);
    let shelf = get(
        &world,
        "/api/playback/progress?include_finished=true",
        Some(riley),
    )
    .await
    .json();
    assert_eq!(shelf["items"][0]["is_finished"], true);
    // The work is finished for Riley too.
    let work = synced["progress"]["work_id"].as_str().unwrap();
    let state = world
        .store
        .user_title_state(world.riley_id, work)
        .await
        .unwrap();
    assert!(state.is_some_and(|state| state.is_finished));

    // Playing a finished edition again starts over.
    assert_eq!(open(&world, riley, &id).await["position_ms"], 0);
}

/// In the desktop window the patron the window is signed in as keeps
/// listening as themselves while elevated to the operator or impersonating
/// someone from the elevation; the operator token (no Owner yet) has
/// nothing to play as, and a browser's request plays as whoever it acts as.
#[tokio::test]
async fn the_window_listens_as_its_own_patron() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let bytes = audio();
    let id = edition(
        &world,
        "B0PLAY0009",
        "First",
        "Ann Author",
        Some((KEY, &bytes)),
    )
    .await;
    let body = json!({"edition_id": id, "player_name": "Desktop"});
    // Riley, the Owner, elevated (later impersonating Sam from it).
    world
        .store
        .set_user_role(world.riley_id, bookclerk_library::UserRole::Owner)
        .await
        .unwrap();
    let raw = "window-elevation";
    world
        .store
        .insert_elevated_operator_session(
            &bookclerk_library::hash_token(raw),
            chrono::Utc::now() + chrono::Duration::hours(1),
            world.riley_id,
        )
        .await
        .unwrap();
    // The window's jar holds the patron's own session and the elevation's.
    let elevated = format!("{}; {}={raw}", world.riley, crate::auth::SESSION_COOKIE);

    // From a browser an elevated session is the operator: no listener.
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(&elevated),
        body.clone(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);

    let answer = as_window(post(&world, "/api/playback/sessions", None, body.clone())).await;
    assert_eq!(
        answer.status,
        StatusCode::FORBIDDEN,
        "the operator token has nobody to listen as"
    );
    let answer = as_window(post(
        &world,
        "/api/playback/sessions",
        Some(&elevated),
        body,
    ))
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let session = answer.json();
    let path = session["tracks"][0]["path"].as_str().unwrap().to_owned();
    let ranged = as_window(send(
        &world,
        Method::GET,
        &path,
        Some(&elevated),
        None,
        Some("bytes=0-9"),
    ))
    .await;
    assert_eq!(ranged.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(ranged.bytes, bytes[..10]);
    // Riley's own session reaches the same play session: it is Riley's.
    let sid = session["session_id"].as_str().unwrap();
    let close = post(
        &world,
        &format!("/api/playback/sessions/{sid}/close"),
        Some(&world.riley),
        json!({"position_ms": 60_000, "listened_ms": 1_000}),
    )
    .await;
    assert_eq!(close.status, StatusCode::OK, "{}", close.json());
    let after = get(&world, "/api/playback/progress", Some(&world.riley)).await;
    assert_eq!(after.json()["items"][0]["position_ms"], 60_000);

    // Impersonating Sam from the elevation still plays as Riley.
    let sam_id = world
        .store
        .upsert_portal_identity("test", "sam-ext", Some("sam-ext"))
        .await
        .unwrap()
        .user_id
        .unwrap();
    world
        .store
        .set_operator_session_impersonating(&bookclerk_library::hash_token(raw), Some(sam_id))
        .await
        .unwrap();
    let body = json!({"edition_id": id, "player_name": "Desktop"});
    let answer = as_window(post(
        &world,
        "/api/playback/sessions",
        Some(&elevated),
        body,
    ))
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json()["position_ms"], 60_000, "Riley's place");
    let sid = answer.json()["session_id"].as_str().unwrap().to_owned();
    let close = post(
        &world,
        &format!("/api/playback/sessions/{sid}/close"),
        Some(&world.riley),
        json!({"position_ms": 90_000, "listened_ms": 1_000}),
    )
    .await;
    assert_eq!(close.status, StatusCode::OK, "{}", close.json());
    let sam = get(&world, "/api/playback/progress", Some(&world.sam)).await;
    assert_eq!(sam.json()["items"].as_array().unwrap().len(), 0);

    // Riley's places are Riley's, but a review is written as Sam, so the
    // choice about reviews is Sam's.
    let answer = as_window(send(
        &world,
        Method::PATCH,
        "/api/sharing/me",
        Some(&elevated),
        Some(json!({"places": false, "reviews": false})),
        None,
    ))
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json()["reviews"]["me"], false);
    for (user, places, reviews) in [(world.riley_id, false, true), (sam_id, true, false)] {
        for (share, shares) in [
            (bookclerk_library::PatronShare::Places, places),
            (bookclerk_library::PatronShare::Reviews, reviews),
        ] {
            assert_eq!(world.store.shares(user, share).await.unwrap(), shares);
        }
    }
}

/// One second of a 16-bit mono WAV at 8 kHz.
fn wav() -> Vec<u8> {
    let frames = 8_000u32;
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

/// The window's player reads a session's track through the stream route
/// by range and gets it back decoded by the media worker; a path that is
/// not a session's track is refused before anything is read.
#[tokio::test(flavor = "multi_thread")]
async fn the_window_player_decodes_a_track_through_the_stream_route() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let bytes = wav();
    let id = edition(
        &world,
        "B0PLAY0010",
        "First",
        "Ann Author",
        Some((KEY, &bytes)),
    )
    .await;
    let riley = crate::embedded::OwnedCredential::Cookies(world.riley.clone());
    let not_a_track = crate::embedded::track::open_track(
        world.app.clone(),
        riley.clone(),
        "/api/library/works",
        0,
    )
    .await
    .unwrap_err();
    assert_eq!(not_a_track, crate::embedded::TrackError::NotATrack);
    if !bookclerk_media::pool().has_worker() {
        assert!(
            std::env::var_os("BOOKCLERK_REQUIRE_TEST_GUESTS").is_none(),
            "the media worker is not built"
        );
        eprintln!("skipping: no media worker beside the test binary");
        return;
    }
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(&world.riley),
        json!({"edition_id": id, "player_name": "Desktop"}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let path = answer.json()["tracks"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut stream = crate::embedded::track::open_track(world.app.clone(), riley, &path, 500)
        .await
        .unwrap();
    let header = stream.header();
    assert_eq!((header.sample_rate, header.channels), (8_000, 1));
    assert_eq!(header.duration_ms, Some(1_000));
    let mut samples = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        samples.extend(chunk.unwrap());
    }
    let expected = usize::try_from((1_000 - header.start_ms) * 8).unwrap();
    assert!(
        samples.len().abs_diff(expected) <= 1_152,
        "{} vs {expected}",
        samples.len()
    );
}

/// Who and what the routes refuse: the operator (no library user), an
/// unknown or unacquired edition, another person's session, a path that
/// names no track, a malformed report, a changed file set and an edition
/// a patron scope hides.
#[tokio::test]
async fn the_routes_refuse_what_the_caller_may_not_play() {
    use bookclerk_control_plane::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };

    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let bytes = audio();
    let id = edition(
        &world,
        "B0PLAY0001",
        "First",
        "Ann Author",
        Some((KEY, &bytes)),
    )
    .await;
    let unacquired = edition(&world, "B0PLAY0002", "Second", "Ben Writer", None).await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let manifest = |id: &str| format!("/api/library/editions/{id}/playback");

    // The operator token has no listening state.
    let answer = get(&world, &manifest(&id), None).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    let answer = post(
        &world,
        "/api/playback/sessions",
        None,
        json!({"edition_id": id}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(
        get(&world, "/api/playback/progress", None).await.status,
        StatusCode::FORBIDDEN
    );

    // Unknown and unacquired editions.
    let answer = get(&world, &manifest("no-such-edition"), Some(riley)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "edition no-such-edition not found");
    let answer = get(&world, &manifest(&unacquired), Some(riley)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json()["playable"], false);
    assert_eq!(answer.json()["tracks"], json!([]));
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": unacquired}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "not_playable");
    // A body with a field the route does not know is not read.
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id, "speed": 2}),
    )
    .await;
    assert!(answer.status.is_client_error(), "{}", answer.status);

    // A session is its opener's alone.
    let session = open(&world, riley, &id).await;
    let session_id = session["session_id"].as_str().unwrap();
    let track = format!("/api/playback/sessions/{session_id}/tracks/0");
    let sync = format!("/api/playback/sessions/{session_id}/sync");
    let answer = get(&world, &track, Some(sam)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "unknown_session");
    let answer = post(&world, &sync, Some(sam), json!({"position_ms": 5})).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(
        get(&world, &track, None).await.status,
        StatusCode::FORBIDDEN
    );
    // A request with neither a session nor the token is not signed in.
    let anonymous = world
        .app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri(&track)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    // Paths that name no track.
    for (case, path) in [
        format!("/api/playback/sessions/{session_id}/tracks/1"),
        format!("/api/playback/sessions/{session_id}/tracks/01"),
        format!("/api/playback/sessions/{session_id}/tracks/512"),
        format!(
            "/api/playback/sessions/{}/tracks/0",
            session_id.to_uppercase()
        ),
        "/api/playback/sessions/0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b/tracks/0".to_string(),
    ]
    .into_iter()
    .enumerate()
    {
        let answer = get(&world, &path, Some(riley)).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "path {case}");
    }

    // Reports the parser refuses.
    for body in [
        json!({}),
        json!([1]),
        json!({"position_ms": -1}),
        json!({"position_ms": 1, "speed": 2}),
        json!({"position_ms": 5_184_000_001u64}),
    ] {
        let answer = post(&world, &sync, Some(riley), body.clone()).await;
        assert!(answer.status.is_client_error(), "{body}: {}", answer.status);
        assert_ne!(answer.status, StatusCode::CONFLICT, "{body}");
    }
    // A cross-site report is stopped before the route.
    let cross_site = world
        .app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method(Method::POST)
                .uri(&sync)
                .header(header::HOST, "library.test")
                .header(header::ORIGIN, "https://elsewhere.test")
                .header(header::COOKIE, riley)
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(r#"{"position_ms": 9}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_site.status(), StatusCode::FORBIDDEN);

    // The scope is read on every request: once the edition is hidden the
    // open session streams no more and the edition reads as unknown.
    assert_eq!(
        get(&world, &track, Some(riley)).await.status,
        StatusCode::OK
    );
    let hide = |scope: Option<PatronScope>| set_patron_scope(&world.store, world.riley_id, scope);
    hide(Some(PatronScope {
        rules: vec![ScopeRule {
            field: ScopeField::Author,
            value: "Ben Writer".into(),
            effect: RuleEffect::Include,
        }],
        ..Default::default()
    }))
    .await
    .unwrap();
    let answer = get(&world, &track, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.json()["error"], "session_ended");
    assert_eq!(
        get(&world, &manifest(&id), Some(riley)).await.status,
        StatusCode::NOT_FOUND
    );
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let shelf_before = get(
        &world,
        "/api/playback/progress?include_finished=true",
        Some(riley),
    )
    .await
    .json();
    assert_eq!(
        shelf_before["items"],
        json!([]),
        "hidden rows are not listed"
    );
    hide(None).await.unwrap();
    assert_eq!(
        get(&world, &track, Some(riley)).await.status,
        StatusCode::OK
    );

    // The edition's files change under the session: it ends, and a new
    // one lists both tracks.
    let book = world
        .store
        .held_title("B0PLAY0001", "acct")
        .await
        .unwrap()
        .unwrap();
    let owner = world
        .store
        .file_owner_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap();
    const PART: &str = "Ann Author/First/First - Part 2.mp3";
    std::fs::write(world.out.path().join(PART), b"second part").unwrap();
    assert!(world
        .store
        .record_edition_file("local", PART, &owner, FileRole::Part)
        .await
        .unwrap());
    let answer = get(&world, &track, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    let session = open(&world, riley, &id).await;
    assert_eq!(session["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(session["tracks"][1]["content_type"], "audio/mpeg");
    let second = get(
        &world,
        session["tracks"][1]["path"].as_str().unwrap(),
        Some(riley),
    )
    .await;
    assert_eq!(second.bytes, b"second part");
}

/// Progress set and forgotten outright, paged by cursor, and bookmarks
/// that only their maker reads or changes.
#[tokio::test]
async fn a_member_keeps_progress_and_bookmarks_of_their_own() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let first = edition(&world, "B0PLAY0001", "First", "Ann Author", None).await;
    let second = edition(&world, "B0PLAY0002", "Second", "Ben Writer", None).await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let put = |uri: String, cookie: &'static str, body: Value| {
        let world = &world;
        async move {
            let cookie = if cookie == "riley" {
                &world.riley
            } else {
                &world.sam
            };
            send(world, Method::PUT, &uri, Some(cookie), Some(body), None).await
        }
    };

    // Progress needs no copy on this node: it is the person's own note.
    for (id, position) in [(&first, 1_000), (&second, 2_000)] {
        let answer = put(
            format!("/api/playback/progress/{id}"),
            "riley",
            json!({"position_ms": position, "duration_ms": 3_600_000}),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        assert_eq!(answer.json()["progress"]["position_ms"], position);
        assert_eq!(answer.json()["finished_now"], false);
    }
    let answer = put(
        format!("/api/playback/progress/{first}"),
        "riley",
        json!({"position_ms": 5_184_000_001u64}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let answer = put(
        "/api/playback/progress/no-such-edition".to_string(),
        "riley",
        json!({"position_ms": 1}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);

    // Most recent first, one row a page.
    let page = get(&world, "/api/playback/progress?limit=1", Some(riley))
        .await
        .json();
    assert_eq!(page["items"][0]["edition_id"], second.as_str());
    let cursor = page["next_cursor"].as_str().expect("a second page");
    let page = get(
        &world,
        &format!("/api/playback/progress?limit=1&cursor={cursor}"),
        Some(riley),
    )
    .await
    .json();
    assert_eq!(page["items"][0]["edition_id"], first.as_str());
    assert!(page.get("next_cursor").is_none());
    for bad in ["not-base64!", "bm90LWEtY3Vyc29y", &"A".repeat(300)] {
        let answer = get(
            &world,
            &format!("/api/playback/progress?cursor={bad}"),
            Some(riley),
        )
        .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    // Sam has none of it.
    let page = get(&world, "/api/playback/progress", Some(sam))
        .await
        .json();
    assert_eq!(page["items"], json!([]));

    // Marked finished by hand, then forgotten. The write that finishes
    // the edition publishes a progress event and a finished event.
    let events = |kind: &'static str| {
        let store = world.store.clone();
        async move {
            store
                .list_domain_events(200)
                .await
                .unwrap()
                .iter()
                .filter(|event| event.event_type == kind)
                .count()
        }
    };
    let (progress_before, finished_before) = (
        events("progress_updated").await,
        events("progress_finished").await,
    );
    let answer = put(
        format!("/api/playback/progress/{first}"),
        "riley",
        json!({"is_finished": true}),
    )
    .await;
    assert_eq!(answer.json()["finished_now"], true);
    assert_eq!(events("progress_updated").await, progress_before + 1);
    assert_eq!(events("progress_finished").await, finished_before + 1);
    let answer = send(
        &world,
        Method::DELETE,
        &format!("/api/playback/progress/{first}"),
        Some(riley),
        None,
        None,
    )
    .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let page = get(
        &world,
        "/api/playback/progress?include_finished=true",
        Some(riley),
    )
    .await
    .json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);

    // A session body is an object naming an edition of a sane length.
    for (body, status) in [
        (json!({"edition_id": ""}), StatusCode::BAD_REQUEST),
        (
            json!({"edition_id": "e".repeat(129)}),
            StatusCode::BAD_REQUEST,
        ),
        (json!([first]), StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let answer = post(&world, "/api/playback/sessions", Some(riley), body).await;
        assert_eq!(answer.status, status);
    }

    // A body past the parser's length limit is refused before it is read,
    // even when all but a few bytes are JSON whitespace.
    let padded = |limit: usize, body: Value| format!("{}{body}", " ".repeat(limit));
    // The length is checked before the session is looked up.
    let session = "0b1c2d3e-0000-4000-8000-000000000000";
    for (method, uri, limit, body) in [
        (
            Method::POST,
            "/api/playback/sessions".to_string(),
            MAX_PLAYBACK_BODY_BYTES,
            json!({"edition_id": first}),
        ),
        (
            Method::POST,
            format!("/api/playback/sessions/{session}/sync"),
            MAX_PLAYBACK_SYNC_BYTES,
            json!({"position_ms": 1000}),
        ),
        (
            Method::POST,
            format!("/api/playback/sessions/{session}/close"),
            MAX_PLAYBACK_SYNC_BYTES,
            json!({"position_ms": 1000}),
        ),
        (
            Method::PUT,
            format!("/api/playback/progress/{first}"),
            MAX_PLAYBACK_BODY_BYTES,
            json!({"position_ms": 1000}),
        ),
        (
            Method::POST,
            format!("/api/library/editions/{first}/bookmarks"),
            MAX_PLAYBACK_BODY_BYTES,
            json!({"position_ms": 1000}),
        ),
    ] {
        let answer = send_text(&world, method, &uri, riley, padded(limit, body)).await;
        assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            answer.json()["error"],
            format!("the body is at most {limit} bytes")
        );
    }
    // The limit itself is inside: padding to exactly the limit is read.
    let body = json!({"position_ms": 1000}).to_string();
    let exact = format!("{}{body}", " ".repeat(MAX_PLAYBACK_BODY_BYTES - body.len()));
    let answer = send_text(
        &world,
        Method::PUT,
        &format!("/api/playback/progress/{first}"),
        riley,
        exact,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());

    // Bookmarks.
    let bookmarks = format!("/api/library/editions/{first}/bookmarks");
    let answer = post(
        &world,
        &bookmarks,
        Some(riley),
        json!({"position_ms": 9_000, "title": "  The storm  "}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json()["title"], "The storm");
    let mark = answer.json()["id"].as_str().unwrap().to_string();
    post(&world, &bookmarks, Some(riley), json!({"position_ms": 500})).await;
    for body in [
        json!({"position_ms": 1, "title": "a\u{7}b"}),
        json!({"position_ms": 1, "title": "x".repeat(bookclerk_library::MAX_BOOKMARK_TITLE_BYTES + 1)}),
        json!({"position_ms": 5_184_000_001u64}),
    ] {
        let answer = post(&world, &bookmarks, Some(riley), body).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    }
    let listed = get(&world, &bookmarks, Some(riley)).await.json();
    let positions: Vec<u64> = listed["bookmarks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|bookmark| bookmark["position_ms"].as_u64())
        .collect();
    assert_eq!(positions, [500, 9_000], "in timeline order");
    assert_eq!(
        get(&world, &bookmarks, Some(sam)).await.json()["bookmarks"],
        json!([])
    );
    assert_eq!(
        get(&world, &bookmarks, None).await.status,
        StatusCode::FORBIDDEN
    );
    // The manifest carries them.
    let manifest = get(
        &world,
        &format!("/api/library/editions/{first}/playback"),
        Some(riley),
    )
    .await
    .json();
    assert_eq!(manifest["bookmarks"].as_array().unwrap().len(), 2);

    let one = format!("/api/playback/bookmarks/{mark}");
    let answer = put(one.clone(), "sam", json!({"title": "mine now"})).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let answer = send(&world, Method::DELETE, &one, Some(sam), None, None).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let answer = put(
        one.clone(),
        "riley",
        json!({"title": "Landfall", "position_ms": 9_500}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json()["title"], "Landfall");
    assert_eq!(answer.json()["position_ms"], 9_500);
    let answer = put(
        "/api/playback/bookmarks/not-an-id".to_string(),
        "riley",
        json!({"title": "x"}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let answer = send(&world, Method::DELETE, &one, Some(riley), None, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let answer = send(&world, Method::DELETE, &one, Some(riley), None, None).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
}

/// A track states the probe's media type when it is an audio one, else
/// one read from the key's extension.
#[test]
fn a_track_states_a_media_type_a_player_can_use() {
    let track = |key: &str, content_type: Option<&str>| PlaybackTrack {
        key: key.into(),
        content_type: content_type.map(str::to_string),
        bitrate_kbps: None,
        lossless: false,
    };
    for (key, probed, expected) in [
        ("a/b.m4b", Some("audio/mp4"), "audio/mp4"),
        ("a/b.bin", Some("audio/flac"), "audio/flac"),
        ("a/b.bin", Some("Audio/MP4; codecs=mp4a.40.2"), "audio/mp4"),
        ("a/b.bin", Some("video/mp4"), "application/octet-stream"),
        ("a/b.m4b", Some("text/html"), "audio/mp4"),
        ("a/b.m4b", Some("audio/\nmp4"), "audio/mp4"),
        ("a/b.MP3", None, "audio/mpeg"),
        ("a/b.flac", None, "audio/flac"),
        ("a/b.opus", None, "audio/ogg"),
        ("a/b.ogg", None, "audio/ogg"),
        ("a/b.aac", None, "audio/aac"),
        ("a/b.wav", None, "audio/wav"),
        ("a.dir/b", None, "application/octet-stream"),
        ("a/b.exe", None, "application/octet-stream"),
    ] {
        assert_eq!(track_content_type(&track(key, probed)), expected, "{key}");
    }
}

/// A chapter list of `(title, start ms)`.
fn chapters(entries: &[(&str, u64)]) -> bookclerk_library::ChapterList {
    bookclerk_library::ChapterList::new(
        entries
            .iter()
            .map(|(title, start_ms)| bookclerk_library::ChapterInput {
                title: (*title).into(),
                start_ms: *start_ms,
                depth: 0,
            })
            .collect(),
        bookclerk_library::ChapterCheck::Lenient,
    )
    .expect("list")
}

/// A copy written once per language (MP3 here) plays each language from its
/// own file: the manifest offers both, a Spanish session streams the Spanish
/// file, places move between the languages by chapter, and a bookmark keeps
/// the language it was made in while each language lists it on its own
/// timeline (#1969, #1976).
#[tokio::test]
async fn a_copy_written_once_per_language_plays_the_file_asked_for() {
    use bookclerk_library::{ChapterClaimWrite, ChapterLanguage, ChapterSource, FileProbe};
    const EN: &str = "Ann Author/Two/Two (en).mp3";
    const ES: &str = "Ann Author/Two/Two (es).mp3";
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let english_bytes = audio();
    let spanish_bytes: Vec<u8> = english_bytes.iter().rev().copied().collect();
    let id = edition(
        &world,
        "B0PLAYEACH",
        "Two",
        "Ann Author",
        Some((EN, &english_bytes)),
    )
    .await;
    std::fs::write(world.out.path().join(ES), &spanish_bytes).unwrap();
    let owner = world
        .store
        .edition_file("local", EN)
        .await
        .unwrap()
        .unwrap()
        .owner;
    let copy = bookclerk_config::OutputCopy::parse("mp3:64k").unwrap();
    let writer = bookclerk_library::AcquireWriter::for_run();
    for (key, role, language, ms) in [
        (EN, FileRole::Audio, "en", 100_000),
        (ES, FileRole::Part, "es", 120_000),
    ] {
        world
            .store
            .record_run_edition_file(
                "local",
                key,
                &owner,
                role,
                Some(&copy),
                Some(language),
                None,
                &writer,
            )
            .await
            .unwrap();
        // The first file's record was there before this write took it over.
        assert!(world
            .store
            .set_written_file_language("local", key, &owner, &writer, Some(language))
            .await
            .unwrap());
        assert!(world
            .store
            .set_edition_file_probe(
                "local",
                key,
                &owner,
                &FileProbe {
                    content_type: "audio/mpeg".into(),
                    bitrate_kbps: None,
                    lossless: false,
                    source_store: None,
                },
                &[bookclerk_library::AudioStream {
                    language: Some(language.into()),
                    is_default: true,
                    duration_ms: Some(ms),
                    ..bookclerk_library::AudioStream::default()
                }],
            )
            .await
            .unwrap());
    }
    for (list, runtime_ms, language) in [
        (
            chapters(&[("One", 0), ("Two", 50_000)]),
            100_000,
            ChapterLanguage::Edition,
        ),
        (
            chapters(&[("Uno", 0), ("Dos", 70_000)]),
            120_000,
            ChapterLanguage::Other("es".into()),
        ),
    ] {
        world
            .store
            .record_chapter_claim(
                &id,
                &ChapterClaimWrite {
                    source: ChapterSource::Processed { input: None },
                    list,
                    runtime_ms: Some(runtime_ms),
                    language,
                },
            )
            .await
            .unwrap();
    }
    world.store.resolve_edition_chapters(&id).await.unwrap();
    let riley = world.riley.as_str();
    let manifest_uri = format!("/api/library/editions/{id}/playback");

    // Each language is one track of its own, never both in a row.
    let manifest = get(&world, &manifest_uri, Some(riley)).await.json();
    assert_eq!(manifest["languages"], json!(["en", "es"]));
    assert_eq!(manifest["language"], "en");
    assert_eq!(manifest["duration_ms"], 100_000);
    assert_eq!(manifest["tracks"].as_array().unwrap().len(), 1);
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id, "language": "es"}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let session = answer.json();
    assert_eq!(session["language"], "es");
    assert_eq!(session["duration_ms"], 120_000);
    assert_eq!(session["tracks"].as_array().unwrap().len(), 1);
    let track = session["tracks"][0]["path"].as_str().unwrap();
    let whole = get(&world, track, Some(riley)).await;
    assert_eq!(whole.status, StatusCode::OK);
    assert_eq!(whole.headers[header::CONTENT_TYPE], "audio/mpeg");
    assert_eq!(whole.bytes, spanish_bytes);

    // A bookmark in the open Spanish session needs no language said.
    let bookmarks = format!("/api/library/editions/{id}/bookmarks");
    let made = post(
        &world,
        &bookmarks,
        Some(riley),
        json!({"position_ms": 75_000, "title": "La puerta"}),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.json());
    let made = made.json();
    assert_eq!(made["language"], "es");
    assert_eq!(made["position_ms"], 75_000);

    let session_id = session["session_id"].as_str().unwrap();
    let closed = post(
        &world,
        &format!("/api/playback/sessions/{session_id}/close"),
        Some(riley),
        json!({"position_ms": 75_000, "listened_ms": 1_000}),
    )
    .await;
    assert_eq!(closed.status, StatusCode::OK, "{}", closed.json());
    let english = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id, "language": "en"}),
    )
    .await
    .json();
    assert_eq!(english["language"], "en");
    assert_eq!(english["position_ms"], 55_000, "mapped by chapter");
    let track = english["tracks"][0]["path"].as_str().unwrap();
    assert_eq!(
        get(&world, track, Some(riley)).await.bytes,
        english_bytes,
        "the English file"
    );

    // Another in English, then each language lists both on its timeline.
    let answer = post(
        &world,
        &bookmarks,
        Some(riley),
        json!({"position_ms": 25_000, "language": "en"}),
    )
    .await;
    assert_eq!(answer.json()["language"], "en");
    let places = |answer: Value| -> Vec<(String, u64)> {
        answer["bookmarks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|mark| {
                (
                    mark["language"].as_str().unwrap().to_owned(),
                    mark["position_ms"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    for (language, expected) in [("en", [25_000, 55_000]), ("es", [35_000, 75_000])] {
        let expected = expected.map(|ms| (language.to_owned(), ms));
        for uri in [&bookmarks, &manifest_uri] {
            let listed = get(&world, &format!("{uri}?language={language}"), Some(riley)).await;
            assert_eq!(listed.status, StatusCode::OK, "{}", listed.json());
            assert_eq!(places(listed.json()), expected, "{uri} {language}");
        }
    }
    // One that names no language stays at the same time in both.
    world
        .store
        .add_bookmark(
            world.riley_id,
            &id,
            bookclerk_library::BookmarkPlace {
                position: bookclerk_library::PlaybackMs::new(30_000).unwrap(),
                language: None,
            },
            "Older",
        )
        .await
        .unwrap()
        .unwrap();
    for language in ["en", "es"] {
        let uri = format!("{bookmarks}?language={language}");
        let listed = places(get(&world, &uri, Some(riley)).await.json());
        assert_eq!(listed.len(), 3, "{listed:?}");
        assert!(
            listed.contains(&(language.to_owned(), 30_000)),
            "{listed:?}"
        );
    }
    // Renaming one answers its place in the language named, and leaves
    // the stored place alone.
    let one = format!("/api/playback/bookmarks/{}", made["id"].as_str().unwrap());
    let renamed = send(
        &world,
        Method::PUT,
        &one,
        Some(riley),
        Some(json!({"title": "The door", "language": "en"})),
        None,
    )
    .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.json());
    assert_eq!(renamed.json()["position_ms"], 55_000);
    assert_eq!(renamed.json()["title"], "The door");
    let stored = world
        .store
        .list_bookmarks(world.riley_id, &id)
        .await
        .unwrap();
    let door = stored.iter().find(|mark| mark.title == "The door").unwrap();
    assert_eq!(door.position.get(), 75_000);
    assert_eq!(door.language.as_deref(), Some("es"));
    // Moving it does change the language it is in.
    let moved = send(
        &world,
        Method::PUT,
        &one,
        Some(riley),
        Some(json!({"position_ms": 60_000, "language": "en"})),
        None,
    )
    .await;
    assert_eq!(moved.json()["position_ms"], 60_000);
    let stored = world
        .store
        .list_bookmarks(world.riley_id, &id)
        .await
        .unwrap();
    let door = stored.iter().find(|mark| mark.title == "The door").unwrap();
    assert_eq!(
        (door.position.get(), door.language.as_deref()),
        (60_000, Some("en"))
    );
    for bad in ["Spanish", "ES"] {
        let refused = get(&world, &format!("{bookmarks}?language={bad}"), Some(riley)).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

/// An MP4 holding an English and a Spanish reading plays one language
/// per session: the manifest offers both, each with its own chapters and
/// running time; a Spanish session streams a file holding the Spanish
/// track alone; and an English session after it starts at the same point
/// of the same chapter.
#[tokio::test]
async fn each_language_of_a_file_plays_on_its_own() {
    use bookclerk_library::{
        AudioStream, ChapterClaimWrite, ChapterLanguage, ChapterSource, FileProbe,
    };
    use bookclerk_tags::StreamRole;
    use sea_orm::ConnectionTrait as _;
    let _dek = crate::auth::tests::process_dek_lock().await;
    bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    let world = world().await;
    let scratch = tempfile::tempdir().unwrap();
    let fixture = scratch.path().join("two.m4b");
    bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(4)
        .with_more_audio(vec![vec![7; 6]; 2])
        .write(&fixture)
        .unwrap();
    let bytes = std::fs::read(&fixture).unwrap();
    let id = edition(
        &world,
        "B0PLAYLANG",
        "Two",
        "Ann Author",
        Some((KEY, &bytes)),
    )
    .await;
    let owner = world
        .store
        .edition_file("local", KEY)
        .await
        .unwrap()
        .unwrap()
        .owner;
    let stream = |track_ref: u32, language: &str, role, ms| AudioStream {
        track_ref,
        language: Some(language.into()),
        role,
        is_default: track_ref == 1,
        duration_ms: Some(ms),
        ..AudioStream::default()
    };
    assert!(world
        .store
        .set_edition_file_probe(
            "local",
            KEY,
            &owner,
            &FileProbe {
                content_type: "audio/mp4".into(),
                bitrate_kbps: None,
                lossless: false,
                source_store: None,
            },
            &[
                stream(1, "en", StreamRole::Main, 100_000),
                stream(2, "es", StreamRole::Dub, 120_000),
            ],
        )
        .await
        .unwrap());
    for (list, runtime_ms, language) in [
        (
            chapters(&[("One", 0), ("Two", 50_000)]),
            100_000,
            ChapterLanguage::Edition,
        ),
        (
            chapters(&[("Uno", 0), ("Dos", 70_000)]),
            120_000,
            ChapterLanguage::Other("es".into()),
        ),
    ] {
        world
            .store
            .record_chapter_claim(
                &id,
                &ChapterClaimWrite {
                    source: ChapterSource::Processed { input: None },
                    list,
                    runtime_ms: Some(runtime_ms),
                    language,
                },
            )
            .await
            .unwrap();
    }
    world.store.resolve_edition_chapters(&id).await.unwrap();
    // The file's transcript is of its default stream, the English one.
    captions::transcribed(
        &world,
        &id,
        KEY,
        &captions::spoken(bookclerk_transcript::plan::Mode::Full),
    )
    .await;
    let riley = world.riley.as_str();

    let manifest = get(
        &world,
        &format!("/api/library/editions/{id}/playback"),
        Some(riley),
    )
    .await
    .json();
    assert_eq!(manifest["languages"], json!(["en", "es"]));
    assert_eq!(manifest["language"], "en", "the default stream's");
    assert_eq!(manifest["duration_ms"], 100_000);
    assert_eq!(manifest["chapters"][1]["start_ms"], 50_000);
    let spanish = get(
        &world,
        &format!("/api/library/editions/{id}/playback?language=es"),
        Some(riley),
    )
    .await
    .json();
    assert_eq!(spanish["language"], "es");
    assert_eq!(spanish["duration_ms"], 120_000);
    assert_eq!(spanish["chapters"][1]["title"], "Dos");
    assert_eq!(spanish["chapters"][1]["end_ms"], 120_000);
    let bad = get(
        &world,
        &format!("/api/library/editions/{id}/playback?language=Spanish"),
        Some(riley),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    // A Spanish session streams the Spanish track alone, whole and by
    // range.
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id, "language": "es", "preferred_languages": ["en-US"]}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let session = answer.json();
    assert_eq!(session["language"], "es");
    assert_eq!(session["languages"], json!(["en", "es"]));
    assert_eq!(session["duration_ms"], 120_000);
    assert!(session.get("moved_from").is_none());
    let track = session["tracks"][0]["path"].as_str().unwrap().to_string();
    // The Spanish track has no captions: the transcript is English.
    assert!(session["tracks"][0].get("captions").is_none());
    let answer = get(&world, &format!("{track}/captions"), Some(riley)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json()["error"], "no_captions");
    let whole = get(&world, &track, Some(riley)).await;
    assert_eq!(whole.status, StatusCode::OK);
    assert_eq!(whole.headers[header::CONTENT_TYPE], "audio/mp4");
    assert_ne!(whole.bytes, bytes, "a view, not the stored file");
    let view = scratch.path().join("view.m4b");
    std::fs::write(&view, &whole.bytes).unwrap();
    let parsed = bookclerk_mp4::parse_mp4(&view).expect("a playable file");
    assert_eq!(parsed.audio.track_id, Some(2));
    assert!(parsed.more_audio.is_empty());
    let part = send(
        &world,
        Method::GET,
        &track,
        Some(riley),
        None,
        Some("bytes=4-11"),
    )
    .await;
    assert_eq!(part.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.bytes, &whole.bytes[4..12]);

    // Ten percent into the second Spanish chapter.
    let session_id = session["session_id"].as_str().unwrap();
    let answer = post(
        &world,
        &format!("/api/playback/sessions/{session_id}/close"),
        Some(riley),
        json!({"position_ms": 75_000, "listened_ms": 1_000}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json()["progress"]["language"], "es");

    // Left to choose, the next session plays the language the position
    // is in; asked for English, it maps the place by chapter.
    assert_eq!(open(&world, riley, &id).await["language"], "es");
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id, "language": "en"}),
    )
    .await;
    let english = answer.json();
    assert_eq!(english["language"], "en");
    let english_captions = english["tracks"][0]["captions"].as_str().unwrap();
    let answer = get(&world, english_captions, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(english["position_ms"], 55_000);
    assert_eq!(
        english["moved_from"],
        json!({"language": "es", "position_ms": 75_000, "mapped": true})
    );

    // A position recorded before languages were kept was measured on the
    // default stream, and so was the running time its player reported: 75 s
    // of a 150 s English recording is a quarter into "Two" (50 s to 150 s),
    // so Spanish starts a quarter into "Dos" (70 s to 120 s).
    let ms = |ms| bookclerk_library::PlaybackMs::new(ms).unwrap();
    let legacy = world
        .store
        .open_playback_session(bookclerk_library::NewPlaybackSession {
            user_id: world.riley_id,
            edition_id: &id,
            serving_node_id: "node-before-languages",
            played: bookclerk_library::PlayedCopy {
                destination: "local",
                key: None,
            },
            files_digest: "digest",
            client_kind: bookclerk_library::PlayerKind::Web,
            client_name: "Before languages",
            language: None,
            default_language: None,
            start: None,
        })
        .await
        .unwrap();
    let change = world
        .store
        .sync_playback_session(
            &legacy,
            None,
            &bookclerk_library::PlaybackSync {
                position: ms(75_000),
                listened: ms(1_000),
                duration: Some(ms(150_000)),
                close: true,
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change.progress.language, None);
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id, "language": "es"}),
    )
    .await;
    let spanish = answer.json();
    assert_eq!(spanish["position_ms"], 82_500, "{spanish}");
    assert_eq!(
        spanish["moved_from"],
        json!({"language": "en", "position_ms": 75_000, "mapped": true})
    );

    // When the default stream names no language either (and two others
    // do, so there is a choice), the unlabelled place has no known
    // timeline: Spanish starts at the beginning.
    assert!(world
        .store
        .set_edition_file_probe(
            "local",
            KEY,
            &owner,
            &FileProbe {
                content_type: "audio/mp4".into(),
                bitrate_kbps: None,
                lossless: false,
                source_store: None,
            },
            &[
                AudioStream {
                    language: None,
                    ..stream(1, "en", StreamRole::Main, 100_000)
                },
                stream(2, "es", StreamRole::Dub, 120_000),
                stream(3, "en", StreamRole::Dub, 100_000),
            ],
        )
        .await
        .unwrap());
    // The Spanish open said the unlabelled place was the default
    // stream's (English); the Spanish session went unheard, so it stays.
    let stored = world
        .store
        .edition_progress(world.riley_id, &id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.language.as_deref(), Some("en"));
    assert_eq!(stored.position, ms(75_000));
    let legacy = world
        .store
        .open_playback_session(bookclerk_library::NewPlaybackSession {
            user_id: world.riley_id,
            edition_id: &id,
            serving_node_id: "node-before-languages",
            played: bookclerk_library::PlayedCopy {
                destination: "local",
                key: None,
            },
            files_digest: "digest",
            client_kind: bookclerk_library::PlayerKind::Web,
            client_name: "Before languages",
            language: None,
            default_language: None,
            start: None,
        })
        .await
        .unwrap();
    let change = world
        .store
        .sync_playback_session(
            &legacy,
            None,
            &bookclerk_library::PlaybackSync {
                position: ms(75_000),
                listened: ms(1_000),
                duration: None,
                close: true,
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change.progress.language, None);
    let answer = post(
        &world,
        "/api/playback/sessions",
        Some(riley),
        json!({"edition_id": id, "language": "es"}),
    )
    .await;
    let spanish = answer.json();
    assert_eq!(spanish["position_ms"], 0, "{spanish}");
    assert_eq!(
        spanish["moved_from"],
        json!({"language": null, "position_ms": 75_000, "mapped": false})
    );

    // Nor is another patron's unlabelled place compared, in any language,
    // even when the catalog says which one the edition is in.
    world
        .store
        .db()
        .execute_unprepared("UPDATE expressions SET language = 'en'")
        .await
        .unwrap();
    let sam_id = world
        .store
        .get_portal_identity("test", "sam-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    listened(&world, sam_id, &id, 70_000).await;
    for language in ["en", "es"] {
        let uri = format!("/api/library/editions/{id}/patrons?language={language}");
        let body = get(&world, &uri, Some(riley)).await.json();
        let place = &body["patrons"][0]["place"];
        assert_eq!(place["comparable"], false, "{language} {body}");
        assert_eq!(body["safe_chapters"], Value::Null, "{language}");
    }
}

/// Listens as `user` to `edition` up to `position` in one go.
async fn listened(world: &World, user: i64, edition: &str, position: u64) {
    listened_in(world, user, edition, position, None).await;
}

/// [`listened`] to the reading in `language`.
async fn listened_in(
    world: &World,
    user: i64,
    edition: &str,
    position: u64,
    language: Option<&str>,
) {
    let ms = |ms| bookclerk_library::PlaybackMs::new(ms).unwrap();
    let mut session = world
        .store
        .open_playback_session(NewPlaybackSession {
            user_id: user,
            edition_id: edition,
            serving_node_id: "node-1",
            played: bookclerk_library::PlayedCopy {
                destination: "local",
                key: None,
            },
            files_digest: "digest",
            client_kind: bookclerk_library::PlayerKind::App,
            client_name: "App",
            language,
            default_language: None,
            start: Some(ms(0)),
        })
        .await
        .unwrap();
    for at in [position / 2, position] {
        world
            .store
            .sync_playback_session(
                &session,
                None,
                &bookclerk_library::PlaybackSync {
                    position: ms(at),
                    listened: ms(position / 2),
                    duration: None,
                    close: false,
                },
            )
            .await
            .unwrap()
            .expect("open");
        session = world
            .store
            .playback_session(&session.id)
            .await
            .unwrap()
            .unwrap();
    }
}

/// Gives `edition` chapters starting at `starts`, over ten hours.
async fn cut(world: &World, edition: &str, starts: &[u64]) {
    let own = bookclerk_library::ChapterLanguage::Edition;
    cut_in(world, edition, starts, own).await;
}

/// [`cut`] for the reading in `language`.
async fn cut_in(
    world: &World,
    edition: &str,
    starts: &[u64],
    language: bookclerk_library::ChapterLanguage,
) {
    let list: Vec<(&str, u64)> = starts.iter().map(|start| ("A spoiler", *start)).collect();
    world
        .store
        .record_chapter_claim(
            edition,
            &bookclerk_library::ChapterClaimWrite {
                source: bookclerk_library::ChapterSource::Processed { input: None },
                list: chapters(&list),
                runtime_ms: Some(36_000_000),
                language,
            },
        )
        .await
        .unwrap();
    world.store.resolve_edition_chapters(edition).await.unwrap();
}

/// Where nothing plays here, a place heard in another language is matched
/// by its chapters, and one whose language cannot be told apart from the
/// edition's own, or that has no chapters, is not compared.
#[tokio::test]
async fn a_place_in_another_language_is_matched_by_chapter_without_a_copy() {
    use sea_orm::ConnectionTrait as _;
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let riley = world.riley.as_str();
    let sam_id = world
        .store
        .get_portal_identity("test", "sam-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    for (asin, language, heard_in, expected) in [
        // The second Spanish chapter, though the third by English times.
        ("B0PATRLN01", Some("en"), "es", Some((2, 1_044_444))),
        // The edition's own language, named by a player elsewhere.
        ("B0PATRLN02", Some("en"), "en", Some((3, 1_300_000))),
        // No French chapters.
        ("B0PATRLN03", Some("en"), "fr", None),
        // An edition of unknown language.
        ("B0PATRLN04", None, "es", None),
    ] {
        let mut book = NewBook::minimal(asin, "acct", "us", asin);
        book.length_minutes = Some(600);
        let saved = world.store.upsert_book(&book).await.unwrap();
        let id = world
            .store
            .edition_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        if let Some(language) = language {
            let sql = format!("UPDATE expressions SET language = '{language}'");
            world.store.db().execute_unprepared(&sql).await.unwrap();
        }
        cut(&world, &id, &[0, 600_000, 1_200_000]).await;
        cut_in(
            &world,
            &id,
            &[0, 900_000, 1_440_000],
            bookclerk_library::ChapterLanguage::Other("es".into()),
        )
        .await;
        listened_in(&world, sam_id, &id, 1_300_000, Some(heard_in)).await;
        let uri = format!("/api/library/editions/{id}/patrons");
        let body = get(&world, &uri, Some(riley)).await.json();
        let place = &body["patrons"][0]["place"];
        let seen = place["comparable"]
            .as_bool()
            .unwrap()
            .then(|| (place["chapter"].clone(), place["position_ms"].clone()));
        assert_eq!(
            seen,
            expected.map(|(chapter, at): (u64, u64)| (json!(chapter), json!(at))),
            "{asin} {body}"
        );
    }
}

/// Patrons see how far the others are, by chapter across editions, until
/// one of them hides or the library turns it off; an edition outside the
/// caller's scope is unknown.
#[tokio::test]
async fn patrons_see_each_others_place_until_one_of_them_hides() {
    use bookclerk_control_plane::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let first = edition(&world, "B0PATRON01", "First", "Ann Author", None).await;
    let second = edition(&world, "B0PATRON02", "First", "Ann Author", None).await;
    assert_ne!(first, second, "two editions");
    let work_of = |id: String| {
        let store = world.store.clone();
        async move {
            store
                .playback_edition(&id)
                .await
                .unwrap()
                .unwrap()
                .work_id
                .unwrap()
        }
    };
    assert_eq!(
        work_of(first.clone()).await,
        work_of(second.clone()).await,
        "of one work"
    );
    let sam_id = world
        .store
        .get_portal_identity("test", "sam-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    // The second edition is read at half the pace of the first.
    cut(&world, &first, &[0, 600_000, 1_200_000]).await;
    cut(&world, &second, &[0, 1_200_000, 2_400_000]).await;
    let uri = format!("/api/library/editions/{first}/patrons");

    // Nobody has started.
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(
        answer.json(),
        json!({
            "enabled": true, "sharing": true, "chapters": 3, "you": null,
            "safe_chapters": null, "patrons": [],
        })
    );

    listened(&world, world.riley_id, &first, 1_300_000).await;
    listened(&world, sam_id, &second, 1_800_000).await;
    let answer = get(&world, &uri, Some(riley)).await;
    let body = answer.json();
    assert_eq!(body["you"]["chapter"], 3);
    assert_eq!(body["you"]["chapters_heard"], 2);
    assert_eq!(body["patrons"].as_array().unwrap().len(), 1, "{body}");
    let place = &body["patrons"][0]["place"];
    assert_eq!(place["chapter"], 2, "half way through the same chapter");
    assert_eq!(place["position_ms"], 900_000);
    assert_eq!(place["comparable"], true);
    assert_eq!(body["safe_chapters"], 1);
    assert_eq!(body["patrons"][0]["patron"]["user_id"], sam_id);
    assert!(
        !String::from_utf8_lossy(&answer.bytes).contains("spoiler"),
        "numbers, never names"
    );

    // An edition cut into another number of chapters does not line up.
    cut(&world, &second, &[0, 1_200_000]).await;
    let body = get(&world, &uri, Some(riley)).await.json();
    assert_eq!(body["patrons"][0]["place"]["comparable"], false);
    assert_eq!(body["patrons"][0]["place"]["chapter"], Value::Null);
    assert_eq!(body["safe_chapters"], Value::Null);

    // The operator has no place and may not ask as somebody.
    assert_eq!(get(&world, &uri, None).await.status, StatusCode::FORBIDDEN);
    let bad = get(&world, &format!("{uri}?language=Spanish"), Some(riley)).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        get(&world, "/api/sharing", None).await.json(),
        json!({"places": {"library": true, "me": null}, "reviews": {"library": true, "me": null}, "stats": {"library": true, "me": null}})
    );

    // Sam hides: neither sees the other.
    let patch = |uri: &'static str, cookie: Option<String>, body: Value| {
        let world = &world;
        async move {
            send(
                world,
                Method::PATCH,
                uri,
                cookie.as_deref(),
                Some(body),
                None,
            )
            .await
        }
    };
    let answer = patch(
        "/api/sharing/me",
        Some(sam.into()),
        json!({"places": false}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(
        answer.json(),
        json!({"places": {"library": true, "me": false}, "reviews": {"library": true, "me": true}, "stats": {"library": true, "me": true}})
    );
    let body = get(&world, &uri, Some(riley)).await.json();
    assert_eq!(body["patrons"], json!([]));
    assert_eq!(body["you"]["chapter"], 3);
    let body = get(&world, &uri, Some(sam)).await.json();
    assert_eq!(body["sharing"], false);
    assert_eq!(body["you"], Value::Null);
    assert_eq!(body["patrons"], json!([]));
    // Nothing to change changes nothing; a misspelt choice is refused.
    let answer = patch("/api/sharing/me", Some(sam.into()), json!({})).await;
    assert_eq!(answer.json()["places"]["me"], false);
    let answer = patch("/api/sharing/me", Some(sam.into()), json!({"place": true})).await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    let answer = patch("/api/sharing/me", None, json!({"places": false})).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    patch("/api/sharing/me", Some(sam.into()), json!({"places": true})).await;
    let body = get(&world, &uri, Some(riley)).await.json();
    assert_eq!(body["patrons"].as_array().unwrap().len(), 1);

    // The library's switch is not a member's to turn.
    let off = json!({"places": false});
    let answer = patch("/api/sharing/library", Some(riley.into()), off.clone()).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    let answer = patch("/api/sharing/library", None, off).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(
        answer.json(),
        json!({"places": false, "reviews": true, "stats": true})
    );
    let body = get(&world, &uri, Some(riley)).await.json();
    assert_eq!(body["enabled"], false);
    assert_eq!(body["you"], Value::Null);
    assert_eq!(body["patrons"], json!([]));
    assert_eq!(
        get(&world, "/api/sharing", Some(riley)).await.json(),
        json!({"places": {"library": false, "me": true}, "reviews": {"library": true, "me": true}, "stats": {"library": true, "me": true}})
    );
    patch("/api/sharing/library", None, json!({"places": true})).await;

    // A book the caller may not see is unknown.
    set_patron_scope(
        &world.store,
        world.riley_id,
        Some(PatronScope {
            rules: vec![ScopeRule {
                effect: RuleEffect::Exclude,
                field: ScopeField::Author,
                value: "Ann Author".into(),
            }],
            ..PatronScope::default()
        }),
    )
    .await
    .unwrap();
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
}

/// The body of a request that changes what is up next.
fn up_next(works: &[&str]) -> Option<Value> {
    Some(json!({"works": works}))
}

/// What a member put up next follows them to every page, holds only books
/// they may see, and is theirs alone.
#[tokio::test]
async fn a_member_keeps_books_up_next() {
    use bookclerk_control_plane::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };
    const URI: &str = "/api/playback/queue";
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let mut works = Vec::new();
    for (asin, title, author) in [
        ("B0UPNEXT01", "First", "Ann Author"),
        ("B0UPNEXT02", "Second", "Bo Writer"),
    ] {
        let id = edition(&world, asin, title, author, None).await;
        let edition = world.store.playback_edition(&id).await.unwrap().unwrap();
        works.push(edition.work_id.unwrap());
    }
    let (first, second) = (works[0].as_str(), works[1].as_str());
    let put = |cookie: Option<String>, body: Option<Value>| {
        let world = &world;
        async move { send(world, Method::PUT, URI, cookie.as_deref(), body, None).await }
    };
    let titles = |answer: Answer| {
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        answer.json()["works"]
            .as_array()
            .unwrap()
            .iter()
            .map(|work| work["title"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    assert!(titles(get(&world, URI, Some(riley)).await).is_empty());
    let answer = put(Some(riley.into()), up_next(&[second, "gone", first])).await;
    assert_eq!(titles(answer), ["Second", "First"]);
    assert_eq!(
        titles(get(&world, URI, Some(riley)).await),
        ["Second", "First"]
    );
    assert!(titles(get(&world, URI, Some(sam)).await).is_empty());

    // Refused: a book twice, a body with something else, and the operator.
    let answer = put(Some(riley.into()), up_next(&[first, first])).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let answer = put(Some(riley.into()), Some(json!({"books": []}))).await;
    assert!(answer.status.is_client_error());
    assert_eq!(get(&world, URI, None).await.status, StatusCode::FORBIDDEN);
    let answer = put(None, up_next(&[first])).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);

    // A book that left the member's scope is not listed, nor taken in.
    set_patron_scope(
        &world.store,
        world.riley_id,
        Some(PatronScope {
            rules: vec![ScopeRule {
                effect: RuleEffect::Exclude,
                field: ScopeField::Author,
                value: "Ann Author".into(),
            }],
            ..PatronScope::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(titles(get(&world, URI, Some(riley)).await), ["Second"]);
    let answer = put(Some(riley.into()), up_next(&[first, second])).await;
    assert_eq!(titles(answer), ["Second"]);
}

/// The history lists where each sitting stopped on the timeline that plays
/// now, for the member who listened only.
#[tokio::test]
async fn a_member_finds_where_they_stopped() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let book = edition(&world, "B0HEARD001", "First", "Ann Author", None).await;
    let uri = format!("/api/library/editions/{book}/history");
    let answer = get(&world, &uri, Some(riley)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json(), json!({"places": []}));

    listened(&world, world.riley_id, &book, 200_000).await;
    listened(&world, world.riley_id, &book, 500_000).await;
    let body = get(&world, &uri, Some(riley)).await.json();
    let places = body["places"].as_array().unwrap();
    assert_eq!(places.len(), 2, "{body}");
    assert_eq!(places[0]["position_ms"], 500_000);
    assert_eq!(places[0]["player"], "app");
    assert_eq!(places[0]["player_name"], "App");
    assert_eq!(places[1]["position_ms"], 200_000);
    assert!(places[0]["at"].as_str() >= places[1]["at"].as_str());

    let body = get(&world, &uri, Some(sam)).await.json();
    assert_eq!(body, json!({"places": []}), "each their own");
    assert_eq!(get(&world, &uri, None).await.status, StatusCode::FORBIDDEN);
    let bad = get(&world, &format!("{uri}?language=Spanish"), Some(riley)).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let gone = "/api/library/editions/00000000-0000-4000-8000-000000000000/history";
    assert_eq!(
        get(&world, gone, Some(riley)).await.status,
        StatusCode::NOT_FOUND
    );
}
