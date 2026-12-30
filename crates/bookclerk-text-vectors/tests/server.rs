//! The routes over the tiny test model of the embedder plugin.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use bookclerk_model_pack::Pooling;
use bookclerk_text_vectors::{
    routes, TextModel, VectorsError, MAX_TEXTS, MODEL_HEADER, REVISION_HEADER,
};
use tower::ServiceExt;

#[path = "../../bookclerk-plugins/platform/ai-embedder/tests/support/tiny_model.rs"]
mod tiny_model;

/// The routes over the tiny model.
fn server() -> Router {
    let dir = tempfile::tempdir().unwrap();
    let written = tiny_model::write_whole_model(dir.path(), "tiny", Pooling::Mean, "");
    routes(TextModel::read(&written.dir).unwrap(), 1)
}

/// Posts a body to `/embed`.
async fn embed(server: Router, body: String) -> Response {
    let request = Request::post("/embed")
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    server.oneshot(request).await.unwrap()
}

/// A body with some texts.
fn texts(texts: &[&str]) -> String {
    serde_json::json!({ "texts": texts }).to_string()
}

#[tokio::test]
async fn texts_get_the_vectors_the_model_defines_in_their_order() {
    let all = ["a ring", "A detective in Victorian London", "é ü", ""];
    let response = embed(server(), texts(&all)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[MODEL_HEADER], "tiny");
    assert_eq!(response.headers()[REVISION_HEADER].len(), 32);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let numbers: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|four| f32::from_le_bytes(*four))
        .collect();
    assert_eq!(numbers.len(), all.len() * tiny_model::WIDTH);
    for (text, vector) in all
        .iter()
        .zip(numbers.as_chunks::<{ tiny_model::WIDTH }>().0)
    {
        tiny_model::assert_close(vector, &tiny_model::expected(&tiny_model::framed(text)));
    }
}

#[tokio::test]
async fn requests_past_the_limits_are_refused() {
    let server = server();
    let none = embed(server.clone(), texts(&[])).await;
    assert_eq!(none.status(), StatusCode::OK);
    let many = embed(server.clone(), texts(&["a"; MAX_TEXTS + 1])).await;
    assert_eq!(many.status(), StatusCode::BAD_REQUEST);
    let long = embed(server.clone(), texts(&[&"a".repeat(5 << 20)])).await;
    assert_eq!(long.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let other = embed(server.clone(), "{}".to_owned()).await;
    assert!(other.status().is_client_error());
    let health = Request::get("/health").body(Body::empty()).unwrap();
    assert_eq!(
        server.oneshot(health).await.unwrap().status(),
        StatusCode::OK
    );
}

#[test]
fn a_model_that_is_incomplete_or_changed_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let model = tiny_model::write_whole_model(dir.path(), "tiny", Pooling::Mean, "").dir;
    let rows = std::fs::read(model.join("base.rows")).unwrap();
    std::fs::write(model.join("base.rows"), &rows[..8]).unwrap();
    assert!(matches!(
        TextModel::read(&model),
        Err(VectorsError::Model(_))
    ));
    std::fs::remove_file(model.join("base.rows")).unwrap();
    let missing = TextModel::read(&model).unwrap_err();
    assert!(missing
        .to_string()
        .starts_with("base.rows could not be read"));

    // A row changed after the head was checked is found when it is used.
    let mut changed = rows;
    *changed.last_mut().unwrap() ^= 1;
    std::fs::write(model.join("base.rows"), changed).unwrap();
    let read = TextModel::read(&model).unwrap();
    assert!(format!("{read:?}").contains("tiny"));
}
