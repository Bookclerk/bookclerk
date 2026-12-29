//! Tests of `GET /api/library/works/{id}/copies`, driven through the
//! router. A copy a real branch sent is covered by the offer tests of
//! `library_link`.

use axum::http::StatusCode;
use bookclerk_library::{
    AcquireWriter, CopyLabel, CopySupplier, FileOrigin, FileOwner, FileRole, NewBook,
};

use super::super::library_works::tests::get_json;

/// Only the operator, Owners and Administrators see where a copy came
/// from, and a branch and a person that are gone keep their ids without a
/// name.
#[tokio::test]
async fn an_administrator_sees_who_sent_a_copy_and_a_member_does_not() {
    let (_state, app, library) = crate::auth::tests::phase2_harness("op-token-copies").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let saved = library
        .upsert_book(&NewBook::minimal("B001", "acct", "us", "Dune"))
        .await
        .expect("book");
    let holding = saved.holding_id.as_str();
    let work = library.work_of_holding(holding).await.expect("read");
    let work = work.expect("a scanned title has a work");
    let edition = library.edition_of_holding(holding).await.expect("read");
    let edition = edition.expect("a scanned title has an edition");
    let owner = FileOwner::Edition(edition.clone());
    let writer = AcquireWriter::for_run();
    let key = "Dune/Dune.m4b";
    library
        .record_run_edition_file(
            "local",
            key,
            &owner,
            FileRole::Audio,
            None,
            None,
            None,
            &writer,
        )
        .await
        .expect("file");
    let origin = FileOrigin {
        cut: None,
        supplier: Some(CopySupplier {
            node_id: "gone".into(),
            user_id: Some(9_999),
        }),
    };
    library
        .set_written_file_origin("local", key, &owner, &writer, &origin)
        .await
        .expect("origin");
    library
        .set_copy_stored(&edition, "local", &CopyLabel::default(), key)
        .await
        .expect("copy");

    let admin = crate::auth::tests::portal_cookie_for(&library, "test", "administrator-ext").await;
    let member = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let uri = format!("/api/library/works/{work}/copies");
    let (status, json) = get_json(&app, Some(&admin), &uri).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["work_id"], work.as_str());
    let copy = &json["copies"][0];
    assert_eq!(copy["destination"], "local", "{json}");
    assert_eq!(copy["storage_key"], key, "{json}");
    assert_eq!(copy["format"], serde_json::Value::Null, "{json}");
    assert_eq!(
        copy["supplied_by"],
        serde_json::json!({
            "node_id": "gone",
            "branch_name": null,
            "user_id": 9_999,
            "person_name": null,
        })
    );

    let (status, json) = get_json(&app, Some(&member), &uri).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    let (status, _) = get_json(&app, Some(&admin), "/api/library/works/none/copies").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
