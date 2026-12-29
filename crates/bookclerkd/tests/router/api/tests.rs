#[test]
fn request_outcomes_split_slowness_from_faults() {
    use axum::http::StatusCode;
    let ok = StatusCode::OK;
    let quiet = RequestOutcome {
        server_error: false,
        slow: false,
        noted: false,
    };
    assert_eq!(RequestOutcome::classify(ok, 10, true), quiet);
    assert_eq!(
        RequestOutcome::classify(ok, NOTED_MS, true),
        RequestOutcome {
            noted: true,
            ..quiet
        }
    );
    assert_eq!(
        RequestOutcome::classify(ok, SLOW_ROUTED_MS, true),
        RequestOutcome {
            slow: true,
            ..quiet
        }
    );
    assert_eq!(
        RequestOutcome::classify(StatusCode::NOT_MODIFIED, 2_900, false),
        RequestOutcome {
            noted: true,
            ..quiet
        },
        "a static file gets the higher threshold"
    );
    assert_eq!(
        RequestOutcome::classify(ok, SLOW_UNROUTED_MS, false),
        RequestOutcome {
            slow: true,
            ..quiet
        }
    );
    assert_eq!(
        RequestOutcome::classify(StatusCode::BAD_GATEWAY, 5, true),
        RequestOutcome {
            server_error: true,
            ..quiet
        }
    );
}

/// A clerk waits longer than the library's client does, and the library
/// answers before that client gives up (30 s).
#[test]
fn clerk_store_routes_outlast_the_library_call() {
    use bookclerk_node_proto::{CLERK_STORE_PASSWORD_PATH, CLERK_STORE_SIGN_IN_PATH};
    let client = std::time::Duration::from_secs(30);
    for path in ["", "/sign-in", "/password"] {
        let path = format!("/api/config/clerk/stores{path}");
        assert!(super::api_timeout_for_path(&path) > client, "{path}");
    }
    for path in [CLERK_STORE_SIGN_IN_PATH, CLERK_STORE_PASSWORD_PATH] {
        let budget = super::api_timeout_for_path(path);
        assert!(budget < client, "{path}");
        assert!(budget > std::time::Duration::from_secs(8), "{path}");
    }
}

/// A portal sign-in that takes too long is answered as a fault, not cut off:
/// one cut off stays counted as refused.
#[test]
fn portal_sign_ins_end_before_their_api_deadline() {
    assert!(
        super::api_timeout_for_path("/api/portal/redeem")
            > bookclerk_integrations::CLAIM_REDEEM_TIMEOUT
    );
    let wait = bookclerk_integrations::INTEGRATION_SIGN_IN_TIMEOUT;
    let budget = super::api_timeout_for_path("/api/portal/login/integration");
    assert!(budget >= wait + std::time::Duration::from_secs(8));
}

/// A sign-in whose caller hangs up is still finished, so its attempt is
/// settled; any other request stops with its caller.
#[tokio::test(start_paused = true)]
async fn a_dropped_sign_in_still_finishes() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tower::ServiceExt as _;

    for (path, finishes) in [
        ("/api/auth/password", true),
        ("/api/auth/passkeys/login/begin", true),
        ("/api/portal/redeem", true),
        ("/api/auth/recovery-codes", false),
        ("/api/library/scan", false),
    ] {
        let finished = Arc::new(AtomicBool::new(false));
        let done = finished.clone();
        let app = axum::Router::new()
            .fallback(move || async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                done.store(true, Ordering::SeqCst);
            })
            .layer(axum::middleware::from_fn(super::finish_sign_ins));
        let request = axum::http::Request::post(path)
            .body(axum::body::Body::empty())
            .expect("request");
        let dropped = tokio::time::timeout(Duration::from_secs(1), app.oneshot(request)).await;
        assert!(dropped.is_err(), "{path}");
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert_eq!(finished.load(Ordering::SeqCst), finishes, "{path}");
    }
}

/// A sign-in whose body never ends stops with its caller, before its
/// handler runs, and one that is too long is refused.
#[tokio::test(start_paused = true)]
async fn a_sign_in_body_is_read_before_it_outlives_its_caller() {
    use std::time::Duration;
    use tower::ServiceExt as _;

    /// Tells when it is dropped, by closing the channel.
    type Held = tokio::sync::oneshot::Sender<()>;

    let app = || {
        axum::Router::new()
            .fallback(|_: axum::body::Bytes| async {})
            .layer(axum::middleware::from_fn(super::finish_sign_ins))
    };
    let send = |body| {
        let request = axum::http::Request::post("/api/auth/password")
            .body(body)
            .expect("request");
        app().oneshot(request)
    };

    let (held, gone): (Held, _) = tokio::sync::oneshot::channel();
    let stalled = futures::stream::once(async move {
        let _held = held;
        std::future::pending::<Result<Vec<u8>, std::io::Error>>().await
    });
    let sent = send(axum::body::Body::from_stream(stalled));
    let dropped = tokio::time::timeout(Duration::from_secs(1), sent).await;
    assert!(dropped.is_err());
    let gone = tokio::time::timeout(Duration::from_secs(1), gone).await;
    assert!(gone.is_ok(), "the stalled body is still held");

    let long = send(axum::body::Body::from(vec![b' '; 2 * 1024 * 1024 + 1])).await;
    let status = long.expect("answer").status();
    assert_eq!(status, axum::http::StatusCode::PAYLOAD_TOO_LARGE);
    let broken = futures::stream::once(async {
        Err::<Vec<u8>, _>(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
    });
    let broken = send(axum::body::Body::from_stream(broken)).await;
    let status = broken.expect("answer").status();
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
}

/// Sample routes outlast the media worker's own limit, and the
/// title-sample lookup outlasts its store calls.
#[test]
fn sample_routes_outlast_their_work() {
    for path in ["/api/samples/abc.def", "/api/library/editions/e-1/sample"] {
        assert!(super::api_timeout_for_path(path) > bookclerk_media::SAMPLE_TIMEOUT);
    }
    assert_eq!(
        super::api_timeout_for_path("/api/library/editions/e-1/cover"),
        std::time::Duration::from_secs(8)
    );
    assert!(
        super::api_timeout_for_path("/api/discover/title-sample")
            > std::time::Duration::from_secs(10)
    );
}

/// Observability reads outlast the fan-out to the other nodes, so a
/// silent one leaves a partial answer rather than a timeout.
#[test]
fn observability_routes_outlast_the_fan_out() {
    let fan_out = crate::observability_fanout::FAN_OUT_DEADLINE;
    let query = super::api_timeout_for_path("/api/observability/query");
    let trace =
        super::api_timeout_for_path(&format!("/api/observability/traces/{}", "a".repeat(32)));
    // A refused handoff costs a second store call, and a trace queries
    // spans and then logs.
    let store_call = std::time::Duration::from_secs(30);
    assert!(query > fan_out + 2 * store_call);
    assert!(trace > fan_out + 4 * store_call);
    // The handlers end first, so their own answer goes out.
    assert!(query > bookclerkd_core::route_budgets::QUERY_HANDLER_DEADLINE);
    assert!(trace > bookclerkd_core::route_budgets::TRACE_HANDLER_DEADLINE);
    assert_eq!(
        super::api_timeout_for_path("/api/observability/traces/a/b"),
        std::time::Duration::from_secs(8)
    );
}

use super::{
    allowed_setting_key, apply_database_enable_updates, build_approved_grant,
    build_database_settings_group, current_settings_snapshot, database_backends_requiring_grant,
    normalize_disabled_shelves, normalize_setting_value, settings_authority,
    stamp_settings_occupancy, validate_daemon_listen, validate_daemon_listen_against_auth,
    InviteLinkError, PluginGrantOverride, RequestOutcome, SettingsAuthority, NOTED_MS,
    SLOW_ROUTED_MS, SLOW_UNROUTED_MS,
};
use bookclerk_config::{Config, ListenAddrs};

/// Only a streamed file PUT runs without the API deadline; the
/// commit and every other upload request keep it.
#[test]
fn only_streamed_upload_puts_skip_the_api_deadline() {
    use super::is_streamed_upload;
    use axum::http::Method;
    assert!(is_streamed_upload(
        &Method::PUT,
        "/api/node/v1/uploads/u-1/files/0"
    ));
    assert!(!is_streamed_upload(
        &Method::POST,
        "/api/node/v1/uploads/u-1/commit"
    ));
    assert!(!is_streamed_upload(
        &Method::PUT,
        "/api/node/v1/uploads/u-1/commit"
    ));
    assert!(!is_streamed_upload(
        &Method::POST,
        "/api/node/v1/uploads/u-1/files/0"
    ));
    assert!(!is_streamed_upload(&Method::PUT, "/api/library/upload"));
}

/// An acquire whose `local` outputs share no node is a 409 `unroutable`
/// refusal, not a 500; other admission failures keep their codes.
#[tokio::test]
async fn unroutable_acquire_is_conflict_not_internal_error() {
    use axum::http::StatusCode;
    use bookclerk_control_plane::{
        create_plugin_instance, ensure_plugin_deployment, resolve_job_requirements, ConfigActor,
        DesiredState,
    };
    use bookclerk_library::{JobKind, JobPayload, LibraryStore};

    const LOCAL: &str = "platform:bookclerk/bookclerk-plugin-destination-local";
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    );
    let operator = ConfigActor::Operator {
        id: "operator".into(),
    };
    for (name, node) in [("", "node-a"), ("second", "node-b")] {
        let instance = create_plugin_instance(&store, &operator, LOCAL, name)
            .await
            .unwrap();
        ensure_plugin_deployment(
            &store,
            &ConfigActor::Bootstrap,
            &instance.id,
            node,
            DesiredState::Present,
        )
        .await
        .unwrap();
    }
    let bound = std::collections::BTreeSet::from([LOCAL.to_string()]);
    let err = resolve_job_requirements(&store, JobKind::Acquire, &JobPayload::default(), &bound)
        .await
        .expect_err("no node runs both outputs");

    let response = super::enqueue_error_response(crate::jobs::requirements_error(err));
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"], "unroutable", "{body}");
    assert_eq!(body["ok"], false, "{body}");

    let other = super::enqueue_error_response(crate::jobs::requirements_error(
        bookclerk_library::LibraryError::Invalid("bad row".into()),
    ));
    assert_eq!(other.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[test]
fn invite_link_error_classifies_missing_invalid_expired_redeemed() {
    use chrono::{Duration, Utc};

    use super::invite_link_error;
    use bookclerk_library::ClaimTicketRecord;

    let now = Utc::now();
    let live = ClaimTicketRecord {
        id: 1,
        token_hash: "x".into(),
        identity_id: Some(1),
        expires_at: now + Duration::hours(1),
        redeemed_at: None,
        created_by: "test".into(),
        created_at: now,
        emailed_to: None,
    };
    assert_eq!(
        invite_link_error(None, None, now),
        Some(InviteLinkError::MissingTicket)
    );
    assert_eq!(
        invite_link_error(Some("  "), None, now),
        Some(InviteLinkError::MissingTicket)
    );
    assert_eq!(
        invite_link_error(Some("nope"), None, now),
        Some(InviteLinkError::Invalid)
    );
    assert_eq!(invite_link_error(Some("ok"), Some(&live), now), None);
    let expired = ClaimTicketRecord {
        expires_at: now - Duration::minutes(1),
        ..live.clone()
    };
    assert_eq!(
        invite_link_error(Some("ok"), Some(&expired), now),
        Some(InviteLinkError::Expired)
    );
    let redeemed = ClaimTicketRecord {
        redeemed_at: Some(now),
        ..live
    };
    assert_eq!(
        invite_link_error(Some("ok"), Some(&redeemed), now),
        Some(InviteLinkError::AlreadyRedeemed)
    );
}

#[test]
fn settings_allowlist_accepts_expected_keys() {
    assert!(allowed_setting_key("daemon.listen"));
    assert!(allowed_setting_key("daemon.auth.enabled"));
    assert!(allowed_setting_key("library.auto_acquire"));
    assert!(allowed_setting_key("library.scan_interval_minutes"));
    assert!(allowed_setting_key("jobs.max_pending"));
    assert!(allowed_setting_key("jobs.concurrency.network"));
    assert!(allowed_setting_key("events.retention_days"));
    assert!(allowed_setting_key("events.dead_letter_retention_days"));
    assert!(allowed_setting_key("events.concurrency"));
    assert!(
        !allowed_setting_key("sources.audible.region"),
        "plugin settings are edited on the plugin instance, not in config.toml"
    );
    assert!(!allowed_setting_key("sources.audible.enabled"));
    assert!(!allowed_setting_key("integrations.audiobookshelf.enabled"));
    assert!(!allowed_setting_key("output.s3.bucket"));
    assert!(allowed_setting_key("database.plugin"));
    assert!(allowed_setting_key("database.sqlite.path"));
    assert!(!allowed_setting_key("database.sqlite.path.extra"));
    assert!(allowed_setting_key("database.sqlite.enabled"));
    assert!(!allowed_setting_key("database"));
    assert!(!allowed_setting_key("database..enabled"));
    assert!(allowed_setting_key("plugins.isolation"));
    assert!(allowed_setting_key("media.isolation"));
    assert!(allowed_setting_key("plugins.jail.memory_mib"));
    assert!(allowed_setting_key("plugins.jail.cpu_cores"));
    assert!(allowed_setting_key("plugins.jail.cpu_rate_percent"));
    assert!(allowed_setting_key("plugins.jail.extra_processes"));
    assert!(!allowed_setting_key("plugins.jail"));
}

#[test]
fn event_queue_status_json_uses_snake_case() {
    let json = serde_json::to_value(super::EventQueueStatus {
        pending: 1,
        running: 2,
        suspended: 3,
        dead_letter: 4,
        acked: 5,
        oldest_pending_age_secs: Some(9),
        retries_total: 6,
        suspensions_total: 7,
        dead_letters_total: 8,
        dispatch_latency_ms_avg: Some(10),
        handler_latency_ms_avg: Some(11),
    })
    .unwrap();
    assert_eq!(json["pending"], 1);
    assert_eq!(json["running"], 2);
    assert_eq!(json["suspended"], 3);
    assert_eq!(json["dead_letter"], 4);
    assert_eq!(json["acked"], 5);
    assert_eq!(json["oldest_pending_age_secs"], 9);
    assert_eq!(json["retries_total"], 6);
    assert_eq!(json["suspensions_total"], 7);
    assert_eq!(json["dead_letters_total"], 8);
    assert_eq!(json["dispatch_latency_ms_avg"], 10);
    assert_eq!(json["handler_latency_ms_avg"], 11);
}

#[test]
fn settings_snapshot_includes_event_retention_keys() {
    let cfg = Config::default();
    let snapshot = current_settings_snapshot(&cfg);
    assert_eq!(
        snapshot.get("events.retention_days").map(String::as_str),
        Some("7")
    );
    assert_eq!(
        snapshot
            .get("events.dead_letter_retention_days")
            .map(String::as_str),
        Some("30")
    );
    assert_eq!(
        snapshot.get("events.concurrency").map(String::as_str),
        Some("1")
    );
}

#[test]
fn settings_snapshot_includes_confinement_keys() {
    let mut cfg = Config::default();
    cfg.plugins.jail.memory_mib = Some(512);
    cfg.plugins.jail.cpu_rate_percent = Some(55);
    let snapshot = current_settings_snapshot(&cfg);
    assert_eq!(
        snapshot.get("plugins.isolation").map(String::as_str),
        Some("required")
    );
    assert_eq!(
        snapshot.get("media.isolation").map(String::as_str),
        Some("required")
    );
    assert_eq!(
        snapshot.get("plugins.jail.memory_mib").map(String::as_str),
        Some("512")
    );
    assert_eq!(
        snapshot.get("plugins.jail.cpu_cores").map(String::as_str),
        Some("0.55")
    );
    assert_eq!(
        snapshot
            .get("plugins.jail.extra_processes")
            .map(String::as_str),
        Some("2")
    );
}

#[test]
fn build_approved_grant_accepts_widen_and_narrow() {
    use bookclerk_plugin_host::PluginGrant;
    use std::collections::BTreeSet;

    let baseline = PluginGrant {
        schema_version: bookclerk_plugin_host::GRANT_SCHEMA_VERSION,
        plugin_key: String::new(),
        plugin_id: "demo".into(),
        entrypoints: BTreeSet::from(["storefront".into()]),
        jobs: Default::default(),
        network_mode: "outbound".into(),
        domains: BTreeSet::from(["a.example".into(), "b.example".into()]),
        manifest_domains: BTreeSet::from(["a.example".into(), "b.example".into()]),
        operator_added_domains: BTreeSet::new(),
        operator_denied_domains: BTreeSet::new(),
        bindings: BTreeSet::from(["config".into(), "secrets".into()]),
        compatibility_flags: BTreeSet::new(),
        cpu_ms: Some(30_000),
        subrequests: Some(50),
        disk_mib: Some(512),
        memory_mib: Some(512),
        cpu_rate_percent: Some(80),
        extra_processes: Some(2),
        approved_at: "2026-01-01T00:00:00Z".into(),
        ..PluginGrant::empty()
    };
    let approved = build_approved_grant(
        &baseline,
        Some(PluginGrantOverride {
            network_mode: Some("deny".into()),
            domains: Some(vec!["a.example".into()]),
            bindings: Some(vec!["config".into()]),
            compatibility_flags: None,
            cpu_ms: Some(12_000),
            subrequests: Some(10),
            disk_mib: Some(1024),
            memory_mib: Some(256),
            cpu_cores: Some(0.40),
            extra_processes: Some(1),
            ..PluginGrantOverride::default()
        }),
    )
    .expect("narrow");
    assert_eq!(approved.network_mode, "deny");
    assert_eq!(
        approved.domains.iter().cloned().collect::<Vec<_>>(),
        vec!["a.example".to_string()]
    );
    assert_eq!(approved.cpu_ms, Some(12_000));
    assert_eq!(approved.disk_mib, Some(1024));
    assert_eq!(approved.memory_mib, Some(256));
    assert_eq!(approved.cpu_rate_percent, Some(40));
    assert_eq!(approved.extra_processes, Some(1));

    let widen = build_approved_grant(
        &baseline,
        Some(PluginGrantOverride {
            network_mode: None,
            domains: Some(vec!["a.example".into(), "evil.example".into()]),
            bindings: Some(vec!["config".into(), "secrets".into()]),
            compatibility_flags: None,
            cpu_ms: Some(60_000),
            subrequests: None,
            disk_mib: Some(2048),
            memory_mib: Some(1024),
            cpu_cores: Some(0.90),
            extra_processes: Some(8),
            ..PluginGrantOverride::default()
        }),
    )
    .expect("network widen beyond baseline");
    assert!(widen.domains.contains("evil.example"));
    assert!(widen.operator_added_domains.contains("evil.example"));
    assert!(!widen.bindings.contains("oauth"));
    assert_eq!(widen.cpu_ms, Some(60_000));
    assert_eq!(widen.disk_mib, Some(2048));
    assert_eq!(widen.memory_mib, Some(1024));
    assert_eq!(widen.cpu_rate_percent, Some(90));
    assert_eq!(widen.extra_processes, Some(8));

    let steal = build_approved_grant(
        &baseline,
        Some(PluginGrantOverride {
            network_mode: None,
            domains: None,
            bindings: Some(vec!["config".into(), "secrets".into(), "oauth".into()]),
            compatibility_flags: None,
            cpu_ms: None,
            subrequests: None,
            disk_mib: None,
            memory_mib: None,
            cpu_cores: None,
            extra_processes: None,
            ..PluginGrantOverride::default()
        }),
    );
    assert!(steal.is_err(), "operator must not invent oauth binding");
}

#[test]
fn host_file_targets_reach_the_approval_and_protected_ones_are_refused() {
    use bookclerk_plugin_host::PluginGrant;

    let baseline = PluginGrant {
        plugin_id: "s3".into(),
        network_mode: "outbound".into(),
        bindings: ["config".to_string(), "host_file:~/.aws".to_string()].into(),
        ..PluginGrant::empty()
    };
    let with = |targets: &[(&str, &str)]| {
        build_approved_grant(
            &baseline,
            Some(PluginGrantOverride {
                host_file_targets: Some(
                    targets
                        .iter()
                        .map(|(path, target)| ((*path).to_string(), (*target).to_string()))
                        .collect(),
                ),
                ..PluginGrantOverride::default()
            }),
        )
    };
    let approved = with(&[("~/.aws", " /mnt/secrets/aws ")]).expect("approved");
    assert_eq!(
        approved.host_file_targets.get("~/.aws").map(String::as_str),
        Some("/mnt/secrets/aws")
    );
    assert_eq!(
        super::PluginGrantView::from_grant(&approved)
            .host_file_targets
            .get("~/.aws")
            .map(String::as_str),
        Some("/mnt/secrets/aws")
    );
    assert!(with(&[("~/.aws", "")])
        .expect("cleared")
        .host_file_targets
        .is_empty());
    assert!(
        with(&[("~/.ssh", "/mnt/x")]).is_err(),
        "not an approved path"
    );
    assert!(with(&[("~/.aws", "relative/aws")]).is_err(), "not absolute");

    let files = tempfile::tempdir().expect("files");
    let elsewhere = tempfile::tempdir().expect("elsewhere");
    let mut paths = bookclerk_config::Paths::from_files_dir(files.path().to_path_buf());
    // A database the configuration keeps elsewhere is protected there.
    paths.library_db = elsewhere.path().join("books.sqlite");
    let refused = |target: std::path::PathBuf| {
        let mut grant = approved.clone();
        grant
            .host_file_targets
            .insert("~/.aws".into(), target.display().to_string());
        super::refuse_protected_targets(&grant, &paths, &[elsewhere.path().join("downloads")])
    };
    let bad = Err(axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(refused(files.path().join("master.key")), bad);
    assert_eq!(refused(elsewhere.path().join("books.sqlite")), bad);
    assert_eq!(refused(elsewhere.path().join("books.sqlite-wal")), bad);
    assert_eq!(refused(elsewhere.path().join("downloads/x")), bad);
    assert_eq!(refused(files.path().join("cache/x")), bad);
    assert_eq!(refused(elsewhere.path().join("other")), Ok(()));
    // A target is judged as a path of this host: a POSIX one is not
    // absolute on Windows, where only a drive path is.
    let posix = super::refuse_protected_targets(&approved, &paths, &[]);
    if cfg!(windows) {
        assert_eq!(posix, bad);
    } else {
        assert_eq!(posix, Ok(()));
    }
}

#[test]
fn narrowing_a_grant_keeps_the_targets_of_the_files_it_still_approves() {
    let stored: std::collections::BTreeMap<String, String> = [
        ("~/.aws", "/mnt/secrets/aws"),
        ("~/.config/gcloud", "/mnt/secrets/gcloud"),
        ("~/.netrc", "/etc/shadow"),
    ]
    .into_iter()
    .map(|(path, target)| (path.to_string(), target.to_string()))
    .collect();
    // `~/.config/gcloud` is no longer approved and `~/.netrc` points into
    // a protected folder; neither resets the target for `~/.aws`.
    let bindings: std::collections::BTreeSet<String> = ["~/.aws", "~/.netrc"]
        .into_iter()
        .map(bookclerk_plugin_host::host_file_grant)
        .collect();
    let kept = super::kept_host_file_targets(&stored, &bindings);
    assert_eq!(
        kept.into_iter().collect::<Vec<_>>(),
        vec![("~/.aws".to_string(), "/mnt/secrets/aws".to_string())]
    );
}

#[test]
fn own_user_agent_hosts_reach_the_approval_and_the_consent_view() {
    use bookclerk_plugin_host::PluginGrant;

    let baseline = PluginGrant {
        plugin_id: "libro".into(),
        network_mode: "outbound".into(),
        own_user_agent_hosts: Some(
            ["*.libro.fm".to_string(), "api.example.com".to_string()].into(),
        ),
        own_user_agent_reason: Some("App API.".into()),
        ..PluginGrant::empty()
    };
    let approved = build_approved_grant(
        &baseline,
        Some(PluginGrantOverride {
            own_user_agent_hosts: Some(vec!["*.libro.fm".into()]),
            ..PluginGrantOverride::default()
        }),
    )
    .expect("narrow own-agent hosts");
    assert_eq!(
        approved.own_user_agent_hosts,
        Some(["*.libro.fm".to_string()].into())
    );

    let view = serde_json::to_value(super::PluginGrantView::from_grant(&approved)).unwrap();
    assert_eq!(view["ownUserAgentHosts"], serde_json::json!(["*.libro.fm"]));
    assert_eq!(view["ownUserAgentReason"], "App API.");
    let legacy = PluginGrant {
        own_user_agent_hosts: None,
        ..baseline
    };
    let view = serde_json::to_value(super::PluginGrantView::from_grant(&legacy)).unwrap();
    assert!(view.get("ownUserAgentHosts").is_none(), "{view}");
}

#[test]
fn echoing_the_redirect_default_is_not_an_operator_answer() {
    use bookclerk_plugin_host::{pending_structural, PluginGrant};

    let baseline = PluginGrant {
        plugin_id: "demo".into(),
        network_mode: "outbound".into(),
        ..PluginGrant::empty()
    };
    let echoed = build_approved_grant(
        &baseline,
        Some(PluginGrantOverride {
            allow_undeclared_public_redirects: Some(false),
            ..PluginGrantOverride::default()
        }),
    )
    .expect("echo the default");
    assert_eq!(echoed.operator_allow_undeclared_public_redirects, None);

    // A later version asking for redirects still waits for consent.
    let upgrade = PluginGrant {
        allow_undeclared_public_redirects: true,
        ..baseline.clone()
    };
    assert!(pending_structural(&echoed, &upgrade).undeclared_public_redirects);

    // Refusing what the manifest asks for is recorded as a refusal.
    let refused = build_approved_grant(
        &upgrade,
        Some(PluginGrantOverride {
            allow_undeclared_public_redirects: Some(false),
            ..PluginGrantOverride::default()
        }),
    )
    .expect("refuse redirects");
    assert_eq!(
        refused.operator_allow_undeclared_public_redirects,
        Some(false)
    );
    assert!(!pending_structural(&refused, &upgrade).undeclared_public_redirects);
}

#[test]
fn listen_validation_uses_effective_auth_flag() {
    let mut cfg = Config::default();
    cfg.daemon.listen = ListenAddrs::parse_list("0.0.0.0:8787").unwrap();
    cfg.daemon.auth.enabled = true;
    assert!(validate_daemon_listen(&cfg).is_ok());
    assert!(validate_daemon_listen_against_auth(&cfg, true).is_ok());
    assert!(validate_daemon_listen_against_auth(&cfg, false).is_err());

    cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
    cfg.daemon.auth.enabled = false;
    assert!(validate_daemon_listen(&cfg).is_ok());
    assert!(validate_daemon_listen_against_auth(&cfg, false).is_ok());
}

/// The node API's TLS listener serves the web app, so with auth off it
/// must be loopback too; with auth on any address is fine.
#[test]
fn listen_validation_covers_the_node_api_tls_listener() {
    let mut cfg = Config::default();
    cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
    cfg.daemon.node_api.mode = bookclerk_config::NodeApiMode::SelfSigned;
    cfg.daemon.node_api.tls_listen = Some("0.0.0.0:8443".into());
    assert!(validate_daemon_listen_against_auth(&cfg, true).is_ok());
    let err = validate_daemon_listen_against_auth(&cfg, false).unwrap_err();
    assert!(err.to_string().contains("tls_listen"), "{err}");
    cfg.daemon.node_api.tls_listen = Some("127.0.0.1:8443".into());
    assert!(validate_daemon_listen_against_auth(&cfg, false).is_ok());
    // Without a TLS listener of its own the address is not served.
    cfg.daemon.node_api.mode = bookclerk_config::NodeApiMode::Proxy;
    cfg.daemon.node_api.tls_listen = Some("0.0.0.0:8443".into());
    assert!(validate_daemon_listen_against_auth(&cfg, false).is_ok());
}

#[test]
fn database_plugin_override_requires_grant() {
    assert_eq!(
        database_backends_requiring_grant(&[("database.plugin".into(), "d1".into())], "sqlite"),
        vec!["d1".to_string()]
    );
    assert!(database_backends_requiring_grant(
        &[("database.plugin".into(), "sqlite".into())],
        "sqlite"
    )
    .is_empty());
    assert!(
        database_backends_requiring_grant(&[("database.plugin".into(), "".into())], "sqlite")
            .is_empty()
    );
    assert_eq!(
        database_backends_requiring_grant(
            &[("database.postgres.enabled".into(), "true".into())],
            "sqlite"
        ),
        vec!["postgres".to_string()]
    );
    assert!(database_backends_requiring_grant(
        &[("database.sqlite.enabled".into(), "true".into())],
        "sqlite"
    )
    .is_empty());
    assert!(database_backends_requiring_grant(
        &[("database.sqlite.enabled".into(), "true".into())],
        "platform:bookclerk/bookclerk-plugin-database-sqlite"
    )
    .is_empty());
    assert_eq!(
        database_backends_requiring_grant(
            &[("database.plugin".into(), "d1".into())],
            "platform:bookclerk/bookclerk-plugin-database-sqlite"
        ),
        vec!["d1".to_string()]
    );
    assert_eq!(
        database_backends_requiring_grant(
            &[(
                "database.plugin".into(),
                "platform:bookclerk/bookclerk-plugin-database-sqlite".into()
            )],
            "sqlite"
        ),
        vec!["platform:bookclerk/bookclerk-plugin-database-sqlite".to_string()]
    );
}

#[test]
fn cutover_guard_compares_the_verified_active_adapters_target() {
    use super::same_connected_database_target;
    use bookclerk_config::{DatabaseConfig, DatabasePluginKind};

    for kind in [DatabasePluginKind::Sqlite, DatabasePluginKind::Postgres] {
        let live = DatabaseConfig {
            plugin: kind.as_str().into(),
            ..Default::default()
        };
        let verified = format!(
            "platform:bookclerk/bookclerk-plugin-database-{}",
            kind.as_str()
        );
        let accepts = |candidate: &DatabaseConfig| {
            same_connected_database_target(&live, candidate, &verified, Some(kind))
        };
        let mut candidate = live.clone();
        candidate.plugin.clone_from(&verified);
        // Editing an inactive adapter is allowed, including when normalizing an alias.
        candidate
            .plugins
            .insert("other".into(), toml::Value::Table(toml::Table::new()));
        assert!(accepts(&candidate));
        match kind {
            DatabasePluginKind::Sqlite => candidate.sqlite.path = Some("different.db".into()),
            DatabasePluginKind::Postgres => {
                candidate.postgres.url = Some("postgres://different/library".into())
            }
        }
        assert!(!accepts(&candidate));
        let other = DatabaseConfig {
            plugin: "unrelated".into(),
            ..live.clone()
        };
        assert!(!accepts(&other));
    }

    // An opaque adapter can consume any of its granted settings.
    let live = DatabaseConfig {
        plugin: "custom".into(),
        ..Default::default()
    };
    let mut candidate = live.clone();
    candidate.plugin = "local:custom".into();
    assert!(same_connected_database_target(
        &live,
        &candidate,
        &candidate.plugin,
        None
    ));
    candidate
        .plugins
        .insert("custom".into(), toml::Value::Table(toml::Table::new()));
    assert!(!same_connected_database_target(
        &live,
        &candidate,
        &candidate.plugin,
        None
    ));
}

#[test]
fn database_groups_keep_their_bootstrap_settings() {
    let cfg = Config::default();

    let postgres = build_database_settings_group(&cfg, "postgres", toml::Table::new());
    assert!(postgres
        .settings
        .iter()
        .any(|option| option.key == "database.postgres.url"));
    assert!(postgres
        .settings
        .iter()
        .any(|option| option.key == "database.postgres.url_file"));
}

#[test]
fn normalize_setting_value_validates_core_fields() {
    assert_eq!(
        normalize_setting_value("library.scan_interval_minutes", "15").expect("int"),
        "15"
    );
    assert!(normalize_setting_value("library.scan_interval_minutes", "nope").is_err());

    assert_eq!(
        normalize_setting_value("daemon.auth.enabled", "true").expect("bool"),
        "true"
    );
    assert_eq!(
        normalize_setting_value("library.auto_acquire", "0").expect("bool"),
        "0"
    );
    assert!(normalize_setting_value("daemon.auth.enabled", "maybe").is_err());

    assert_eq!(
        normalize_setting_value("daemon.listen", " 127.0.0.1:8787 ").expect("listen"),
        "127.0.0.1:8787"
    );
    assert_eq!(
        normalize_setting_value("daemon.listen", "127.0.0.1:1,[::1]:1").expect("multi"),
        "127.0.0.1:1,[::1]:1"
    );
    assert!(normalize_setting_value("daemon.listen", "   ").is_err());
    assert!(normalize_setting_value("daemon.listen", "not-a-socket").is_err());

    assert_eq!(
        normalize_setting_value("sources.audible.region", " us ").expect("plugin"),
        "us"
    );
    assert_eq!(
        normalize_setting_value("sources.audible.enabled", "yes").expect("enabled bool"),
        "true"
    );
    assert!(normalize_setting_value("sources.audible.enabled", "sometimes").is_err());
}

#[test]
fn database_enable_updates_clear_active_on_disable() {
    let mut cfg = Config::default();
    assert_eq!(cfg.database.plugin, "sqlite");
    apply_database_enable_updates(
        &mut cfg,
        &[("database.sqlite.enabled".into(), "false".into())],
        &[],
    )
    .expect("disable");
    assert_eq!(cfg.database.plugin, "");

    apply_database_enable_updates(
        &mut cfg,
        &[("database.postgres.enabled".into(), "true".into())],
        &[],
    )
    .expect("enable postgres");
    assert_eq!(cfg.database.plugin, "postgres");

    apply_database_enable_updates(
        &mut cfg,
        &[
            ("database.postgres.enabled".into(), "false".into()),
            ("database.sqlite.enabled".into(), "true".into()),
        ],
        &[],
    )
    .expect("switch");
    assert_eq!(cfg.database.plugin, "sqlite");
}

#[test]
fn database_enabled_toggle_follows_plugin_key_occupancy() {
    let mut cfg = Config::default();
    cfg.database.plugin = "platform:bookclerk/bookclerk-plugin-database-sqlite".into();
    let sqlite = build_database_settings_group(&cfg, "sqlite", toml::Table::new());
    assert_eq!(
        sqlite
            .settings
            .iter()
            .find(|option| option.key == "database.sqlite.enabled")
            .map(|option| option.value.as_str()),
        Some("true"),
        "first-party PluginKey occupancy must still show sqlite as enabled"
    );
    let postgres = build_database_settings_group(&cfg, "postgres", toml::Table::new());
    assert_eq!(
        postgres
            .settings
            .iter()
            .find(|option| option.key == "database.postgres.enabled")
            .map(|option| option.value.as_str()),
        Some("false")
    );
}

#[test]
fn database_enable_updates_clear_plugin_key_occupancy() {
    let mut cfg = Config::default();
    cfg.database.plugin = "platform:bookclerk/bookclerk-plugin-database-sqlite".into();
    apply_database_enable_updates(
        &mut cfg,
        &[("database.sqlite.enabled".into(), "false".into())],
        &[],
    )
    .expect("disable keyed sqlite");
    assert_eq!(cfg.database.plugin, "");
}

#[test]
fn stamp_settings_occupancy_fail_closed_when_missing() {
    let mut cfg = Config::default();
    cfg.database.plugin = "postgres".into();
    let err = stamp_settings_occupancy(&mut cfg, &[], &["postgres".into()]).unwrap_err();
    assert!(
        err.contains("not installed") || err.contains("postgres"),
        "{err}"
    );
    assert_eq!(cfg.database.plugin, "postgres");
}

#[test]
fn normalize_disabled_shelves_trims_dedupes_and_lowercases() {
    let normalized = normalize_disabled_shelves(vec![
        "  Requests ".into(),
        "requests".into(),
        " Continue-Series ".into(),
        "".into(),
        "   ".into(),
        "continue-series".into(),
    ]);
    assert_eq!(normalized, vec!["requests", "continue-series"]);
}

fn stage_logo_plugin(files: &std::path::Path, logo_line: &str) -> std::path::PathBuf {
    let root = files.join("plugins").join("logo_echo");
    std::fs::create_dir_all(root.join("assets")).unwrap();
    let bin = root.join("guest");
    std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Minimal 1x1 PNG
    let png: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x05, 0xfe, 0xd4, 0xef, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    std::fs::write(root.join("assets/logo.png"), png).unwrap();
    std::fs::write(
        root.join("plugin.toml"),
        format!(
            r#"
api_version = 3
id = "logo_echo"
version = "0.1.0"
{logo_line}
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
"#
        ),
    )
    .unwrap();
    root
}

/// Stages a native plugin asking for `tcp` (a TOML array of TCP grants).
fn stage_network_plugin(files: &std::path::Path, tcp: &str) {
    let root = files.join("plugins").join("net_echo");
    std::fs::create_dir_all(&root).unwrap();
    let bin = root.join("guest");
    std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(
        root.join("plugin.toml"),
        format!(
            r#"
api_version = 3
id = "net_echo"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[capabilities.network]
mode = "outbound"
tcp = {tcp}
"#
        ),
    )
    .unwrap();
}

/// An `AppState` over `cfg` with an in-memory library and auth off.
async fn consent_test_state(cfg: Config) -> std::sync::Arc<super::AppState> {
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::LibraryStore;
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use std::sync::Arc;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .expect("sqlite memory");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let library = LibraryStore::from_connection(db);
    Arc::new(super::AppState {
        config: Arc::new(RwLock::new(cfg)),
        library: Arc::new(RwLock::new(library)),
        database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
        job_notify: Arc::new(Notify::new()),
        capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
        job_runtime: Arc::new(RwLock::new(())),
        work_lock: Mutex::new(()),
        discover_gate: Arc::new(Semaphore::new(1)),
        work_vectors: Arc::default(),
        taste_jobs: Default::default(),
        integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
        sources: Arc::new(RwLock::new(SourceRegistry::new())),
        destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
        auth: Arc::new(RwLock::new(Arc::new(crate::auth::OperatorAuthState::new(
            String::new(),
            12,
            false,
            5,
            30,
        )))),
        reload_lock: Mutex::new(()),
        listen_reload: Arc::new(Notify::new()),
        last_bound_listen: RwLock::new(None),
        bound_addrs: RwLock::default(),
        tray: RwLock::new(None),
        tray_handoff: Mutex::new(None),
        deployment_runtime: std::sync::OnceLock::new(),
        node_api_tls_bound: std::sync::Mutex::default(),
        catalog_lease: Default::default(),
        library_swaps: tokio::sync::watch::Sender::new(0),
        covers: Arc::new(crate::covers::CoverService::detached()),
        samples: Arc::new(crate::samples::SampleService::detached()),
        hooks: std::sync::OnceLock::new(),
    })
}

/// An upgrade that adds a TCP port is reported as pending (#700), and
/// approving it clears that.
#[tokio::test]
async fn plugin_consent_reports_what_an_upgrade_adds() {
    use axum::extract::{Path, Query, State};
    use axum::Json;

    let files = tempfile::tempdir().unwrap();
    stage_network_plugin(
        files.path(),
        r#"[{ host = "db.store.example", ports = [5432] }]"#,
    );
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let plugin = bookclerk_plugin_host::discover_plugins(&cfg)
        .unwrap()
        .into_iter()
        .find(|p| p.manifest.id == "net_echo")
        .expect("staged plugin");
    let approved = bookclerk_plugin_host::consent_request(&plugin.manifest, plugin.plugin_key());
    let mut store = bookclerk_plugin_host::PluginGrantStore::default();
    store.upsert(approved);
    store.save(files.path()).unwrap();

    // The upgrade asks for another port on the same host.
    stage_network_plugin(
        files.path(),
        r#"[{ host = "db.store.example", ports = [5432, 6432] }]"#,
    );
    let state = consent_test_state(cfg).await;
    let Json(before) = super::get_plugin_consent(
        State(state.clone()),
        Path("net_echo".to_string()),
        Query(super::PluginConsentQuery::default()),
    )
    .await
    .expect("consent");
    let body = serde_json::to_value(&before).unwrap();
    assert_eq!(body["covered"], false, "{body}");
    assert_eq!(
        body["pending"]["tcp"],
        serde_json::json!([{ "host": "db.store.example", "ports": [6432] }])
    );
    assert!(body["pending"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l == "  raw TCP connect: db.store.example:[6432]"));

    let Json(after) = super::post_plugin_consent(
        State(state.clone()),
        Path("net_echo".to_string()),
        Query(super::PluginConsentQuery::default()),
        Json(super::PluginConsentApproveRequest {
            approve: true,
            turn_off: false,
            grant: None,
            setting_destinations: Vec::new(),
        }),
    )
    .await
    .expect("approve");
    let body = serde_json::to_value(&after).unwrap();
    assert_eq!(body["covered"], true, "{body}");
    assert_eq!(body["pending"]["lines"], serde_json::json!([]));
}

/// A plugin that needs one scope and asks for two more.
const SCOPE_ECHO_TOML: &str = r#"
api_version = 3
id = "scope_echo"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"
required = true
reason = "Files the new book."

[[events.consumers]]
type = "progress_finished"
identity = { reason = "Finds whose shelf it is on." }
"#;

/// Writes the [`SCOPE_ECHO_TOML`] plugin into the host's own plugin folder.
fn stage_scope_echo(files: &std::path::Path) {
    let root = files.join("plugins").join("scope_echo");
    std::fs::create_dir_all(&root).unwrap();
    let bin = root.join("guest");
    std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(root.join("plugin.toml"), SCOPE_ECHO_TOML).unwrap();
}

/// A library install runs under its version's grant, so the dialog shows and
/// changes that one: a scope turned down there is gone on every node.
#[tokio::test]
async fn plugin_consent_changes_the_installed_versions_grant() {
    use axum::extract::{Path, Query, State};
    use axum::Json;
    use bookclerk_control_plane as cp;

    let files = tempfile::tempdir().unwrap();
    stage_scope_echo(files.path());
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let plugin = bookclerk_plugin_host::discover_plugins(&cfg)
        .unwrap()
        .remove(0);
    let key = plugin.plugin_key().canonical().to_string();
    let state = consent_test_state(cfg).await;
    let library = state.library_snapshot().await;
    let actor = cp::ConfigActor::Bootstrap;
    let version = cp::PluginVersion {
        plugin_key: key.clone(),
        version: "0.1.0".into(),
        manifest_id: "scope_echo".into(),
        manifest_toml: SCOPE_ECHO_TOML.into(),
        settings: bookclerk_plugin_abi::SettingsSchema::default(),
        artifacts: vec![cp::PluginArtifact {
            target: "any".into(),
            url: format!("{}{}", cp::ARTIFACT_BLOB_SCHEME, "a".repeat(64)),
            format: "tar.gz".into(),
            archive_root: ".".into(),
            archive_sha256: "a".repeat(64),
            payload_root_sha256: "b".repeat(64),
            executable: "guest".into(),
        }],
        publisher_verified: true,
        grant_json: String::new(),
        coordinate: String::new(),
        installed_at: String::new(),
        installed_by: String::new(),
    };
    cp::add_plugin_version(&library, &actor, version)
        .await
        .unwrap();
    cp::activate_version(&library, &actor, &key, "0.1.0", "node-a")
        .await
        .unwrap();

    let view = || async {
        let Json(view) = super::get_plugin_consent(
            State(state.clone()),
            Path("scope_echo".to_string()),
            Query(super::PluginConsentQuery::default()),
        )
        .await
        .expect("consent");
        serde_json::to_value(&view).unwrap()
    };
    let approve = |scopes: &[&str]| {
        super::post_plugin_consent(
            State(state.clone()),
            Path("scope_echo".to_string()),
            Query(super::PluginConsentQuery::default()),
            Json(super::PluginConsentApproveRequest {
                approve: true,
                turn_off: false,
                grant: Some(super::PluginGrantOverride {
                    scopes: Some(scopes.iter().map(|s| s.parse().unwrap()).collect()),
                    ..super::PluginGrantOverride::default()
                }),
                setting_destinations: Vec::new(),
            }),
        )
    };
    let recorded = || async {
        let row = cp::load_active_version(&library, &key)
            .await
            .unwrap()
            .unwrap();
        let grant = bookclerk_plugin_host::version_grant(&row).unwrap();
        let scopes = grant.scopes.iter().map(ToString::to_string);
        scopes.collect::<std::collections::BTreeSet<String>>()
    };

    // An approval in this host's file does not cover the version.
    let mut store = bookclerk_plugin_host::PluginGrantStore::load(files.path()).unwrap();
    store.upsert(bookclerk_plugin_host::consent_request(
        &plugin.manifest,
        plugin.plugin_key(),
    ));
    store.save(files.path()).unwrap();
    let before = view().await;
    assert_eq!(before["covered"], false, "{before}");

    let all = [
        "library.downloads:read",
        "activity.progress:read",
        "activity.progress.identity:read",
    ];
    let _ = approve(&all).await.expect("approve everything");
    assert_eq!(recorded().await, all.map(String::from).into());
    assert_eq!(view().await["covered"], true);

    let _ = approve(&all[..2]).await.expect("turn one down");
    assert_eq!(recorded().await, [all[0], all[1]].map(String::from).into());
    let after = view().await;
    assert_eq!(after["covered"], true, "{after}");
    assert_eq!(
        after["existing"]["refusedScopes"],
        serde_json::json!([all[2]])
    );
}

/// Turning down an optional scope is kept by a later approval; leaving out
/// a required one is refused, or turns the plugin off when that is meant.
#[tokio::test]
async fn plugin_consent_approves_scope_by_scope() {
    use axum::body::to_bytes;
    use axum::extract::{Path, Query, State};
    use axum::response::IntoResponse;
    use axum::Json;
    use bookclerk_control_plane::{
        create_plugin_instance, ensure_plugin_deployment, list_deployments_for_instance,
        ConfigActor, DesiredState,
    };

    let files = tempfile::tempdir().unwrap();
    stage_scope_echo(files.path());
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let state = consent_test_state(cfg).await;
    let Json(view) = super::get_plugin_consent(
        State(state.clone()),
        Path("scope_echo".to_string()),
        Query(super::PluginConsentQuery::default()),
    )
    .await
    .expect("consent");
    let body = serde_json::to_value(&view).unwrap();
    let asked: Vec<(&str, bool)> = body["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["scope"].as_str().unwrap(),
                s["required"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        asked,
        [
            ("library.downloads:read", true),
            ("activity.progress:read", false),
            ("activity.progress.identity:read", false),
        ],
        "{body}"
    );

    let approve = |scopes: Option<&[&str]>, turn_off: bool| {
        super::post_plugin_consent(
            State(state.clone()),
            Path("scope_echo".to_string()),
            Query(super::PluginConsentQuery::default()),
            Json(super::PluginConsentApproveRequest {
                approve: true,
                turn_off,
                grant: scopes.map(|scopes| super::PluginGrantOverride {
                    scopes: Some(scopes.iter().map(|s| s.parse().unwrap()).collect()),
                    ..super::PluginGrantOverride::default()
                }),
                setting_destinations: Vec::new(),
            }),
        )
    };
    let kept = ["library.downloads:read", "activity.progress:read"];
    let Json(after) = approve(Some(&kept), false).await.expect("approve");
    let body = serde_json::to_value(&after).unwrap();
    assert_eq!(body["covered"], true, "{body}");
    assert_eq!(
        body["existing"]["refusedScopes"],
        serde_json::json!(["activity.progress.identity:read"])
    );
    let plugin_key = body["plugin_key"].as_str().unwrap().to_string();
    // An approval that names no scopes keeps the refusal.
    let Json(again) = approve(None, false).await.expect("re-approve");
    let body = serde_json::to_value(&again).unwrap();
    assert_eq!(
        body["existing"]["refusedScopes"],
        serde_json::json!(["activity.progress.identity:read"])
    );

    // A scope the plugin did not ask for is refused.
    assert!(approve(
        Some(&["library.downloads:read", "library.books:read"]),
        false
    )
    .await
    .is_err());

    let refused = approve(Some(&["activity.progress:read"]), false)
        .await
        .expect_err("a required scope")
        .into_response();
    assert_eq!(refused.status(), axum::http::StatusCode::BAD_REQUEST);
    let bytes = to_bytes(refused.into_body(), 64 * 1024).await.unwrap();
    let refused: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refused["error"], "required_scope", "{refused}");

    let library = state.library_snapshot().await;
    let instance = create_plugin_instance(&library, &ConfigActor::Bootstrap, &plugin_key, "")
        .await
        .expect("instance");
    ensure_plugin_deployment(
        &library,
        &ConfigActor::Bootstrap,
        &instance.id,
        "node-a",
        DesiredState::Present,
    )
    .await
    .expect("deploy");
    let Json(off) = approve(Some(&["activity.progress:read"]), true)
        .await
        .expect("turn off");
    let body = serde_json::to_value(&off).unwrap();
    assert_eq!(body["covered"], false, "{body}");
    let deployments = list_deployments_for_instance(&library, &instance.id)
        .await
        .expect("deployments");
    assert_eq!(deployments.len(), 1);
    assert_eq!(deployments[0].desired, DesiredState::Absent);
}

/// A bucket binding's destination and folder are approved with the
/// grant, normalized, and kept by a later approval that sends none.
#[tokio::test]
async fn plugin_consent_maps_bucket_bindings_to_a_folder() {
    use axum::extract::{Path, Query, State};
    use axum::Json;

    const DEST: &str = "6f1c2c43-6e43-4a43-9a43-4b1c2c436e43";
    let files = tempfile::tempdir().unwrap();
    let root = files.path().join("plugins").join("bucket_echo");
    std::fs::create_dir_all(&root).unwrap();
    let bin = root.join("guest");
    std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(
        root.join("plugin.toml"),
        r#"
api_version = 3
id = "bucket_echo"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[[buckets]]
binding = "FILES"

[capabilities.network]
mode = "deny"
"#,
    )
    .unwrap();
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let state = consent_test_state(cfg).await;
    let Json(view) = super::get_plugin_consent(
        State(state.clone()),
        Path("bucket_echo".to_string()),
        Query(super::PluginConsentQuery::default()),
    )
    .await
    .expect("consent");
    let body = serde_json::to_value(&view).unwrap();
    assert!(body["request"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b == "bucket:FILES"));
    // No storage destination is deployed in this state.
    assert!(body.get("bucket_destinations").is_none(), "{body}");

    let approve = |grant: Option<super::PluginGrantOverride>| {
        super::post_plugin_consent(
            State(state.clone()),
            Path("bucket_echo".to_string()),
            Query(super::PluginConsentQuery::default()),
            Json(super::PluginConsentApproveRequest {
                approve: true,
                turn_off: false,
                grant,
                setting_destinations: Vec::new(),
            }),
        )
    };
    let target = |prefix: &str| super::BucketTargetView {
        destination: DEST.into(),
        prefix: prefix.into(),
    };
    let refused = approve(Some(super::PluginGrantOverride {
        bucket_targets: Some(std::collections::BTreeMap::from([(
            "FILES".to_string(),
            target("../escape"),
        )])),
        ..super::PluginGrantOverride::default()
    }))
    .await;
    assert!(
        refused.is_err(),
        "a folder outside the destination is refused"
    );

    let Json(after) = approve(Some(super::PluginGrantOverride {
        bucket_targets: Some(std::collections::BTreeMap::from([(
            "FILES".to_string(),
            target("obs/logs"),
        )])),
        ..super::PluginGrantOverride::default()
    }))
    .await
    .expect("approve");
    let body = serde_json::to_value(&after).unwrap();
    assert_eq!(body["covered"], true, "{body}");
    let expected = serde_json::json!({ "FILES": { "destination": DEST, "prefix": "obs/logs/" } });
    assert_eq!(body["existing"]["bucketTargets"], expected, "{body}");

    // An approval without targets (the CLI) keeps the stored mapping.
    let Json(again) = approve(None).await.expect("re-approve");
    let body = serde_json::to_value(&again).unwrap();
    assert_eq!(body["existing"]["bucketTargets"], expected, "{body}");
}

/// Storage plugins whose buckets lead into each other would wait for one
/// another, so the approval that closes the loop is refused and not stored.
#[tokio::test]
async fn plugin_consent_refuses_buckets_that_form_a_loop() {
    use axum::extract::{Path, Query, State};
    use axum::response::IntoResponse;
    use axum::Json;
    use bookclerk_control_plane::{create_plugin_instance, ConfigActor};

    let files = tempfile::tempdir().unwrap();
    for id in ["first", "second", "third"] {
        let root = files.path().join("plugins").join(id);
        std::fs::create_dir_all(&root).unwrap();
        let bin = root.join("guest");
        std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(
            root.join("plugin.toml"),
            format!(
                r#"
api_version = 3
id = "{id}"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["storage"]

[[buckets]]
binding = "FILES"

[capabilities.network]
mode = "deny"
"#
            ),
        )
        .unwrap();
    }
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let discovered = bookclerk_plugin_host::discover_plugins(&cfg).unwrap();
    let state = consent_test_state(cfg).await;
    let library = state.library_snapshot().await;
    let mut ids = std::collections::BTreeMap::new();
    for plugin in &discovered {
        let instance = create_plugin_instance(
            &library,
            &ConfigActor::Bootstrap,
            plugin.plugin_key().canonical(),
            &format!("The {} one", plugin.manifest.id),
        )
        .await
        .expect("instance");
        ids.insert(plugin.manifest.id.clone(), instance.id.as_str().to_string());
    }
    let map = |plugin: &str, destination: &str| {
        super::post_plugin_consent(
            State(state.clone()),
            Path(plugin.to_string()),
            Query(super::PluginConsentQuery::default()),
            Json(super::PluginConsentApproveRequest {
                approve: true,
                turn_off: false,
                grant: Some(super::PluginGrantOverride {
                    bucket_targets: Some(std::collections::BTreeMap::from([(
                        "FILES".to_string(),
                        super::BucketTargetView {
                            destination: ids[destination].clone(),
                            prefix: "store".into(),
                        },
                    )])),
                    ..super::PluginGrantOverride::default()
                }),
                setting_destinations: Vec::new(),
            }),
        )
    };
    let _ = map("first", "second").await.expect("no loop yet");
    let refused = map("second", "first")
        .await
        .expect_err("the loop is refused")
        .into_response();
    assert_eq!(refused.status(), axum::http::StatusCode::CONFLICT);
    let bytes = axum::body::to_bytes(refused.into_body(), 4096)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"], "bucket_cycle", "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("The second one → The first one → The second one"),
        "{body}"
    );
    let stored = bookclerk_plugin_host::PluginGrantStore::load(files.path()).unwrap();
    assert!(
        stored
            .grants
            .iter()
            .all(|grant| grant.plugin_id != "second"),
        "a refused grant is not stored"
    );
    let _ = map("second", "third")
        .await
        .expect("an independent destination is fine");

    // Once the first plugin no longer declares the bucket, its stored
    // mapping leads nowhere.
    let manifest = files.path().join("plugins/first/plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        text.replace("[[buckets]]\nbinding = \"FILES\"\n", ""),
    )
    .unwrap();
    let _ = map("second", "first")
        .await
        .expect("no loop through a bucket that is gone");
}

/// Stages a native plugin whose `server_url` setting names a fetch
/// destination (default `default_url`) and whose `db` setting names a
/// TCP one.
fn stage_setting_network_plugin(files: &std::path::Path, default_url: &str) {
    let root = files.join("plugins").join("abs_echo");
    std::fs::create_dir_all(&root).unwrap();
    let bin = root.join("guest");
    std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(
        root.join("plugin.toml"),
        format!(
            r#"
api_version = 3
id = "abs_echo"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[vars]

[capabilities.network]
mode = "outbound"

[[settings]]
key = "server_url"
label = "Server URL"
type = "string"
network = "fetch"
default = "{default_url}"

[[settings]]
key = "db"
type = "string"
network = "tcp"
default_port = 5432
"#
        ),
    )
    .unwrap();
}

/// A setting's destination shows as pending, approving it stores it per
/// setting, a stale approval is ignored, and a changed value withdraws
/// the old destination.
#[tokio::test]
async fn plugin_consent_lists_and_approves_setting_destinations() {
    use axum::extract::{Path, Query, State};
    use axum::Json;
    use bookclerk_control_plane::{
        create_plugin_instance, import_instance_config_if_absent, ConfigActor,
        PluginInstanceConfigV1, SettingValue,
    };

    let files = tempfile::tempdir().unwrap();
    stage_setting_network_plugin(files.path(), "http://abs.home.lan:13378");
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let plugin = bookclerk_plugin_host::discover_plugins(&cfg)
        .unwrap()
        .into_iter()
        .find(|p| p.manifest.id == "abs_echo")
        .expect("staged plugin");
    let mut store = bookclerk_plugin_host::PluginGrantStore::default();
    store.upsert(bookclerk_plugin_host::consent_request(
        &plugin.manifest,
        plugin.plugin_key(),
    ));
    store.save(files.path()).unwrap();
    let state = consent_test_state(cfg).await;
    let get = || {
        super::get_plugin_consent(
            State(state.clone()),
            Path("abs_echo".to_string()),
            Query(super::PluginConsentQuery::default()),
        )
    };
    let approve = |items: Vec<(&str, &str)>| {
        super::post_plugin_consent(
            State(state.clone()),
            Path("abs_echo".to_string()),
            Query(super::PluginConsentQuery::default()),
            Json(super::PluginConsentApproveRequest {
                approve: true,
                turn_off: false,
                grant: None,
                setting_destinations: items
                    .into_iter()
                    .map(
                        |(setting, destination)| super::PluginSettingDestinationApproval {
                            setting: setting.into(),
                            destination: destination.into(),
                        },
                    )
                    .collect(),
            }),
        )
    };

    // No instance yet: the default is judged, and it awaits consent.
    let Json(before) = get().await.expect("consent");
    let body = serde_json::to_value(&before).unwrap();
    assert_eq!(body["covered"], false, "{body}");
    assert_eq!(
        body["setting_destinations"],
        serde_json::json!([
            {
                "setting": "server_url",
                "label": "Server URL",
                "network": "fetch",
                "destination": "http://abs.home.lan:13378",
                "scope": "name",
                "tls": false,
                "state": "pending",
            },
            { "setting": "db", "label": "db", "network": "tcp", "state": "unset" },
        ])
    );

    // A destination no setting names is not approved.
    let Json(stale) = approve(vec![("server_url", "https://abs.evil.example:443")])
        .await
        .expect("approve");
    let body = serde_json::to_value(&stale).unwrap();
    assert_eq!(body["covered"], false, "{body}");
    assert_eq!(body["setting_destinations"][0]["state"], "pending");

    let Json(after) = approve(vec![("server_url", "http://abs.home.lan:13378")])
        .await
        .expect("approve");
    let body = serde_json::to_value(&after).unwrap();
    assert_eq!(body["covered"], true, "{body}");
    assert_eq!(body["setting_destinations"][0]["state"], "approved");
    let grants = bookclerk_plugin_host::PluginGrantStore::load(files.path()).unwrap();
    let stored = grants
        .get_by_plugin_key(plugin.plugin_key().canonical())
        .unwrap();
    assert_eq!(
        stored.setting_destinations["server_url"]
            .iter()
            .map(bookclerk_plugin_manifest::SettingDestination::display)
            .collect::<Vec<_>>(),
        vec!["http://abs.home.lan:13378".to_string()]
    );

    // The instance now names another server and an invalid database.
    let library = state.library_snapshot().await;
    let instance = create_plugin_instance(
        &library,
        &ConfigActor::Bootstrap,
        plugin.plugin_key().canonical(),
        "",
    )
    .await
    .unwrap();
    let mut body = PluginInstanceConfigV1::empty();
    body.settings.insert(
        "server_url".into(),
        SettingValue::String("https://192.168.1.20".into()),
    );
    body.settings
        .insert("db".into(), SettingValue::String("user@db.lan".into()));
    import_instance_config_if_absent(
        &library,
        &ConfigActor::Bootstrap,
        &instance.id,
        &plugin.manifest.settings_schema(),
        &body,
        "test-import",
    )
    .await
    .unwrap();
    let Json(changed) = get().await.expect("consent");
    let body = serde_json::to_value(&changed).unwrap();
    assert_eq!(body["covered"], false, "{body}");
    let rows = &body["setting_destinations"];
    assert_eq!(rows[0]["instanceId"], instance.id.to_string());
    assert_eq!(rows[0]["destination"], "https://192.168.1.20:443");
    assert_eq!(rows[0]["scope"], "localAddress");
    assert_eq!(rows[0]["tls"], true);
    assert_eq!(rows[0]["state"], "pending");
    assert_eq!(rows[1]["state"], "invalid");
    assert!(rows[1]["error"].as_str().unwrap().contains("user name"));

    // Answering the dialog again drops the old server's approval.
    let Json(_) = approve(Vec::new()).await.expect("approve");
    let grants = bookclerk_plugin_host::PluginGrantStore::load(files.path()).unwrap();
    let stored = grants
        .get_by_plugin_key(plugin.plugin_key().canonical())
        .unwrap();
    assert!(stored.setting_destinations.is_empty(), "{stored:?}");
}

fn write_logo_svg(root: &std::path::Path, svg: &str) {
    std::fs::write(root.join("assets/logo.svg"), svg.as_bytes()).unwrap();
}

#[test]
fn embedded_logo_route_bytes_via_discovery() {
    let files = tempfile::tempdir().unwrap();
    stage_logo_plugin(files.path(), r#"logo = "assets/logo.png""#);
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let (bytes, ctype) =
        super::plugin_logo_bytes_for(&cfg, "integration", "logo_echo").expect("logo bytes");
    assert_eq!(ctype, "image/png");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn remote_logo_url_is_not_served_by_embed_route() {
    let files = tempfile::tempdir().unwrap();
    stage_logo_plugin(
        files.path(),
        r#"logo = "https://www.google.com/s2/favicons?domain=example.com&sz=128""#,
    );
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let err = super::plugin_logo_bytes_for(&cfg, "integration", "logo_echo").unwrap_err();
    assert_eq!(err, axum::http::StatusCode::NOT_FOUND);
}

#[test]
fn embedded_svg_logo_is_sanitized_stripping_script() {
    let files = tempfile::tempdir().unwrap();
    let root = stage_logo_plugin(files.path(), r#"logo = "assets/logo.svg""#);
    write_logo_svg(
        &root,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
  <script>alert(1)</script>
  <circle cx="5" cy="5" r="4" fill="#333" onclick="alert(2)"/>
</svg>"##,
    );
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let (bytes, ctype) =
        super::plugin_logo_bytes_for(&cfg, "integration", "logo_echo").expect("sanitized svg");
    assert_eq!(ctype, "image/svg+xml");
    let body = String::from_utf8(bytes).expect("utf-8 svg");
    assert!(
        !body.to_ascii_lowercase().contains("<script"),
        "script element must be stripped: {body}"
    );
    assert!(
        !body.to_ascii_lowercase().contains("onclick"),
        "onclick must be stripped: {body}"
    );
    assert!(
        body.contains("circle") || body.contains("<svg"),
        "benign markup should remain: {body}"
    );
}

#[test]
fn malformed_svg_logo_is_rejected_not_served_raw() {
    let files = tempfile::tempdir().unwrap();
    let root = stage_logo_plugin(files.path(), r#"logo = "assets/logo.svg""#);
    // Not well-formed XML — svg-hush must fail closed (no raw bytes).
    write_logo_svg(&root, "<svg><script>alert(1)</script><not-closed>");
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();
    let err = super::plugin_logo_bytes_for(&cfg, "integration", "logo_echo").unwrap_err();
    assert_eq!(err, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn queue_info_counts_deliveries_and_lists_live_consumers() {
    let store = bookclerk_library::LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("memory store"),
    );
    store
        .upsert_event_subscriber(
            "node-a",
            "path:file:///tmp/a#qecho",
            &[bookclerk_library::EventCatalogSubscription::queue("echo")],
            true,
        )
        .await
        .expect("catalog");
    store
        .upsert_event_subscriber(
            "node-a",
            "path:file:///tmp/b#disabled",
            &[bookclerk_library::EventCatalogSubscription::queue("echo")],
            false,
        )
        .await
        .expect("catalog");
    let event_id = match store
        .publish_domain_event(bookclerk_library::PublishDomainEventSpec {
            schema_version: 1,
            dedup_key: "m1".into(),
            payload: "{}".into(),
            queue_name: "echo".into(),
            ..bookclerk_library::PublishDomainEventSpec::default()
        })
        .await
        .expect("publish")
    {
        bookclerk_library::PublishDomainEventOutcome::Created { id } => id,
        other => panic!("unexpected publish outcome {other:?}"),
    };
    let catalog = store
        .list_live_event_subscribers()
        .await
        .expect("live catalog");
    let event = store
        .get_domain_event(&event_id)
        .await
        .expect("query")
        .expect("row");
    let subscribers = bookclerk_library::catalog_subscribers_for_event(&catalog, &event);
    assert_eq!(subscribers.len(), 1, "only the enabled consumer subscribes");
    store
        .dispatch_event_deliveries(&event_id, &subscribers, "op-1")
        .await
        .expect("dispatch");
    let info = super::queue_info(&store, &catalog, "echo")
        .await
        .expect("queue info");
    assert_eq!(info.name, "echo");
    assert!(!info.core);
    assert_eq!(info.pending, 1, "{info:?}");
    assert_eq!(info.running, 0);
    assert_eq!(info.acked, 0);
    assert_eq!(info.dead_letter, 0);
    assert_eq!(info.consumers, vec!["path:file:///tmp/a#qecho".to_string()]);
    let core = super::queue_info(&store, &catalog, bookclerk_library::CORE_EVENTS_QUEUE)
        .await
        .expect("core info");
    assert!(core.core);
    assert_eq!(core.pending, 0);
    assert!(core.consumers.is_empty());
}

/// A request span never records an unsubscribe token from the path.
#[test]
fn request_spans_leave_unsubscribe_tokens_out_of_the_path() {
    assert_eq!(
        super::traced_path("/unsubscribe/AQID"),
        "/unsubscribe/{token}"
    );
    assert_eq!(super::traced_path("/unsubscribe/"), "/unsubscribe/{token}");
    assert_eq!(super::traced_path("/api/status"), "/api/status");
    assert_eq!(super::traced_path("/unsubscribed"), "/unsubscribed");
    assert_eq!(
        super::traced_path("/hooks/q3J9Xb2LmN8vR4tY7wZ1aC5dE0fG6hJ2kL9mN3pQ7rS/events"),
        "/hooks/{token}/{name}"
    );
}

/// A response names its request's trace; a request with credentials
/// continues the caller's trace, and one without starts its own.
#[test]
fn sign_in_tokens_stay_out_of_traced_paths() {
    assert!(super::TRACED_SIGN_IN_PATH.starts_with(bookclerk_integrations::SIGN_IN_MOUNT));
    let page = format!(
        "{}/0123456789abcdef0123456789abcdef/ap/signin",
        bookclerk_integrations::SIGN_IN_MOUNT
    );
    assert_eq!(super::traced_path(&page), super::TRACED_SIGN_IN_PATH);
    assert_eq!(super::traced_path("/api/status"), "/api/status");
}

#[tokio::test]
async fn a_response_names_the_trace_a_trusted_caller_continues() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;
    use tracing_subscriber::layer::SubscriberExt as _;

    const CALLER: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let subscriber = tracing_subscriber::registry()
        .with(bookclerk_config::trace_context::otel_layer())
        .with(bookclerk_config::trace_context::trace_id_layer());
    let _default = tracing::subscriber::set_default(subscriber);
    let mut signed_in = super::SignedInRoutes::default();
    signed_in.extend(&["/ping".to_owned(), "/ping".to_owned()]);
    let signed_in = std::sync::Arc::new(signed_in);
    let no_content = || async { StatusCode::NO_CONTENT };
    let app = axum::Router::new()
        .route("/ping", axum::routing::get(no_content))
        .route("/hooks/{token}", axum::routing::post(no_content))
        .layer(axum::middleware::from_fn(super::trace_response_header))
        .layer(
            tower_http::trace::TraceLayer::new_for_http().make_span_with(
                move |request: &axum::extract::Request| super::request_span(request, &signed_in),
            ),
        );
    let answer = |uri: &'static str, authorization: Option<&str>| {
        let mut request = Request::builder()
            .method(if uri == "/ping" { "GET" } else { "POST" })
            .uri(uri)
            .header("traceparent", CALLER);
        if let Some(value) = authorization {
            request = request.header(axum::http::header::AUTHORIZATION, value);
        }
        let app = app.clone();
        async move {
            let response = app
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            let header = response
                .headers()
                .get("traceparent")
                .expect("named")
                .to_str()
                .unwrap()
                .to_owned();
            bookclerk_config::trace_context::TraceParent::parse(header.as_bytes()).expect("valid")
        }
    };
    let trusted = answer("/ping", Some("Bearer t")).await;
    assert_eq!(trusted.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_ne!(trusted.parent_id_hex(), "00f067aa0ba902b7");
    let slash = answer("/ping/", Some("Bearer t")).await;
    assert_eq!(slash.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
    let anonymous = answer("/ping", None).await;
    assert_ne!(anonymous.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
    // A public route, such as a webhook, ignores an Authorization header
    // it does not check, so it starts fresh whatever the caller sends.
    let webhook = answer("/hooks/abc", Some("Bearer forged")).await;
    assert_ne!(webhook.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::COOKIE,
        "a=b; bookclerk_portal_session=x".parse().unwrap(),
    );
    headers.append("traceparent", CALLER.parse().unwrap());
    assert!(
        super::trusted_traceparent(&headers).is_some(),
        "a session cookie counts"
    );
    headers.append("traceparent", CALLER.parse().unwrap());
    assert!(
        super::trusted_traceparent(&headers).is_none(),
        "two headers are refused"
    );
}

/// Records the name of every span opened while it is installed.
#[derive(Clone, Default)]
struct OpenedSpans(std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for OpenedSpans {
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        _id: &tracing::span::Id,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        self.0.lock().unwrap().push(attrs.metadata().name());
    }
}

/// Work admitted by its handler continues the caller's trace and names
/// the request's own; without a `traceparent` it stays in the request's.
#[tokio::test]
async fn admitted_work_continues_the_callers_trace() {
    use tracing::Instrument as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    const CALLER: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let subscriber = tracing_subscriber::registry()
        .with(bookclerk_config::trace_context::otel_layer())
        .with(bookclerk_config::trace_context::trace_id_layer());
    let _default = tracing::subscriber::set_default(subscriber);
    let current = || async {
        bookclerk_config::trace_context::traceparent_of(&tracing::Span::current()).expect("traced")
    };
    let request = tracing::info_span!(parent: None, "http.request");
    let own = bookclerk_config::trace_context::traceparent_of(&request).expect("traced");
    assert_ne!(own.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");

    let caller = bookclerk_config::trace_context::TraceParent::parse(CALLER.as_bytes());
    let admitted = super::in_callers_trace(caller, current())
        .instrument(request.clone())
        .await;
    assert_eq!(admitted.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_ne!(admitted.parent_id_hex(), "00f067aa0ba902b7");

    let fresh = super::in_callers_trace(None, current())
        .instrument(request.clone())
        .await;
    assert_eq!(fresh.trace_id_hex(), own.trace_id_hex());

    let mut headers = axum::http::HeaderMap::new();
    assert!(super::single_traceparent(&headers).is_none());
    headers.append("traceparent", "00-bad".parse().unwrap());
    assert!(super::single_traceparent(&headers).is_none(), "malformed");
    let mut headers = axum::http::HeaderMap::new();
    headers.append("traceparent", CALLER.parse().unwrap());
    assert!(super::single_traceparent(&headers).is_some());
    headers.append("traceparent", CALLER.parse().unwrap());
    assert!(super::single_traceparent(&headers).is_none(), "two");
}

/// An Accounts request continues the caller's trace only with a live
/// portal session; a missing or unknown session starts fresh.
#[tokio::test]
async fn a_portal_request_continues_a_trace_only_with_a_live_session() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;
    use tracing_subscriber::layer::SubscriberExt as _;

    const CALLER: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-portal-trace").await;
    let user = library
        .create_user(bookclerk_library::UserRole::Member, Some("Pat"), None)
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, None)
        .await
        .unwrap();
    let raw = uuid::Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &bookclerk_library::hash_token(&raw),
            identity.id,
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .unwrap();

    let opened = OpenedSpans::default();
    let subscriber = tracing_subscriber::registry()
        .with(bookclerk_config::trace_context::otel_layer())
        .with(bookclerk_config::trace_context::trace_id_layer())
        .with(opened.clone());
    let _default = tracing::subscriber::set_default(subscriber);
    let continued = |cookie: Option<String>, traceparent: bool| {
        let app = app.clone();
        let opened = opened.clone();
        async move {
            opened.0.lock().unwrap().clear();
            let mut request = Request::builder().method("GET").uri("/api/portal/me");
            if let Some(cookie) = cookie {
                request = request.header(axum::http::header::COOKIE, cookie);
            }
            if traceparent {
                request = request.header("traceparent", CALLER);
            }
            let _ = app
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            let names = opened.0.lock().unwrap().clone();
            names.contains(&"http.authenticated")
        }
    };
    let live = format!("{}={raw}", crate::auth::PORTAL_SESSION_COOKIE);
    assert!(continued(Some(live.clone()), true).await, "live session");
    assert!(!continued(Some(live), false).await, "no traceparent");
    let unknown = format!("{}=not-a-session", crate::auth::PORTAL_SESSION_COOKIE);
    assert!(!continued(Some(unknown), true).await, "unknown session");
    assert!(!continued(None, true).await, "anonymous");
}

#[tokio::test]
async fn plugin_logo_http_route_serves_png() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let files = tempfile::tempdir().unwrap();
    stage_logo_plugin(files.path(), r#"logo = "assets/logo.png""#);
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();

    async fn logo_handler(
        axum::extract::State(cfg): axum::extract::State<Config>,
        axum::extract::Path((kind, id)): axum::extract::Path<(String, String)>,
    ) -> Result<axum::response::Response, StatusCode> {
        let (bytes, content_type) = super::plugin_logo_bytes_for(&cfg, &kind, &id)?;
        Ok(super::plugin_logo_response(bytes, content_type))
    }

    let app = axum::Router::new()
        .route(
            "/api/plugins/{kind}/{id}/logo",
            axum::routing::get(logo_handler),
        )
        .with_state(cfg);

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/plugins/integration/logo_echo/logo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert_eq!(
        res.headers()
            .get(axum::http::header::X_CONTENT_TYPE_OPTIONS)
            .unwrap(),
        "nosniff"
    );
    assert!(res
        .headers()
        .get(axum::http::header::CONTENT_SECURITY_POLICY)
        .is_none());
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..8], b"\x89PNG\r\n\x1a\n");
}

#[tokio::test]
async fn plugin_logo_http_route_serves_benign_svg_with_csp() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let files = tempfile::tempdir().unwrap();
    let root = stage_logo_plugin(files.path(), r#"logo = "assets/logo.svg""#);
    write_logo_svg(
        &root,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8">
  <rect width="8" height="8" fill="#abc"/>
</svg>"##,
    );
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();

    async fn logo_handler(
        axum::extract::State(cfg): axum::extract::State<Config>,
        axum::extract::Path((kind, id)): axum::extract::Path<(String, String)>,
    ) -> Result<axum::response::Response, StatusCode> {
        let (bytes, content_type) = super::plugin_logo_bytes_for(&cfg, &kind, &id)?;
        Ok(super::plugin_logo_response(bytes, content_type))
    }

    let app = axum::Router::new()
        .route(
            "/api/plugins/{kind}/{id}/logo",
            axum::routing::get(logo_handler),
        )
        .with_state(cfg);

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/plugins/integration/logo_echo/logo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
        "image/svg+xml"
    );
    assert_eq!(
        res.headers()
            .get(axum::http::header::X_CONTENT_TYPE_OPTIONS)
            .unwrap(),
        "nosniff"
    );
    assert_eq!(
        res.headers()
            .get(axum::http::header::CONTENT_SECURITY_POLICY)
            .unwrap(),
        super::SVG_LOGO_CSP
    );
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("rect") || text.contains("<svg"), "{text}");
    assert!(!text.to_ascii_lowercase().contains("<script"), "{text}");
}

#[tokio::test]
async fn plugin_logo_http_route_rejects_malicious_unparseable_svg() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let files = tempfile::tempdir().unwrap();
    let root = stage_logo_plugin(files.path(), r#"logo = "assets/logo.svg""#);
    write_logo_svg(&root, "<svg><script>alert(1)</script><broken");
    let cfg = Config::load(Some(files.path().to_path_buf()), None).unwrap();

    async fn logo_handler(
        axum::extract::State(cfg): axum::extract::State<Config>,
        axum::extract::Path((kind, id)): axum::extract::Path<(String, String)>,
    ) -> Result<axum::response::Response, StatusCode> {
        let (bytes, content_type) = super::plugin_logo_bytes_for(&cfg, &kind, &id)?;
        Ok(super::plugin_logo_response(bytes, content_type))
    }

    let app = axum::Router::new()
        .route(
            "/api/plugins/{kind}/{id}/logo",
            axum::routing::get(logo_handler),
        )
        .with_state(cfg);

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/plugins/integration/logo_echo/logo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&body);
    assert!(
        !text.contains("<script") && !text.contains("alert"),
        "must not leak raw svg: {text}"
    );
}

/// #116: after swapping auth-disabled → auth-enabled (as reload does before
/// advertising a public listen), protected routes must reject anonymous calls.
#[tokio::test]
async fn auth_reload_enables_middleware_before_public_listen() {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::middleware;
    use axum::routing::get;
    use axum::Router;
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::LibraryStore;
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};
    use tower::ServiceExt;

    use crate::api::AppState;
    use crate::auth::{require_operator_auth, OperatorAuthState};

    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    );
    let mut cfg = Config::default();
    cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
    cfg.daemon.auth.enabled = false;

    let state = Arc::new(AppState {
        config: Arc::new(RwLock::new(cfg)),
        library: Arc::new(RwLock::new(library)),
        database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
        job_notify: Arc::new(Notify::new()),
        capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
        job_runtime: Arc::new(RwLock::new(())),
        work_lock: Mutex::new(()),
        discover_gate: Arc::new(Semaphore::new(1)),
        work_vectors: Arc::default(),
        taste_jobs: Default::default(),
        integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
        sources: Arc::new(RwLock::new(SourceRegistry::new())),
        destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
        auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
            String::new(),
            12,
            false,
            5,
            30,
        )))),
        reload_lock: Mutex::new(()),
        listen_reload: Arc::new(Notify::new()),
        last_bound_listen: RwLock::new(None),
        bound_addrs: RwLock::default(),
        tray: RwLock::new(None),
        tray_handoff: Mutex::new(None),
        deployment_runtime: std::sync::OnceLock::new(),
        node_api_tls_bound: std::sync::Mutex::default(),
        catalog_lease: Default::default(),
        library_swaps: tokio::sync::watch::Sender::new(0),
        covers: Arc::new(crate::covers::CoverService::detached()),
        samples: Arc::new(crate::samples::SampleService::detached()),
        hooks: std::sync::OnceLock::new(),
    });

    let app = Router::new()
        .route("/api/status", get(|| async { StatusCode::OK }))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_operator_auth,
        ))
        .with_state(state.clone());

    let open = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(open.status(), StatusCode::OK);

    // Simulate reload publish: enable auth (and conceptually move listen public)
    // before any unauthenticated request can slip through.
    {
        let mut auth = state.auth.write().await;
        let previous = auth.clone();
        let mut next = OperatorAuthState::new("reload-token-value-001".into(), 12, true, 5, 30);
        next.install_token_grace_from(&previous, crate::auth::OPERATOR_TOKEN_GRACE);
        next.take_session_state_from(&previous);
        *auth = Arc::new(next);
    }
    state.config.write().await.daemon.listen = ListenAddrs::parse_list("0.0.0.0:8787").unwrap();
    state.config.write().await.daemon.auth.enabled = true;

    let denied = app
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn scan_admit_returns_200_then_409_and_cancel() {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::routing::{get, post};
    use axum::Router;
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::LibraryStore;
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use http_body_util::BodyExt;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};
    use tower::ServiceExt;

    use crate::api::AppState;
    use crate::auth::OperatorAuthState;

    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    );
    let mut cfg = Config::default();
    cfg.daemon.auth.enabled = false;
    cfg.jobs.max_pending = 1;

    let state = Arc::new(AppState {
        config: Arc::new(RwLock::new(cfg)),
        library: Arc::new(RwLock::new(library)),
        database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
        job_notify: Arc::new(Notify::new()),
        capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
        job_runtime: Arc::new(RwLock::new(())),
        work_lock: Mutex::new(()),
        discover_gate: Arc::new(Semaphore::new(1)),
        work_vectors: Arc::default(),
        taste_jobs: Default::default(),
        integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
        sources: Arc::new(RwLock::new(SourceRegistry::new())),
        destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
        auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
            String::new(),
            12,
            false,
            5,
            30,
        )))),
        reload_lock: Mutex::new(()),
        listen_reload: Arc::new(Notify::new()),
        last_bound_listen: RwLock::new(None),
        bound_addrs: RwLock::default(),
        tray: RwLock::new(None),
        tray_handoff: Mutex::new(None),
        deployment_runtime: std::sync::OnceLock::new(),
        node_api_tls_bound: std::sync::Mutex::default(),
        catalog_lease: Default::default(),
        library_swaps: tokio::sync::watch::Sender::new(0),
        covers: Arc::new(crate::covers::CoverService::detached()),
        samples: Arc::new(crate::samples::SampleService::detached()),
        hooks: std::sync::OnceLock::new(),
    });

    let app = Router::new()
        .route("/api/library/scan", post(super::trigger_scan))
        .route("/api/library/acquire", post(super::trigger_acquire))
        .route("/api/jobs", get(super::list_jobs))
        .route("/api/jobs/{id}/cancel", post(super::cancel_job))
        .layer(axum::Extension(super::ScanRequester::Operator))
        .with_state(state);

    let first = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/library/scan")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = first.into_body().collect().await.unwrap().to_bytes();
    let first_json: serde_json::Value = serde_json::from_slice(&first_body).unwrap();
    let job_id = first_json["job_id"].as_str().unwrap().to_string();
    assert!(first_json["ok"].as_bool().unwrap());

    let dup = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/library/scan")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dup.status(), StatusCode::CONFLICT);
    let dup_body = dup.into_body().collect().await.unwrap().to_bytes();
    let dup_json: serde_json::Value = serde_json::from_slice(&dup_body).unwrap();
    assert_eq!(dup_json["job_id"], job_id);
    assert_eq!(dup_json["error"], "conflict");

    let full = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/library/acquire")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(full.status(), StatusCode::TOO_MANY_REQUESTS);
    let full_json: serde_json::Value =
        serde_json::from_slice(&full.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(full_json["error"], "queue_full");

    let listed = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/jobs")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let jobs: Vec<serde_json::Value> =
        serde_json::from_slice(&listed.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["id"], job_id);
    assert_eq!(jobs[0]["status"], "pending");

    let cancel = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/jobs/{job_id}/cancel"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cancel.status(), StatusCode::OK);
}

#[tokio::test]
async fn scan_all_is_planned_per_account_and_needs_a_requester() {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::routing::post;
    use axum::Router;
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::LibraryStore;
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use http_body_util::BodyExt;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};
    use tower::ServiceExt;

    use crate::api::AppState;
    use crate::auth::OperatorAuthState;

    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    );
    for (account, scan) in [("a1", true), ("a2", true), ("a3", false)] {
        library
            .upsert_account("pk", account, "us", None, scan, "test")
            .await
            .unwrap();
    }
    let member = library
        .create_user(bookclerk_library::UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    let mut cfg = Config::default();
    cfg.daemon.auth.enabled = false;
    cfg.jobs.max_pending = 8;
    let state = Arc::new(AppState {
        config: Arc::new(RwLock::new(cfg)),
        library: Arc::new(RwLock::new(library)),
        database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
        job_notify: Arc::new(Notify::new()),
        capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
        job_runtime: Arc::new(RwLock::new(())),
        work_lock: Mutex::new(()),
        discover_gate: Arc::new(Semaphore::new(1)),
        work_vectors: Arc::default(),
        taste_jobs: Default::default(),
        integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
        sources: Arc::new(RwLock::new(SourceRegistry::new())),
        destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
        auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
            String::new(),
            12,
            false,
            5,
            30,
        )))),
        reload_lock: Mutex::new(()),
        listen_reload: Arc::new(Notify::new()),
        last_bound_listen: RwLock::new(None),
        bound_addrs: RwLock::default(),
        tray: RwLock::new(None),
        tray_handoff: Mutex::new(None),
        deployment_runtime: std::sync::OnceLock::new(),
        node_api_tls_bound: std::sync::Mutex::default(),
        catalog_lease: Default::default(),
        library_swaps: tokio::sync::watch::Sender::new(0),
        covers: Arc::new(crate::covers::CoverService::detached()),
        samples: Arc::new(crate::samples::SampleService::detached()),
        hooks: std::sync::OnceLock::new(),
    });
    let scan = || {
        Request::builder()
            .method("POST")
            .uri("/api/library/scan")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap()
    };

    // The document allows `null` for a body that may be left out. As a
    // Member who owns nothing, so no job is queued.
    let nobody = Router::new()
        .route("/api/library/acquire", post(super::trigger_acquire))
        .layer(axum::Extension(super::ScanRequester::User(member)))
        .with_state(state.clone());
    for body in ["null", "{}"] {
        let request = Request::builder()
            .method("POST")
            .uri("/api/library/acquire")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let answer = nobody.clone().oneshot(request).await.unwrap();
        let answer: serde_json::Value =
            serde_json::from_slice(&answer.into_body().collect().await.unwrap().to_bytes())
                .unwrap_or_default();
        assert_eq!(answer["error"], "nothing_to_acquire", "{body}");
    }

    // Without the auth layer's requester the handler refuses.
    let bare = Router::new()
        .route("/api/library/scan", post(super::trigger_scan))
        .with_state(state.clone());
    let refused = bare.oneshot(scan()).await.unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    let app = Router::new()
        .route("/api/library/scan", post(super::trigger_scan))
        .route("/api/library/acquire", post(super::trigger_acquire))
        .layer(axum::Extension(super::ScanRequester::Operator))
        .with_state(state.clone());
    let acquire = |body: serde_json::Value| {
        Request::builder()
            .method("POST")
            .uri("/api/library/acquire")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    // Each named title is its own acquire job.
    let titles = app
        .clone()
        .oneshot(acquire(serde_json::json!({ "titles": ["T1", "T2", "t1"] })))
        .await
        .unwrap();
    assert_eq!(titles.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&titles.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["job_ids"].as_array().unwrap().len(), 2, "{body}");
    // A Member may not acquire an account that is not theirs, and owning
    // nothing has nothing to acquire.
    let as_member = Router::new()
        .route("/api/library/acquire", post(super::trigger_acquire))
        .layer(axum::Extension(super::ScanRequester::User(member)))
        .with_state(state.clone());
    let refused = as_member
        .clone()
        .oneshot(acquire(serde_json::json!({ "account": "a1" })))
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let nothing = as_member
        .oneshot(acquire(serde_json::json!({})))
        .await
        .unwrap();
    assert_eq!(nothing.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: serde_json::Value =
        serde_json::from_slice(&nothing.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["error"], "nothing_to_acquire");

    let first = app.clone().oneshot(scan()).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&first.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let ids = body["job_ids"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 2, "one job per scan-enabled account: {body}");
    assert_eq!(body["job_id"], ids[0]);

    let again = app.oneshot(scan()).await.unwrap();
    assert_eq!(again.status(), StatusCode::CONFLICT);
    let body: serde_json::Value =
        serde_json::from_slice(&again.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["error"], "conflict");
    assert_eq!(body["job_ids"].as_array().unwrap(), &ids);
}

#[tokio::test]
async fn mixed_settings_request_does_not_commit_events() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::Json;
    use bookclerk_control_plane::{
        audit_count, bootstrap_control_plane, change_count, load_events, overlay_events,
        EVENTS_NAMESPACE,
    };
    use bookclerk_library::LibraryStore;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n\n[daemon.auth]\nenabled = true\n",
    )
    .unwrap();
    let mut cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let scratch = dir.path().join("cache");
    let session = bootstrap_control_plane(&store, dir.path(), &scratch, None, &cfg)
        .await
        .unwrap();
    overlay_events(&mut cfg, &session.events, &session.library_id);
    let original_retention = session.events.body.retention_days;
    let requested = if original_retention == 14 { 15 } else { 14 };
    let audits = audit_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let changes = change_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let toml_before = std::fs::read(dir.path().join("config.toml")).unwrap();
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store.clone(),
        cfg,
    ));

    let err = super::patch_settings(
        State(state.clone()),
        Json(super::PatchSettingsRequest {
            settings: vec![
                super::SettingsUpdate {
                    key: "events.retention_days".into(),
                    value: requested.to_string(),
                },
                super::SettingsUpdate {
                    key: "daemon.listen".into(),
                    value: "0.0.0.0:8787".into(),
                },
                super::SettingsUpdate {
                    key: "daemon.auth.enabled".into(),
                    value: "false".into(),
                },
            ],
            expected_output_revision: None,
        }),
    )
    .await
    .expect_err("mixed authorities");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    use http_body_util::BodyExt;
    let bytes = err.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"], "mixed_configuration_authorities");

    let loaded = load_events(&store).await.unwrap();
    assert_eq!(loaded.revision, session.events.revision);
    assert_eq!(loaded.body.retention_days, original_retention);
    assert_eq!(audit_count(&store, EVENTS_NAMESPACE).await.unwrap(), audits);
    assert_eq!(
        change_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        changes
    );
    assert_eq!(
        std::fs::read(dir.path().join("config.toml")).unwrap(),
        toml_before
    );
    let live = state.config.read().await;
    assert_eq!(live.events.retention_days, original_retention);
    assert_eq!(live.events_revision, Some(session.events.revision));
    assert!(!live.daemon.listen.join_comma().contains("0.0.0.0"));
    assert!(live.daemon.auth.enabled);
}

/// A file-backed update the daemon refuses during reload answers
/// `settings_reload_failed` and leaves the previous `config.toml`, the
/// live settings, and what a restart would load unchanged; an accepted
/// update still reaches the file.
#[tokio::test]
async fn refused_settings_reload_keeps_the_previous_config() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::Json;
    use bookclerk_control_plane::{bootstrap_control_plane, overlay_events};
    use bookclerk_library::LibraryStore;
    use http_body_util::BodyExt;

    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    std::fs::write(
        &config_path,
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n\n[daemon.auth]\nenabled = true\n",
    )
    .unwrap();
    let mut cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let scratch = dir.path().join("cache");
    let session = bootstrap_control_plane(&store, dir.path(), &scratch, None, &cfg)
        .await
        .unwrap();
    overlay_events(&mut cfg, &session.events, &session.library_id);
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store.clone(),
        cfg,
    ));
    let toml_before = std::fs::read(&config_path).unwrap();
    let listen_before = state.config.read().await.daemon.listen.clone();

    // A valid address that is already taken fails the reload's bind preflight.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_addr = taken.local_addr().unwrap().to_string();
    let err = super::patch_settings(
        State(state.clone()),
        Json(super::PatchSettingsRequest {
            settings: vec![super::SettingsUpdate {
                key: "daemon.listen".into(),
                value: taken_addr.clone(),
            }],
            expected_output_revision: None,
        }),
    )
    .await
    .expect_err("held listen address");
    assert_eq!(err.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let bytes = err.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"], "settings_reload_failed");
    assert!(
        body["message"].as_str().unwrap().contains("previous"),
        "{body}"
    );
    assert_eq!(std::fs::read(&config_path).unwrap(), toml_before);
    assert_eq!(state.config.read().await.daemon.listen, listen_before);
    let on_restart = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    assert_eq!(on_restart.daemon.listen, listen_before);
    assert!(!on_restart.daemon.listen.join_comma().contains(&taken_addr));
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("restore"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    drop(taken);

    let ok = super::patch_settings(
        State(state.clone()),
        Json(super::PatchSettingsRequest {
            settings: vec![super::SettingsUpdate {
                key: "library.scan_interval_minutes".into(),
                value: "45".into(),
            }],
            expected_output_revision: None,
        }),
    )
    .await
    .expect("accepted file-backed update");
    assert_eq!(
        ok.0.settings
            .get("library.scan_interval_minutes")
            .map(String::as_str),
        Some("45")
    );
    let saved = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    assert_eq!(saved.library.scan_interval_minutes, 45);
    assert_eq!(saved.daemon.listen, listen_before);
}

/// When `config.toml` changes while a refused update is reloading, the
/// change is kept rather than overwritten with the older file.
#[test]
fn failed_reload_restore_leaves_a_concurrent_edit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "# working\n").unwrap();
    let previous = super::PreviousConfigFile::read(&path).unwrap();
    let written = bookclerk_config::Config::default();
    written.write_toml_file(&path).unwrap();

    std::fs::write(&path, "# edited meanwhile\n").unwrap();
    assert!(!previous.restore_after_failed_reload(&path, &written));
    assert_eq!(std::fs::read(&path).unwrap(), b"# edited meanwhile\n");

    written.write_toml_file(&path).unwrap();
    assert!(previous.restore_after_failed_reload(&path, &written));
    assert_eq!(std::fs::read(&path).unwrap(), b"# working\n");

    let fresh = dir.path().join("absent.toml");
    let none = super::PreviousConfigFile::read(&fresh).unwrap();
    written.write_toml_file(&fresh).unwrap();
    assert!(none.restore_after_failed_reload(&fresh, &written));
    assert!(!fresh.exists());
}

#[tokio::test]
async fn events_only_settings_patch_commits() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use axum::extract::State;
    use axum::Json;
    use bookclerk_control_plane::{bootstrap_control_plane, load_events, overlay_events};
    use bookclerk_library::LibraryStore;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n\n[daemon.auth]\nenabled = true\n",
    )
    .unwrap();
    let mut cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let scratch = dir.path().join("cache");
    let session = bootstrap_control_plane(&store, dir.path(), &scratch, None, &cfg)
        .await
        .unwrap();
    overlay_events(&mut cfg, &session.events, &session.library_id);
    let requested = if session.events.body.retention_days == 14 {
        15
    } else {
        14
    };
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store.clone(),
        cfg,
    ));
    let ok = super::patch_settings(
        State(state.clone()),
        Json(super::PatchSettingsRequest {
            settings: vec![super::SettingsUpdate {
                key: "events.retention_days".into(),
                value: requested.to_string(),
            }],
            expected_output_revision: None,
        }),
    )
    .await
    .expect("events-only patch");
    assert_eq!(
        ok.0.effective
            .get("events.retention_days")
            .map(String::as_str),
        Some(requested.to_string()).as_deref()
    );
    let loaded = load_events(&store).await.unwrap();
    assert_eq!(loaded.body.retention_days, requested);
    assert_eq!(loaded.revision, session.events.revision + 1);
    let live = state.config.read().await;
    assert_eq!(live.events.retention_days, requested);
    assert_eq!(live.events_revision, Some(loaded.revision));
}

#[test]
fn diagnostics_sharing_is_a_settings_toggle() {
    for key in ["diagnostics.share_reports", "diagnostics.share_usage"] {
        assert!(allowed_setting_key(key));
        assert!(matches!(settings_authority(key), SettingsAuthority::File));
        assert_eq!(normalize_setting_value(key, " On ").as_deref(), Ok("true"));
        assert_eq!(normalize_setting_value(key, "0").as_deref(), Ok("false"));
        assert!(normalize_setting_value(key, "sometimes").is_err());
    }
    let mut cfg = Config::default();
    cfg.diagnostics.share_usage = true;
    let snapshot = current_settings_snapshot(&cfg);
    assert_eq!(
        snapshot
            .get("diagnostics.share_reports")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        snapshot.get("diagnostics.share_usage").map(String::as_str),
        Some("true")
    );
}

#[tokio::test]
async fn diagnostics_reports_list_newest_first() {
    use axum::extract::State;
    use bookclerk_library::LibraryStore;

    let dir = tempfile::tempdir().unwrap();
    let cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    let store = LibraryStore::from_connection(db);
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store, cfg,
    ));
    let empty = super::get_diagnostics_reports(State(state.clone())).await;
    assert!(empty.0.reports.is_empty());
    for n in 1..=2_u64 {
        bookclerk_config::record_report(
            dir.path(),
            bookclerk_config::ReportRecord {
                report_id: bookclerk_config::ReportId::parse(&format!(
                    "0e9ced79-df3c-4dae-872b-2e5772b0000{n}"
                ))
                .unwrap(),
                trigger: "crash".into(),
                version: "1".into(),
                sent_at_unix_ms: n,
                access_code: bookclerk_config::AccessCode::parse("K7QM3XRDPW9TH2CF")
                    .filter(|_| n == 2),
                deleted_at_unix_ms: None,
            },
        )
        .unwrap();
    }
    let listed = super::get_diagnostics_reports(State(state)).await;
    assert_eq!(
        listed
            .0
            .reports
            .iter()
            .map(|r| r.report_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "0e9ced79-df3c-4dae-872b-2e5772b00002",
            "0e9ced79-df3c-4dae-872b-2e5772b00001"
        ]
    );
    assert_eq!(
        listed.0.reports[0].access_code.as_deref(),
        Some("K7QM-3XRD-PW9T-H2CF")
    );
    assert_eq!(listed.0.reports[1].access_code, None);
}

#[tokio::test]
async fn cache_settings_patch_commits_to_the_database_only() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use axum::extract::State;
    use axum::Json;
    use bookclerk_control_plane::{bootstrap_control_plane, load_cache_settings};
    use bookclerk_library::LibraryStore;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n",
    )
    .unwrap();
    let cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    bootstrap_control_plane(&store, dir.path(), &dir.path().join("cache"), None, &cfg)
        .await
        .unwrap();
    let toml_before = std::fs::read(dir.path().join("config.toml")).unwrap();
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store.clone(),
        cfg,
    ));
    let patch = |settings: Vec<(&str, &str)>| super::PatchSettingsRequest {
        settings: settings
            .into_iter()
            .map(|(key, value)| super::SettingsUpdate {
                key: key.into(),
                value: value.into(),
            })
            .collect(),
        expected_output_revision: None,
    };

    let before = super::get_settings(State(state.clone())).await.unwrap();
    assert_eq!(
        before
            .0
            .settings
            .get("cache.budget_bytes")
            .map(String::as_str),
        Some("1073741824")
    );

    let ok = super::patch_settings(
        State(state.clone()),
        Json(patch(vec![
            ("cache.unviewed_days", "30"),
            ("cache.budget_bytes", "536870912"),
        ])),
    )
    .await
    .expect("cache-only patch");
    assert_eq!(
        ok.0.effective
            .get("cache.unviewed_days")
            .map(String::as_str),
        Some("30")
    );
    let stored = load_cache_settings(&store).await.unwrap().expect("stored");
    assert_eq!(stored.body.unviewed_days, 30);
    assert_eq!(stored.body.budget_bytes, 512 << 20);
    assert_eq!(
        std::fs::read(dir.path().join("config.toml")).unwrap(),
        toml_before,
        "cache settings never reach config.toml"
    );

    for bad in [
        patch(vec![("cache.budget_bytes", "12")]),
        patch(vec![
            ("cache.unviewed_days", "31"),
            ("events.concurrency", "2"),
        ]),
    ] {
        let err = super::patch_settings(State(state.clone()), Json(bad))
            .await
            .expect_err("rejected");
        assert_eq!(err.status(), axum::http::StatusCode::BAD_REQUEST);
    }
    let unchanged = load_cache_settings(&store).await.unwrap().expect("stored");
    assert_eq!(unchanged.revision, stored.revision);
}

/// After another host commits a newer `core.output`, `settings` shows
/// the stored document while `effective` keeps the values this host has
/// applied, next to the revision they came from.
#[tokio::test]
async fn effective_output_values_are_the_applied_revision() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use axum::extract::State;
    use bookclerk_config::NamingProfile;
    use bookclerk_control_plane::{
        bootstrap_control_plane, overlay_core_documents, replace_output, ConfigActor, OutputReplace,
    };
    use bookclerk_library::LibraryStore;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n",
    )
    .unwrap();
    let mut cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let session =
        bootstrap_control_plane(&store, dir.path(), &dir.path().join("cache"), None, &cfg)
            .await
            .unwrap();
    overlay_core_documents(&mut cfg, &session);
    let applied = session.output.body.naming_profile;
    let other = match applied {
        NamingProfile::Audiobookshelf => NamingProfile::Classic,
        NamingProfile::Classic => NamingProfile::Audiobookshelf,
    };
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store.clone(),
        cfg,
    ));

    // Another host commits the next revision; this one has not reconciled.
    let mut body = session.output.body.clone();
    body.naming_profile = other;
    let OutputReplace::Applied(stored) = replace_output(
        &store,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        session.output.revision,
        &body,
        "other-host-output",
    )
    .await
    .unwrap() else {
        panic!("output replace did not apply");
    };

    let spelled = |profile: NamingProfile| profile.as_str().to_string();
    let got = super::get_settings(State(state)).await.unwrap().0;
    assert_eq!(got.output_revision, Some(stored.revision));
    assert_eq!(
        got.settings.get("output.naming_profile"),
        Some(&spelled(other))
    );
    assert_eq!(
        got.effective.get("output.naming_profile"),
        Some(&spelled(applied))
    );
    assert_eq!(
        got.effective.get("output.revision"),
        Some(&session.output.revision.to_string())
    );
}

#[tokio::test]
async fn output_settings_patch_commits_and_rejects_mixed_or_invalid_requests() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::Json;
    use bookclerk_control_plane::{
        audit_count, bootstrap_control_plane, load_output, overlay_core_documents, OUTPUT_NAMESPACE,
    };
    use bookclerk_library::LibraryStore;

    let dir = tempfile::tempdir().unwrap();
    // The TOML seed: imported once, then ignored.
    std::fs::write(
        dir.path().join("config.toml"),
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n\n[daemon.auth]\nenabled = true\n\n\
             [output]\nwidevine = true\nnaming_profile = \"classic\"\n",
    )
    .unwrap();
    let mut cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let scratch = dir.path().join("cache");
    let session = bootstrap_control_plane(&store, dir.path(), &scratch, None, &cfg)
        .await
        .unwrap();
    assert!(session.output.body.widevine);
    overlay_core_documents(&mut cfg, &session);
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store.clone(),
        cfg,
    ));
    let patch = |settings: Vec<(&str, &str)>| {
        super::patch_settings(
            State(state.clone()),
            Json(super::PatchSettingsRequest {
                settings: settings
                    .into_iter()
                    .map(|(key, value)| super::SettingsUpdate {
                        key: key.into(),
                        value: value.into(),
                    })
                    .collect(),
                expected_output_revision: None,
            }),
        )
    };

    let shown = super::get_settings(State(state.clone())).await.unwrap();
    assert_eq!(
        shown
            .0
            .settings
            .get("output.naming_profile")
            .map(String::as_str),
        Some("classic")
    );
    assert_eq!(
        shown.0.effective.get("output.revision").map(String::as_str),
        Some("1")
    );

    let ok = patch(vec![
        ("output.format", "single_mp3"),
        ("output.multi_destination", "refetch_all"),
    ])
    .await
    .expect("output-only patch");
    assert_eq!(
        ok.0.settings.get("output.format").map(String::as_str),
        Some("single_mp3")
    );
    let loaded = load_output(&store).await.unwrap();
    assert_eq!(loaded.revision, session.output.revision + 1);
    assert_eq!(
        loaded.body.format,
        bookclerk_config::OutputFormat::SingleMp3
    );
    {
        let live = state.config.read().await;
        assert_eq!(
            live.output.format,
            bookclerk_config::OutputFormat::SingleMp3
        );
        assert_eq!(
            live.output.multi_destination,
            bookclerk_config::MultiDestinationMode::RefetchAll
        );
        assert_eq!(live.output_revision, Some(loaded.revision));
    }
    let audits = audit_count(&store, OUTPUT_NAMESPACE).await.unwrap();

    // A client that read an older revision gets 409 and writes nothing.
    let stale = super::patch_settings(
        State(state.clone()),
        Json(super::PatchSettingsRequest {
            settings: vec![super::SettingsUpdate {
                key: "output.create_cue".into(),
                value: "true".into(),
            }],
            expected_output_revision: Some(session.output.revision),
        }),
    )
    .await
    .expect_err("stale expected revision");
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(load_output(&store).await.unwrap(), loaded);
    assert_eq!(audit_count(&store, OUTPUT_NAMESPACE).await.unwrap(), audits);

    let mixed = patch(vec![
        ("output.create_cue", "true"),
        ("library.auto_acquire", "true"),
    ])
    .await
    .expect_err("mixed authorities");
    assert_eq!(mixed.status(), StatusCode::BAD_REQUEST);
    let invalid = patch(vec![("output.cover_size", "huge")])
        .await
        .expect_err("invalid value");
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(load_output(&store).await.unwrap(), loaded);
    assert_eq!(audit_count(&store, OUTPUT_NAMESPACE).await.unwrap(), audits);
}

#[tokio::test]
async fn output_settings_revision_tracks_the_document_not_the_applied_runtime() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use axum::extract::State;
    use axum::Json;
    use bookclerk_control_plane::{
        bootstrap_control_plane, load_output, overlay_core_documents, replace_output, ConfigActor,
        OutputReplace,
    };
    use bookclerk_library::LibraryStore;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n\n[daemon.auth]\nenabled = true\n",
    )
    .unwrap();
    let mut cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let scratch = dir.path().join("cache");
    let session = bootstrap_control_plane(&store, dir.path(), &scratch, None, &cfg)
        .await
        .unwrap();
    overlay_core_documents(&mut cfg, &session);
    let state = std::sync::Arc::new(crate::config_authority::control_plane_test_state(
        store.clone(),
        cfg,
    ));

    // Another host commits a new revision; this host has not applied it.
    let mut body = session.output.body.clone();
    body.set("output.create_cue", "true").unwrap();
    let written = match replace_output(
        &store,
        &ConfigActor::Operator { id: "peer".into() },
        session.output.revision,
        &body,
        "peer-write",
    )
    .await
    .unwrap()
    {
        OutputReplace::Applied(doc) => doc,
        other => panic!("unexpected outcome: {other:?}"),
    };

    let shown = super::get_settings(State(state.clone())).await.unwrap().0;
    assert_eq!(
        shown.settings.get("output.create_cue").map(String::as_str),
        Some("true")
    );
    assert_eq!(shown.output_revision, Some(written.revision));
    assert_eq!(
        shown.effective.get("output.revision").map(String::as_str),
        Some(session.output.revision.to_string()).as_deref()
    );

    // The document revision the panel echoes back is accepted.
    let saved = super::patch_settings(
        State(state.clone()),
        Json(super::PatchSettingsRequest {
            settings: vec![super::SettingsUpdate {
                key: "output.download_pdf".into(),
                value: (!written.body.download_pdf).to_string(),
            }],
            expected_output_revision: shown.output_revision,
        }),
    )
    .await
    .expect("document revision is current")
    .0;
    let loaded = load_output(&store).await.unwrap();
    assert_eq!(loaded.revision, written.revision + 1);
    assert_eq!(saved.output_revision, Some(loaded.revision));
    assert_ne!(loaded.body.download_pdf, written.body.download_pdf);
    assert!(loaded.body.create_cue);
}

#[tokio::test]
async fn reload_events_read_failure_keeps_the_previous_runtime() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use async_trait::async_trait;
    use bookclerk_control_plane::{bootstrap_control_plane, load_events, overlay_events};
    use bookclerk_integrations::{
        DomainEvent, EventResult, Integration, IntegrationContext, IntegrationHealth,
        IntegrationRegistry,
    };
    use bookclerk_library::LibraryStore;

    struct StopProbe {
        stopped: Arc<AtomicBool>,
    }

    #[async_trait]
    impl Integration for StopProbe {
        fn id(&self) -> &str {
            "stop-probe"
        }

        async fn start(&self, _ctx: IntegrationContext) -> bookclerk_integrations::Result<()> {
            Ok(())
        }

        async fn stop(&self) -> bookclerk_integrations::Result<()> {
            self.stopped.store(true, Ordering::SeqCst);
            Ok(())
        }

        async fn health(&self) -> bookclerk_integrations::Result<IntegrationHealth> {
            Ok(IntegrationHealth {
                id: "stop-probe".into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }

        async fn deliver_domain_event(
            &self,
            _event: DomainEvent,
        ) -> bookclerk_integrations::Result<EventResult> {
            Ok(EventResult::Ack)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[daemon]\nlisten = \"127.0.0.1:8787\"\n\n[daemon.auth]\nenabled = false\n",
    )
    .unwrap();
    let mut cfg = bookclerk_config::Config::load(Some(dir.path().to_path_buf()), None).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    let scratch = dir.path().join("cache");
    let session = bootstrap_control_plane(&store, dir.path(), &scratch, None, &cfg)
        .await
        .unwrap();
    overlay_events(&mut cfg, &session.events, &session.library_id);
    let revision = session.events.revision;
    let retention = session.events.body.retention_days;
    let stopped = Arc::new(AtomicBool::new(false));
    let mut app = crate::config_authority::control_plane_test_state(store.clone(), cfg);
    app.integrations = Arc::new(tokio::sync::RwLock::new(IntegrationRegistry::new()));
    app.integrations.write().await.register(Arc::new(StopProbe {
        stopped: Arc::clone(&stopped),
    }));
    let state = Arc::new(app);
    let auth_before = state.auth.read().await.token.clone();
    let err = crate::config_authority::FAIL_EVENTS_PUBLICATION_READ
        .scope((), super::reload_daemon_config_held(&state))
        .await
        .expect_err("injected read must fail the reload");
    assert!(
        err.to_string()
            .contains("injected events publication read failure"),
        "{err}"
    );
    assert!(
        !stopped.load(Ordering::SeqCst),
        "old integration was stopped"
    );
    assert_eq!(state.integrations.read().await.all().len(), 1);
    assert_eq!(state.integrations.read().await.all()[0].id(), "stop-probe");
    assert_eq!(state.auth.read().await.token, auth_before);
    let live = state.config.read().await;
    assert_eq!(live.events_revision, Some(revision));
    assert_eq!(live.events.retention_days, retention);
    assert_eq!(
        live.events_authority.as_deref(),
        Some(session.library_id.as_str())
    );
    let loaded = load_events(&store).await.unwrap();
    assert_eq!(loaded.revision, revision);
    assert_eq!(loaded.body.retention_days, retention);
}

/// A live invite serves the app's document under its policy, and a
/// missing build is a 404.
#[tokio::test]
async fn the_invite_page_serves_the_app_under_its_policy() {
    let dist = tempfile::tempdir().unwrap();
    let index = dist.path().join("index.html");
    std::fs::write(&index, "<!doctype html><title>SPA</title>").unwrap();
    let res = super::serve_invite_spa(&index).await;
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    assert_eq!(
        res.headers()[axum::http::header::CONTENT_SECURITY_POLICY],
        super::SPA_CSP
    );
    let missing = super::serve_invite_spa(&dist.path().join("gone.html")).await;
    assert_eq!(missing.status(), axum::http::StatusCode::NOT_FOUND);
}
