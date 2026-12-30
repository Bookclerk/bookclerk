//! `/api/live` socket and feed tests: admission, topics per caller,
//! change frames, re-authentication, binary refusal and the operator feed.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderValue;
use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload};
use bookclerk_library::{LibraryStore, UserRole};
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt as _;

use super::*;

/// The operator token of the test daemon.
const TOKEN: &str = "live-test-token";

/// A bootstrapped daemon with operator auth on, served on loopback.
async fn served(files: &tempfile::TempDir) -> (Arc<AppState>, LibraryStore, SocketAddr) {
    let (state, store) = crate::node_api::tests::test_state(files).await;
    *state.auth.write().await = Arc::new(crate::auth::OperatorAuthState::new(
        TOKEN.into(),
        1,
        true,
        5,
        30,
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = crate::api::router(Arc::clone(&state), None);
    bookclerk_config::task::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (state, store, addr)
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Opens the socket with `origin` and extra headers; answers the socket or
/// the refusal's HTTP status.
async fn open(addr: SocketAddr, origin: &str, extra: &[(&str, &str)]) -> Result<Socket, u16> {
    let mut request = format!("ws://127.0.0.1:{}{LIVE_PATH}", addr.port())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("origin", HeaderValue::from_str(origin).unwrap());
    for (name, value) in extra {
        request.headers_mut().insert(
            axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    match tokio_tungstenite::connect_async(request).await {
        Ok((socket, _)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Err(response.status().as_u16())
        }
        Err(other) => panic!("unexpected socket error: {other}"),
    }
}

/// The next JSON text frame within `wait`.
async fn next_frame(socket: &mut Socket, wait: Duration) -> Option<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, socket.next()).await {
            Err(_) => return None,
            Ok(Some(Ok(Message::Text(text)))) => {
                return Some(serde_json::from_str(text.as_str()).unwrap())
            }
            Ok(Some(Ok(Message::Close(frame)))) => {
                return Some(serde_json::json!({
                    "type": "closed",
                    "code": frame.map(|f| u16::from(f.code)).unwrap_or(0),
                }))
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(_)) | None) => return Some(serde_json::json!({ "type": "closed" })),
        }
    }
}

fn topics(frame: &serde_json::Value) -> Vec<String> {
    frame["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap().to_string())
        .collect()
}

async fn enqueue(store: &LibraryStore) {
    store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Scan,
            payload: JobPayload::default(),
            priority: 0,
            max_attempts: 3,
            max_pending: 64,
            run_after: None,
        })
        .await
        .unwrap();
}

/// Another origin is refused before the upgrade, even for the operator;
/// the right origin without credentials is 401.
#[tokio::test]
async fn a_foreign_origin_or_no_session_is_refused() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (_state, _store, addr) = served(&files).await;
    let own = format!("http://127.0.0.1:{}", addr.port());
    let bearer = format!("Bearer {TOKEN}");
    assert_eq!(
        open(addr, "https://evil.example", &[("authorization", &bearer)])
            .await
            .err(),
        Some(403)
    );
    assert_eq!(
        open(addr, "http://127.0.0.1:1", &[("authorization", &bearer)])
            .await
            .err(),
        Some(403),
        "a different port is a different origin"
    );
    assert_eq!(open(addr, &own, &[]).await.err(), Some(401));
    assert_eq!(
        open(addr, &own, &[("authorization", "Bearer wrong")])
            .await
            .err(),
        Some(401)
    );
}

/// The operator hears every topic: a job queued in the shared database is
/// reported as `jobs`, a consent change at once as `consents`, and a
/// binary frame closes the socket.
#[tokio::test]
async fn the_operator_hears_job_and_consent_changes() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (_state, store, addr) = served(&files).await;
    let own = format!("http://127.0.0.1:{}", addr.port());
    let bearer = format!("Bearer {TOKEN}");
    let mut socket = open(addr, &own, &[("authorization", &bearer)])
        .await
        .expect("admitted");
    let hello = next_frame(&mut socket, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["v"], 1);
    let all: Vec<String> = LiveTopic::ALL
        .iter()
        .map(|t| t.as_str().to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut heard = topics(&hello);
    heard.sort();
    assert_eq!(heard, all);
    assert!(
        !hello.to_string().contains(TOKEN),
        "frames never carry credentials"
    );

    // Let the baseline read land, then change the jobs table.
    tokio::time::sleep(POLL_INTERVAL + Duration::from_millis(300)).await;
    enqueue(&store).await;
    let changed = next_frame(&mut socket, POLL_INTERVAL * 3).await.unwrap();
    assert_eq!(changed["type"], "changed", "{changed}");
    assert!(topics(&changed).contains(&"jobs".to_string()), "{changed}");
    assert_eq!(
        changed.as_object().unwrap().len(),
        3,
        "type, v and topics only"
    );

    crate::library_link::consent::notify_consent_changed();
    let poked = next_frame(&mut socket, Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(topics(&poked), vec!["consents".to_string()]);

    socket
        .send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    let closed = next_frame(&mut socket, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(closed["type"], "closed");
    assert_eq!(closed["code"], 1003);
}

/// Asks `GET /api/auth/me` with `bearer`, or signed out.
async fn session_answer(state: &Arc<AppState>, bearer: Option<&str>) -> axum::response::Response {
    let mut request = axum::http::Request::get("/api/auth/me");
    if let Some(bearer) = bearer {
        request = request.header("authorization", bearer);
    }
    crate::api::router(Arc::clone(state), None)
        .oneshot(request.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap()
}

/// The marks `GET /api/auth/me` carries, by topic.
async fn marks_before(state: &Arc<AppState>, bearer: &str) -> BTreeMap<String, String> {
    let answer = session_answer(state, Some(bearer)).await;
    assert_eq!(answer.status(), 200);
    let header = answer.headers()[crate::live::MARKS_HEADER]
        .to_str()
        .unwrap()
        .to_string();
    header
        .split(',')
        .map(|pair| pair.split_once('=').unwrap())
        .map(|(topic, mark)| (topic.to_string(), mark.to_string()))
        .collect()
}

/// The topics `hello` says moved since `before`.
fn moved(before: &BTreeMap<String, String>, hello: &serde_json::Value) -> Vec<String> {
    topics(hello)
        .into_iter()
        .filter(|topic| hello["marks"][topic].as_str() != before.get(topic).map(String::as_str))
        .collect()
}

/// `hello` tells what moved since the page asked who is signed in, both by a
/// write to the library and by a poke that moves no revision; nobody signed
/// in gets no marks.
#[tokio::test]
async fn hello_marks_what_moved_since_the_session_answer() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, addr) = served(&files).await;
    let own = format!("http://127.0.0.1:{}", addr.port());
    let bearer = format!("Bearer {TOKEN}");
    let before = marks_before(&state, &bearer).await;
    assert_eq!(before.len(), LiveTopic::ALL.len());

    enqueue(&store).await;
    crate::library_link::consent::notify_consent_changed();
    // Past the read the answer shared with the sockets.
    tokio::time::sleep(POLL_INTERVAL).await;
    let mut socket = open(addr, &own, &[("authorization", &bearer)])
        .await
        .expect("admitted");
    let hello = next_frame(&mut socket, Duration::from_secs(5))
        .await
        .unwrap();
    let moved = moved(&before, &hello);
    assert!(moved.contains(&"jobs".to_string()), "{moved:?}");
    assert!(moved.contains(&"consents".to_string()), "{moved:?}");
    assert!(!moved.contains(&"discover".to_string()), "{moved:?}");

    let nobody = session_answer(&state, None).await;
    assert_eq!(nobody.status(), 401);
    assert!(!nobody.headers().contains_key(crate::live::MARKS_HEADER));
}

/// A library that does not answer costs the session check a moment, not its
/// whole time limit: the answer goes out without marks.
#[tokio::test]
async fn marks_do_not_wait_for_a_library_that_stalls() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, _store, _addr) = served(&files).await;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());
    let stalled = state.library.write().await;
    let marks = tokio::time::timeout(
        Duration::from_secs(4),
        crate::live::marks_header(&state, &headers),
    )
    .await
    .expect("answered well inside the session check's limit");
    assert_eq!(marks, None);
    drop(stalled);
    assert!(crate::live::marks_header(&state, &headers).await.is_some());
}

/// A write made right after `hello` arrives is reported: the baseline is
/// read before `hello` is sent, so it cannot absorb the write.
#[tokio::test]
async fn a_write_right_after_hello_is_reported() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (_state, store, addr) = served(&files).await;
    let own = format!("http://127.0.0.1:{}", addr.port());
    let bearer = format!("Bearer {TOKEN}");
    for round in 0..3 {
        let mut socket = open(addr, &own, &[("authorization", &bearer)])
            .await
            .expect("admitted");
        let hello = next_frame(&mut socket, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(hello["type"], "hello");
        // No pause: the write races the daemon's first revision read. A
        // distinct account per round, so the job is not deduplicated.
        store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Scan,
                payload: JobPayload {
                    account: Some(format!("account-{round}")),
                    ..JobPayload::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 64,
                run_after: None,
            })
            .await
            .unwrap();
        let changed = next_frame(&mut socket, POLL_INTERVAL * 3)
            .await
            .expect("the write is reported");
        assert_eq!(changed["type"], "changed", "{changed}");
        assert!(topics(&changed).contains(&"jobs".to_string()), "{changed}");
        let _ = socket.close(None).await;
    }
}

/// A member hears only their own topics, never `jobs`: a jobs poke is
/// filtered out, library and discover pokes come through; signing the member out closes the
/// socket with 4401.
#[tokio::test]
async fn a_member_hears_only_their_topics_until_signed_out() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (_state, store, addr) = served(&files).await;
    let identity = store
        .upsert_portal_identity("test", "member-ext", Some("Member"))
        .await
        .unwrap();
    let user_id = identity.user_id.expect("a bridged user");
    assert_eq!(
        store.get_user(user_id).await.unwrap().unwrap().role,
        UserRole::Member
    );
    let cookie = crate::auth::tests::portal_cookie_for(&store, "test", "member-ext").await;
    let own = format!("http://127.0.0.1:{}", addr.port());
    let mut socket = open(addr, &own, &[("cookie", &cookie)])
        .await
        .expect("a signed-in member is admitted");
    let hello = next_frame(&mut socket, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(
        topics(&hello),
        vec![
            "library".to_string(),
            "nodes".to_string(),
            "discover".to_string(),
            "playback".to_string(),
            "notifications".to_string(),
            "accounts".to_string(),
            "theme".to_string()
        ]
    );

    poke(LiveTopic::Jobs);
    poke(LiveTopic::Consents);
    poke(LiveTopic::Library);
    let first = next_frame(&mut socket, Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(
        topics(&first),
        vec!["library".to_string()],
        "operator topics are filtered out"
    );
    poke(LiveTopic::Discover);
    let shelves = next_frame(&mut socket, Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(topics(&shelves), vec!["discover".to_string()]);

    store
        .delete_portal_sessions_for_user(user_id)
        .await
        .unwrap();
    let mut closed = None;
    for _ in 0..10 {
        match next_frame(&mut socket, REAUTH_INTERVAL * 4).await {
            Some(frame) if frame["type"] == "closed" => {
                closed = Some(frame);
                break;
            }
            Some(_) => continue,
            None => break,
        }
    }
    let closed = closed.expect("the socket closes once the session is gone");
    assert_eq!(closed["code"], CLOSE_UNAUTHORIZED);
}

/// The next frame the feed sent, as JSON.
async fn next_feed_frame(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
) -> serde_json::Value {
    let text = tokio::time::timeout(POLL_INTERVAL * 3, rx.recv())
        .await
        .expect("a frame in time")
        .expect("the feed is running");
    serde_json::from_str(&text).unwrap()
}

/// The desktop window's feed: `hello` with every topic, then the same
/// change frames the socket sends, until the receiver says stop.
#[tokio::test]
async fn the_operator_feed_reports_changes_until_told_to_stop() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::node_api::tests::test_state(&files).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let feed = bookclerk_config::task::spawn(operator_feed(Arc::clone(&state), move |text| {
        tx.send(text).is_ok()
    }));
    let hello = next_feed_frame(&mut rx).await;
    assert_eq!(hello["type"], "hello");
    let all: Vec<String> = LiveTopic::ALL
        .iter()
        .map(|topic| topic.as_str().to_string())
        .collect();
    let mut heard = topics(&hello);
    heard.sort();
    let mut want = all.clone();
    want.sort();
    assert_eq!(heard, want, "the operator hears every topic");

    enqueue(&store).await;
    // Other tests' pokes reach this process-wide feed too; wait for jobs.
    loop {
        let changed = next_feed_frame(&mut rx).await;
        assert_eq!(changed["type"], "changed", "{changed}");
        if topics(&changed).contains(&"jobs".to_string()) {
            break;
        }
    }

    // A receiver that is gone ends the feed at its next frame.
    drop(rx);
    poke(LiveTopic::Config);
    tokio::time::timeout(Duration::from_secs(5), feed)
        .await
        .expect("the feed ends once its receiver is gone")
        .unwrap();
}
