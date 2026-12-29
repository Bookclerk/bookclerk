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
    // Enough of an MP4 to be known as one.
    let bytes = b"\0\0\0\x20ftypM4".to_vec();
    let whole = || SampleBody::Whole(bytes.clone());
    let (status, headers, body) = read(sample_response(
        whole(),
        None,
        SampleCodec::Opus,
        STORE_CACHE_CONTROL,
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "audio/mp4; codecs=opus");
    assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
    assert_eq!(headers[header::CONTENT_LENGTH], "10");
    assert_eq!(body, bytes);
    let range = HeaderValue::from_static("bytes=2-4");
    let (status, headers, body) = read(sample_response(
        whole(),
        Some(&range),
        SampleCodec::Aac,
        STORE_CACHE_CONTROL,
    ))
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(headers[header::CONTENT_TYPE], "audio/mp4; codecs=mp4a.40.2");
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 2-4/10");
    assert_eq!(body, bytes[2..5]);
    let past = HeaderValue::from_static("bytes=10-");
    let (status, headers, _) = read(sample_response(
        whole(),
        Some(&past),
        SampleCodec::Mp3,
        STORE_CACHE_CONTROL,
    ))
    .await;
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
    files: tempfile::TempDir,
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
        files,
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

/// A member hears a sample of an edition this node holds, re-encoded in
/// each format offered, with its size known up front and byte ranges while
/// it is cut; it records no progress and opens no session. What is not
/// theirs to hear, or not here, is refused.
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
    let isolated = bookclerk_media::pool().has_worker();
    assert_eq!(
        title_sample(&world, riley, &held).await,
        if isolated {
            json!({
                "edition_sample_path": uri(&held),
                "formats": [
                    {"format": "opus", "content_type": "audio/mp4; codecs=opus"},
                    {"format": "aac", "content_type": "audio/mp4; codecs=mp4a.40.2"},
                    {"format": "mp3", "content_type": "audio/mpeg"},
                ],
            })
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

    if bookclerk_media::pool().has_worker() {
        let formats = [
            ("", "audio/mpeg", &[0xff_u8][..]),
            ("?format=mp3", "audio/mpeg", &[0xff][..]),
            ("?format=opus", "audio/mp4; codecs=opus", &[][..]),
            ("?format=aac", "audio/mp4; codecs=mp4a.40.2", &[][..]),
        ];
        for (query, content_type, magic) in formats {
            let sample_uri = format!("{}{query}", uri(&held));
            let (status, headers, body) = send(&world, Method::GET, &sample_uri, riley, None).await;
            assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
            assert_eq!(headers[header::CONTENT_TYPE], content_type);
            assert_eq!(headers[header::CACHE_CONTROL], EDITION_CACHE_CONTROL);
            assert!(body.starts_with(magic), "{query}: encoded, not the WAV");
            if magic.is_empty() {
                // The index comes before the audio, so a player needs
                // nothing from the end to start.
                assert_eq!(body[4..8], *b"ftyp", "{query}");
                let at = |kind: &[u8]| body.windows(4).position(|w| w == kind).unwrap();
                assert!(at(b"moov") < at(b"mdat"), "{query}");
            }
            // The source states its duration, so the size is known while
            // the sample is cut, and a range is served from it.
            assert_eq!(
                headers[header::CONTENT_LENGTH],
                body.len().to_string().as_str(),
                "{query}"
            );
            assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
            let ranged = world
                .app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(&sample_uri)
                        .header(header::HOST, "library.test")
                        .header(header::ORIGIN, "http://library.test")
                        .header(header::COOKIE, world.riley.as_str())
                        .header(header::RANGE, "bytes=4-9")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let (status, headers, part) = read(ranged).await;
            assert_eq!(status, StatusCode::PARTIAL_CONTENT, "{query}");
            assert_eq!(part, body[4..10]);
            assert_eq!(
                headers[header::CONTENT_RANGE],
                format!("bytes 4-9/{}", body.len()).as_str()
            );
        }
        let (status, _, body) = send(
            &world,
            Method::GET,
            &format!("{}?format=flac", uri(&held)),
            riley,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["error"],
            "unknown_format"
        );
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

/// An MP4 of two AAC tracks: English for about 2 s, Spanish for about 6 s.
fn two_languages() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("one.m4b");
    bookclerk_codecs::package_m4b_from_pcm(&vec![0i16; 44_100 * 2 * 2], 44_100, 2, &one, &[])
        .unwrap();
    let bytes = std::fs::read(&one).unwrap();
    let samples: Vec<Vec<u8>> = bookclerk_mp4::parse_mp4(&one)
        .unwrap()
        .audio
        .samples
        .iter()
        .map(|sample| {
            let at = usize::try_from(sample.offset).unwrap();
            bytes[at..at + usize::try_from(sample.size).unwrap()].to_vec()
        })
        .collect();
    let two = dir.path().join("two.m4b");
    bookclerk_mp4::fixture::ProgressiveFixture {
        timescale: 44_100,
        sample_duration: 1024,
        ..Default::default()
    }
    .with_samples(samples.clone())
    .with_more_audio([&samples[..], &samples, &samples].concat())
    .write(&two)
    .unwrap();
    std::fs::read(&two).unwrap()
}

/// A file with a stream per language is sampled in the one the listener's
/// position is in, else the default stream, and each is kept apart
/// (#1970).
#[tokio::test(flavor = "multi_thread")]
async fn a_sample_is_cut_from_the_stream_a_player_plays() {
    use bookclerk_library::{AudioStream, FileProbe};
    use bookclerk_tags::{AudioCodec, StreamRole};
    if !bookclerk_media::pool().has_worker() {
        assert!(
            std::env::var_os("BOOKCLERK_REQUIRE_TEST_GUESTS").is_none(),
            "the media worker is not built"
        );
        return;
    }
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let id = edition(&world, "B0SAMPLANG", Some(&two_languages())).await;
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
        codec: Some(AudioCodec::Aac),
        duration_ms: Some(ms),
        ..AudioStream::default()
    };
    let probe = FileProbe {
        content_type: "audio/mp4".into(),
        bitrate_kbps: None,
        lossless: false,
        source_store: None,
    };
    let streams = [
        stream(1, "en", StreamRole::Main, 2_000),
        stream(2, "es", StreamRole::Dub, 6_000),
    ];
    assert!(world
        .store
        .set_edition_file_probe("local", KEY, &owner, &probe, &streams)
        .await
        .unwrap());
    let riley = Some(world.riley.as_str());
    let uri = format!("/api/library/editions/{id}/sample");
    let sample = || async {
        let (status, _, body) = send(&world, Method::GET, &uri, riley, None).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        // The bit rate follows the file's size, so bytes do not tell which
        // stream a sample is of; its running time does.
        let file = world.files.path().join("sample.mp3");
        std::fs::write(&file, &body).unwrap();
        let record = bookclerk_media::pool()
            .read_tags(
                u64::try_from(body.len()).unwrap(),
                &bookclerk_media::FileRange::new(&file),
            )
            .await
            .unwrap();
        record.duration.expect("a running time").ms
    };
    let english = sample().await;

    // Riley listens to the Spanish reading for a while.
    let (status, _, body) = send(
        &world,
        Method::POST,
        "/api/playback/sessions",
        riley,
        Some(json!({"edition_id": id, "language": "es"})),
    )
    .await;
    assert!(
        status.is_success(),
        "{status} {}",
        String::from_utf8_lossy(&body)
    );
    let session: Value = serde_json::from_slice(&body).unwrap();
    let (status, _, body) = send(
        &world,
        Method::POST,
        &format!(
            "/api/playback/sessions/{}/close",
            session["session_id"].as_str().unwrap()
        ),
        riley,
        Some(json!({"position_ms": 3_000, "listened_ms": 1_000})),
    )
    .await;
    assert!(
        status.is_success(),
        "{status} {}",
        String::from_utf8_lossy(&body)
    );

    // Without a view (here its cache cannot be written) the whole file is
    // sampled, from its first stream, and not kept as the Spanish sample.
    let views = world.files.path().join("cache/stream-views");
    std::fs::remove_dir_all(&views).unwrap();
    std::fs::write(&views, b"in the way").unwrap();
    let whole = sample().await;
    assert!(whole < english * 2, "{whole} and {english} ms");
    std::fs::remove_file(&views).unwrap();
    let spanish = sample().await;
    assert!(
        spanish > english * 2,
        "the Spanish track runs three times as long: {spanish} and {english} ms"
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

/// A `mediaDownload` stand-in that streams `body` in two parts, stating
/// its length or not.
struct Streamer {
    /// The bytes it sends.
    body: Vec<u8>,
    /// Whether it states their length up front.
    states_length: bool,
    /// How much longer the body is by its ranges than it is.
    other_length: u64,
    /// Holds the body's second part back until told to send it.
    hold: Option<Arc<tokio::sync::Notify>>,
}

#[async_trait::async_trait]
impl bookclerk_integrations::Integration for Streamer {
    fn id(&self) -> &str {
        "streamer"
    }

    fn plugin_key(&self) -> &str {
        "media_download"
    }

    fn supports_media_download(&self) -> bool {
        true
    }

    async fn start(
        &self,
        _ctx: bookclerk_integrations::IntegrationContext,
    ) -> bookclerk_integrations::Result<()> {
        Ok(())
    }

    async fn deliver_domain_event(
        &self,
        _event: bookclerk_plugin_abi::DomainEvent,
    ) -> bookclerk_integrations::Result<bookclerk_plugin_abi::EventResult> {
        Ok(bookclerk_plugin_abi::EventResult::Ack)
    }

    async fn health(
        &self,
    ) -> bookclerk_integrations::Result<bookclerk_integrations::IntegrationHealth> {
        Ok(bookclerk_integrations::IntegrationHealth {
            id: "streamer".into(),
            enabled: true,
            ok: true,
            detail: None,
        })
    }

    async fn download_media(
        &self,
        params: bookclerk_plugin_abi::MediaDownloadParams,
    ) -> bookclerk_integrations::Result<Vec<bookclerk_integrations::FetchedMedia>> {
        let from = usize::try_from(params.range_start).unwrap();
        let to = from + usize::try_from(params.range_length).unwrap();
        Ok(vec![bookclerk_integrations::FetchedMedia {
            url: params.urls[0].clone(),
            body: Some(self.body[from..to].to_vec()),
            complete_length: Some(u64::try_from(self.body.len()).unwrap() + self.other_length),
            ..bookclerk_integrations::FetchedMedia::default()
        }])
    }

    async fn stream_media(
        &self,
        params: bookclerk_plugin_abi::MediaDownloadParams,
        body: tokio::sync::mpsc::Sender<MediaBodyEvent>,
    ) -> bookclerk_integrations::Result<Vec<bookclerk_integrations::FetchedMedia>> {
        let content_length = self
            .states_length
            .then(|| u64::try_from(self.body.len()).unwrap());
        body.send(MediaBodyEvent::Begin { content_length })
            .await
            .unwrap();
        let (first, rest) = self.body.split_at(self.body.len() / 2);
        for (index, part) in [first, rest].into_iter().enumerate() {
            if let (1, Some(hold)) = (index, &self.hold) {
                hold.notified().await;
            }
            body.send(MediaBodyEvent::Bytes(part.to_vec()))
                .await
                .unwrap();
        }
        Ok(vec![bookclerk_integrations::FetchedMedia {
            url: params.urls[0].clone(),
            body: None,
            content_type: Some("audio/wav".into()),
            error: None,
            not_modified: false,
            missing: false,
            complete_length: None,
            headers: bookclerk_integrations::CoverHeaders::default(),
        }])
    }
}

/// A store sample's download is handed to the cut as it streams in, sized
/// by its stated length, or by the whole body when it states none.
#[tokio::test]
async fn a_store_download_streams_into_the_cut() {
    use bookclerk_media::RangeSource as _;
    for states_length in [true, false] {
        let mut registry = bookclerk_integrations::IntegrationRegistry::new();
        registry.register(Arc::new(Streamer {
            body: wav(),
            states_length,
            other_length: 0,
            hold: None,
        }));
        let registry = tokio::sync::RwLock::new(registry);
        let (body, size) = download(&registry, "https://samples.example/a.wav".into())
            .await
            .unwrap();
        assert_eq!(size, u64::try_from(wav().len()).unwrap());
        let whole = body
            .read_range(bookclerk_media::ByteSpan {
                offset: 0,
                len: size,
            })
            .await
            .unwrap();
        assert_eq!(whole, wav());
        assert_eq!(body.finished_len().await.unwrap(), size);
    }
    let none = tokio::sync::RwLock::new(bookclerk_integrations::IntegrationRegistry::new());
    assert!(matches!(
        download(&none, "https://samples.example/a.wav".into()).await,
        Err(SampleFailure::Unavailable(_))
    ));
}

/// The end of a sample is read while its download has only begun, and only
/// from the body that is downloading.
#[tokio::test]
async fn the_end_of_a_store_sample_is_read_before_it_arrives() {
    use bookclerk_media::RangeSource as _;
    let wanted: Vec<u8> = (0..3_000_000_u32)
        .map(|n| n.to_le_bytes()[0] ^ n.to_le_bytes()[1])
        .collect();
    for other_length in [0, 1] {
        let hold = Arc::new(tokio::sync::Notify::new());
        let mut registry = bookclerk_integrations::IntegrationRegistry::new();
        registry.register(Arc::new(Streamer {
            body: wanted.clone(),
            states_length: true,
            other_length,
            hold: Some(Arc::clone(&hold)),
        }));
        let registry = tokio::sync::RwLock::new(registry);
        let (body, size) = download(&registry, "https://samples.example/a.m4a".into())
            .await
            .unwrap();
        let end = {
            let body = body.clone();
            bookclerk_config::task::spawn(async move {
                body.read_range(bookclerk_media::ByteSpan {
                    offset: size - 100,
                    len: 100,
                })
                .await
            })
        };
        if other_length == 0 {
            assert_eq!(end.await.unwrap().unwrap(), wanted[wanted.len() - 100..]);
            hold.notify_one();
        } else {
            // Another body's range is no use: the read waits for this one.
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert!(!end.is_finished());
            hold.notify_one();
            assert_eq!(end.await.unwrap().unwrap(), wanted[wanted.len() - 100..]);
        }
        assert_eq!(body.finished_len().await.unwrap(), size);
    }
}
