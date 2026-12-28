//! Tests of the edition transcript routes, driven through the router.

use axum::http::{header, StatusCode};
use bookclerk_library::{
    FileOwner, FileProbe, FileRole, JobKind, JobTrigger, LibraryStore, NewBook, NewCopyTranscript,
    NewFileTranscript,
};
use bookclerk_transcript::plan::Mode;

/// The operator token of these tests.
const TOKEN: &str = "op-token-transcripts";

/// The JSON content type.
const JSON: &str = "application/json";

/// Scans `title` (product `asin`) onto account `acct` and returns its
/// edition.
async fn scan(library: &LibraryStore, asin: &str, title: &str) -> String {
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let saved = library
        .upsert_book(&NewBook::minimal(asin, "acct", "us", title))
        .await
        .expect("book");
    library
        .edition_of_holding(&saved.holding_id)
        .await
        .expect("edition read")
        .expect("a scanned title has an edition")
}

/// Sends `method uri` with an empty JSON body, as the operator or with
/// `cookie`.
async fn call(
    app: &axum::Router,
    cookie: Option<&str>,
    method: &str,
    uri: &str,
) -> (StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, JSON);
    request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}")),
    };
    let response = app
        .clone()
        .oneshot(request.body(axum::body::Body::from("{}")).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// Records a probed audio file of `edition` at `key` on `local` and
/// stores a sampled transcript of it.
async fn store_transcript(library: &LibraryStore, edition: &str, key: &str) {
    let owner = FileOwner::Edition(edition.to_owned());
    assert!(library
        .record_edition_file("local", key, &owner, FileRole::Audio)
        .await
        .expect("file"));
    let unprobed = library
        .unprobed_audio_files(&["local".to_string()], "9999-01-01T00:00:00Z", None, 10)
        .await
        .expect("unprobed")
        .into_iter()
        .find(|file| file.storage_key == key)
        .expect("the file");
    let probe = FileProbe {
        content_type: "audio/mp4".into(),
        bitrate_kbps: Some(64),
        lossless: false,
        source_store: None,
    };
    assert!(library
        .set_backfilled_file_probe(&unprobed, &probe, &[])
        .await
        .expect("probe"));
    let files = [NewFileTranscript {
        destination: "local".into(),
        storage_key: key.into(),
        written_at: unprobed.written_at,
        transcript_key: format!("{key}.transcript.jsonl"),
        offset_ms: 0,
        duration_ms: 3_600_000,
        covered_ms: 1_920_000,
        words: 4_812,
    }];
    assert!(library
        .store_copy_transcript(&NewCopyTranscript {
            edition_id: edition,
            mode: Mode::Sample,
            readable: true,
            model: "@transcriber/parakeet-tdt-v3",
            revision: "sha256:0a1b",
            files: &files,
        })
        .await
        .expect("transcript"));
}

#[tokio::test]
async fn an_administrator_reads_what_a_transcript_covers() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let edition = scan(&library, "B001", "Dune").await;
    let uri = format!("/api/library/editions/{edition}/transcript");

    let member = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let (status, json) = call(&app, Some(&member), "GET", &uri).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");

    // No transcript yet.
    let (status, json) = call(&app, None, "GET", &uri).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(
        json,
        serde_json::json!({
            "edition_id": edition,
            "full_requested": false,
            "mode": null,
            "readable": false,
            "model": null,
            "revision": null,
            "files": 0,
            "words": 0,
            "covered_ms": 0,
            "duration_ms": 0,
            "computed_at": null,
        })
    );

    store_transcript(&library, &edition, "Dune/Dune.m4b").await;
    let (status, json) = call(&app, None, "GET", &uri).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["mode"], "sample");
    assert_eq!(json["readable"], true);
    assert_eq!(json["model"], "@transcriber/parakeet-tdt-v3");
    assert_eq!(json["revision"], "sha256:0a1b");
    assert_eq!(json["files"], 1);
    assert_eq!(json["words"], 4_812);
    assert_eq!(json["covered_ms"], 1_920_000);
    assert_eq!(json["duration_ms"], 3_600_000);
    assert!(json["computed_at"].is_string(), "{json}");

    let (status, _) = call(&app, None, "GET", "/api/library/editions/gone/transcript").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_administrator_queues_one_transcript_per_edition() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().expect("files dir");
    state.config.write().await.paths = Some(bookclerk_config::Paths::from_files_dir(
        files.path().to_path_buf(),
    ));
    let edition = scan(&library, "B001", "Dune").await;
    let uri = format!("/api/library/editions/{edition}/transcript");

    let member = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    for uri in [uri.clone(), format!("{uri}/full")] {
        let (status, json) = call(&app, Some(&member), "POST", &uri).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    }

    let (status, json) = call(&app, None, "POST", &uri).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{json}");
    let job_id = json["job_id"].as_str().expect("a job id").to_string();
    let job = library.get_job(&job_id).await.expect("read").expect("job");
    assert_eq!(job.kind, JobKind::Transcribe);
    assert_eq!(job.payload.title.as_deref(), Some(edition.as_str()));
    assert_eq!(job.payload.trigger, JobTrigger::Api);
    assert!(job.payload.node_id.is_some(), "pinned to this node");
    assert!(!library
        .full_transcript_requested(&edition)
        .await
        .expect("read"));

    // Asking for the whole book records the request and folds into the
    // job that waits.
    let (status, json) = call(&app, None, "POST", &format!("{uri}/full")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{json}");
    assert_eq!(json["job_id"], job_id.as_str());
    assert!(library
        .full_transcript_requested(&edition)
        .await
        .expect("read"));
    let (status, json) = call(&app, None, "GET", &uri).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["full_requested"], true);

    for gone in [
        "/api/library/editions/gone/transcript",
        "/api/library/editions/gone/transcript/full",
    ] {
        let (status, _) = call(&app, None, "POST", gone).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    // A session that is not signed in is told so.
    let (status, json) = call(&app, Some("bookclerk_session=nobody"), "POST", &uri).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{json}");

    // A full job queue is reported, not answered as queued.
    let other = scan(&library, "B002", "Emma").await;
    state.config.write().await.jobs.max_pending = 0;
    let (status, json) = call(
        &app,
        None,
        "POST",
        &format!("/api/library/editions/{other}/transcript"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{json}");
    assert_eq!(json["error"], "the job queue is full; try again later");

    // The wish for a full transcript is recorded first, and the answer
    // says it was kept though no job was queued.
    let (status, json) = call(
        &app,
        None,
        "POST",
        &format!("/api/library/editions/{other}/transcript/full"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{json}");
    assert!(
        json["error"]
            .as_str()
            .is_some_and(|said| said.starts_with("the full transcript is recorded as wanted")),
        "{json}"
    );
    assert!(library
        .full_transcript_requested(&other)
        .await
        .expect("read"));
}
