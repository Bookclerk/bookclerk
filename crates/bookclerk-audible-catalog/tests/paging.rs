//! The page a product search and a review listing ask Audible for: callers
//! count from 1, Audible counts from 0.
// Test code: a failed assertion is the test failing, not a documented panic.
#![allow(clippy::missing_panics_doc)]

use bookclerk_audible_catalog::{
    fetch_audible_catalog_reviews_page_at, public_http_client, search_catalog_products_paged,
    search_catalog_products_paged_at, CatalogReviewsSort,
};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
#[allow(clippy::expect_used)]
async fn a_product_search_starts_at_the_first_title() {
    let server = MockServer::start().await;
    for (sent, asin) in [("0", "B002V1OF70"), ("1", "B0FJMTS4FZ")] {
        Mock::given(method("GET"))
            .and(path("/1.0/catalog/products"))
            .and(query_param("keywords", "dune"))
            .and(query_param("num_results", "50"))
            .and(query_param("page", sent))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "products": [{ "asin": asin, "title": "Dune" }] })),
            )
            .mount(&server)
            .await;
    }
    let http = public_http_client().expect("client");
    // Page 0 is not a page of ours; it reads as the first.
    for (page, asin) in [(0, "B002V1OF70"), (1, "B002V1OF70"), (2, "B0FJMTS4FZ")] {
        let found = search_catalog_products_paged_at(
            &http,
            &server.uri(),
            "",
            None,
            Some("dune"),
            None,
            None,
            None,
            page,
            "Relevance",
            false,
            50,
            false,
        )
        .await
        .expect("a page");
        let asins: Vec<&str> = found.iter().map(|p| p.asin.as_str()).collect();
        assert_eq!(asins, [asin], "page {page}");
    }
}

/// Reviews `first..first + count`, as Audible sends them.
fn reviews(first: usize, count: usize) -> serde_json::Value {
    let list: Vec<_> = (first..first + count)
        .map(|n| json!({ "id": format!("r{n}"), "title": format!("Review {n}"), "body": "Good." }))
        .collect();
    json!({ "customer_reviews": list })
}

#[tokio::test]
#[allow(clippy::expect_used)]
async fn review_pages_follow_each_other_without_a_gap() {
    let server = MockServer::start().await;
    // Five reviews, three to a page.
    for (sent, body) in [("0", reviews(0, 3)), ("1", reviews(3, 2))] {
        Mock::given(method("GET"))
            .and(path("/1.0/catalog/products/B002V1OF70/reviews"))
            .and(query_param("num_results", "3"))
            .and(query_param("page", sent))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
    }
    let http = public_http_client().expect("client");
    let mut titles = Vec::new();
    let mut more = Vec::new();
    for page in [1, 2] {
        let got = fetch_audible_catalog_reviews_page_at(
            &http,
            &server.uri(),
            "b002v1of70",
            page,
            3,
            CatalogReviewsSort::MostHelpful,
        )
        .await
        .expect("a page");
        assert_eq!(got.page, page);
        titles.extend(got.reviews.into_iter().filter_map(|r| r.title));
        more.push(got.has_more);
    }
    assert_eq!(
        titles,
        ["Review 0", "Review 1", "Review 2", "Review 3", "Review 4"]
    );
    assert_eq!(more, [true, false]);
}

/// A search with no terms and a review page of no title are answered empty
/// without asking Audible, whose answer would be titles nobody searched for.
#[tokio::test]
#[allow(clippy::expect_used)]
async fn nothing_to_look_up_asks_audible_nothing() {
    let http = public_http_client().expect("client");
    let found = search_catalog_products_paged(
        &http,
        "us",
        " ",
        Some(" "),
        None,
        None,
        None,
        None,
        1,
        "Relevance",
        false,
        50,
        false,
    )
    .await
    .expect("no request");
    assert!(found.is_empty());
    let page = fetch_audible_catalog_reviews_page_at(
        &http,
        "http://127.0.0.1:9",
        " ",
        0,
        3,
        CatalogReviewsSort::MostHelpful,
    )
    .await
    .expect("no request");
    assert!(page.reviews.is_empty());
    assert!(!page.has_more);
    assert_eq!(page.page, 1, "page 0 reads as the first");
}
