//! Tests for the daemon's startup: [`run`]'s early exits and
//! [`assemble_host`] on a control plane opened over an in-process database,
//! the way the other daemon tests open one, since [`start_host`] would
//! launch the database plugin as a jailed guest.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookclerk_config::Config;
use sea_orm::ConnectionTrait as _;
use tower::ServiceExt;

use super::embedded::{EmbeddedHost, EmbeddedOptions};
use super::{assemble_host, run, serve_listeners, Args, HostMode, OpenApiVersion};

/// Opens the control plane over an in-process SQLite database in `files`,
/// with `config_toml` as its `config.toml`.
pub(crate) async fn opened(
    files: &tempfile::TempDir,
    config_toml: &str,
) -> bookclerk_plugin_host::HostControlPlane {
    let files_path = files.path();
    std::fs::write(files_path.join("config.toml"), config_toml).unwrap();
    let config = Config::load(
        Some(files_path.to_path_buf()),
        Some(files_path.join("config.toml")),
    )
    .unwrap();
    config.paths().ensure_dirs().unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&files_path.join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = bookclerk_library::LibraryStore::from_connection(db);
    bookclerk_plugin_host::open_host_control_plane_with_store(
        &config,
        bookclerk_plugin_host::DatabaseRegistry::default(),
        store,
    )
    .await
    .unwrap()
}

/// Arguments that point the daemon at `files` and nothing else.
fn args_for(files: &tempfile::TempDir) -> Args {
    Args {
        bookclerk_files: Some(files.path().to_path_buf()),
        config: None,
        listen: None,
        print_openapi: None,
    }
}

#[tokio::test]
async fn an_embedded_host_serves_its_router_without_binding_anything() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let host = assemble_host(opened(&files, "").await, HostMode::Embedded)
        .await
        .unwrap();
    assert!(host.state.last_bound_listen.read().await.is_none());
    let response = host
        .app
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    host.process_shutdown
        .store(true, std::sync::atomic::Ordering::SeqCst);
}

#[tokio::test]
async fn a_listening_host_refuses_an_unsafe_listen_address() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let config = "[daemon]\nlisten = \"0.0.0.0:0\"\n\n[daemon.auth]\nenabled = false\n";
    let Err(err) = assemble_host(opened(&files, config).await, HostMode::Listening).await else {
        panic!("a non-loopback listen without auth must be refused");
    };
    assert!(err.to_string().contains("unsafe"), "{err}");
}

#[tokio::test]
async fn an_embedded_host_ignores_the_listen_address() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let config = "[daemon]\nlisten = \"0.0.0.0:0\"\n\n[daemon.auth]\nenabled = false\n";
    let host = assemble_host(opened(&files, config).await, HostMode::Embedded).await;
    assert!(host.is_ok(), "nothing is bound, so listen is not checked");
}

#[tokio::test]
async fn run_prints_the_openapi_document_and_starts_nothing() {
    for version in [OpenApiVersion::V31, OpenApiVersion::V30] {
        let files = tempfile::tempdir().unwrap();
        let args = Args {
            print_openapi: Some(version),
            ..args_for(&files)
        };
        run(args).await.unwrap();
        assert!(
            !files.path().join("library.db").exists(),
            "printing the document opens no library"
        );
    }
}

#[tokio::test]
async fn run_refuses_an_unparsable_listen_flag_before_starting() {
    let files = tempfile::tempdir().unwrap();
    let args = Args {
        listen: Some("not an address".into()),
        ..args_for(&files)
    };
    let err = run(args).await.unwrap_err();
    assert!(err.to_string().contains("--listen"), "{err}");
    assert!(!files.path().join("library.db").exists());
}

#[tokio::test]
async fn the_desktop_host_answers_as_the_operator_before_an_owner_exists() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let parts = assemble_host(opened(&files, "").await, HostMode::Embedded)
        .await
        .unwrap();
    let host = EmbeddedHost::from_host(parts, None);
    let response = host
        .handle(Request::get("/api/status").body(Vec::new()).unwrap())
        .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the window is the operator without a token of its own"
    );
    host.shutdown().await;
}

/// A JSON request from the window's own page.
fn window_json(method: &str, path: &str, body: &str) -> Request<Vec<u8>> {
    Request::builder()
        .method(method)
        .uri(format!("bookclerk://localhost{path}"))
        .header("origin", "bookclerk://localhost")
        .header("content-type", "application/json")
        .body(body.as_bytes().to_vec())
        .unwrap()
}

/// The window's `GET /api/auth/me` answer.
async fn who(host: &EmbeddedHost) -> (StatusCode, serde_json::Value) {
    let response = host.handle(window_json("GET", "/api/auth/me", "")).await;
    let status = response.status();
    let body = serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null);
    (status, body)
}

/// Whatever a sign-out clears, and whether or not this branch can seal the
/// window's session, no session of the patron outlives it.
#[tokio::test]
async fn signing_the_desktop_window_out_leaves_no_session_behind() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let password = r#"{"login_name":"dana","password":"correct horse battery staple"}"#;
    let elevate = r#"{"password":"correct horse battery staple"}"#;
    for (node, impersonating, sign_out) in [
        (None, true, "/api/auth/logout"),
        // Leaves the operator cookie, so only the path tells it is a sign-out.
        (Some("window-test-node"), false, "/api/portal/logout"),
        (Some("window-test-node"), true, "/api/portal/logout"),
    ] {
        let case = format!("{node:?} {impersonating} {sign_out}");
        let files = tempfile::tempdir().unwrap();
        let parts = assemble_host(opened(&files, "").await, HostMode::Embedded)
            .await
            .unwrap();
        let state = parts.state.clone();
        let host = EmbeddedHost::from_host(parts, node.map(str::to_owned));
        let library = state.library_snapshot().await;
        let send = |method: &'static str, path: &'static str, body: String| {
            let (host, case) = (&host, &case);
            async move {
                let answer = host.handle(window_json(method, path, &body)).await;
                assert!(answer.status().is_success(), "{case}: {path}");
                serde_json::from_slice::<serde_json::Value>(answer.body()).unwrap_or_default()
            }
        };
        let owner = send("POST", "/api/auth/bootstrap", password.into()).await["user_id"]
            .as_i64()
            .expect("the Owner's id");
        let identity = library
            .first_portal_identity_for_user(owner)
            .await
            .unwrap()
            .expect("the Owner's identity");
        let owner_sessions = || async {
            library
                .list_portal_sessions_for_identity(identity.id)
                .await
                .unwrap()
                .len()
        };
        send("POST", "/api/auth/elevate", elevate.into()).await;
        if impersonating {
            let mut members = Vec::new();
            for name in ["sam", "kim"] {
                let body =
                    format!(r#"{{"role":"member","login_name":"{name}","mint_invite":false}}"#);
                let made = send("POST", "/api/users", body).await;
                members.push(made["user"]["id"].as_i64().expect("new member id"));
            }
            let act_as = |id: i64| format!(r#"{{"user_id":{id}}}"#);
            send("POST", "/api/auth/impersonate", act_as(members[0])).await;
            send("DELETE", "/api/auth/impersonate", String::new()).await;
            assert_eq!(owner_sessions().await, 1, "{case}: stopped");
            let (_, me) = who(&host).await;
            assert_eq!(me["elevated"], true, "{case}: {me}");
            send("POST", "/api/auth/impersonate", act_as(members[1])).await;
            assert_eq!(owner_sessions().await, 1, "{case}: set aside");
        }
        send("POST", sign_out, "{}".into()).await;
        assert_eq!(owner_sessions().await, 0, "{case}: signed out");
        if let Some(node) = node {
            let kept = crate::embedded::session::remembered(&library, node).await;
            assert_eq!(kept.unwrap(), None, "{case}");
        }
        host.shutdown().await;
    }
}

/// The window never puts back a session that ended meanwhile, and goes back
/// to its own patron when the elevation runs out while impersonating.
#[tokio::test]
async fn impersonation_in_the_window_ends_as_its_own_live_patron() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let parts = assemble_host(opened(&files, "").await, HostMode::Embedded)
        .await
        .unwrap();
    let state = parts.state.clone();
    let host = EmbeddedHost::from_host(parts, None);
    let library = state.library_snapshot().await;
    let send = |method: &'static str, path: &'static str, body: String| {
        let host = &host;
        async move {
            let answer = host.handle(window_json(method, path, &body)).await;
            assert!(answer.status().is_success(), "{method} {path}");
            serde_json::from_slice::<serde_json::Value>(answer.body()).unwrap_or_default()
        }
    };
    let sessions = |user: i64| {
        let library = &library;
        async move {
            let identity = library
                .first_portal_identity_for_user(user)
                .await
                .unwrap()
                .expect("the user's identity");
            let rows = library.list_portal_sessions_for_identity(identity.id).await;
            rows.unwrap().len()
        }
    };
    let act_as = |id: i64| format!(r#"{{"user_id":{id}}}"#);
    let elevate = || String::from(r#"{"password":"correct horse battery staple"}"#);
    let bootstrap = r#"{"login_name":"dana","password":"correct horse battery staple"}"#;
    let dana = send("POST", "/api/auth/bootstrap", bootstrap.into()).await["user_id"]
        .as_i64()
        .expect("the Owner's id");
    send("POST", "/api/auth/elevate", elevate()).await;
    let mut others = Vec::new();
    for (name, role) in [("sam", "owner"), ("kim", "member")] {
        let body = format!(
            r#"{{"role":"{role}","login_name":"{name}","password":"correct horse battery staple","mint_invite":false}}"#
        );
        let made = send("POST", "/api/users", body).await;
        others.push(made["user"]["id"].as_i64().expect("new user id"));
    }
    let (sam, kim) = (others[0], others[1]);

    // The patron's session was revoked from another device meanwhile: the
    // window keeps the one the route made.
    send("POST", "/api/auth/impersonate", act_as(kim)).await;
    library.delete_portal_sessions_for_user(dana).await.unwrap();
    send("DELETE", "/api/auth/impersonate", String::new()).await;
    assert_eq!(sessions(dana).await, 1);
    let (_, me) = who(&host).await;
    assert_eq!(me["user"]["id"], dana, "{me}");

    // The elevation runs out while impersonating: the window is the Owner
    // again, on the same session, and no longer elevated.
    send("POST", "/api/auth/impersonate", act_as(sam)).await;
    host.expire_elevation();
    let (_, me) = who(&host).await;
    assert_eq!(me["user"]["id"], dana, "{me}");
    assert_eq!(me["elevated"], false, "{me}");
    assert!(me["impersonating"].is_null(), "{me}");
    assert_eq!(sessions(dana).await, 1);

    // The library ended the elevation early, and Kim signs in while the
    // window still holds its cookie: the Owner does not come back later.
    send("POST", "/api/auth/elevate", elevate()).await;
    send("POST", "/api/auth/impersonate", act_as(sam)).await;
    let kim_signs_in = r#"{"login":"kim","password":"correct horse battery staple"}"#;
    send("POST", "/api/auth/password", kim_signs_in.into()).await;
    host.expire_elevation();
    let (_, me) = who(&host).await;
    assert_eq!(me["user"]["id"], kim, "{me}");
    assert!(me["impersonating"].is_null(), "{me}");
    assert_eq!(sessions(dana).await, 0);

    send("POST", "/api/auth/logout", "{}".into()).await;
    assert_eq!(sessions(dana).await, 0);
    assert_eq!(sessions(kim).await, 0);
    host.shutdown().await;
}

#[tokio::test]
async fn the_desktop_window_opens_as_its_kept_patron_and_elevates_like_the_web() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let node = "window-test-node";
    // Public origin set: the window's cookie requests still pass the CSRF check.
    let config = "[integrations]\npublic_origin = \"https://library.example\"\n";
    let parts = assemble_host(opened(&files, config).await, HostMode::Embedded)
        .await
        .unwrap();
    let state = parts.state.clone();
    let host = EmbeddedHost::from_host(parts, Some(node.to_owned()));
    let library = state.library_snapshot().await;
    let kept = || async {
        crate::embedded::session::remembered(&library, node)
            .await
            .unwrap()
    };

    // First run: the operator creates the Owner, and the window becomes them.
    let created = host
        .handle(window_json(
            "POST",
            "/api/auth/bootstrap",
            r#"{"login_name":"dana","password":"correct horse battery staple"}"#,
        ))
        .await;
    assert_eq!(created.status(), StatusCode::OK);
    assert!(created.headers().get("set-cookie").is_none());
    let first = kept().await.expect("session kept");
    let (status, me) = who(&host).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["role"], "owner", "{me}");
    assert_eq!(me["elevated"], false);

    // Server settings need the operator; the Owner elevates with a password.
    let refused = host
        .handle(window_json("GET", "/api/config/plugin-instances", ""))
        .await;
    assert!(refused.status().is_client_error(), "{}", refused.status());
    let elevated = host
        .handle(window_json(
            "POST",
            "/api/auth/elevate",
            r#"{"password":"correct horse battery staple"}"#,
        ))
        .await;
    assert_eq!(elevated.status(), StatusCode::OK);
    assert!(elevated.headers().get("set-cookie").is_none());
    let (_, me) = who(&host).await;
    assert_eq!(me["elevated"], true, "{me}");
    let status = host
        .handle(window_json("GET", "/api/config/plugin-instances", ""))
        .await;
    assert_eq!(status.status(), StatusCode::OK);

    // Elevated, the Owner impersonates a Member and stops, as on the web.
    let member = host
        .handle(window_json(
            "POST",
            "/api/users",
            r#"{"role":"member","login_name":"sam","mint_invite":false}"#,
        ))
        .await;
    assert!(member.status().is_success(), "{}", member.status());
    let member: serde_json::Value = serde_json::from_slice(member.body()).unwrap();
    let member_id = member["user"]["id"].as_i64().expect("new member id");
    let acting = host
        .handle(window_json(
            "POST",
            "/api/auth/impersonate",
            &format!(r#"{{"user_id":{member_id}}}"#),
        ))
        .await;
    assert_eq!(acting.status(), StatusCode::OK);
    let (_, me) = who(&host).await;
    assert_eq!(me["impersonating"]["user_id"], member_id, "{me}");
    let stopped = host
        .handle(window_json("DELETE", "/api/auth/impersonate", ""))
        .await;
    assert_eq!(stopped.status(), StatusCode::OK);
    let (_, me) = who(&host).await;
    assert!(me["impersonating"].is_null(), "{me}");
    assert_eq!(me["elevated"], true, "{me}");

    let ended = host
        .handle(window_json("DELETE", "/api/auth/elevate", ""))
        .await;
    assert_eq!(ended.status(), StatusCode::OK);
    let (_, me) = who(&host).await;
    assert_eq!(
        (me["role"].clone(), me["elevated"].clone()),
        ("owner".into(), false.into())
    );
    assert_eq!(
        kept().await,
        Some(first.clone()),
        "elevating and impersonating never rewrite the kept session"
    );
    let owner_id = crate::embedded::session::patron(&library, &first)
        .await
        .unwrap()
        .expect("the kept session still signs the Owner in");
    let identity = library
        .first_portal_identity_for_user(owner_id)
        .await
        .unwrap()
        .expect("the Owner's identity");
    let owner_sessions = || async {
        library
            .list_portal_sessions_for_identity(identity.id)
            .await
            .unwrap()
            .len()
    };
    assert_eq!(
        owner_sessions().await,
        1,
        "stopping leaves no spare session"
    );

    // The next launch opens as the same patron, on a fresh session.
    let reopened = host.relaunched();
    reopened.open_session().await;
    let renewed = kept().await.expect("session still kept");
    assert_ne!(renewed, first, "the session is swapped at launch");
    assert_eq!(
        crate::embedded::session::patron(&library, &first)
            .await
            .unwrap(),
        None
    );
    let (_, me) = who(&reopened).await;
    assert_eq!(me["role"], "owner", "{me}");

    // Signing out while impersonating ends the kept session with the rest,
    // forgets this computer, and the window asks for a sign-in.
    for (path, body) in [
        (
            "/api/auth/elevate",
            String::from(r#"{"password":"correct horse battery staple"}"#),
        ),
        (
            "/api/auth/impersonate",
            format!(r#"{{"user_id":{member_id}}}"#),
        ),
    ] {
        let answer = reopened.handle(window_json("POST", path, &body)).await;
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
    }
    assert_eq!(kept().await, Some(renewed));
    let out = reopened
        .handle(window_json("POST", "/api/auth/logout", "{}"))
        .await;
    assert!(out.status().is_success(), "{}", out.status());
    assert_eq!(kept().await, None);
    assert_eq!(
        owner_sessions().await,
        0,
        "no session outlives the sign-out"
    );
    let (status, _) = who(&reopened).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Signing in again remembers the patron.
    let signed_in = reopened
        .handle(window_json(
            "POST",
            "/api/auth/password",
            r#"{"login":"dana","password":"correct horse battery staple"}"#,
        ))
        .await;
    assert_eq!(
        signed_in.status(),
        StatusCode::OK,
        "{:?}",
        String::from_utf8_lossy(signed_in.body())
    );
    let current = kept().await.expect("the sign-in is kept");
    // The sign-in's web session was swapped for a window session.
    let sessions = reopened
        .handle(window_json("GET", "/api/auth/sessions", ""))
        .await;
    let sessions: serde_json::Value = serde_json::from_slice(sessions.body()).unwrap();
    let current_session = sessions["sessions"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["is_current"] == true))
        .unwrap_or_else(|| panic!("no current session in {sessions}"));
    assert!(
        current_session["client_label"]
            .as_str()
            .is_some_and(|label| label.starts_with("Desktop app on")),
        "{current_session}"
    );

    // The portal's own sign-out forgets the window's session too.
    let out = reopened
        .handle(window_json("POST", "/api/portal/logout", "{}"))
        .await;
    assert!(out.status().is_success(), "{}", out.status());
    assert_eq!(kept().await, None);
    let signed_in = reopened
        .handle(window_json(
            "POST",
            "/api/auth/password",
            r#"{"login":"dana","password":"correct horse battery staple"}"#,
        ))
        .await;
    assert_eq!(signed_in.status(), StatusCode::OK);
    assert_ne!(kept().await, Some(current));
    let current = kept().await.expect("the new sign-in is kept");

    // A revoked session sends the next launch to the sign-in screen.
    crate::embedded::session::end(&library, &current).await;
    let revoked = host.relaunched();
    revoked.open_session().await;
    assert_eq!(kept().await, None);
    let (status, _) = who(&revoked).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    host.shutdown().await;
}

#[tokio::test]
async fn the_desktop_host_refuses_to_start_on_an_interrupted_shared_branch_join() {
    let files = tempfile::tempdir().unwrap();
    // A copy beside `config.toml` is what a shared branch join that died while
    // replacing the bootstrap files leaves behind.
    std::fs::write(files.path().join("config.toml.pre-shared-branch"), "").unwrap();
    let options = EmbeddedOptions {
        bookclerk_files: Some(files.path().to_path_buf()),
        config: None,
    };
    let Err(err) = EmbeddedHost::start(options, "bookclerk-desktop-test").await else {
        panic!("an interrupted shared branch join must stop the start");
    };
    assert!(err.to_string().contains("interrupted"), "{err}");
    assert!(!files.path().join("library.db").exists());
}

#[tokio::test]
async fn a_listening_host_binds_serves_and_stops_on_shutdown() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let config = "[daemon]\nlisten = \"127.0.0.1:0\"\ntray = false\n";
    let parts = assemble_host(opened(&files, config).await, HostMode::Listening)
        .await
        .unwrap();
    let state = parts.state.clone();
    let reload = parts.listen_reload.clone();
    let shutdown = parts.process_shutdown.clone();
    let served = bookclerk_config::task::spawn(serve_listeners(parts));
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while state.last_bound_listen.read().await.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the listener binds");
    shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
    // The listeners stop on a reload notice too; with the flag set, the
    // daemon then exits instead of rebinding.
    reload.notify_waiters();
    tokio::time::timeout(std::time::Duration::from_secs(30), served)
        .await
        .expect("the daemon stops")
        .unwrap()
        .unwrap();
}

/// Every line a started host writes in its first seconds (startup, the
/// first pass of each background service, a job worker and event worker
/// idling, a web request) carries a trace id and span id. A line written
/// outside every span would have none: a background loop without its
/// service span, or a task started without the caller's span.
///
/// Work on blocking threads is not seen here (the capture is this
/// thread's), and neither are other crates' lines.
#[tokio::test]
async fn every_line_a_started_host_writes_carries_trace_ids() {
    use std::sync::{Arc, Mutex};
    use tracing::Instrument as _;
    use tracing_subscriber::layer::{Context, SubscriberExt as _};
    use tracing_subscriber::registry::LookupSpan;
    use tracing_subscriber::Layer;

    /// Each Bookclerk line without ids: its target and message.
    type Untraced = Arc<Mutex<Vec<String>>>;

    /// Records the Bookclerk lines that have no ids in scope.
    struct Capture(Untraced, Arc<Mutex<usize>>);

    impl<S> Layer<S> for Capture
    where
        S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    {
        fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
            let target = event.metadata().target();
            if !(target.starts_with("bookclerk") || target == "sql_trace") {
                return;
            }
            *self.1.lock().unwrap() += 1;
            let traced = ctx
                .event_scope(event)
                .and_then(bookclerk_config::trace_context::ids_in_scope)
                .is_some();
            if !traced {
                /// The event's message.
                #[derive(Default)]
                struct Message(String);
                impl tracing::field::Visit for Message {
                    fn record_debug(
                        &mut self,
                        field: &tracing::field::Field,
                        value: &dyn std::fmt::Debug,
                    ) {
                        if field.name() == "message" {
                            self.0 = format!("{value:?}");
                        }
                    }
                }
                let mut message = Message::default();
                event.record(&mut message);
                self.0
                    .lock()
                    .unwrap()
                    .push(format!("{target}: {}", message.0));
            }
        }
    }

    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let untraced = Untraced::default();
    let seen = Arc::new(Mutex::new(0_usize));
    let subscriber = tracing_subscriber::registry()
        .with(bookclerk_config::trace_context::otel_layer())
        .with(bookclerk_config::trace_context::trace_id_layer())
        .with(Capture(Arc::clone(&untraced), Arc::clone(&seen)));
    let _default = tracing::subscriber::set_default(subscriber);

    let files = tempfile::tempdir().unwrap();
    let parts = async {
        let opened = opened(&files, "[daemon]\ntray = false\n").await;
        assemble_host(opened, HostMode::Embedded).await.unwrap()
    }
    .instrument(bookclerk_config::root_span!("daemon.start"))
    .await;
    let response = parts
        .app
        .clone()
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // Long enough for each service's first pass and an idle worker tick.
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;

    let untraced = untraced.lock().unwrap().clone();
    assert!(*seen.lock().unwrap() > 0, "the host wrote nothing");
    assert!(
        untraced.is_empty(),
        "{} lines without ids:\n{}",
        untraced.len(),
        untraced.join("\n")
    );
}

/// Loopback with a port the system picks, so tests never collide.
const ANY_PORT: &str = "[daemon]\nlisten = \"127.0.0.1:0\"\n";

/// The first Owner, as the window's setup screen creates one.
const FIRST_OWNER: &str = r#"{"login_name":"dana","password":"correct horse battery staple"}"#;

/// Whether the branch's server is up.
async fn serving(state: &crate::api::AppState) -> bool {
    state.last_bound_listen.read().await.is_some()
}

/// Waits until the branch's server is up (`up`) or down.
async fn until_serving(state: &crate::api::AppState, up: bool) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while serving(state).await != up {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the server did not become {up}"));
}

/// Gives the branch server's service time for a pass it should do nothing in.
async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
}

/// A free loopback port. Another program could take it before it is bound;
/// the server would then keep retrying and the test time out, not pass.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test]
async fn the_desktop_serves_localhost_once_it_is_set_up_as_a_branch() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let port = free_port();
    let config = format!("[daemon]\nlisten = \"127.0.0.1:{port}\"\n");
    let parts = assemble_host(opened(&files, &config).await, HostMode::Embedded)
        .await
        .unwrap();
    let state = parts.state.clone();
    let host = EmbeddedHost::from_host(parts, None);
    assert_eq!(*host.branch().borrow(), None, "nobody looked yet");
    host.serve_as_branch();
    let mut branch = host.branch();
    settle().await;
    assert!(!serving(&state).await, "nobody set this computer up yet");
    assert_eq!(*branch.borrow_and_update(), Some(false));
    assert_eq!(host.files_dir().await, files.path());
    let connect = || tokio::net::TcpStream::connect(("127.0.0.1", port));
    assert!(connect().await.is_err(), "no port is open before setup");

    let created = host
        .handle(window_json("POST", "/api/auth/bootstrap", FIRST_OWNER))
        .await;
    assert!(created.status().is_success());
    until_serving(&state, true).await;
    let told = branch.wait_for(|branch| *branch == Some(true));
    let told = tokio::time::timeout(std::time::Duration::from_secs(5), told).await;
    drop(
        told.expect("the shell hears that this is a branch")
            .unwrap(),
    );

    // A browser gets the app, and none of the window's own sign-in.
    let get = |path: &'static str| async move {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let mut socket = connect().await.unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        socket.read_to_string(&mut answer).await.unwrap();
        answer
    };
    assert!(get("/health").await.starts_with("HTTP/1.1 200"));
    assert!(get("/api/status").await.starts_with("HTTP/1.1 401"));
    let window = host.handle(window_json("GET", "/api/auth/me", "")).await;
    assert_eq!(window.status(), StatusCode::OK);

    host.shutdown().await;
    assert!(!serving(&state).await);
    assert!(connect().await.is_err(), "the port closes with the window");
}

#[tokio::test]
async fn a_desktop_that_joined_a_library_serves_from_launch_while_it_is_a_branch() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let parts = assemble_host(opened(&files, ANY_PORT).await, HostMode::Embedded)
        .await
        .unwrap();
    let state = parts.state.clone();
    let library = state.library_snapshot().await;
    bookclerk_control_plane::record_library_link(
        &library,
        &bookclerk_control_plane::NewLibraryLink {
            parent_library_id: "library-parent".into(),
            owner_origin: "https://owner.example".into(),
            remote_node_id: "node-here".into(),
            spki_pin: None,
            library_key: bookclerk_node_proto::LibraryKey::of_seed(&[7; 32]),
        },
        &bookclerk_control_plane::LibraryLinkKeys::generate(),
    )
    .await
    .unwrap();
    let host = EmbeddedHost::from_host(parts, None);
    host.serve_as_branch();
    until_serving(&state, true).await;

    // Leaving keeps the library here, so it is still a branch.
    bookclerk_control_plane::leave_library_link(&library, "library-parent", None)
        .await
        .unwrap();
    settle().await;
    assert!(serving(&state).await);

    library
        .db()
        .execute_unprepared("DELETE FROM library_links")
        .await
        .unwrap();
    bookclerk_library::commit_signal::signal_topic(
        bookclerk_library::commit_signal::CommitTopic::Links,
    );
    until_serving(&state, false).await;
    let mut branch = host.branch();
    let told = branch.wait_for(|branch| *branch == Some(false));
    let told = tokio::time::timeout(std::time::Duration::from_secs(5), told).await;
    drop(
        told.expect("the shell hears that it stopped being one")
            .unwrap(),
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_desktop_branch_refuses_an_unsafe_listen_address_and_keeps_its_window() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let config = "[daemon]\nlisten = \"0.0.0.0:0\"\n\n[daemon.auth]\nenabled = false\n";
    let parts = assemble_host(opened(&files, config).await, HostMode::Embedded)
        .await
        .unwrap();
    let state = parts.state.clone();
    let host = EmbeddedHost::from_host(parts, None);
    let created = host
        .handle(window_json("POST", "/api/auth/bootstrap", FIRST_OWNER))
        .await;
    assert!(created.status().is_success());
    host.serve_as_branch();
    settle().await;
    assert!(!serving(&state).await, "an unsafe address is never bound");
    let health = host.handle(window_json("GET", "/health", "")).await;
    assert_eq!(health.status(), StatusCode::OK);
    host.shutdown().await;
}

#[tokio::test]
async fn a_desktop_branch_whose_port_is_taken_serves_once_it_is_free() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = taken.local_addr().unwrap();
    let config = format!("[daemon]\nlisten = \"{listen}\"\n");
    let parts = assemble_host(opened(&files, &config).await, HostMode::Embedded)
        .await
        .unwrap();
    let state = parts.state.clone();
    let host = EmbeddedHost::from_host(parts, None);
    host.serve_as_branch();
    let created = host
        .handle(window_json("POST", "/api/auth/bootstrap", FIRST_OWNER))
        .await;
    assert!(created.status().is_success());
    settle().await;
    assert!(!serving(&state).await, "another program has the port");
    let health = host.handle(window_json("GET", "/health", "")).await;
    assert_eq!(
        health.status(),
        StatusCode::OK,
        "the window works meanwhile"
    );

    drop(taken);
    until_serving(&state, true).await;
    host.shutdown().await;
}
