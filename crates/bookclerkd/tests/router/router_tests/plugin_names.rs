//! Tests that no answer the web app shows names a plugin by its key, driven
//! through the router with a storefront loaded from a folder.

use axum::http::StatusCode;
use bookclerk_control_plane::ConfigActor;
use bookclerk_library::NewBook;
use serde_json::{json, Value};

use super::connected_services::{call, patron, TOKEN};

/// The key of a storefront loaded from a folder.
const FOLDER: &str = "path:file:///opt/bookclerk/plugins/graphicaudio";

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
