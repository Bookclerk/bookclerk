#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::personal::tests::client_for_server;
use bookclerk_plugin_sdk::{PersonalFields, PersonalStateChange};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The wishlist's items path.
const ITEMS: &str = "/1.0/collections/__WISHLIST/items";

/// Answers the wishlist with `asins` on one page.
async fn wishlist(server: &MockServer, asins: &[&str]) {
    let items: Vec<_> = asins
        .iter()
        .map(|asin| json!({"asin": asin, "addition_date": "2025-12-16T10:09:58Z"}))
        .collect();
    Mock::given(method("GET"))
        .and(path(ITEMS))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "items": items })))
        .mount(server)
        .await;
}

/// Answers the wishlist's state with token `S1`, `times` times.
async fn state(server: &MockServer, times: u64) {
    Mock::given(method("GET"))
        .and(path("/1.0/collections/__WISHLIST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state_token": "S1"})))
        .expect(times)
        .mount(server)
        .await;
}

/// A title asked for by `store_ref` or, without one, by `asins`.
fn asked(product_id: &str, store_ref: &str, asins: &[&str]) -> PersonalTitleRef {
    PersonalTitleRef {
        product_id: product_id.into(),
        store_ref: store_ref.into(),
        identifiers: asins
            .iter()
            .map(|asin| Identifier {
                scheme: IdentifierScheme::Asin,
                value: (*asin).to_owned(),
                marketplace: None,
            })
            .collect(),
    }
}

/// The change that puts `asin`, answered under `id`, on `shelf`.
fn shelve(id: &str, asin: &str, shelf: ReadingStatus) -> PersonalStateChange {
    PersonalStateChange {
        fields: PersonalFields {
            reading_status: true,
            ..PersonalFields::default()
        },
        entry: PersonalStateEntry {
            product_id: id.into(),
            store_ref: Some(asin.into()),
            reading_status: shelf,
            ..PersonalStateEntry::default()
        },
    }
}

/// The list carries each title's catalog name, authors, identifiers and
/// cover; one the catalog no longer describes is left out.
#[tokio::test]
async fn the_list_names_its_titles_from_the_catalog() {
    let server = MockServer::start().await;
    wishlist(&server, &["B0WANT0001", "B0GONE0001"]).await;
    Mock::given(method("GET"))
        .and(path("/1.0/catalog/products"))
        .and(query_param("asins", "B0WANT0001,B0GONE0001"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "products": [
                {"asin": "B0WANT0001", "title": "Wanted\u{7} One", "isbn": "9781250866448",
                 "authors": [{"name": "Ann Author"}, {"name": "Bo Writer"}],
                 "product_images": {"500": "https://m.media-amazon.com/images/I/1.jpg"}},
                {"asin": "B0GONE0001"}
            ]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let page = list_titles(&client_for_server(&server), "us", &Place::default())
        .await
        .unwrap();
    assert_eq!(page.next_cursor, "");
    let [title] = page.titles.as_slice() else {
        panic!("{:?}", page.titles);
    };
    assert_eq!(title.store_ref, "B0WANT0001");
    assert_eq!(title.title, "Wanted  One");
    assert_eq!(title.authors, ["Ann Author", "Bo Writer"]);
    let ids: Vec<_> = title.identifiers.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(ids, ["B0WANT0001", "9781250866448"]);
    assert!(title.cover_url.as_deref().unwrap().contains("amazon.com"));
    bookclerk_plugin_abi::validate_wanted_titles(&page, "").unwrap();
}

/// A page of Audible's longer than a reply is listed in parts, and the next
/// page follows it.
#[tokio::test]
async fn a_long_page_is_listed_in_parts() {
    let server = MockServer::start().await;
    let asins: Vec<String> = (0..60).map(|n| format!("B0LONG{n:04}")).collect();
    let items: Vec<_> = asins.iter().map(|asin| json!({ "asin": asin })).collect();
    Mock::given(method("GET"))
        .and(path(ITEMS))
        .and(query_param_is_missing("continuation_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": items, "continuation_token": "P.2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(ITEMS))
        .and(query_param("continuation_token", "P.2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{"asin": "B0LAST0001"}], "continuation_token": null
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/catalog/products"))
        .respond_with(|request: &wiremock::Request| {
            let asins = request
                .url
                .query_pairs()
                .find(|(key, _)| key == "asins")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            let products: Vec<_> = asins
                .split(',')
                .map(|asin| json!({"asin": asin, "title": asin}))
                .collect();
            ResponseTemplate::new(200).set_body_json(json!({ "products": products }))
        })
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let mut cursor = String::new();
    let mut listed = Vec::new();
    let mut cursors = Vec::new();
    loop {
        let place = Place::parse(&cursor).unwrap();
        let page = list_titles(&client, "us", &place).await.unwrap();
        listed.extend(page.titles.into_iter().map(|t| t.store_ref));
        cursor = page.next_cursor;
        if cursor.is_empty() {
            break;
        }
        cursors.push(cursor.clone());
    }
    assert_eq!(cursors, ["50.", "0.P.2"]);
    let mut want = asins;
    want.push("B0LAST0001".into());
    assert_eq!(listed, want);
}

/// Only cursors this plugin made are taken.
#[test]
fn a_foreign_cursor_is_refused() {
    for cursor in ["x", "0.", "-1.T", "1", "3.a b"] {
        assert_eq!(
            Place::parse(cursor).unwrap_err().code,
            PluginErrorCode::InvalidCursor,
            "{cursor}"
        );
    }
}

/// A next page that cannot be asked for fails the read, so a list cut short
/// is never taken for titles removed.
#[tokio::test]
async fn an_unreadable_next_page_fails_the_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(ITEMS))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [], "continuation_token": "not usable"
        })))
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    assert!(read_wishlist(&client, "us").await.is_err());
}

/// A title is on the wishlist, off it, or not one Audible sells here; one
/// asked for by its reference needs no catalog.
#[tokio::test]
async fn shelves_say_what_is_on_the_wishlist() {
    let server = MockServer::start().await;
    wishlist(&server, &["B0WANT0001", "B0WANT0002"]).await;
    Mock::given(method("GET"))
        .and(path("/1.0/catalog/products"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "products": [
                {"asin": "B0SOLD0001", "title": "Sold"}
            ]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let shelves = read_shelves(
        &client_for_server(&server),
        "us",
        &[
            asked("known", "B0WANT0001", &[]),
            asked("gone", "B0LEFT0001", &[]),
            asked("by-id", "", &["B0OTHER001", "b0want0002"]),
            asked("sold", "", &["B0ABROAD01", "B0SOLD0001"]),
            asked("abroad", "", &["B0ABROAD02"]),
            asked("nameless", "", &[]),
        ],
    )
    .await
    .unwrap();
    let got: Vec<_> = shelves
        .iter()
        .map(|e| {
            (
                e.product_id.as_str(),
                e.store_ref.as_deref().unwrap(),
                e.reading_status,
                e.reading_status_changed_at_unix_ms,
            )
        })
        .collect();
    let added = Some(1_765_879_798_000);
    assert_eq!(
        got,
        [
            ("known", "B0WANT0001", ReadingStatus::WantToRead, added),
            ("gone", "B0LEFT0001", ReadingStatus::None, None),
            ("by-id", "B0WANT0002", ReadingStatus::WantToRead, added),
            ("sold", "B0SOLD0001", ReadingStatus::None, None),
        ]
    );
}

/// Titles go on and come off the list in one request each way, naming the
/// list's state.
#[tokio::test]
async fn shelf_changes_add_and_remove_titles() {
    let server = MockServer::start().await;
    state(&server, 2).await;
    Mock::given(method("POST"))
        .and(path(ITEMS))
        .and(body_json(json!({
            "collection_id": "__WISHLIST",
            "asins": ["B0PUTON001", "B0PUTON002"],
            "state_token": "S1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"num_items_added": 2})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(ITEMS))
        .and(query_param("state_token", "S1"))
        .and(query_param("asins", "B0TAKEN001"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let changes = [
        shelve("work-1", "B0PUTON001", ReadingStatus::WantToRead),
        shelve("work-2", "B0PUTON002", ReadingStatus::WantToRead),
        shelve("B0TAKEN001", "B0TAKEN001", ReadingStatus::None),
        shelve("work-3", "", ReadingStatus::WantToRead),
    ];
    let changes: Vec<&PersonalStateChange> = changes.iter().collect();
    let mut outcomes = Vec::new();
    write_shelves(&client_for_server(&server), "us", &changes, &mut outcomes)
        .await
        .unwrap();
    let mut got: Vec<_> = outcomes
        .iter()
        .map(|o| (o.product_id.as_str(), o.status))
        .collect();
    got.sort_by_key(|(id, _)| *id);
    assert_eq!(
        got,
        [
            ("B0TAKEN001", PersonalWriteStatus::Applied),
            ("work-1", PersonalWriteStatus::Applied),
            ("work-2", PersonalWriteStatus::Applied),
            ("work-3", PersonalWriteStatus::Refused),
        ]
    );
}

/// When Audible refuses titles sent together, each is sent alone, so only
/// the one it does not take is refused; a "slow down" stops the call.
#[tokio::test]
async fn a_refused_title_keeps_no_other_off_the_list() {
    let server = MockServer::start().await;
    state(&server, 3).await;
    Mock::given(method("POST"))
        .and(path(ITEMS))
        .and(body_json(json!({
            "collection_id": "__WISHLIST", "asins": ["B0PUTON001"], "state_token": "S1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ITEMS))
        .respond_with(ResponseTemplate::new(400))
        .expect(2)
        .mount(&server)
        .await;
    let changes = [
        shelve("work-1", "B0PUTON001", ReadingStatus::WantToRead),
        shelve("work-2", "B0ODD00001", ReadingStatus::WantToRead),
    ];
    let changes: Vec<&PersonalStateChange> = changes.iter().collect();
    let mut outcomes = Vec::new();
    write_shelves(&client_for_server(&server), "us", &changes, &mut outcomes)
        .await
        .unwrap();
    let got: Vec<_> = outcomes.iter().map(|o| o.status).collect();
    assert_eq!(
        got,
        [PersonalWriteStatus::Applied, PersonalWriteStatus::Refused]
    );

    let busy = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429))
        .mount(&busy)
        .await;
    let stopped = write_shelves(&client_for_server(&busy), "us", &changes, &mut outcomes)
        .await
        .unwrap_err();
    assert_eq!(stopped.0.code, PluginErrorCode::RateLimited);
}

/// When Audible stops the call after some shelves were saved, a change that
/// also carries another field is not reported as saved: that field was never
/// sent.
#[tokio::test]
async fn a_stop_after_a_saved_shelf_leaves_the_other_fields_unsent() {
    let server = MockServer::start().await;
    state(&server, 2).await;
    Mock::given(method("DELETE"))
        .and(path(ITEMS))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ITEMS))
        .respond_with(ResponseTemplate::new(429))
        .mount(&server)
        .await;
    let mut mixed = shelve("mixed", "B0TAKEN001", ReadingStatus::None);
    mixed.fields.position = true;
    let changes = [
        mixed,
        shelve("shelf", "B0TAKEN002", ReadingStatus::None),
        shelve("stopped", "B0PUTON001", ReadingStatus::WantToRead),
    ];
    let written = crate::personal::write_all(&client_for_server(&server), "us", &changes)
        .await
        .unwrap();
    let mut got: Vec<_> = written
        .outcomes
        .iter()
        .map(|o| (o.product_id.as_str(), o.status))
        .collect();
    got.sort_by_key(|(id, _)| *id);
    assert_eq!(
        got,
        [
            ("mixed", PersonalWriteStatus::Failed),
            ("shelf", PersonalWriteStatus::Applied),
            ("stopped", PersonalWriteStatus::Failed),
        ]
    );
    assert_eq!(written.stop.unwrap().code, PluginErrorCode::RateLimited);
}
