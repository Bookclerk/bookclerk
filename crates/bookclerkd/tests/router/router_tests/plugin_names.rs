//! Tests that no answer the web app shows names a plugin by its key, driven
//! through the router with a storefront loaded from a folder.

use axum::http::StatusCode;
use bookclerk_control_plane::{
    activate_version, add_plugin_version, clear_install, ConfigActor, PluginArtifact,
    PluginVersion, ARTIFACT_BLOB_SCHEME,
};
use bookclerk_library::NewBook;
use serde_json::{json, Value};

use super::connected_services::{call, patron, TOKEN};

/// The key of a storefront loaded from a folder.
const FOLDER: &str = "path:file:///opt/bookclerk/plugins/graphicaudio";

/// The key of a plugin installed into the library from a registry.
const INSTALLED: &str = "cargo:https://index.crates.io/#bookclerk-plugin-echo";

/// Reads `uri` as the operator, which must answer.
async fn read(app: &axum::Router, uri: &str) -> Value {
    let (status, body) = call(app, None, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    body
}

#[tokio::test]
async fn a_store_loaded_from_a_folder_goes_by_its_id() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    library
        .upsert_account(FOLDER, "acct", "us", None, true, "graphicaudio")
        .await
        .expect("an account");
    let mut book = NewBook::minimal("GA01", "acct", "us", "Elantris");
    book.plugin_key = FOLDER.into();
    book.source = "graphicaudio".into();
    let saved = library.upsert_book(&book).await.expect("a book");
    let work = library
        .work_of_holding(&saved.holding_id)
        .await
        .expect("a read")
        .expect("a scanned title has a work");
    library
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .expect("an index");

    let facet = read(&app, "/api/library/works/facets/source?limit=50").await;
    assert_eq!(
        facet["values"],
        json!([{ "value": FOLDER, "store": "graphicaudio", "works": 1 }]),
        "the key filters, the id is shown"
    );
    let stats = read(&app, "/api/stats/library?tz=UTC").await;
    assert_eq!(
        stats["sources"],
        json!([{ "name": "graphicaudio", "works": 1 }])
    );
}

#[tokio::test]
async fn plugin_names_cover_instances_and_are_not_for_patrons() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let instance = bookclerk_control_plane::create_plugin_instance(
        &library,
        &ConfigActor::Bootstrap,
        FOLDER,
        "Dramatised books",
    )
    .await
    .expect("an instance");
    let names = read(&app, "/api/plugins/names").await;
    assert_eq!(names["names"][instance.id.as_str()], "Dramatised books");

    let riley = patron(&library, "riley-ext").await;
    let (status, _) = call(&app, Some(&riley), "GET", "/api/plugins/names", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Version `version` of an echo plugin that calls itself `name`.
fn echo_version(key: &str, version: &str, name: &str) -> PluginVersion {
    let digest = |digit: &str| digit.repeat(64);
    PluginVersion {
        plugin_key: key.into(),
        version: version.into(),
        manifest_id: "echo".into(),
        manifest_toml: format!(
            r#"
api_version = 3
id = "echo"
name = "{name}"
version = "{version}"
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
"#
        ),
        settings: bookclerk_plugin_abi::SettingsSchema::default(),
        artifacts: vec![PluginArtifact {
            target: "any".into(),
            url: format!("{ARTIFACT_BLOB_SCHEME}{}", digest("a")),
            format: "tar.gz".into(),
            archive_root: ".".into(),
            archive_sha256: digest("a"),
            payload_root_sha256: digest("b"),
            executable: "guest".into(),
        }],
        publisher_verified: true,
        grant_json: String::new(),
        coordinate: String::new(),
        installed_at: String::new(),
        installed_by: String::new(),
    }
}

#[tokio::test]
async fn a_version_installed_into_the_library_goes_by_its_active_name() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let actor = ConfigActor::Bootstrap;
    let key = INSTALLED;
    for (version, name) in [("1.0.0", "Echo Books"), ("2.0.0", "Echo Plus")] {
        add_plugin_version(&library, &actor, echo_version(key, version, name))
            .await
            .expect("a version");
    }
    activate_version(&library, &actor, key, "1.0.0", "node-a")
        .await
        .expect("an active version");
    let names = read(&app, "/api/plugins/names").await;
    assert_eq!(
        names["names"][key], "Echo Books",
        "not the newest, the active"
    );

    clear_install(&library, &actor, key).await.expect("removed");
    let names = read(&app, "/api/plugins/names").await;
    assert_eq!(names["names"][key], "Echo Plus", "its records keep a name");
}

#[tokio::test]
async fn an_active_version_names_a_plugin_over_an_older_folder() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().expect("a folder");
    let root = files.path().join("plugins").join("echo");
    std::fs::create_dir_all(&root).expect("a plugin folder");
    let old = echo_version(INSTALLED, "1.0.0", "Echo Books");
    std::fs::write(root.join("plugin.toml"), &old.manifest_toml).expect("a manifest");
    state.config.write().await.paths = Some(bookclerk_config::Paths::from_files_dir(
        files.path().to_path_buf(),
    ));
    let root = root.canonicalize().expect("its path");
    let key = bookclerk_plugin_catalog::PluginKey::from_install_path(&root, "echo").expect("a key");
    let key = key.canonical();
    let names = read(&app, "/api/plugins/names").await;
    assert_eq!(names["names"][key], "Echo Books", "the folder's own name");

    let actor = ConfigActor::Bootstrap;
    add_plugin_version(&library, &actor, echo_version(key, "2.0.0", "Echo Plus"))
        .await
        .expect("a version");
    let names = read(&app, "/api/plugins/names").await;
    assert_eq!(names["names"][key], "Echo Books", "not active yet");
    activate_version(&library, &actor, key, "2.0.0", "node-a")
        .await
        .expect("an active version");
    let names = read(&app, "/api/plugins/names").await;
    assert_eq!(names["names"][key], "Echo Plus");
    assert_eq!(names["names"]["echo"], "Echo Plus");
}
