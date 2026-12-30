/// Pins an empty schema for `plugin_key` that declares the `output`
/// family, so its instances count as storage instances: drop folder
/// settings and destination filters require one.
pub(crate) async fn pin_storage_plugin(store: &LibraryStore, plugin_key: &str) {
    use bookclerk_control_plane::{pin_plugin_schema, PluginFamily, SchemaPin};
    let schema = bookclerk_plugin_abi::SettingsSchema::default();
    pin_plugin_schema(
        store,
        &SchemaPin {
            plugin_key,
            manifest_id: plugin_key,
            package_version: "0.1.0",
            schema: &schema,
            families: &[PluginFamily::Output],
            account_permissions: &[],
            node_id: "node-test",
        },
    )
    .await
    .expect("pin storage plugin schema");
}

use super::{
    control_plane_test_state, finish_reload_events, load_events_publication, publish_loaded,
    reconcile_events, EventsPublish, LoadedEvents,
};
use bookclerk_config::Config;
use bookclerk_control_plane::{
    bootstrap_control_plane, overlay_events, replace_events, ConfigActor, EventsReplace,
    EventsSettingsV1,
};
use bookclerk_library::LibraryStore;

/// A destination's feed row reads as its sync view: times in RFC 3339,
/// a listing with a sequence is in progress, every feed state maps.
#[test]
fn a_destination_feed_reads_as_its_sync_view() {
    use super::{StorageFeedState, StorageSyncView};
    use bookclerk_library::{DestinationFeed, FeedState};
    let at = chrono::DateTime::parse_from_rfc3339("2026-11-20T18:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let mut feed = DestinationFeed::new("local");
    feed.feed_state = FeedState::Failing;
    feed.feed_error = Some("denied".into());
    feed.feed_checked_at = Some(at);
    feed.listed_at = Some(at);
    feed.next_listing_at = Some(at + chrono::Duration::hours(6));
    feed.listing_seq = Some(4);
    feed.listing_error = Some("held back".into());
    feed.objects = 12;
    let view = StorageSyncView::from(&feed);
    assert_eq!(view.feed_state, StorageFeedState::Failing);
    assert_eq!(view.feed_error.as_deref(), Some("denied"));
    assert_eq!(
        view.feed_checked_at.as_deref(),
        Some("2026-11-20T18:00:00Z")
    );
    assert_eq!(view.listed_at.as_deref(), Some("2026-11-20T18:00:00Z"));
    assert_eq!(
        view.next_listing_at.as_deref(),
        Some("2026-11-21T00:00:00Z")
    );
    assert!(view.listing_in_progress);
    assert_eq!(view.listing_error.as_deref(), Some("held back"));
    assert_eq!(view.objects, 12);
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["feed_state"], "failing");

    let fresh = StorageSyncView::from(&DestinationFeed::new("s3"));
    assert_eq!(fresh.feed_state, StorageFeedState::Off);
    assert!(!fresh.listing_in_progress);
    assert_eq!(fresh.listed_at, None);
    for (state, view) in [
        (FeedState::Off, StorageFeedState::Off),
        (FeedState::Healthy, StorageFeedState::Healthy),
        (FeedState::Gap, StorageFeedState::Gap),
        (FeedState::Failing, StorageFeedState::Failing),
    ] {
        assert_eq!(StorageFeedState::from(state), view);
    }
}

/// Stops `pid` without the `kill` binary, which Windows images do not ship.
#[allow(unsafe_code)]
fn kill_pid(pid: u32) {
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                panic!("kill {pid}: {err}");
            }
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, TerminateProcess, PROCESS_TERMINATE,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if handle.is_null() {
                return;
            }
            let _ = TerminateProcess(handle, 1);
            let _ = CloseHandle(handle);
        }
    }
}

fn operator() -> ConfigActor {
    ConfigActor::Operator {
        id: "operator".into(),
    }
}

fn events(retention: u64) -> EventsSettingsV1 {
    EventsSettingsV1 {
        retention_days: retention,
        dead_letter_retention_days: 30,
        concurrency: 1,
    }
}

pub(crate) async fn enrolled() -> (
    LibraryStore,
    bookclerk_control_plane::ControlPlaneSession,
    Config,
    tempfile::TempDir,
) {
    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = LibraryStore::from_connection(db);
    let files = tempfile::tempdir().expect("files");
    let mut config = Config::default();
    let scratch = files.path().join("cache");
    let session = bootstrap_control_plane(&store, files.path(), &scratch, None, &config)
        .await
        .expect("bootstrap");
    overlay_events(&mut config, &session.events, &session.library_id);
    (store, session, config, files)
}

/// Sends one JSON request to `app` and reads the JSON body back.
async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// A bootstrapped daemon state on a file-backed SQLite library, with
/// this node's id.
async fn daemon_state() -> (
    std::sync::Arc<crate::api::AppState>,
    LibraryStore,
    String,
    tempfile::TempDir,
) {
    let files = tempfile::tempdir().unwrap();
    let files_path = files.path();
    std::fs::write(files_path.join("config.toml"), "").unwrap();
    let db = bookclerk_plugin_database_sqlite::open(&files_path.join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let session = bootstrap_control_plane(
        &store,
        files_path,
        &files_path.join("cache"),
        None,
        &Config::default(),
    )
    .await
    .unwrap();
    let config = Config::load(
        Some(files_path.to_path_buf()),
        Some(files_path.join("config.toml")),
    )
    .unwrap();
    let state = std::sync::Arc::new(control_plane_test_state(store.clone(), config));
    (state, store, session.node.node_id, files)
}

#[tokio::test]
async fn destination_filter_routes_read_and_replace_the_filter() {
    use axum::http::StatusCode;
    use axum::routing::get;
    use serde_json::{json, Value};
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, store, _node, _files) = daemon_state().await;
    let instance = bookclerk_control_plane::create_plugin_instance(
        &store,
        &super::operator_actor(),
        "s3",
        "Backup",
    )
    .await
    .unwrap();
    let app = axum::Router::new()
        .route(
            "/api/config/plugin-instances/{id}/filter",
            get(super::get_destination_filter).put(super::put_destination_filter),
        )
        .with_state(std::sync::Arc::clone(&state));
    let uri = format!("/api/config/plugin-instances/{}/filter", instance.id);

    let (status, empty) = send(&app, "GET", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["revision"], 0);
    assert_eq!(empty["filter"]["rules"], json!([]));

    let rules = json!({"rules": [
        {"field": "storefront", "value": " libro ", "effect": "include"},
        {"field": "media_kind", "value": "podcast", "effect": "exclude"}
    ]});
    let (status, put) = send(&app, "PUT", &uri, rules).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["filter"]["rules"][0]["value"], "libro");
    assert!(put["revision"].as_i64().unwrap() >= 1);
    let (status, read) = send(&app, "GET", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read, put);

    // An invalid rule and an unknown shape are refused and change nothing.
    let (status, bad) = send(
        &app,
        "PUT",
        &uri,
        json!({"rules": [{"field": "patron", "value": "me", "effect": "include"}]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    let (status, _) = send(&app, "PUT", &uri, json!({"rules": [], "extra": 1})).await;
    assert!(status.is_client_error());
    let (_, after) = send(&app, "GET", &uri, Value::Null).await;
    assert_eq!(after, put);

    // An unknown instance and a malformed id.
    let missing = "/api/config/plugin-instances/3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b/filter";
    let (status, _) = send(&app, "GET", missing, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(&app, "PUT", missing, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        "GET",
        "/api/config/plugin-instances/nope/filter",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn intake_routes_set_change_and_clear_a_drop_folder() {
    use axum::http::StatusCode;
    use axum::routing::get;
    use serde_json::{json, Value};
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, store, _node, _files) = daemon_state().await;
    let instance = bookclerk_control_plane::create_plugin_instance(
        &store,
        &super::operator_actor(),
        "local",
        "Drop folder",
    )
    .await
    .unwrap();
    pin_storage_plugin(&store, "local").await;
    let app = axum::Router::new()
        .route(
            "/api/config/plugin-instances/{id}/intake",
            get(super::get_intake)
                .put(super::put_intake)
                .delete(super::delete_intake),
        )
        .with_state(std::sync::Arc::clone(&state));
    let uri = format!("/api/config/plugin-instances/{}/intake", instance.id);
    let reader = store
        .create_user(bookclerk_library::UserRole::Member, Some("Reader"), None)
        .await
        .unwrap()
        .id;

    let (status, empty) = send(&app, "GET", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["revision"], 0);
    assert_eq!(empty["intake"], Value::Null);

    // A patron who is not a user is refused.
    let (status, _) = send(&app, "PUT", &uri, json!({"patron": 4242})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, put) = send(
        &app,
        "PUT",
        &uri,
        json!({"patron": reader, "settle_seconds": 90}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["intake"]["settle_seconds"], 90);
    assert_eq!(put["intake"]["after_ingest"], "move");
    let (_, read) = send(&app, "GET", &uri, Value::Null).await;
    assert_eq!(read, put);

    // Bad settings and repeated keys are refused and change nothing.
    let (status, _) = send(&app, "PUT", &uri, json!({"settle_seconds": 90})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = send(&app, "PUT", &uri, json!({"patron": reader, "colour": 1})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = send(
        &app,
        "PUT",
        &uri,
        json!({"patron": reader, "ignore": ["x".repeat(16 * 1024)]}),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (_, after) = send(&app, "GET", &uri, Value::Null).await;
    assert_eq!(after, put);

    // Deployed, the role is fixed.
    let deployment = bookclerk_control_plane::ensure_plugin_deployment(
        &store,
        &super::operator_actor(),
        &instance.id,
        "node-x",
        bookclerk_control_plane::DesiredState::Present,
    )
    .await
    .unwrap();
    let (status, conflict) = send(&app, "DELETE", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    bookclerk_control_plane::replace_plugin_deployment(
        &store,
        &super::operator_actor(),
        &deployment.deployment_id,
        deployment.revision,
        bookclerk_control_plane::DesiredState::Absent,
        "intake-route-test-undeploy",
    )
    .await
    .unwrap();
    let (status, cleared) = send(&app, "DELETE", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["intake"], Value::Null);

    let missing = "/api/config/plugin-instances/3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b/intake";
    let (status, _) = send(&app, "GET", missing, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_refused_settings_write_keeps_the_stored_secrets() {
    use axum::http::StatusCode;
    use axum::routing::put;
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingsSchema};
    use serde_json::json;

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, store, node, _files) = daemon_state().await;
    let key = "path:file:///tmp/secret-write#fixture";
    let schema = SettingsSchema::new(vec![SettingSpec {
        key: "token".into(),
        label: "Token".into(),
        kind: SettingKind::Secret,
        values: Vec::new(),
        default: None,
        required: false,
        description: None,
        columns: Vec::new(),
        network: None,
        default_port: None,
        generated: false,
    }]);
    bookclerk_control_plane::pin_plugin_schema(
        &store,
        &bookclerk_control_plane::SchemaPin {
            plugin_key: key,
            manifest_id: "fixture",
            package_version: "0.1.0",
            schema: &schema,
            families: &[],
            account_permissions: &[],
            node_id: &node,
        },
    )
    .await
    .unwrap();
    let app = axum::Router::new()
        .route(
            "/api/config/plugin-instances",
            axum::routing::post(super::post_plugin_instance),
        )
        .route(
            "/api/config/plugin-instances/{id}/config",
            put(super::put_plugin_instance_config).get(super::get_plugin_instance_config),
        )
        .layer(axum::Extension(crate::auth::NodeAdminCaller::Operator))
        .with_state(std::sync::Arc::clone(&state));
    let (status, created) = send(
        &app,
        "POST",
        "/api/config/plugin-instances",
        json!({ "plugin_key": key }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["plugin_instance_id"].as_str().unwrap().to_string();
    let uri = format!("/api/config/plugin-instances/{id}/config");
    let (_, document) = send(&app, "GET", &uri, json!(null)).await;
    let revision = document["revision"].as_i64().unwrap();
    let body = |revision: i64, token: &str| {
        json!({
            "expected_revision": revision,
            "settings": {},
            "secret_refs": [],
            "secrets": { "token": token },
        })
    };
    let stored = || async {
        let record = bookclerk_library::secrets::get_secret(
            store.db(),
            bookclerk_library::secrets::secret_kind::PLUGIN_INSTANCE,
            Some(key),
            bookclerk_library::secrets::secret_account_type::PLUGIN_INSTANCE,
            Some(&id),
            "token",
        )
        .await
        .unwrap()
        .expect("sealed");
        bookclerk_library::secrets::unseal_secret(&record).unwrap()
    };

    let (status, saved) = send(&app, "PUT", &uri, body(revision, "first")).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["revision"], revision + 1);
    assert_eq!(saved["secret_refs"][0]["name"], "token");
    assert_eq!(stored().await, b"first");

    let (status, stale) = send(&app, "PUT", &uri, body(revision, "stale")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    // A value over the limit used to save the document and then fail.
    let long = "k".repeat(bookclerk_control_plane::MAX_INSTANCE_SECRET_BYTES + 1);
    let (status, refused) = send(&app, "PUT", &uri, body(revision + 1, &long)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (_, after) = send(&app, "GET", &uri, json!(null)).await;
    assert_eq!(after["revision"], revision + 1);
    assert_eq!(stored().await, b"first");
}

#[tokio::test]
async fn guided_setup_routes_refuse_before_running_the_plugin() {
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingsSchema};
    use serde_json::{json, Value};

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, store, node, _files) = daemon_state().await;
    let key = "path:file:///tmp/guided-setup#guided";
    let schema = SettingsSchema::new(vec![SettingSpec {
        key: "bucket".into(),
        label: "Bucket".into(),
        kind: SettingKind::String,
        values: Vec::new(),
        default: None,
        required: true,
        description: None,
        columns: Vec::new(),
        network: None,
        default_port: None,
        generated: false,
    }]);
    bookclerk_control_plane::pin_plugin_schema(
        &store,
        &bookclerk_control_plane::SchemaPin {
            plugin_key: key,
            manifest_id: "guided",
            package_version: "0.1.0",
            schema: &schema,
            families: &[],
            account_permissions: &[],
            node_id: &node,
        },
    )
    .await
    .unwrap();
    let app = axum::Router::new()
        .route(
            "/api/config/plugin-instances",
            post(super::post_plugin_instance),
        )
        .route(
            "/api/config/plugin-instances/{id}/config",
            get(super::get_plugin_instance_config),
        )
        .route(
            "/api/config/plugin-instances/{id}/provision",
            post(super::post_plugin_instance_provision),
        )
        .route(
            "/api/config/plugin-instances/{id}/deprovision",
            post(super::post_plugin_instance_deprovision),
        )
        .route(
            "/api/config/plugin-instances/{id}/provisioning",
            get(super::get_plugin_instance_provisioning),
        )
        .layer(axum::Extension(crate::auth::NodeAdminCaller::Operator))
        .with_state(std::sync::Arc::clone(&state));
    let (status, created) = send(
        &app,
        "POST",
        "/api/config/plugin-instances",
        json!({ "plugin_key": key }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["plugin_instance_id"].as_str().unwrap().to_string();
    let (_, document) = send(
        &app,
        "GET",
        &format!("/api/config/plugin-instances/{id}/config"),
        Value::Null,
    )
    .await;
    let revision = document["revision"].as_i64().unwrap();
    let provision = format!("/api/config/plugin-instances/{id}/provision");
    let run = |revision: i64, token: &str, inputs: Value| {
        json!({
            "expected_revision": revision,
            "grant": { "kind": "api_token", "token": token },
            "inputs": inputs,
        })
    };

    // A malformed token is refused before anything is read.
    let (status, refused) = send(&app, "POST", &provision, run(revision, "  ", json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (status, refused) = send(
        &app,
        "POST",
        &provision,
        run(revision, "two words", json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(!refused.to_string().contains("two words"), "{refused}");

    // A stale revision and an input the schema refuses stop the run.
    let (status, stale) = send(
        &app,
        "POST",
        &provision,
        run(revision + 5, "tok3n", json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["current_revision"], revision);
    let (status, bad) = send(
        &app,
        "POST",
        &provision,
        run(revision, "tok3n", json!({ "region": "auto" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");

    // The plugin is not installed on this server: every route says so.
    let (status, absent) = send(
        &app,
        "POST",
        &provision,
        run(revision, "tok3n", json!({ "bucket": "books" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{absent}");
    assert!(absent["error"].as_str().unwrap().contains("not installed"));
    assert!(!absent.to_string().contains("tok3n"), "{absent}");
    let (status, absent) = send(
        &app,
        "POST",
        &format!("/api/config/plugin-instances/{id}/deprovision"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{absent}");
    let (status, absent) = send(
        &app,
        "GET",
        &format!("/api/config/plugin-instances/{id}/provisioning"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{absent}");

    // Nothing was written.
    let (_, after) = send(
        &app,
        "GET",
        &format!("/api/config/plugin-instances/{id}/config"),
        Value::Null,
    )
    .await;
    assert_eq!(after["revision"], revision);

    // An unknown instance is a 404.
    let missing = "/api/config/plugin-instances/3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b/provisioning";
    let (status, _) = send(&app, "GET", missing, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test]
fn guided_setup_failures_map_to_statuses() {
    use axum::http::StatusCode;
    use bookclerk_plugin_abi::{PluginError, PluginErrorCode};
    use bookclerk_plugin_host::ProvisionRunError;

    let grant = super::ProvisionGrantBody::ApiToken {
        token: "s3cret".into(),
    };
    assert_eq!(format!("{grant:?}"), "ApiToken(<redacted>)");
    let cases = [
        (
            ProvisionRunError::NotOffered("no".into()),
            StatusCode::CONFLICT,
        ),
        (
            ProvisionRunError::BadInput("no".into()),
            StatusCode::BAD_REQUEST,
        ),
        (
            ProvisionRunError::Refused(PluginError::new(PluginErrorCode::Forbidden, "no")),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            ProvisionRunError::Refused(PluginError::new(PluginErrorCode::Internal, "no")),
            StatusCode::BAD_GATEWAY,
        ),
        (
            ProvisionRunError::Answer(
                bookclerk_plugin_abi::provision::ProvisionRefusal::TooManySecrets,
            ),
            StatusCode::BAD_GATEWAY,
        ),
        (
            ProvisionRunError::Host("down".into()),
            StatusCode::BAD_GATEWAY,
        ),
    ];
    for (err, status) in cases {
        let label = format!("{err:?}");
        assert_eq!(super::provision_error("i", err).status(), status, "{label}");
    }
}

#[tokio::test]
async fn guided_setup_routes_read_the_installed_plugin() {
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingsSchema};
    use serde_json::{json, Value};

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, store, node, files) = daemon_state().await;
    let root = files.path().join("plugins").join("guided");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("plugin.toml"),
        r#"
api_version = 3
id = "guided"
version = "0.1.0"
runtime = "native"
command = "./guided"
entrypoints = ["storage", "provisioning"]

[capabilities.network]
mode = "deny"

[provisioning]
provider = "cloudflare"
grants = ["api_token"]
token_url = "https://example.com/tokens"
token_permissions = ["Account > Storage > Edit"]
inputs = ["bucket"]
outputs = ["bucket"]

[vars]

[[settings]]
key = "bucket"
label = "Bucket"
type = "string"
"#,
    )
    .unwrap();
    std::fs::write(root.join("guided"), b"#!/bin/sh\n").unwrap();
    let config = state.config.read().await.clone();
    let key = bookclerk_plugin_host::discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "guided")
        .expect("discovered")
        .plugin_key()
        .canonical()
        .to_string();
    let schema = SettingsSchema::new(vec![SettingSpec {
        key: "bucket".into(),
        label: "Bucket".into(),
        kind: SettingKind::String,
        values: Vec::new(),
        default: None,
        required: false,
        description: None,
        columns: Vec::new(),
        network: None,
        default_port: None,
        generated: false,
    }]);
    bookclerk_control_plane::pin_plugin_schema(
        &store,
        &bookclerk_control_plane::SchemaPin {
            plugin_key: &key,
            manifest_id: "guided",
            package_version: "0.1.0",
            schema: &schema,
            families: &[],
            account_permissions: &[],
            node_id: &node,
        },
    )
    .await
    .unwrap();
    let app = axum::Router::new()
        .route(
            "/api/config/plugin-instances",
            post(super::post_plugin_instance),
        )
        .route(
            "/api/config/plugin-instances/{id}/deprovision",
            post(super::post_plugin_instance_deprovision),
        )
        .route(
            "/api/config/plugin-instances/{id}/provisioning",
            get(super::get_plugin_instance_provisioning),
        )
        .layer(axum::Extension(crate::auth::NodeAdminCaller::Operator))
        .with_state(std::sync::Arc::clone(&state));
    let (status, created) = send(
        &app,
        "POST",
        "/api/config/plugin-instances",
        json!({ "plugin_key": key }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["plugin_instance_id"].as_str().unwrap().to_string();

    let (status, view) = send(
        &app,
        "GET",
        &format!("/api/config/plugin-instances/{id}/provisioning"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["plugin_instance_id"], id.as_str());
    let table = &view["provisioning"];
    assert_eq!(table["provider"], "cloudflare");
    assert_eq!(table["grants"], json!(["api_token"]));
    assert_eq!(table["token_url"], "https://example.com/tokens");
    assert_eq!(table["inputs"], json!(["bucket"]));
    assert_eq!(table["deprovision"], false);

    // The plugin does not remove what it creates, so undo is refused
    // before a guest starts; a malformed token is refused first.
    let deprovision = format!("/api/config/plugin-instances/{id}/deprovision");
    let (status, refused) = send(
        &app,
        "POST",
        &deprovision,
        json!({ "grant": { "kind": "api_token", "token": "two words" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (status, refused) = send(&app, "POST", &deprovision, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(refused["error"]
        .as_str()
        .unwrap()
        .contains("does not remove"));
}

#[tokio::test]
async fn plugin_instance_routes_return_typed_bodies() {
    use axum::http::StatusCode;
    use axum::routing::get;
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingsSchema};
    use serde_json::{json, Value};

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, store, node, _files) = daemon_state().await;
    let key = "path:file:///tmp/typed-bodies#typed";
    let schema = SettingsSchema::new(vec![
        SettingSpec {
            key: "root".into(),
            label: "Library root".into(),
            kind: SettingKind::String,
            values: Vec::new(),
            default: Some(json!("/srv/audiobooks")),
            required: false,
            description: Some("Where finished books go.".into()),
            columns: Vec::new(),
            network: None,
            default_port: None,
            generated: false,
        },
        SettingSpec {
            key: "api_token".into(),
            label: String::new(),
            kind: SettingKind::Secret,
            values: Vec::new(),
            default: None,
            required: false,
            description: None,
            columns: Vec::new(),
            network: None,
            default_port: None,
            generated: false,
        },
    ]);
    bookclerk_control_plane::pin_plugin_schema(
        &store,
        &bookclerk_control_plane::SchemaPin {
            plugin_key: key,
            manifest_id: "typed",
            package_version: "0.1.0",
            schema: &schema,
            families: &[],
            account_permissions: &[],
            node_id: &node,
        },
    )
    .await
    .unwrap();
    let app = axum::Router::new()
        .route(
            "/api/config/plugin-instances",
            get(super::get_plugin_instances).post(super::post_plugin_instance),
        )
        .route(
            "/api/config/plugin-instances/{id}",
            axum::routing::delete(super::delete_plugin_instance_route),
        )
        .route(
            "/api/config/plugin-instances/{id}/config",
            get(super::get_plugin_instance_config).put(super::put_plugin_instance_config),
        )
        .route(
            "/api/config/plugin-instances/{id}/deployments/{node_id}",
            axum::routing::put(super::put_plugin_deployment),
        )
        .route(
            "/api/config/shared-branches",
            get(super::get_shared_branches),
        )
        .route(
            "/api/config/nodes/{node_id}",
            axum::routing::delete(super::delete_shared_node),
        )
        .route("/api/library-status", get(super::get_library_status))
        .layer(axum::Extension(crate::auth::NodeAdminCaller::Operator))
        .with_state(std::sync::Arc::clone(&state));

    // Create a second instance; the body names it and its plugin.
    let (status, created) = send(
        &app,
        "POST",
        "/api/config/plugin-instances",
        json!({ "plugin_key": key, "display_name": " Archive " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["plugin_key"], key);
    assert_eq!(created["display_name"], "Archive");
    assert_eq!(created["owner_node_id"], Value::Null);
    let id = created["plugin_instance_id"].as_str().unwrap().to_string();
    let (status, missing) = send(
        &app,
        "POST",
        "/api/config/plugin-instances",
        json!({ "plugin_key": "path:file:///tmp/nope#nope" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert!(missing["error"].as_str().unwrap().contains("nope"));

    // The listing carries the pinned schema and an empty document.
    let (status, listed) = send(&app, "GET", "/api/config/plugin-instances", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["node_id"], json!(node));
    let instance = listed["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["plugin_instance_id"] == json!(id))
        .expect("new instance listed");
    assert_eq!(instance["alias"], "typed");
    assert!(instance["is_default"].is_boolean());
    assert_eq!(instance["schema"][0]["key"], "root");
    assert_eq!(instance["schema"][0]["type"], "string");
    assert_eq!(instance["config"]["settings"], json!({}));
    assert_eq!(instance["deployments"], json!([]));

    // The document reads back with the effective (defaulted) settings.
    let config_uri = format!("/api/config/plugin-instances/{id}/config");
    let (status, document) = send(&app, "GET", &config_uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{document}");
    assert_eq!(document["plugin_key"], key);
    assert_eq!(document["effective"]["root"], "/srv/audiobooks");
    assert_eq!(document["schema"][1]["type"], "secret");
    let revision = document["revision"].as_i64().unwrap();

    // A write applies, seals the secret and reports the next revision.
    let (status, written) = send(
        &app,
        "PUT",
        &config_uri,
        json!({
            "expected_revision": revision,
            "settings": { "root": "/srv/archive" },
            "secrets": { "api_token": "s3cret" },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{written}");
    assert_eq!(written["plugin_instance_id"], json!(id));
    assert_eq!(written["revision"], revision + 1);
    assert_eq!(written["settings"]["root"], "/srv/archive");
    assert_eq!(
        written["secret_refs"],
        json!([{ "key": "api_token", "name": "api_token" }])
    );
    // Reading the document back names the secret but never its value.
    let (status, reread) = send(&app, "GET", &config_uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{reread}");
    assert_eq!(reread["revision"], revision + 1);
    assert_eq!(reread["secret_refs"][0]["name"], "api_token");
    assert!(!reread.to_string().contains("s3cret"), "{reread}");
    let (status, stale) = send(
        &app,
        "PUT",
        &config_uri,
        json!({ "expected_revision": revision, "settings": { "root": "/x" } }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(
        stale,
        json!({ "error": "revision_conflict", "current_revision": revision + 1 })
    );
    let (status, invalid) = send(
        &app,
        "PUT",
        &config_uri,
        json!({ "expected_revision": revision + 1, "settings": { "root": 7 } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    assert!(invalid["error"].as_str().unwrap().contains("root"));

    // A deployment to a node the library does not know names the node.
    let (status, no_node) = send(
        &app,
        "PUT",
        &format!("/api/config/plugin-instances/{id}/deployments/no-such-node"),
        json!({ "desired": "present" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{no_node}");
    assert_eq!(no_node["error"], "node no-such-node not found");

    // Removing it is idempotent; its document is gone afterwards.
    let delete_uri = format!("/api/config/plugin-instances/{id}");
    let (status, deleted) = send(&app, "DELETE", &delete_uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(
        deleted,
        json!({ "plugin_instance_id": id, "deleted": true })
    );
    let (status, again) = send(&app, "DELETE", &delete_uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let (status, _) = send(&app, "GET", &config_uri, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Writing to it, or deploying it, names the missing instance.
    let gone = format!("plugin instance {id} not found");
    let (status, unwritable) = send(
        &app,
        "PUT",
        &config_uri,
        json!({ "expected_revision": revision + 1, "settings": {} }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{unwritable}");
    assert_eq!(unwritable["error"], gone);
    let (status, undeployable) = send(
        &app,
        "PUT",
        &format!("/api/config/plugin-instances/{id}/deployments/{node}"),
        json!({ "desired": "present" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{undeployable}");
    assert_eq!(undeployable["error"], gone);
    let (status, bad_id) = send(
        &app,
        "DELETE",
        "/api/config/plugin-instances/nope",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_id}");

    // Shared branches: this node, with no owner; removing it is refused and an
    // unknown node is 404.
    let (status, shared_branches) =
        send(&app, "GET", "/api/config/shared-branches", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{shared_branches}");
    assert_eq!(shared_branches["node_id"], json!(node));
    assert_eq!(shared_branches["nodes"][0]["node_id"], json!(node));
    assert_eq!(shared_branches["nodes"][0]["this_node"], true);
    assert_eq!(shared_branches["nodes"][0]["owner"], Value::Null);
    assert_eq!(shared_branches["nodes"][0]["kind"], "shared");
    let (status, refused) = send(
        &app,
        "DELETE",
        &format!("/api/config/nodes/{node}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused["error"].is_string());
    let (status, _) = send(
        &app,
        "DELETE",
        "/api/config/nodes/no-such-node",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Library status: counters, the schema state and the node list.
    let (status, library) = send(&app, "GET", "/api/library-status", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{library}");
    assert_eq!(library["library"]["nodes"], 1);
    assert_eq!(library["library"]["schema"]["compatible"], true);
    assert!(library["library"]["schema"]["state"].is_string());
    assert!(library["library"]["schema"].get("error").is_none());
    assert!(library["library"]["deliveries"]["pending"].is_i64());
    assert_eq!(library["capabilities"]["scope"], "all");
    assert_eq!(library["nodes"][0]["node_id"], json!(node));
}

#[tokio::test]
async fn domain_routes_return_typed_bodies_and_revision_conflicts() {
    use super::{
        get_events_domain, get_output_domain, put_events_domain, put_output_domain, DomainReplayed,
        EventsDomainChange, OutputDomainChange, PutEventsDomainRequest, PutOutputDomainRequest,
    };
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::Json;
    use http_body_util::BodyExt;

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (store, _session, config, _files) = enrolled().await;
    let state = std::sync::Arc::new(control_plane_test_state(store, config));

    // GET: the revision metadata and the settings share one object.
    let Json(current) = get_events_domain(State(state.clone())).await.unwrap();
    let current = serde_json::to_value(&current).unwrap();
    assert_eq!(current["namespace"], "core.events");
    assert_eq!(current["scope_type"], "library");
    assert_eq!(current["revision"], 1);
    assert!(current["retention_days"].is_u64());
    assert!(current["dead_letter_retention_days"].is_u64());
    assert!(current["concurrency"].is_u64());

    // PUT against the current revision applies and reports the next one.
    let Json(applied) = put_events_domain(
        State(state.clone()),
        Json(PutEventsDomainRequest {
            expected_revision: 1,
            retention_days: 9,
            dead_letter_retention_days: 45,
            concurrency: 2,
        }),
    )
    .await
    .unwrap();
    let applied = serde_json::to_value(&applied).unwrap();
    assert_eq!(applied["namespace"], "core.events");
    assert_eq!(applied["revision"], 2);
    assert_eq!(applied["retention_days"], 9);
    assert_eq!(applied["concurrency"], 2);
    assert!(applied.get("replayed").is_none());

    // PUT against a stale revision is a 409 naming the revision that won.
    let conflict = put_events_domain(
        State(state.clone()),
        Json(PutEventsDomainRequest {
            expected_revision: 1,
            retention_days: 3,
            dead_letter_retention_days: 3,
            concurrency: 1,
        }),
    )
    .await
    .expect_err("stale revision must be refused");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let body = conflict.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "error": "revision_conflict", "current_revision": 2 })
    );

    // A replayed write renders the namespace, the flag and the revision.
    let replayed = serde_json::to_value(EventsDomainChange::Replayed(DomainReplayed::new(
        "core.events",
        2,
    )))
    .unwrap();
    assert_eq!(
        replayed,
        serde_json::json!({ "namespace": "core.events", "replayed": true, "revision": 2 })
    );

    // The output domain follows the same shape, with the settings under
    // `document`.
    let Json(output) = get_output_domain(State(state.clone())).await.unwrap();
    let output_value = serde_json::to_value(&output).unwrap();
    assert_eq!(output_value["namespace"], "core.output");
    assert_eq!(output_value["revision"], 1);
    assert!(output_value["document"].is_object());
    assert_eq!(output_value["document"]["create_cue"], false);
    let mut changed = output.document.clone();
    changed.create_cue = true;
    let Json(applied) = put_output_domain(
        State(state.clone()),
        Json(PutOutputDomainRequest {
            expected_revision: 1,
            document: changed.clone(),
        }),
    )
    .await
    .unwrap();
    let applied = serde_json::to_value(&applied).unwrap();
    assert_eq!(applied["namespace"], "core.output");
    assert_eq!(applied["revision"], 2);
    assert_eq!(applied["document"]["create_cue"], true);
    assert_eq!(applied["document"], serde_json::to_value(&changed).unwrap());
    // The change is what a later read returns.
    let Json(reread) = get_output_domain(State(state.clone())).await.unwrap();
    let reread = serde_json::to_value(&reread).unwrap();
    assert_eq!(reread["revision"], 2);
    assert_eq!(reread["document"], applied["document"]);
    let conflict = put_output_domain(
        State(state.clone()),
        Json(PutOutputDomainRequest {
            expected_revision: 1,
            document: output.document.clone(),
        }),
    )
    .await
    .expect_err("stale revision must be refused");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let body = conflict.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "error": "revision_conflict", "current_revision": 2 })
    );
    let replayed = serde_json::to_value(OutputDomainChange::Replayed(DomainReplayed::new(
        bookclerk_control_plane::OUTPUT_NAMESPACE,
        2,
    )))
    .unwrap();
    assert_eq!(replayed["namespace"], "core.output");
    assert_eq!(replayed["replayed"], true);
}

/// Both Settings selectors reject a live switch before requesting access to
/// the installed target. Resolving an alias to the active adapter can still
/// request its missing grant.
#[tokio::test]
async fn cutover_guard_checks_the_target_before_requesting_plugin_consent() {
    use axum::http::StatusCode;
    use bookclerk_plugin_host::{discover_plugins, resolve_plugin_ref, PluginGrantStore};
    use serde_json::json;

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, _, _, files) = daemon_state().await;
    // The router discovers both adapters, but never needs to spawn either one.
    for id in ["sqlite", "postgres"] {
        let dir = files.path().join("plugins").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("guest"), b"").unwrap();
        std::fs::write(
            dir.join("plugin.toml"),
            format!(
                r#"api_version = 3
id = "{id}"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]
[capabilities.network]
mode = "deny"
"#
            ),
        )
        .unwrap();
    }

    let config_path = files.path().join("config.toml");
    let mut active = state.config.read().await.clone();
    let installed = discover_plugins(&active).unwrap();
    let sqlite = resolve_plugin_ref(&installed, "sqlite")
        .unwrap()
        .plugin_key()
        .canonical()
        .to_string();
    let postgres = resolve_plugin_ref(&installed, "postgres")
        .unwrap()
        .plugin_key()
        .canonical()
        .to_string();
    active.database.plugin.clone_from(&sqlite);
    active.write_toml_file(&config_path).unwrap();
    state
        .config
        .write()
        .await
        .database
        .plugin
        .clone_from(&sqlite);
    let before = std::fs::read(&config_path).unwrap();
    let app = crate::api::router(state.clone(), None);
    for (key, value) in [
        ("database.plugin", "postgres"),
        ("database.plugin", postgres.as_str()),
        ("database.postgres.enabled", "true"),
        ("database.sqlite.enabled", "false"),
    ] {
        let (status, detail) = send(
            &app,
            "PATCH",
            "/api/settings",
            json!({"settings":[{"key":key,"value":value}]}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{key}={value}: {detail}");
        assert_eq!(
            detail["error"], "migration_requires_exclusivity",
            "{key}={value}: {detail}"
        );
    }
    // Conflicting selectors must never prompt for an adapter that cannot become active.
    let (status, _) = send(
        &app,
        "PATCH",
        "/api/settings",
        json!({"settings":[
            {"key":"database.postgres.enabled","value":"true"},
            {"key":"database.plugin","value":sqlite}
        ]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, detail) = send(
        &app,
        "PATCH",
        "/api/settings",
        json!({"settings":[{"key":"database.plugin","value":"sqlite"}]}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{detail}");
    assert_eq!(detail["error"], "consent_required", "{detail}");
    assert_eq!(detail["plugin_id"], "sqlite", "{detail}");
    assert!(PluginGrantStore::load(files.path())
        .unwrap()
        .grants
        .is_empty());
    assert_eq!(std::fs::read(config_path).unwrap(), before);
    assert_eq!(state.config.read().await.database.plugin, sqlite);
}

#[tokio::test]
async fn cutover_guard_refuses_invalid_previews_and_live_config_changes() {
    use axum::http::StatusCode;
    use serde_json::json;

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, _, _, files) = daemon_state().await;
    let app = crate::api::router(state.clone(), None);
    let config_path = files.path().join("config.toml");
    let active = state.config.read().await.database.clone();
    for preview in [
        json!({"dry_run": true, "to": " "}),
        json!({"dry_run": true, "from": " sqlite ", "to": "SQLITE"}),
        json!({"dry_run": true, "force": true, "to": "uninstalled-target"}),
    ] {
        let (status, body) = send(&app, "POST", "/api/database/migrate", preview).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    // Simulate an operator editing the bootstrap file while the daemon is live.
    let edited = "[database.sqlite]\npath = 'different.db'\n";
    std::fs::write(&config_path, edited).unwrap();
    let (status, detail) = send(
        &app,
        "PATCH",
        "/api/settings",
        json!({"settings":[{"key":"library.auto_acquire","value":"true"}]}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{detail}");
    assert_eq!(detail["error"], "migration_requires_exclusivity");
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), edited);
    let (status, _) = send(&app, "POST", "/api/config/reload", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(state.config.read().await.database, active);
    assert!(!files.path().join("different.db").exists());
}

#[tokio::test]
async fn refused_cutover_preserves_an_acknowledged_concurrent_revision() {
    use axum::http::StatusCode;
    use bookclerk_library::entities::configuration_changes::{Column, Entity};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
    use serde_json::json;

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (state, store, _node, files) = daemon_state().await;
    let app = crate::api::router(state.clone(), None);
    let config_path = files.path().join("config.toml");
    let before = std::fs::read(&config_path).unwrap();
    let actor = operator();
    let body = events(9);
    let (migration, write) = tokio::join!(
        send(
            &app,
            "POST",
            "/api/database/migrate",
            json!({"to":"postgres", "force":true, "apply":true})
        ),
        replace_events(&store, &actor, 1, &body, "migration-concurrent-write")
    );
    assert_eq!(migration.0, StatusCode::CONFLICT, "{}", migration.1);
    assert_eq!(migration.1["error"], "migration_requires_exclusivity");
    let EventsReplace::Applied(ack) = write.unwrap() else {
        panic!("concurrent write was refused");
    };
    let active_store = state.library_snapshot().await;
    let live = load_events_publication(&active_store).await.unwrap();
    assert_eq!(live.document.revision, ack.revision);
    assert_eq!(live.document.body.retention_days, 9);
    let latest_notice = Entity::find()
        .filter(Column::ScopeType.eq(ack.scope_type))
        .filter(Column::ScopeId.eq(ack.scope_id))
        .filter(Column::Namespace.eq(ack.namespace))
        .order_by_desc(Column::Id)
        .one(active_store.db())
        .await
        .unwrap()
        .expect("latest transactional change notice");
    assert_eq!(latest_notice.revision, ack.revision);
    assert_eq!(std::fs::read(&config_path).unwrap(), before);
}

#[tokio::test]
async fn stale_read_cannot_replace_a_newer_publication() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (store, session, config, _files) = enrolled().await;
    let state = control_plane_test_state(store.clone(), config);
    let stale = load_events_publication(&store).await.unwrap();
    assert_eq!(stale.document.revision, 1);

    let applied = replace_events(&store, &operator(), 1, &events(9), "daemon-pub-2")
        .await
        .unwrap();
    let EventsReplace::Applied(doc) = applied else {
        panic!("newer write should apply: {applied:?}");
    };
    assert!(
        publish_loaded(
            &state,
            &LoadedEvents {
                library_id: session.library_id.clone(),
                document: doc.clone(),
            },
            EventsPublish::Monotonic,
        )
        .await
    );

    assert!(
        !publish_loaded(&state, &stale, EventsPublish::Monotonic).await,
        "releasing the older read must not publish"
    );
    {
        let live = state.config.read().await;
        assert_eq!(live.events.retention_days, 9);
        assert_eq!(live.events_revision, Some(doc.revision));
        assert_eq!(
            live.events_authority.as_deref(),
            Some(session.library_id.as_str())
        );
    }

    let newer = replace_events(
        &store,
        &operator(),
        doc.revision,
        &events(10),
        "daemon-pub-3",
    )
    .await
    .unwrap();
    let EventsReplace::Applied(doc3) = newer else {
        panic!("third write should apply: {newer:?}");
    };
    let held = LoadedEvents {
        library_id: session.library_id.clone(),
        document: doc.clone(),
    };
    assert!(
        publish_loaded(
            &state,
            &LoadedEvents {
                library_id: session.library_id.clone(),
                document: doc3.clone(),
            },
            EventsPublish::Monotonic,
        )
        .await
    );
    assert!(!publish_loaded(&state, &held, EventsPublish::Monotonic).await);
    reconcile_events(&state).await.unwrap();
    let live = state.config.read().await;
    assert_eq!(live.events.retention_days, 10);
    assert_eq!(live.events_revision, Some(doc3.revision));
}

#[tokio::test]
async fn database_swap_replaces_authority_and_stale_revisions_do_not() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (store, session, config, _files) = enrolled().await;
    let state = control_plane_test_state(store.clone(), config);
    let original = load_events_publication(&store).await.unwrap();
    let mut swapped_doc = original.document.clone();
    swapped_doc.body = events(3);
    swapped_doc.revision = 1;
    let swapped = LoadedEvents {
        library_id: "other-library".into(),
        document: swapped_doc,
    };
    assert!(
        !publish_loaded(&state, &swapped, EventsPublish::Monotonic).await,
        "a different library is not a newer revision"
    );
    {
        let live = state.config.read().await;
        assert_eq!(
            live.events_authority.as_deref(),
            Some(session.library_id.as_str())
        );
        assert_eq!(live.events.retention_days, 7);
    }
    assert!(publish_loaded(&state, &swapped, EventsPublish::DatabaseSwap).await);
    assert!(!publish_loaded(&state, &original, EventsPublish::Monotonic).await);
    let live = state.config.read().await;
    assert_eq!(live.events_authority.as_deref(), Some("other-library"));
    assert_eq!(live.events.retention_days, 3);
    assert_eq!(live.events_revision, Some(1));
}

#[tokio::test]
async fn reload_merge_keeps_the_newer_body_until_a_swap() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (store, session, config, _files) = enrolled().await;
    let state = control_plane_test_state(store.clone(), config);
    let early = load_events_publication(&store).await.unwrap();
    let applied = replace_events(&store, &operator(), 1, &events(9), "reload-2")
        .await
        .unwrap();
    let EventsReplace::Applied(doc) = applied else {
        panic!("{applied:?}");
    };
    publish_loaded(
        &state,
        &LoadedEvents {
            library_id: session.library_id.clone(),
            document: doc,
        },
        EventsPublish::Monotonic,
    )
    .await;
    let live = state.config.read().await.clone();
    let mut candidate = Config::default();
    candidate.events.retention_days = 1;
    finish_reload_events(&live, &mut candidate, &early, false);
    assert_eq!(candidate.events.retention_days, 9);
    assert_eq!(candidate.events_revision, live.events_revision);
    assert_eq!(candidate.events_authority, live.events_authority);

    let mut other = early.document.clone();
    other.body = events(4);
    other.revision = 1;
    let fresh = LoadedEvents {
        library_id: "swapped-library".into(),
        document: other,
    };
    let swapped_from = candidate.clone();
    finish_reload_events(&swapped_from, &mut candidate, &fresh, true);
    assert_eq!(candidate.events.retention_days, 4);
    assert_eq!(candidate.events_revision, Some(1));
    assert_eq!(
        candidate.events_authority.as_deref(),
        Some("swapped-library")
    );
}

#[tokio::test]
async fn output_publication_is_monotonic_and_reload_keeps_host_scratch() {
    use super::{
        finish_reload_output, load_output_publication, publish_loaded_output, reconcile_output,
        LoadedOutput,
    };
    use bookclerk_control_plane::{replace_output, OutputReplace};

    let _dek = crate::auth::tests::process_dek_lock().await;
    let (store, session, mut config, _files) = enrolled().await;
    bookclerk_control_plane::overlay_core_documents(&mut config, &session);
    let state = control_plane_test_state(store.clone(), config);
    let stale = load_output_publication(&store).await.unwrap();
    assert_eq!(stale.document.revision, 1);

    let mut body = stale.document.body.clone();
    body.set("output.naming_profile", "classic").unwrap();
    let applied = replace_output(&store, &operator(), 1, &body, "output-pub-2")
        .await
        .unwrap();
    let OutputReplace::Applied(doc) = applied else {
        panic!("{applied:?}");
    };
    // Another host's write reaches this daemon through the reconciler.
    reconcile_output(&state).await.unwrap();
    assert!(
        !publish_loaded_output(&state, &stale, EventsPublish::Monotonic).await,
        "an older read must not publish"
    );
    let live = state.config.read().await.clone();
    assert_eq!(
        live.output.naming_profile,
        bookclerk_config::NamingProfile::Classic
    );
    assert_eq!(live.output_revision, Some(doc.revision));

    // Reload: the candidate's TOML values lose to the live revision, but
    // its host-local scratch directory is kept.
    let mut candidate = Config::default();
    candidate.output.in_progress = Some("/reloaded/scratch".into());
    candidate.output.naming_profile = bookclerk_config::NamingProfile::Audiobookshelf;
    finish_reload_output(&live, &mut candidate, &stale, false);
    assert_eq!(
        candidate.output.naming_profile,
        bookclerk_config::NamingProfile::Classic
    );
    assert_eq!(candidate.output_revision, live.output_revision);
    assert_eq!(
        candidate.output.in_progress.as_deref(),
        Some(std::path::Path::new("/reloaded/scratch"))
    );

    // A database swap installs the other library's document even at a
    // lower revision.
    let swapped = LoadedOutput {
        library_id: "swapped-library".into(),
        document: stale.document.clone(),
    };
    let from = candidate.clone();
    finish_reload_output(&from, &mut candidate, &swapped, true);
    assert_eq!(
        candidate.output.naming_profile,
        bookclerk_config::NamingProfile::Audiobookshelf
    );
    assert_eq!(candidate.output_revision, Some(1));
    assert_eq!(
        candidate.output_authority.as_deref(),
        Some("swapped-library")
    );
}

/// `[[settings]]` schema of the storefront manifest at `toml`.
fn manifest_schema(toml: &std::path::Path) -> bookclerk_plugin_abi::SettingsSchema {
    bookclerk_plugin_host::PluginManifest::parse(&std::fs::read_to_string(toml).unwrap())
        .unwrap()
        .settings_schema()
}

fn stage_audible_package(files_path: &std::path::Path, toml: &std::path::Path) -> String {
    stage_plugin_package(
        files_path,
        "audible",
        toml,
        "bookclerk-plugin-source-audible",
        "source",
        "audible",
        "outbound",
    )
}

fn stage_plugin_package(
    files_path: &std::path::Path,
    package_name: &str,
    toml: &std::path::Path,
    binary_name: &str,
    kind: &str,
    id: &str,
    network: &str,
) -> String {
    use std::path::PathBuf;

    let package_dir = files_path
        .join(bookclerk_plugin_host::AUTHORIZED_PACKAGE_DIR)
        .join(package_name);
    std::fs::create_dir_all(&package_dir).unwrap();
    let staging = files_path.join(format!("{package_name}-stage"));
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::copy(toml, staging.join("plugin.toml")).unwrap();
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("target"));
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let exe_name = format!("{binary_name}{}", std::env::consts::EXE_SUFFIX);
    let binary = target.join(profile).join(&exe_name);
    assert!(binary.is_file(), "missing {}", binary.display());
    if !std::env::consts::EXE_SUFFIX.is_empty() {
        let text = std::fs::read_to_string(staging.join("plugin.toml")).unwrap();
        std::fs::write(
            staging.join("plugin.toml"),
            text.replace(&format!("./{binary_name}"), &format!("./{exe_name}")),
        )
        .unwrap();
    }
    let staged_bin = staging.join(&exe_name);
    if std::fs::hard_link(&binary, &staged_bin).is_err() {
        std::fs::copy(&binary, &staged_bin).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&staged_bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&staged_bin, perms).unwrap();
    }
    let archive = package_dir.join("archive.tar.gz");
    let tar = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&staging)
        .args(["plugin.toml", exe_name.as_str()])
        .status()
        .expect("tar");
    assert!(tar.success());
    let archive = archive.canonicalize().unwrap();
    let manifest = serde_json::json!({
        "schema_version": 1,
        "api_version": 1,
        "kind": kind,
        "id": id,
        "sandbox": { "network": network },
        "artifacts": [{
            "target": bookclerk_plugin_host::host_bookclerk_target(),
            "url": url::Url::from_file_path(&archive).unwrap().to_string(),
            "archive_sha256": "ab".repeat(32),
            "executable": exe_name
        }]
    });
    std::fs::write(
        package_dir.join("package.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let packages =
        bookclerk_plugin_host::load_authorized_local_packages(files_path).expect("packages");
    let needle = format!("{package_name}/archive.tar.gz");
    let encoded = format!("{package_name}%2Farchive.tar.gz");
    packages
        .keys()
        .find(|key| {
            // A Windows archive path names the package with `\`.
            let key = key.replace('\\', "/").replace("%5C", "%2F");
            key.contains(&needle) || key.contains(&encoded)
        })
        .cloned()
        .unwrap_or_else(|| panic!("package key for {package_name} missing from {packages:?}"))
}

#[tokio::test]
async fn daemon_reconcile_registers_a_job_trigger_storage_plugin_as_a_destination() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use bookclerk_config::Isolation;
    use bookclerk_control_plane::{
        bootstrap_control_plane, create_plugin_instance, ensure_plugin_deployment,
        import_instance_config_if_absent, load_observation, ConfigActor, DeploymentStatus,
        DesiredState, PluginInstanceConfigV1, SettingValue,
    };

    let files = tempfile::tempdir().expect("files");
    let files_path = files.path();
    std::fs::write(files_path.join("config.toml"), "").unwrap();
    // `local` declares `[triggers] jobs = ["stream_copy"]` beside its
    // `storage` entrypoint; that must not route it to the integration
    // registry, where `run_plugin_copy` and acquire can't reach it.
    let toml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/platform/destination-local/plugin.toml");
    let plugin_key = stage_plugin_package(
        files_path,
        "local",
        &toml,
        "bookclerk-plugin-destination-local",
        "output",
        "local",
        "deny",
    );

    let db = bookclerk_plugin_database_sqlite::open(&files_path.join("library.db"))
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = bookclerk_library::LibraryStore::from_connection(db);
    let scratch = files_path.join("cache");
    let session = bootstrap_control_plane(
        &store,
        files_path,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap");
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, &plugin_key, "")
        .await
        .expect("instance");
    let mut settings = BTreeMap::new();
    settings.insert(
        "root".into(),
        SettingValue::String(files_path.join("out").display().to_string()),
    );
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &manifest_schema(&toml),
        &PluginInstanceConfigV1 {
            settings,
            secret_refs: Vec::new(),
        },
        "import-daemon-local",
    )
    .await
    .expect("import");
    let toml_text = std::fs::read_to_string(&toml).unwrap();
    let manifest = bookclerk_plugin_host::PluginManifest::parse(&toml_text).unwrap();
    assert!(manifest.runs_jobs());
    let mut grant = bookclerk_plugin_host::consent_request_alias(&manifest);
    grant.plugin_key = plugin_key;
    let mut grants = bookclerk_plugin_host::PluginGrantStore::default();
    grants.upsert(grant);
    grants.save(files_path).unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .expect("deployment");

    let mut config = Config::load(
        Some(files_path.to_path_buf()),
        Some(files_path.join("config.toml")),
    )
    .unwrap();
    config.plugins.isolation = Isolation::Off;
    let state = control_plane_test_state(store.clone(), config);
    super::reconcile_deployments(&state)
        .await
        .expect("daemon reconcile");

    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .expect("observation");
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    state
        .destinations
        .read()
        .await
        .require_plugin_session("local", bookclerk_plugin_host::OPERATOR_ACCOUNT)
        .expect("the storage guest is registered as a destination");
    assert!(
        state.integrations.read().await.all().is_empty(),
        "a storage guest with job triggers is not an integration"
    );
}

/// Installs the real native echo guest under a new manifest and grant.
async fn install_echo_consumer(
    files: &std::path::Path,
    store: &bookclerk_library::LibraryStore,
    node_id: &str,
    version: &str,
    event: &str,
) -> bookclerk_plugin_host::InstalledVersion {
    let mut manifest = include_str!("../../../../../examples/plugins-echo-native-rust/plugin.toml")
        .parse::<toml::Table>()
        .unwrap();
    manifest.insert("version".into(), version.into());
    let mut consumer = toml::Table::new();
    consumer.insert("type".into(), event.into());
    consumer.insert("schema_versions".into(), toml::Value::Array(vec![1.into()]));
    manifest["events"]["consumers"]
        .as_array_mut()
        .unwrap()
        .push(consumer.into());
    let manifest = toml::to_string(&manifest).unwrap();
    let path = files.join(format!("echo-{version}.toml"));
    std::fs::write(&path, manifest).unwrap();
    let key = stage_plugin_package(
        files,
        &format!("echo-{version}"),
        &path,
        "bookclerk-plugin-echo-native-rust",
        "integration",
        "echo_native_rust",
        "deny",
    );
    let packages = bookclerk_plugin_host::load_authorized_local_packages(files).unwrap();
    let package = packages.get(&key).unwrap();
    let coordinate = bookclerk_plugin_catalog::Installer::local_archive_coordinate(
        &package.archive,
        &package.manifest,
    );
    bookclerk_plugin_host::install_version(
        store,
        &bookclerk_control_plane::ConfigActor::Operator { id: "test".into() },
        files,
        node_id,
        bookclerk_plugin_host::InstallRequest {
            package: package.manifest.clone(),
            coordinate,
            archive: Some(package.archive.clone()),
            target: None,
            offline: true,
            activate: true,
            approve: true,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn installed_upgrade_registers_new_events_before_replacing_the_guest() {
    use bookclerk_control_plane::{
        ensure_plugin_deployment, load_observation, undeploy_instance, ConfigActor,
        DeploymentStatus, DesiredState,
    };
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) =
        crate::node_api::tests::test_state_with(&files, "[plugins]\nisolation = \"off\"\n").await;
    let node = bookclerk_control_plane::load_or_create_node_identity(files.path())
        .unwrap()
        .node_id;
    let old = install_echo_consumer(files.path(), &store, &node, "0.1.0", "echo_old").await;
    let instance = &old.instance.id;
    let actor = ConfigActor::Operator { id: "test".into() };
    let deployment =
        ensure_plugin_deployment(&store, &actor, instance, &node, DesiredState::Present)
            .await
            .unwrap();

    let registered_guest = || async {
        state
            .integrations
            .read()
            .await
            .get(instance.as_str())
            .expect("registered integration")
    };
    let events = |guest: &dyn bookclerk_integrations::Integration| {
        guest
            .event_subscriptions()
            .into_iter()
            .map(|s| s.event_type)
            .collect::<Vec<_>>()
    };
    let catalog_events = || async {
        let row = store
            .list_live_event_subscribers()
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.plugin_id == instance.as_str() && row.enabled)
            .unwrap();
        row.subscriptions
            .into_iter()
            .filter(|s| s.queue.is_empty())
            .map(|s| s.event_type)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let expected = |extra: &str| {
        ["book_acquired".to_owned(), extra.to_owned()]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
    };

    super::reconcile_deployments(&state).await.unwrap();
    let observation = load_observation(&store, &deployment.deployment_id, &node)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        observation.status,
        DeploymentStatus::Healthy,
        "{}",
        observation.detail
    );
    crate::event_worker::upsert_event_subscriber_catalog(&state).await;
    assert_eq!(catalog_events().await, expected("echo_old"));
    let old_guest = registered_guest().await;

    let new = install_echo_consumer(files.path(), &store, &node, "0.2.0", "echo_new").await;
    assert_eq!(new.instance.id, *instance);
    assert!(new.active);
    let config = state.config.read().await.clone();
    assert!(
        !bookclerk_plugin_host::discover_plugins(&config)
            .unwrap()
            .iter()
            .any(|p| p.manifest.id == "echo_native_rust"),
        "this node runs the installed digest only"
    );

    // Deliver the install wake to registration first, while v1 is still serving.
    assert_eq!(events(old_guest.as_ref()), ["book_acquired", "echo_old"]);
    crate::event_worker::upsert_event_subscriber_catalog(&state).await;
    let inherited = catalog_events().await;
    assert_eq!(inherited.into_iter().collect::<Vec<_>>(), ["book_acquired"]);

    // The inherited grant admits only the shared event. Approving v2
    // admits its new consumer while the v1 process is still registered.
    // A scope refused with it stays refused until an approval starts afresh.
    let approve = |refuse: &str, reset: bool| {
        crate::plugin_installs::approve_plugin_version(
            axum::extract::State(state.clone()),
            axum::extract::Path((new.version.plugin_key.clone(), new.version.version.clone())),
            Some(axum::Json(Some(
                crate::plugin_installs::PluginVersionApproval {
                    refuse_scopes: refuse
                        .split_whitespace()
                        .map(|s| s.parse().unwrap())
                        .collect(),
                    reset,
                },
            ))),
        )
    };
    for refuse in ["plugins.echo_new:read", ""] {
        let _approval = approve(refuse, false).await.unwrap();
        crate::event_worker::upsert_event_subscriber_catalog(&state).await;
        let left = catalog_events().await;
        assert_eq!(left.into_iter().collect::<Vec<_>>(), ["book_acquired"]);
    }
    assert!(approve("activity.reviews:read", false).await.is_err());
    let _approval = approve("", true).await.unwrap();
    crate::event_worker::upsert_event_subscriber_catalog(&state).await;
    assert_eq!(catalog_events().await, expected("echo_new"));
    assert!(std::sync::Arc::ptr_eq(
        &registered_guest().await,
        &old_guest
    ));

    super::reconcile_deployments(&state).await.unwrap();
    let new_guest = registered_guest().await;
    assert!(!std::sync::Arc::ptr_eq(&old_guest, &new_guest));
    assert_eq!(events(new_guest.as_ref()), ["book_acquired", "echo_new"]);
    assert_eq!(catalog_events().await, expected("echo_new"));

    undeploy_instance(&store, &actor, instance).await.unwrap();
    super::reconcile_deployments(&state).await.unwrap();
    assert!(state
        .integrations
        .read()
        .await
        .get(instance.as_str())
        .is_none());
}

#[tokio::test]
async fn daemon_reconcile_installs_and_runs_a_local_archive() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use bookclerk_config::Isolation;
    use bookclerk_control_plane::{
        bootstrap_control_plane, create_plugin_instance, ensure_plugin_deployment,
        import_instance_config_if_absent, load_deployment, load_observation, ConfigActor,
        DeploymentStatus, DesiredState, PluginInstanceConfigV1, SettingValue,
    };

    let files = tempfile::tempdir().expect("files");
    let files_path = files.path();
    std::fs::write(files_path.join("config.toml"), "").unwrap();
    let toml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/optional/source-audible/plugin.toml");
    let plugin_key = stage_audible_package(files_path, &toml);
    let plugin_key_for_lookup = plugin_key.clone();

    let db = bookclerk_plugin_database_sqlite::open(&files_path.join("library.db"))
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = bookclerk_library::LibraryStore::from_connection(db);
    let scratch = files_path.join("cache");
    let session = bootstrap_control_plane(
        &store,
        files_path,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap");
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, &plugin_key, "")
        .await
        .expect("instance");
    let mut settings = BTreeMap::new();
    settings.insert("bitrate".into(), SettingValue::String("normal".into()));
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &manifest_schema(&toml),
        &PluginInstanceConfigV1 {
            settings,
            secret_refs: Vec::new(),
        },
        "import-daemon-audible",
    )
    .await
    .expect("import");
    let toml_text = std::fs::read_to_string(&toml).unwrap();
    let manifest = bookclerk_plugin_host::PluginManifest::parse(&toml_text).unwrap();
    let mut grant = bookclerk_plugin_host::consent_request_alias(&manifest);
    grant.plugin_key = plugin_key;
    let mut grants = bookclerk_plugin_host::PluginGrantStore::default();
    grants.upsert(grant);
    grants.save(files_path).unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .expect("deployment");

    let mut config = Config::load(
        Some(files_path.to_path_buf()),
        Some(files_path.join("config.toml")),
    )
    .unwrap();
    config.plugins.isolation = Isolation::Off;
    let state = control_plane_test_state(store.clone(), config);
    super::reconcile_deployments(&state)
        .await
        .expect("daemon reconcile");

    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .expect("observation");
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    let desired = load_deployment(&store, &deployment.deployment_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(desired.desired, DesiredState::Present);
    // The operator package became the active library release; the node
    // runs it from the digest cache and wrote no receipt or ledger row.
    let release = bookclerk_control_plane::load_active_version(&store, &instance.plugin_key)
        .await
        .unwrap()
        .expect("active release");
    let artifact = bookclerk_plugin_host::host_artifact(&release).unwrap();
    assert!(
        artifact.url.starts_with("file://"),
        "a guest binary over the blob cap is referenced in place: {}",
        artifact.url
    );
    assert!(
        bookclerk_plugin_host::version_cache_path(files_path, &artifact.payload_root_sha256)
            .unwrap()
            .join("plugin.toml")
            .is_file()
    );
    for entry in std::fs::read_dir(files_path.join("plugins")).unwrap() {
        let path = entry.unwrap().path();
        assert!(
            !path.join("receipt.json").is_file(),
            "no host-local install was committed at {}",
            path.display()
        );
    }
    assert!(!files_path.join("install-ledger.json").exists());

    let runtime = state.deployment_runtime();
    let instance_id = instance.id.as_str();
    let first_pid = runtime.tracked_guest_pid(instance_id).expect("guest pid");
    super::reconcile_deployments(&state)
        .await
        .expect("second tick");
    assert_eq!(runtime.tracked_guest_pid(instance_id), Some(first_pid));
    assert!(
        bookclerk_plugin_host::DeploymentRuntime::guest_still_running(
            runtime.as_ref(),
            instance_id
        )
        .await
    );
    let job_registry = crate::registry::registry_for_job(&state).await;
    let found = job_registry.get(instance_id).expect("instance address");
    assert_eq!(found.plugin_instance_id(), Some(instance_id));
    assert_eq!(found.guest_pid(), Some(first_pid));
    assert!(job_registry.get(&plugin_key_for_lookup).is_some());

    // The storefront runs on demand: killing its guest leaves the
    // deployment in place, and the next call starts a replacement.
    kill_pid(first_pid);
    let proxy = runtime
        .on_demand(instance_id)
        .expect("storefront runs on demand");
    let mut dead = false;
    for _ in 0..50 {
        if !proxy.is_awake() {
            dead = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(dead, "killed guest still looks alive");
    super::reconcile_deployments(&state)
        .await
        .expect("replacement tick");
    assert_eq!(proxy.wakes(), 0, "reconcile leaves the guest asleep");
    let scope = state
        .library_snapshot()
        .await
        .scope(found.plugin_key(), found.id());
    // No account exists, so the call fails after the wake.
    let _ = found.revoke_credentials(&scope, "no-such-account").await;
    assert_eq!(proxy.wakes(), 1);
    let second_pid = runtime
        .tracked_guest_pid(instance_id)
        .expect("replacement pid");
    assert_ne!(first_pid, second_pid);
    assert!(
        bookclerk_plugin_host::DeploymentRuntime::guest_still_running(
            runtime.as_ref(),
            instance_id
        )
        .await
    );
    kill_pid(second_pid);
}

#[tokio::test]
async fn daemon_job_lookup_reaches_both_instances_of_one_key() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use bookclerk_config::Isolation;
    use bookclerk_control_plane::{
        bootstrap_control_plane, create_plugin_instance, ensure_plugin_deployment,
        import_instance_config_if_absent, load_observation, ConfigActor, DeploymentStatus,
        DesiredState, PluginInstanceConfigV1, SettingValue,
    };

    let files = tempfile::tempdir().expect("files");
    let files_path = files.path();
    std::fs::write(files_path.join("config.toml"), "").unwrap();
    let toml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/optional/source-audible/plugin.toml");
    let plugin_key = stage_audible_package(files_path, &toml);

    let db = bookclerk_plugin_database_sqlite::open(&files_path.join("library.db"))
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = bookclerk_library::LibraryStore::from_connection(db);
    let scratch = files_path.join("cache");
    let session = bootstrap_control_plane(
        &store,
        files_path,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap");
    let actor = ConfigActor::Bootstrap;
    let first = create_plugin_instance(&store, &actor, &plugin_key, "")
        .await
        .expect("first instance");
    let second = create_plugin_instance(&store, &actor, &plugin_key, "")
        .await
        .expect("second instance");
    assert_ne!(first.id, second.id);
    let mut deployment_ids = Vec::new();
    for (instance, bitrate, operation) in [
        (&first, "high", "import-alpha"),
        (&second, "normal", "import-beta"),
    ] {
        let mut settings = BTreeMap::new();
        settings.insert("bitrate".into(), SettingValue::String(bitrate.into()));
        import_instance_config_if_absent(
            &store,
            &actor,
            &instance.id,
            &manifest_schema(&toml),
            &PluginInstanceConfigV1 {
                settings,
                secret_refs: Vec::new(),
            },
            operation,
        )
        .await
        .expect("import");
        let deployment = ensure_plugin_deployment(
            &store,
            &actor,
            &instance.id,
            &session.node.node_id,
            DesiredState::Present,
        )
        .await
        .expect("deployment");
        deployment_ids.push(deployment.deployment_id);
    }
    let toml_text = std::fs::read_to_string(&toml).unwrap();
    let manifest = bookclerk_plugin_host::PluginManifest::parse(&toml_text).unwrap();
    let mut grant = bookclerk_plugin_host::consent_request_alias(&manifest);
    grant.plugin_key = plugin_key.clone();
    let mut grants = bookclerk_plugin_host::PluginGrantStore::default();
    grants.upsert(grant);
    grants.save(files_path).unwrap();

    let mut config = Config::load(
        Some(files_path.to_path_buf()),
        Some(files_path.join("config.toml")),
    )
    .unwrap();
    config.plugins.isolation = Isolation::Off;
    let state = control_plane_test_state(store.clone(), config);
    super::reconcile_deployments(&state)
        .await
        .expect("daemon reconcile");
    for deployment_id in &deployment_ids {
        let obs = load_observation(&store, deployment_id, &session.node.node_id)
            .await
            .unwrap()
            .expect("observation");
        assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    }

    let runtime = state.deployment_runtime();
    let registry = crate::registry::registry_for_job(&state).await;
    for (instance, bitrate) in [(&first, "high"), (&second, "normal")] {
        let id = instance.id.as_str();
        let source = registry.get(id).expect("job lookup");
        assert_eq!(source.plugin_instance_id(), Some(id));
        assert_eq!(source.guest_pid(), runtime.tracked_guest_pid(id));
        let opened = runtime.opened_config_json(id).expect("opened config");
        assert_eq!(opened["bitrate"], bitrate);
    }
    let routed = registry
        .get(&plugin_key)
        .expect("a bare plugin key routes to the default instance");
    assert_eq!(routed.plugin_instance_id(), Some(first.id.as_str()));
    assert_eq!(
        registry
            .get("audible")
            .expect("alias routes")
            .plugin_instance_id(),
        Some(first.id.as_str())
    );
    let pinned = registry
        .route(&plugin_key, Some(second.id.as_str()))
        .expect("a job pin selects the other instance");
    assert_eq!(pinned.plugin_instance_id(), Some(second.id.as_str()));
    let unknown = registry
        .require_routed(&plugin_key, Some("not-an-instance"))
        .err()
        .expect("an unknown pin does not fall back")
        .to_string();
    assert!(unknown.contains("not a registered instance"), "{unknown}");

    for instance in [&first, &second] {
        if let Some(pid) = runtime.tracked_guest_pid(instance.id.as_str()) {
            kill_pid(pid);
        }
    }
}

#[tokio::test]
async fn daemon_reload_keeps_deployed_sessions() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use std::path::PathBuf;

    use bookclerk_config::Isolation;
    use bookclerk_control_plane::{
        bootstrap_control_plane, create_plugin_instance, ensure_plugin_deployment,
        import_instance_config_if_absent, load_observation, ConfigActor, DeploymentStatus,
        DesiredState, PluginInstanceConfigV1, SettingValue,
    };

    let files = tempfile::tempdir().expect("files");
    let files_path = files.path();
    std::fs::write(
        files_path.join("config.toml"),
        "[plugins]\nisolation = \"off\"\n\n[daemon.auth]\nenabled = false\n",
    )
    .unwrap();
    let toml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/optional/source-audible/plugin.toml");
    let plugin_key = stage_audible_package(files_path, &toml);

    let db = bookclerk_plugin_database_sqlite::open(&files_path.join("library.db"))
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = bookclerk_library::LibraryStore::from_connection(db);
    let scratch = files_path.join("cache");
    let session = bootstrap_control_plane(
        &store,
        files_path,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap");
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, &plugin_key, "")
        .await
        .expect("instance");
    let mut settings = std::collections::BTreeMap::new();
    settings.insert("bitrate".into(), SettingValue::String("normal".into()));
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &manifest_schema(&toml),
        &PluginInstanceConfigV1 {
            settings,
            secret_refs: Vec::new(),
        },
        "import-reload-audible",
    )
    .await
    .expect("import");
    let manifest =
        bookclerk_plugin_host::PluginManifest::parse(&std::fs::read_to_string(&toml).unwrap())
            .unwrap();
    let mut grant = bookclerk_plugin_host::consent_request_alias(&manifest);
    grant.plugin_key = plugin_key.clone();
    let mut grants = bookclerk_plugin_host::PluginGrantStore::default();
    grants.upsert(grant);
    grants.save(files_path).unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .expect("deployment");

    let config = Config::load(
        Some(files_path.to_path_buf()),
        Some(files_path.join("config.toml")),
    )
    .unwrap();
    assert_eq!(config.plugins.isolation, Isolation::Off);
    let state = control_plane_test_state(store.clone(), config);
    super::reconcile_deployments(&state)
        .await
        .expect("daemon reconcile");
    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .expect("observation");
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);

    let runtime = state.deployment_runtime();
    let instance_id = instance.id.as_str();
    let pid = runtime.tracked_guest_pid(instance_id).expect("guest pid");

    // Reload re-enrolls local plugins and runs a reconcile pass; the
    // healthy guest the reconciler owns is neither stopped nor respawned.
    crate::api::reload_daemon_config(&state)
        .await
        .expect("reload");
    assert_eq!(runtime.tracked_guest_pid(instance_id), Some(pid));
    let after = crate::registry::registry_for_job(&state).await;
    let by_instance = after.get(instance_id).expect("job lookup after reload");
    assert_eq!(by_instance.guest_pid(), Some(pid));
    let by_key = after
        .get(&plugin_key)
        .expect("plugin key routes after reload");
    assert_eq!(by_key.plugin_instance_id(), Some(instance_id));
    assert!(
        bookclerk_plugin_host::DeploymentRuntime::guest_still_running(
            runtime.as_ref(),
            instance_id
        )
        .await
    );

    // Re-enrollment adopted the existing instance rather than minting one.
    let instances =
        crate::config_authority::list_plugin_instance_views(&store, &session.node.node_id)
            .await
            .expect("instance views");
    let ours: Vec<_> = instances
        .iter()
        .filter(|view| view.plugin_key == plugin_key)
        .collect();
    assert_eq!(ours.len(), 1, "{instances:?}");
    assert!(ours[0].is_default);
    assert_eq!(ours[0].alias, "audible");
    assert!(ours[0].schema.iter().any(|spec| spec.key == "bitrate"));
    let local = ours[0]
        .deployments
        .iter()
        .find(|row| row.node_id == session.node.node_id)
        .expect("this node's deployment");
    assert_eq!(local.status.as_deref(), Some("healthy"));

    crate::api::reload_daemon_config(&state)
        .await
        .expect("second reload");
    assert_eq!(runtime.tracked_guest_pid(instance_id), Some(pid));

    kill_pid(pid);
}
