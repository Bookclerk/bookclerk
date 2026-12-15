//! Daemon state and routers for the unit tests of this crate: a bootstrapped
//! single-node library with this daemon's hooks installed. The router test
//! target (`tests/router`) keeps its own copy in `node_api::tests`.

use std::sync::Arc;

/// A bootstrapped single-node library and its daemon state, with this
/// daemon's hooks ([`bookclerkd_core::test_support::test_state`]).
pub(crate) async fn test_state(
    files: &tempfile::TempDir,
) -> (Arc<crate::api::AppState>, bookclerk_library::LibraryStore) {
    test_state_with(files, "").await
}

/// [`test_state`] with `config_toml` as the daemon's `config.toml`.
pub(crate) async fn test_state_with(
    files: &tempfile::TempDir,
    config_toml: &str,
) -> (Arc<crate::api::AppState>, bookclerk_library::LibraryStore) {
    let (state, store) = bookclerkd_core::test_support::test_state_with(files, config_toml).await;
    crate::daemon_hooks::install(&state);
    (state, store)
}

/// A minimal [`AppState`](crate::api::AppState) and the daemon's router
/// over it, without seeding Owner / Member rows (the router test target's
/// `auth::tests::phase2_harness_unseeded`).
pub(crate) async fn phase2_harness_unseeded(
    token: &str,
) -> (
    Arc<crate::api::AppState>,
    axum::Router,
    bookclerk_library::LibraryStore,
) {
    phase2_harness_opts(token, false).await
}

/// [`bookclerkd_auth::test_support::phase2_state_opts`] with the daemon's
/// router over it.
///
/// # Arguments
///
/// * `token` - Operator token stored in the harness auth state.
/// * `seed_users` - When true, create Owner / Administrator / Member fixtures.
async fn phase2_harness_opts(
    token: &str,
    seed_users: bool,
) -> (
    Arc<crate::api::AppState>,
    axum::Router,
    bookclerk_library::LibraryStore,
) {
    let (state, library) =
        bookclerkd_auth::test_support::phase2_state_opts(token, seed_users).await;
    let app = crate::api::router(state.clone(), None);
    (state, app, library)
}

/// An in-memory library with the control plane bootstrapped and its events
/// settings laid over a default config (the router test target's
/// `config_authority::tests::enrolled`).
pub(crate) async fn enrolled() -> (
    bookclerk_library::LibraryStore,
    bookclerk_control_plane::ControlPlaneSession,
    bookclerk_config::Config,
    tempfile::TempDir,
) {
    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = bookclerk_library::LibraryStore::from_connection(db);
    let files = tempfile::tempdir().expect("files");
    let mut config = bookclerk_config::Config::default();
    let scratch = files.path().join("cache");
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        files.path(),
        &scratch,
        None,
        &config,
    )
    .await
    .expect("bootstrap");
    bookclerk_control_plane::overlay_events(&mut config, &session.events, &session.library_id);
    (store, session, config, files)
}
