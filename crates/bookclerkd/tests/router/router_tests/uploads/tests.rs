//! Tests of the upload routes and the ingest job, through the router.

use super::*;
use axum::body::Body;
use axum::http::Request as HttpRequest;
use bookclerk_config::Paths;
use http_body_util::BodyExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use crate::auth::tests::{phase2_harness, portal_cookie_for};

/// The operator token the harness accepts.
const TOKEN: &str = "op-token-uploads";

#[test]
fn review_cursors_round_trip_and_refuse_junk() {
    let id = IngestBatchId::new();
    let raw = format!("{id}:12");
    assert_eq!(parse_review_cursor(&raw), Some((id.clone(), 12)));
    assert_eq!(parse_review_cursor(&format!("{id}:")), None);
    assert_eq!(parse_review_cursor(&format!("{id}:+1")), None);
    assert_eq!(parse_review_cursor("nothex:1"), None);
    assert_eq!(parse_review_cursor(id.as_str()), None);
}

/// Sends `request` and returns the status and JSON body (`Null` when empty).
async fn send(app: &axum::Router, request: HttpRequest<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

/// A request as the operator.
fn operator(method: &str, uri: &str) -> axum::http::request::Builder {
    HttpRequest::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
}

/// A `PATCH` of `bytes` at `offset`.
fn patch(id: &str, member_no: u32, offset: u64, bytes: &'static [u8]) -> HttpRequest<Body> {
    operator("PATCH", &format!("/api/uploads/{id}/files/{member_no}"))
        .header(header::CONTENT_TYPE, OFFSET_STREAM)
        .header(UPLOAD_OFFSET, offset.to_string())
        .body(Body::from(bytes))
        .unwrap()
}

#[tokio::test]
async fn an_upload_is_staged_committed_and_ingested() {
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
        // The test machine's own free space must not decide the outcome.
        cfg.uploads.free_disk_floor_percent = 0;
    }
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());

    // A Member may not upload until an Owner allows it.
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let manifest = json!({ "files": [
        { "path": "Mystery Book/01.mp3", "size": 3, "sha256": hex::encode(Sha256::digest(b"abc")) },
        { "path": "Mystery Book/cover.jpg", "size": 1 },
        { "path": "Mystery Book/setup.exe", "size": 1 },
    ]})
    .to_string();
    let (status, _) = send(
        &app,
        HttpRequest::builder()
            .method("POST")
            .uri("/api/uploads")
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-csrf-token", "1")
            .body(Body::from(manifest.clone()))
            .unwrap(),
    )
    .await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
        "{status}"
    );

    // The operator's upload is held by the first active Owner.
    let (status, _) = send(
        &app,
        operator("POST", "/api/uploads")
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from(manifest.clone()))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (status, created) = send(
        &app,
        operator("POST", "/api/uploads")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(manifest))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["files"].as_array().unwrap().len(), 3);

    // Bytes resume at the staged length.
    let (status, body) = send(&app, patch(&id, 0, 0, b"ab")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["received"], 2);
    let (status, _) = send(&app, patch(&id, 0, 0, b"ab")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = send(&app, patch(&id, 0, 2, b"cd")).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _) = send(&app, patch(&id, 9, 0, b"a")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        operator("POST", &format!("/api/uploads/{id}/commit"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "files still missing");
    let (_, body) = send(&app, patch(&id, 0, 2, b"c")).await;
    assert_eq!(body["complete"], true);
    send(&app, patch(&id, 1, 0, b"j")).await;
    send(&app, patch(&id, 2, 0, b"x")).await;

    let (status, committed) = send(
        &app,
        operator("POST", &format!("/api/uploads/{id}/commit"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{committed}");
    assert_eq!(committed["state"], "committed");

    // The job stores the book under a new local edition for review.
    let payload = JobPayload {
        ingest_batch: Some(id.clone()),
        ..JobPayload::default()
    };
    let summary = run_ingest_batch(&state, &payload, None).await.unwrap();
    let summary: Value = serde_json::from_str(&summary).unwrap();
    assert_eq!(summary["needsReview"], 2, "{summary}");
    assert_eq!(summary["refused"], 1, "{summary}");
    let (_, done) = send(
        &app,
        operator("GET", &format!("/api/uploads/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(done["state"], "done", "{done}");
    let outcomes: Vec<_> = done["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["outcome"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(outcomes, ["needs_review", "needs_review", "refused"]);
    let edition = done["files"][0]["editionId"].as_str().unwrap().to_string();
    let acquired = library
        .edition_acquisition(&edition)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(acquired.status, bookclerk_library::AcquireStatus::Acquired);
    let key = acquired.storage_key.unwrap();
    assert_eq!(std::fs::read(storage.path().join(&key)).unwrap(), b"abc");
    let folder = std::path::Path::new(&key).parent().unwrap();
    assert_eq!(
        std::fs::read(storage.path().join(folder).join("cover.jpg")).unwrap(),
        b"j"
    );
    assert!(!staging::batch_dir(files.path(), &IngestBatchId::parse(&id).unwrap()).exists());

    // An Administrator sees it to review; the upload can no longer change.
    let (status, review) = send(
        &app,
        operator("GET", "/api/uploads/review")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(review["items"].as_array().unwrap().len(), 2);
    let (status, _) = send(
        &app,
        operator("DELETE", &format!("/api/uploads/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, list) = send(
        &app,
        operator("GET", "/api/uploads").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(list["uploads"].as_array().unwrap().len(), 1);

    // Uploading the same book again finds the edition it already has.
    let again = json!({ "files": [{ "path": "Mystery Book/01.mp3", "size": 3 }] }).to_string();
    let (_, created) = send(
        &app,
        operator("POST", "/api/uploads")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(again))
            .unwrap(),
    )
    .await;
    let second = created["id"].as_str().unwrap().to_string();
    send(&app, patch(&second, 0, 0, b"abc")).await;
    send(
        &app,
        operator("POST", &format!("/api/uploads/{second}/commit"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let payload = JobPayload {
        ingest_batch: Some(second.clone()),
        ..JobPayload::default()
    };
    let summary: Value =
        serde_json::from_str(&run_ingest_batch(&state, &payload, None).await.unwrap()).unwrap();
    assert_eq!(summary["duplicate"], 1, "{summary}");

    // A cancelled upload drops its bytes, and a prune pass is clean.
    let third = json!({ "files": [{ "path": "x.mp3", "size": 5 }] }).to_string();
    let (_, created) = send(
        &app,
        operator("POST", "/api/uploads")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(third))
            .unwrap(),
    )
    .await;
    let third = created["id"].as_str().unwrap().to_string();
    send(&app, patch(&third, 0, 0, b"ab")).await;
    let (status, _) = send(
        &app,
        operator("DELETE", &format!("/api/uploads/{third}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!staging::batch_dir(files.path(), &IngestBatchId::parse(&third).unwrap()).exists());
    prune_once(&state).await.unwrap();
}

#[tokio::test]
async fn an_intake_batch_is_queued_ingested_and_announced() {
    use bookclerk_control_plane::{
        batch_members, first_active_owner, load_batch, CreateRefusal, IntakeRef, MemberOutcome,
        MemberSpec,
    };
    let (state, _app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    state.config.write().await.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
    let drop = tempfile::tempdir().unwrap();
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    crate::node_api::uploads::set_test_intake(files.path(), "local", drop.path());
    std::fs::create_dir_all(drop.path().join("incoming/Dropped")).unwrap();
    std::fs::write(drop.path().join("incoming/Dropped/01.mp3"), b"drop").unwrap();
    let owner = first_active_owner(&library).await.unwrap().unwrap();

    // Nothing to ingest is refused before anything is queued.
    let empty = queue_intake_batch(&state, &IngestBatchId::new(), owner, "local", &[]).await;
    assert!(
        matches!(empty, Err(IntakeError::Refused(CreateRefusal::Empty))),
        "{empty:?}"
    );

    let member = |path: &str, key: &str, size| MemberSpec {
        path: bookclerk_archive::EntryPath::admit(path).unwrap(),
        size,
        sha256: None,
        intake: Some(IntakeRef {
            key: key.to_string(),
            signature: None,
        }),
    };
    let id = IngestBatchId::new();
    queue_intake_batch(
        &state,
        &id,
        owner,
        "local",
        &[
            member("Dropped/01.mp3", "incoming/Dropped/01.mp3", 4),
            member("Gone/01.mp3", "incoming/Gone/01.mp3", 1),
        ],
    )
    .await
    .unwrap();
    let batch = load_batch(&library, &id).await.unwrap().unwrap();
    assert_eq!(batch.state, IngestState::Committed);

    let payload = JobPayload {
        node_id: Some(batch.node_id.clone()),
        ingest_batch: Some(id.as_str().to_string()),
        ..JobPayload::default()
    };
    run_ingest_batch(&state, &payload, None).await.unwrap();
    let members = batch_members(&library, &id).await.unwrap();
    let outcomes: Vec<_> = members
        .iter()
        .map(|member| (member.outcome, member.reason.clone()))
        .collect();
    assert_eq!(
        outcomes,
        [
            (MemberOutcome::NeedsReview, None),
            (
                MemberOutcome::Failed,
                Some("intake_unavailable".to_string())
            ),
        ]
    );

    let events = library.list_domain_events(50).await.unwrap();
    let finished: Vec<_> = events
        .iter()
        .filter(|event| event.event_type == bookclerk_library::INGEST_BATCH_FINISHED)
        .collect();
    assert_eq!(finished.len(), 1);
    let body: Value = serde_json::from_str(&finished[0].payload).unwrap();
    assert_eq!(body["batchId"], id.as_str());
    assert_eq!(body["state"], "done");
    assert_eq!(body["source"], "intake");
    assert_eq!(body["intakeInstance"], "local");
}

/// Supplies a measured chapter start inside the test upload.
struct UploadChapterProvider {
    /// Running time of the tagged fixture, in milliseconds.
    duration_ms: u64,
}

#[async_trait::async_trait]
impl bookclerk_integrations::Integration for UploadChapterProvider {
    fn id(&self) -> &str {
        "test-chapters"
    }

    fn supports_metadata(&self) -> bool {
        true
    }

    async fn metadata_chapters(
        &self,
        _params: bookclerk_plugin_abi::MetadataChaptersParams,
    ) -> bookclerk_integrations::Result<bookclerk_plugin_abi::MetadataChapters> {
        use bookclerk_plugin_abi::{MetadataChapter, MetadataChapters};
        let chapters = [("One", 0), ("Two", self.duration_ms / 2)]
            .into_iter()
            .map(|(title, start_ms)| MetadataChapter {
                title: title.into(),
                start_ms,
                ..Default::default()
            })
            .collect();
        Ok(MetadataChapters {
            found: true,
            chapters,
            runtime_ms: Some(self.duration_ms),
            accurate: true,
            ..Default::default()
        })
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
            id: self.id().into(),
            enabled: true,
            ok: true,
            detail: None,
        })
    }
}

/// An uploaded file's tags are stored as its probe and stream, and the
/// chapters it carries become its copy's file claim.
#[tokio::test]
async fn an_uploaded_files_chapters_and_running_time_are_recorded() {
    bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
        cfg.uploads.free_disk_floor_percent = 0;
    }
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    let bytes: &'static [u8] = Box::leak(bookclerk_tags::fixtures::tagged_m4b().into_boxed_slice());
    let tags = bookclerk_tags::read_all(bytes).unwrap();
    // A video with no audio track beside the book is no part of it.
    let trailer: &'static [u8] =
        Box::leak(bookclerk_tags::fixtures::multitrack_m4b(&[]).into_boxed_slice());
    let manifest = json!({ "files": [
        { "path": "Tagged Book/Book.m4b", "size": bytes.len() },
        { "path": "Tagged Book/A trailer.mp4", "size": trailer.len() },
    ]})
    .to_string();
    let (status, created) = send(
        &app,
        operator("POST", "/api/uploads")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(manifest))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    for (member, bytes) in [(0, bytes), (1, trailer)] {
        let (_, body) = send(&app, patch(&id, member, 0, bytes)).await;
        assert_eq!(body["complete"], true, "{body}");
    }
    let (status, _) = send(
        &app,
        operator("POST", &format!("/api/uploads/{id}/commit"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let payload = JobPayload {
        ingest_batch: Some(id.clone()),
        ..JobPayload::default()
    };
    run_ingest_batch(&state, &payload, None).await.unwrap();
    let (_, done) = send(
        &app,
        operator("GET", &format!("/api/uploads/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(done["files"][1]["outcome"], "refused", "{done}");
    assert_eq!(done["files"][1]["reason"], "no_audio", "{done}");
    let edition = done["files"][0]["editionId"].as_str().unwrap().to_string();

    let stored = library.edition_audio_files(&edition).await.unwrap();
    assert_eq!(stored.len(), 1, "{stored:?}");
    let file = &stored[0];
    assert_eq!(file.duration_ms(), tags.duration.map(|d| d.ms));
    assert_eq!(
        file.probe.as_ref().map(|p| p.content_type.as_str()),
        Some("audio/mp4")
    );

    let resolved = library.edition_chapters(&edition).await.unwrap().unwrap();
    assert_eq!(
        resolved.source_kind,
        bookclerk_library::ChapterSourceKind::File
    );
    assert_eq!(
        resolved.source_id,
        bookclerk_library::copy_source_id(
            &file.destination,
            std::slice::from_ref(&file.storage_key)
        )
    );
    let titles: Vec<_> = resolved
        .list
        .chapters()
        .iter()
        .map(|c| c.title.clone())
        .collect();
    let expected: Vec<_> = tags.chapters.iter().map(|c| c.title.clone()).collect();
    assert_eq!(titles, expected);
    assert_eq!(resolved.runtime_ms, tags.duration.map(|d| d.ms));

    // The file names an ASIN, so a provider alignment is queued; with no
    // provider deployed it must not open the destination object.
    std::fs::remove_file(storage.path().join(&file.storage_key)).unwrap();
    let align = library
        .list_jobs(50)
        .await
        .unwrap()
        .into_iter()
        .find(|job| job.kind == bookclerk_library::JobKind::ChapterAlign)
        .expect("a chapter alignment is queued");
    assert_eq!(align.payload.title.as_deref(), Some(edition.as_str()));
    let summary = crate::chapter_align::run_chapter_align(&state, &align.payload, None)
        .await
        .unwrap();
    assert!(
        summary.contains("no provider has a chapter layout"),
        "{summary}"
    );
    let scratch = state
        .config
        .read()
        .await
        .download_cache_dir()
        .join(crate::chapter_align::SCRATCH_DIR);
    assert!(!scratch.exists(), "no layout needs no alignment scratch");

    // A compatible provider now requires the interior of this file. The
    // reservation must fit before the audio is read.
    std::fs::write(storage.path().join(&file.storage_key), bytes).unwrap();
    state
        .integrations
        .write()
        .await
        .register(std::sync::Arc::new(UploadChapterProvider {
            duration_ms: file.duration_ms().unwrap(),
        }));
    let size = u64::try_from(bytes.len()).unwrap();
    let ctx = crate::job_handler::JobExecCtx {
        fence: bookclerk_library::JobFence {
            job_id: align.id.clone(),
            owner: "test".into(),
            generation: 1,
        },
        cancel: Default::default(),
        attempt_count: 1,
        dedup_key: align.id.clone(),
        lease_expires_at: None,
        checkpoint: None,
        invocation_sequence: 0,
        host: None,
        host_bindings: None,
    };
    state.config.write().await.jobs.temp_quota_bytes = size - 1;
    let error = crate::chapter_align::run_chapter_align(&state, &align.payload, Some(&ctx))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("scratch quota"), "{error}");
    assert!(!scratch.exists());
    state.config.write().await.jobs.temp_quota_bytes = size;
    let completed = crate::chapter_align::run_chapter_align(&state, &align.payload, Some(&ctx))
        .await
        .unwrap();
    assert!(completed.contains("2 chapters"), "{completed}");
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    assert!(library
        .list_job_temp_paths(&align.id)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_drop_folder_item_is_ingested_and_moved_to_imported() {
    use bookclerk_config::IntakeSettings;
    use bookclerk_control_plane::{
        create_plugin_instance, first_active_owner, load_batch, load_intake_items, ConfigActor,
    };
    let (state, _app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    state.config.write().await.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
    let instance = create_plugin_instance(
        &library,
        &ConfigActor::Operator {
            id: "operator:test".into(),
        },
        "local",
        "Drop folder",
    )
    .await
    .unwrap()
    .id
    .as_str()
    .to_string();
    let storage = tempfile::tempdir().unwrap();
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    crate::node_api::uploads::set_test_intake(files.path(), &instance, folder.path());
    std::fs::create_dir_all(folder.path().join("Dropped")).unwrap();
    std::fs::write(folder.path().join("Dropped/01.mp3"), b"drop").unwrap();
    let owner = first_active_owner(&library).await.unwrap().unwrap();
    let settings = IntakeSettings::for_patron(owner);
    let backend = bookclerk_storage::LocalFsBackend::new(folder.path().to_path_buf()).unwrap();
    let handoff = crate::intake::QueueHandOff { state: &state };
    let drop_folder = crate::intake::Folder {
        store: &library,
        instance_id: &instance,
        backend: &backend,
        prefix: "",
        settings: &settings,
    };

    crate::intake::run_pass(drop_folder, &|| 0, Some(&handoff))
        .await
        .unwrap();
    let ready = crate::intake::run_pass(drop_folder, &|| 60_000, Some(&handoff))
        .await
        .unwrap();
    assert_eq!(ready.queued, ["Dropped"]);
    let batch_id = load_intake_items(&library, &instance)
        .await
        .unwrap()
        .remove("Dropped")
        .and_then(|record| record.batch_id)
        .unwrap();

    // Not finished while the job has not run.
    assert_eq!(
        crate::intake::finish_ended(drop_folder, 60_000)
            .await
            .unwrap(),
        0
    );
    let batch = load_batch(
        &library,
        &bookclerk_control_plane::IngestBatchId::parse(&batch_id).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    let payload = JobPayload {
        node_id: Some(batch.node_id.clone()),
        ingest_batch: Some(batch_id.clone()),
        ..JobPayload::default()
    };
    run_ingest_batch(&state, &payload, None).await.unwrap();

    // 2026-11-20T00:00:00Z.
    let finished = crate::intake::finish_ended(drop_folder, 1_795_132_800_000)
        .await
        .unwrap();
    assert_eq!(finished, 1);
    assert!(folder
        .path()
        .join("_imported/2026-11-20/Dropped/01.mp3")
        .is_file());
    assert!(!folder.path().join("Dropped").join("01.mp3").exists());
    assert!(load_intake_items(&library, &instance)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_intake_file_that_grew_after_settling_fails() {
    use bookclerk_control_plane::{
        batch_members, first_active_owner, load_batch, IntakeRef, MemberOutcome, MemberSpec,
    };
    let (state, _app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let drop = tempfile::tempdir().unwrap();
    state.config.write().await.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    crate::node_api::uploads::set_test_intake(files.path(), "drop", drop.path());
    std::fs::write(drop.path().join("Growing.mp3"), b"longer than it was").unwrap();
    let owner = first_active_owner(&library).await.unwrap().unwrap();
    let id = IngestBatchId::new();
    queue_intake_batch(
        &state,
        &id,
        owner,
        "drop",
        &[MemberSpec {
            path: bookclerk_archive::EntryPath::admit("Growing.mp3").unwrap(),
            size: 4,
            sha256: None,
            intake: Some(IntakeRef {
                key: "Growing.mp3".to_string(),
                signature: None,
            }),
        }],
    )
    .await
    .unwrap();
    let batch = load_batch(&library, &id).await.unwrap().unwrap();
    let payload = JobPayload {
        node_id: Some(batch.node_id.clone()),
        ingest_batch: Some(id.as_str().to_string()),
        ..JobPayload::default()
    };
    run_ingest_batch(&state, &payload, None).await.unwrap();
    let members = batch_members(&library, &id).await.unwrap();
    assert_eq!(members[0].outcome, MemberOutcome::Failed);
    assert_eq!(members[0].reason.as_deref(), Some("intake_changed"));
}

/// One audio track of `minutes` minutes, as an M4B with no tags.
fn untagged_m4b(minutes: u32) -> &'static [u8] {
    let track = bookclerk_tags::fixtures::FixtureTrack {
        id: 1,
        enabled: true,
        alt_group: 0,
        language: *b"eng",
        extended_language: None,
        name: None,
        dash_role: None,
        duration_ms: minutes * 60_000,
        btrt_bits: None,
    };
    Box::leak(bookclerk_tags::fixtures::multitrack_m4b(&[track]).into_boxed_slice())
}

/// One tar entry: `kind` is `0` for a file and `2` for a symbolic link.
fn tar_entry(name: &str, kind: u8, bytes: &[u8]) -> Vec<u8> {
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[124..136].copy_from_slice(format!("{:011o}\0", bytes.len()).as_bytes());
    header[148..156].fill(b' ');
    header[156] = kind;
    header[157] = b'x';
    header[257..265].copy_from_slice(b"ustar\x0000");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let mut entry = [header.as_slice(), bytes].concat();
    entry.resize(entry.len().next_multiple_of(512), 0);
    entry
}

/// A book ripped into disc folders is one edition: its parts play in disc
/// order and every disc's own cover is kept. Its parts' running times, like
/// those of a book in one folder, add up to the running time the Audible
/// match scores.
#[tokio::test]
async fn books_in_parts_have_the_whole_running_time() {
    bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
        cfg.uploads.free_disk_floor_percent = 0;
    }
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    // The archive's second part is a link, which is refused, so its book is
    // not whole and must not pass for a 25-minute one.
    let archive: &'static [u8] = Box::leak(
        [
            tar_entry("01.m4b", b'0', untagged_m4b(25)),
            tar_entry("02.m4b", b'2', b""),
            vec![0; 1024],
        ]
        .concat()
        .into_boxed_slice(),
    );
    let members: [(&str, &'static [u8]); 8] = [
        ("Torn Book.tar", archive),
        ("Long Book/CD10/01.m4b", untagged_m4b(10)),
        ("Long Book/CD10/cover.jpg", b"ten"),
        ("Long Book/Disc 2/01.m4b", untagged_m4b(20)),
        ("Long Book/CD1/01.m4b", untagged_m4b(60)),
        ("Long Book/CD1/cover.jpg", b"one"),
        ("Flat Book/01.m4b", untagged_m4b(30)),
        ("Flat Book/02.m4b", untagged_m4b(45)),
    ];
    let manifest = json!({ "files": members
        .iter()
        .map(|(path, bytes)| json!({ "path": path, "size": bytes.len() }))
        .collect::<Vec<_>>() })
    .to_string();
    let (status, created) = send(
        &app,
        operator("POST", "/api/uploads")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(manifest))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    for (member, (_, bytes)) in (0..).zip(members) {
        let (_, body) = send(&app, patch(&id, member, 0, bytes)).await;
        assert_eq!(body["complete"], true, "{body}");
    }
    let (status, _) = send(
        &app,
        operator("POST", &format!("/api/uploads/{id}/commit"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let payload = JobPayload {
        ingest_batch: Some(id.clone()),
        ..JobPayload::default()
    };
    run_ingest_batch(&state, &payload, None).await.unwrap();

    // The walk the Audible match reads its candidates from.
    let page = library.enrich_candidates_page(None, 10).await.unwrap();
    let mut books: Vec<_> = page
        .candidates
        .iter()
        .map(|c| (c.title.as_str(), c.duration_minutes))
        .collect();
    books.sort_unstable();
    assert_eq!(
        books,
        vec![
            ("Flat Book", Some(75)),
            ("Long Book", Some(90)),
            ("Torn Book", None)
        ]
    );

    let discs = page
        .candidates
        .iter()
        .find(|c| c.title == "Long Book")
        .unwrap();
    let mut stored = library
        .edition_audio_files(&discs.edition_id)
        .await
        .unwrap();
    stored.sort_by_key(|file| file.position);
    let minutes: Vec<_> = stored
        .iter()
        .map(|file| file.duration_ms().map(|ms| ms / 60_000))
        .collect();
    assert_eq!(minutes, vec![Some(60), Some(20), Some(10)]);
    let folder = storage
        .path()
        .join(&stored[0].storage_key)
        .parent()
        .unwrap()
        .to_path_buf();
    assert_eq!(std::fs::read(folder.join("cover.jpg")).unwrap(), b"one");
    assert_eq!(
        std::fs::read(folder.join("CD10 cover.jpg")).unwrap(),
        b"ten"
    );
}

/// The ASIN [`AsinProvider`] knows. A book titled with an ASIN is scored
/// without a search of the public catalog.
const KNOWN_ASIN: &str = "B00TEST001";

/// A metadata provider that knows one audiobook by its ASIN.
struct AsinProvider {
    /// Its plugin key. A pause is kept per key for the whole process, so the
    /// test that asks for one uses a key of its own.
    id: &'static str,
    /// Whether it asks to be called less often instead of answering.
    throttled: bool,
}

#[async_trait::async_trait]
impl bookclerk_integrations::Integration for AsinProvider {
    fn id(&self) -> &str {
        self.id
    }

    fn supports_metadata(&self) -> bool {
        true
    }

    async fn metadata_lookup(
        &self,
        params: bookclerk_plugin_abi::MetadataLookupParams,
    ) -> bookclerk_integrations::Result<Vec<bookclerk_plugin_abi::MetadataRecord>> {
        if self.throttled {
            return Err(bookclerk_integrations::IntegrationError::RateLimited {
                message: "slow down".into(),
                retry_after: Some(std::time::Duration::from_secs(600)),
            });
        }
        let known = params.identifiers.iter().any(|id| id.value == KNOWN_ASIN);
        Ok(known
            .then(|| bookclerk_plugin_abi::MetadataRecord {
                title: KNOWN_ASIN.into(),
                description: Some("A blurb".into()),
                length_minutes: Some(75),
                media_kind: bookclerk_plugin_abi::MediaKind::Audio,
                ..Default::default()
            })
            .into_iter()
            .collect())
    }

    async fn metadata_search(
        &self,
        _params: bookclerk_plugin_abi::MetadataSearchParams,
    ) -> bookclerk_integrations::Result<Vec<bookclerk_plugin_abi::MetadataRecord>> {
        Ok(Vec::new())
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
            id: self.id().into(),
            enabled: true,
            ok: true,
            detail: None,
        })
    }
}

/// Uploads one file per book of `titles`, the first `minutes` long and each
/// next one a minute longer (the same bytes would be one book), and runs
/// the batch.
async fn upload_books(
    state: &crate::api::AppState,
    app: &axum::Router,
    titles: &[String],
    minutes: u32,
) -> String {
    let books: Vec<_> = (minutes..).map(untagged_m4b).zip(titles).collect();
    let manifest = json!({ "files": books
        .iter()
        .map(|(bytes, title)| json!({ "path": format!("{title}/01.m4b"), "size": bytes.len() }))
        .collect::<Vec<_>>() })
    .to_string();
    let (status, created) = send(
        app,
        operator("POST", "/api/uploads")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(manifest))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    for (member, (bytes, _)) in (0..).zip(books) {
        let (_, body) = send(app, patch(&id, member, 0, bytes)).await;
        assert_eq!(body["complete"], true, "{body}");
    }
    let (status, _) = send(
        app,
        operator("POST", &format!("/api/uploads/{id}/commit"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let payload = JobPayload {
        ingest_batch: Some(id.clone()),
        ..JobPayload::default()
    };
    run_ingest_batch(state, &payload, None).await.unwrap();
    id
}

/// The claim of `job` by the node `test`.
fn claimed(job: &bookclerk_library::JobRecord) -> crate::job_handler::JobExecCtx {
    crate::job_handler::JobExecCtx {
        fence: bookclerk_library::JobFence {
            job_id: job.id.clone(),
            owner: "test".into(),
            generation: job.lease_generation,
        },
        cancel: Default::default(),
        attempt_count: 1,
        dedup_key: job.dedup_key.clone(),
        lease_expires_at: None,
        checkpoint: job.payload.checkpoint.clone(),
        invocation_sequence: 0,
        host: None,
        host_bindings: None,
    }
}

/// The library's jobs of `kind`, newest first.
async fn jobs_of(
    library: &bookclerk_library::LibraryStore,
    kind: bookclerk_library::JobKind,
) -> Vec<bookclerk_library::JobRecord> {
    let mut jobs = library.list_jobs(50).await.unwrap();
    jobs.retain(|job| job.kind == kind);
    jobs
}

/// A library with no store account never scans; a finished upload still
/// queues a match of its books, which finds the ASIN, the missing details
/// and then the chapters.
#[tokio::test]
async fn an_upload_is_matched_with_no_store_account() {
    use bookclerk_library::JobKind;
    bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
        cfg.uploads.free_disk_floor_percent = 0;
    }
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    assert!(library.list_accounts().await.unwrap().is_empty());

    // With no metadata provider there is nobody to ask.
    upload_books(&state, &app, &["Unasked".to_string()], 30).await;
    assert!(jobs_of(&library, JobKind::EditionMatch).await.is_empty());
    let summary = crate::edition_match::run_edition_match(&state, &JobPayload::default(), None)
        .await
        .unwrap();
    assert!(summary.ends_with("no plugin to ask runs here"), "{summary}");

    state
        .integrations
        .write()
        .await
        .register(std::sync::Arc::new(AsinProvider {
            id: "catalog",
            throttled: false,
        }));
    let id = upload_books(&state, &app, &[KNOWN_ASIN.to_string()], 75).await;
    let queued = jobs_of(&library, JobKind::EditionMatch).await;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].payload.ingest_batch.as_deref(), Some(id.as_str()));
    let summary = crate::edition_match::run_edition_match(&state, &queued[0].payload, None)
        .await
        .unwrap();
    assert_eq!(
        summary,
        "asked about 1 edition(s): 1 matched to an ASIN, 0 given missing details"
    );
    let page = library.enrich_candidates_page(None, 10).await.unwrap();
    let book = page
        .candidates
        .iter()
        .find(|book| book.title == KNOWN_ASIN)
        .unwrap();
    assert_eq!(book.asin.as_deref(), Some(KNOWN_ASIN));
    assert_eq!(book.description.as_deref(), Some("A blurb"));
    let align = jobs_of(&library, JobKind::ChapterAlign).await;
    assert_eq!(align.len(), 1);
    assert_eq!(
        align[0].payload.title.as_deref(),
        Some(book.edition_id.as_str())
    );
}

/// A storefront that knows [`KNOWN_ASIN`] and one review of it.
struct AsinShop;

#[async_trait::async_trait]
impl bookclerk_source::ContentSource for AsinShop {
    fn id(&self) -> &str {
        "asinshop"
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        bookclerk_source::PortalAuthMode::None
    }

    fn portal_brand(&self) -> bookclerk_source::SourceBrand {
        bookclerk_source::SourceBrand {
            id: "asinshop",
            name: "Shop",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "https://example.invalid/icon",
        }
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
        Err(bookclerk_source::SourceError::api("not in this test"))
    }

    async fn list_accounts(
        &self,
        _scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        Err(bookclerk_source::SourceError::api("not in this test"))
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        Err(bookclerk_source::SourceError::api("not in this test"))
    }

    fn answers_catalog_detail_by_asin(&self) -> bool {
        true
    }

    async fn catalog_detail_by_asin(
        &self,
        asin: &str,
        _region: &str,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CatalogHit>> {
        Ok((asin == KNOWN_ASIN).then(|| bookclerk_source::CatalogHit {
            product_id: KNOWN_ASIN.into(),
            title: KNOWN_ASIN.into(),
            length_minutes: Some(75),
            media_kind: bookclerk_plugin_abi::MediaKind::Audio,
            ..Default::default()
        }))
    }

    fn answers_customer_reviews(&self) -> bool {
        true
    }

    async fn customer_reviews(
        &self,
        query: &bookclerk_plugin_abi::ListReviewsParams,
    ) -> bookclerk_source::Result<bookclerk_plugin_abi::CustomerReviews> {
        Ok(bookclerk_plugin_abi::CustomerReviews {
            reviews: vec![bookclerk_plugin_abi::CustomerReview {
                body: format!("About {}", query.product_id),
                ..Default::default()
            }],
            next_page: None,
        })
    }
}

/// With no metadata provider, a storefront that knows ASINs matches an
/// upload while `library.match_editions` is on, and its customers' reviews
/// are served.
#[tokio::test]
async fn a_storefront_alone_matches_an_upload() {
    use bookclerk_library::JobKind;
    bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
        cfg.uploads.free_disk_floor_percent = 0;
        cfg.library.match_editions = false;
    }
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    state
        .sources
        .write()
        .await
        .register(std::sync::Arc::new(AsinShop));

    // A storefront only names ASINs, so with matching off nobody is asked.
    upload_books(&state, &app, &["Unasked".to_string()], 30).await;
    assert!(jobs_of(&library, JobKind::EditionMatch).await.is_empty());
    let mut sweep = crate::edition_match::MatchSweep::default();
    let now = std::time::Instant::now();
    assert!(!sweep.pass(&state, now).await.unwrap());

    state.config.write().await.library.match_editions = true;
    upload_books(&state, &app, &[KNOWN_ASIN.to_string()], 75).await;
    let queued = jobs_of(&library, JobKind::EditionMatch).await;
    assert_eq!(queued.len(), 1);
    let summary = crate::edition_match::run_edition_match(&state, &queued[0].payload, None)
        .await
        .unwrap();
    assert_eq!(
        summary,
        "asked about 1 edition(s): 1 matched to an ASIN, 0 given missing details"
    );
    let page = library.enrich_candidates_page(None, 10).await.unwrap();
    let book = page.candidates.iter().find(|book| book.title == KNOWN_ASIN);
    assert_eq!(book.unwrap().asin.as_deref(), Some(KNOWN_ASIN));

    let (status, reviews) = send(
        &app,
        operator("POST", "/api/discover/title-reviews")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "asin": KNOWN_ASIN }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reviews}");
    assert_eq!(reviews["reviews"][0]["body"], format!("About {KNOWN_ASIN}"));
}

/// The sweep matches the library once per set of providers and once a day,
/// without a scan; its job steps aside after a turn and goes on where it
/// stopped.
#[tokio::test]
async fn the_library_is_matched_a_turn_at_a_time_without_a_scan() {
    use bookclerk_library::{JobKind, JobResourceClass, JobState};
    use sea_orm::ConnectionTrait as _;
    use std::time::{Duration, Instant};
    bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
        cfg.uploads.free_disk_floor_percent = 0;
    }
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    let titles: Vec<String> = (0..26).map(|n| format!("B00NONE0{n:02}")).collect();
    upload_books(&state, &app, &titles, 30).await;

    let mut sweep = crate::edition_match::MatchSweep::default();
    let start = Instant::now();
    assert!(!sweep.pass(&state, start).await.unwrap(), "no provider");
    state
        .integrations
        .write()
        .await
        .register(std::sync::Arc::new(AsinProvider {
            id: "catalog",
            throttled: false,
        }));
    assert!(sweep.pass(&state, start).await.unwrap());
    assert!(!sweep.pass(&state, start).await.unwrap(), "not again");
    let day = Duration::from_secs(24 * 60 * 60);
    let again = sweep.pass(&state, start + day).await.unwrap();
    assert!(!again, "the first one still waits");
    assert_eq!(jobs_of(&library, JobKind::EditionMatch).await.len(), 1);

    let mut asked = Vec::new();
    loop {
        let job = library
            .claim_next_job(JobResourceClass::Network, "test", 600)
            .await
            .unwrap()
            .expect("the match is claimable");
        if job.kind != JobKind::EditionMatch {
            continue;
        }
        let ctx = claimed(&job);
        let summary = crate::edition_match::run_edition_match(&state, &job.payload, Some(&ctx))
            .await
            .unwrap();
        asked.push(summary.contains("asked about 25 edition(s)"));
        if !summary.starts_with(crate::jobs::JOB_SUSPENDED_DETAIL_PREFIX) {
            assert!(summary.contains("asked about 26 edition(s)"), "{summary}");
            break;
        }
        let parked = library.get_job(&job.id).await.unwrap().unwrap();
        assert_eq!(parked.state, JobState::Pending);
        // Its minute is up.
        library
            .db()
            .execute_unprepared(
                "UPDATE jobs SET run_after = '2000-01-01T00:00:00+00:00' \
                 WHERE kind = 'edition_match'",
            )
            .await
            .unwrap();
    }
    assert_eq!(asked, [true, false]);
}

/// A daemon whose only provider asks to be called less often, with one
/// uploaded book. The second value holds the daemon's folders.
async fn throttled_upload() -> (
    std::sync::Arc<crate::api::AppState>,
    [tempfile::TempDir; 2],
    bookclerk_library::LibraryStore,
) {
    bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(Paths::from_files_dir(files.path().to_path_buf()));
        cfg.uploads.free_disk_floor_percent = 0;
    }
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    state
        .integrations
        .write()
        .await
        .register(std::sync::Arc::new(AsinProvider {
            id: "throttled-catalog",
            throttled: true,
        }));
    upload_books(&state, &app, &[KNOWN_ASIN.to_string()], 75).await;
    (state, [files, storage], library)
}

/// When a provider asks to be called less often, a batch's match leaves the
/// wait to the match of the library, which parks for as long as it asked.
#[tokio::test]
async fn a_throttled_provider_parks_one_match() {
    use bookclerk_library::{JobKind, JobResourceClass, JobState};
    use sea_orm::ConnectionTrait as _;
    let (state, _dirs, library) = throttled_upload().await;

    let mut summaries = Vec::new();
    while summaries.len() < 2 {
        let job = library
            .claim_next_job(JobResourceClass::Network, "test", 600)
            .await
            .unwrap()
            .expect("a match is claimable");
        if job.kind != JobKind::EditionMatch {
            continue;
        }
        let ctx = claimed(&job);
        let summary = crate::edition_match::run_edition_match(&state, &job.payload, Some(&ctx))
            .await
            .unwrap();
        if job.payload.ingest_batch.is_some() {
            assert!(library
                .complete_job(&ctx.fence, Some(&summary))
                .await
                .unwrap());
        }
        // The library's match is not due before the pause is over, neither
        // when the batch queues it nor when it parks itself.
        let waiting = library
            .list_jobs_in(&[JobState::Pending], 50)
            .await
            .unwrap();
        let of_library = waiting
            .iter()
            .find(|job| job.kind == JobKind::EditionMatch && job.payload.ingest_batch.is_none())
            .expect("the library's match waits");
        let wait = of_library.run_after - chrono::Utc::now();
        assert!(wait > chrono::Duration::minutes(9), "{wait}");
        library
            .db()
            .execute_unprepared(
                "UPDATE jobs SET run_after = '2000-01-01T00:00:00+00:00' \
                 WHERE kind = 'edition_match'",
            )
            .await
            .unwrap();
        summaries.push(summary);
    }
    assert!(
        summaries[0].ends_with("so the match of the whole library goes on"),
        "{summaries:?}"
    );
    assert!(summaries[1].starts_with(crate::jobs::JOB_SUSPENDED_DETAIL_PREFIX));
    let book = library.enrich_candidates_page(None, 10).await.unwrap();
    assert_eq!(book.candidates[0].asin, None);
}

/// A library match that runs now may be past the batch's books in its last
/// turn, so the paused batch waits for itself.
#[tokio::test]
async fn a_paused_batch_waits_beside_a_running_match() {
    use bookclerk_library::{JobKind, JobResourceClass};
    let (state, _dirs, library) = throttled_upload().await;
    crate::edition_match::queue_library_match(&state).await;
    let mut batch = None;
    let mut whole = None;
    while batch.is_none() || whole.is_none() {
        let job = library
            .claim_next_job(JobResourceClass::Network, "test", 600)
            .await
            .unwrap()
            .expect("a match is claimable");
        match (job.kind, job.payload.ingest_batch.is_some()) {
            (JobKind::EditionMatch, true) => batch = Some(job),
            (JobKind::EditionMatch, false) => whole = Some(job),
            _ => {}
        }
    }
    let batch = batch.unwrap();
    let ctx = claimed(&batch);
    let summary = crate::edition_match::run_edition_match(&state, &batch.payload, Some(&ctx))
        .await
        .unwrap();
    assert!(
        summary.starts_with(crate::jobs::JOB_SUSPENDED_DETAIL_PREFIX),
        "{summary}"
    );
    let parked = library.get_job(&batch.id).await.unwrap().unwrap();
    let wait = parked.run_after - chrono::Utc::now();
    assert!(wait > chrono::Duration::minutes(9), "{wait}");
}
