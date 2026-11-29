//! Wiremock fixtures for GraphicAudio login, products, links, Magento ZIP, Browser Player.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(clippy::unwrap_used)]

use std::io::{Cursor, Write};

use bookclerk_plugin_source_graphicaudio::{
    fetch_title_materials, guest_fetch_title, guest_login, guest_scan_page, GraphicAudioAccess,
    GraphicAudioAuthFile, GraphicAudioBitrate, GraphicAudioClient, GraphicAudioContainer,
    GraphicAudioSource, DEFAULT_STORE_URL, LOGIN_PATH, PRODUCTS_PATH, REMOVE_PATH,
};
use bookclerk_storefront::{
    CatalogSearchOpts, LoginOptions, PriceLookup, PurchaseHintOpts, SourceError,
    DEFAULT_CATALOG_SEARCH_LIMIT,
};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

/// A stored GraphicAudio account the way the host keeps it.
fn stored_auth(email: &str) -> GraphicAudioAuthFile {
    GraphicAudioAuthFile {
        token: "tok".into(),
        client_id: "dev".into(),
        email: email.into(),
        marketplace: "us".into(),
        label: None,
    }
}

fn test_password() -> String {
    ["sec", "ret"].concat()
}

#[tokio::test]
async fn device_login_returns_credentials_for_the_host() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(LOGIN_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "token": "ga-token-xyz"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let (account_id, _marketplace, label, scan_enabled, credentials) = guest_login(
        &server.uri(),
        DEFAULT_STORE_URL,
        GraphicAudioAccess::Device,
        LoginOptions {
            marketplace: "us".into(),
            label: Some("GA".into()),
            email: Some("reader@example.com".into()),
            password: Some(test_password()),
            force: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // GraphicAudioAuthFile::account_id() returns email.
    assert_eq!(account_id, "reader@example.com");
    assert_eq!(label.as_deref(), Some("GA"));
    assert!(scan_enabled);

    // The guest hands the credential document back for the host to seal.
    let auth: GraphicAudioAuthFile = serde_json::from_value(credentials).unwrap();
    assert_eq!(auth.token, "ga-token-xyz");
    assert!(!auth.client_id.is_empty());
}

#[tokio::test]
async fn scan_skips_samples_returns_owned() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(PRODUCTS_PATH))
        .and(header("authorization", "tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "Id": "1",
                "Type": "sample",
                "ProductName": "Sample Only",
                "Author": "A"
            },
            {
                "Id": "99",
                "Type": "owned",
                "ProductName": "Owned Title",
                "Author": "Ada Author",
                "Series": "Saga",
                "Episode": "2",
                "Genre": "Sci-Fi",
                "Purchased Date": "2024-06-01"
            }
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let params = bookclerk_plugin_sdk::ScanParams {
        account_id: "a@ex.com".into(),
        credential: bookclerk_plugin_sdk::AccountCredential {
            account_id: "a@ex.com".into(),
            credentials: serde_json::to_vec(&stored_auth("a@ex.com")).unwrap(),
            refresh_kept_elsewhere: false,
        },
        ..bookclerk_plugin_sdk::ScanParams::default()
    };
    let page = guest_scan_page(
        &server.uri(),
        DEFAULT_STORE_URL,
        GraphicAudioAccess::Device,
        None,
        &params,
        None,
    )
    .await
    .unwrap();
    assert!(page.complete && page.next_cursor.is_empty());
    assert_eq!(page.store_pages, 1);
    assert_eq!(page.books.len(), 1);
    assert_eq!(page.books[0].product_id, "99");
    assert_eq!(page.books[0].account_id, "a@ex.com");

    // A credential for another account fails the call.
    let foreign = bookclerk_plugin_sdk::ScanParams {
        account_id: "someone-else".into(),
        ..params
    };
    let err = guest_scan_page(
        &server.uri(),
        DEFAULT_STORE_URL,
        GraphicAudioAccess::Device,
        None,
        &foreign,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, bookclerk_plugin_sdk::PluginErrorCode::Internal);
}

#[tokio::test]
async fn fetch_title_downloads_hi_mp3() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/links"))
        .and(query_param("product", "99"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Lo": format!("{}/media/lo.mp3", server.uri()),
            "Hi": format!("{}/media/hi.mp3", server.uri())
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/media/hi.mp3"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ID3\x03hi-audio"))
        .expect(1)
        .mount(&server)
        .await;

    let client = GraphicAudioClient::new(server.uri()).with_token("tok");
    let cache = tempfile::tempdir().unwrap();
    let plain = fetch_title_materials(&client, "99", cache.path())
        .await
        .unwrap();
    assert_eq!(plain.parts.len(), 1);
    let bytes = std::fs::read(&plain.parts[0].path).unwrap();
    assert!(bytes.starts_with(b"ID3"));
}

#[tokio::test]
async fn guest_fetch_uses_host_credentials() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(PRODUCTS_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "Id": "7",
                "Type": "owned",
                "ProductName": "Seven"
            }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/links"))
        .and(query_param("product", "7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Hi": format!("{}/m.mp3", server.uri())
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/m.mp3"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ID3x"))
        .mount(&server)
        .await;

    let credentials = serde_json::to_value(stored_auth("u@ex.com")).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let fetch = guest_fetch_title(
        &server.uri(),
        DEFAULT_STORE_URL,
        &credentials,
        "7",
        cache.path(),
        GraphicAudioAccess::Device,
        GraphicAudioBitrate::Hi,
        GraphicAudioContainer::Auto,
        None,
    )
    .await
    .unwrap();
    assert_eq!(fetch.parts.len(), 1);
}

#[tokio::test]
async fn remove_activation_posts_client_id() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(REMOVE_PATH))
        .and(header("authorization", "tok"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let client = GraphicAudioClient::new(server.uri()).with_token("tok");
    client
        .remove_activation("bookclerk-device-1")
        .await
        .unwrap();
}

#[tokio::test]
async fn magento_zip_guest_fetch() {
    let store_server = MockServer::start().await;
    let access = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/customer/account/login/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<input name="form_key" type="hidden" value="fk123"/>"#),
        )
        .mount(&store_server)
        .await;
    Mock::given(method("POST"))
        .and(path("/customer/account/loginPost/"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/customer/account/"))
        .mount(&store_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/customer/account/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<a href="/customer/account/logout/">Log Out</a> My Account"#),
        )
        .mount(&store_server)
        .await;

    let link_path = "/downloadable/download/link/id/ABC/";
    let products_html = format!(
        r#"<html><title>My Downloadable Products</title>
        <tr>
          <td><strong class="product-name">Owned Title</strong>
          <a href="{uri}{link}" class="action download">M4B Zip Download</a></td>
          <td>Available</td><td>2</td>
        </tr></html>"#,
        uri = store_server.uri(),
        link = link_path
    );
    Mock::given(method("GET"))
        .and(path("/downloadable/customer/products/"))
        .respond_with(ResponseTemplate::new(200).set_body_string(products_html))
        .mount(&store_server)
        .await;

    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut zip_buf);
        zip.start_file("book.m4b", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"ftypM4Bfake").unwrap();
        zip.finish().unwrap();
    }
    let zip_bytes = zip_buf.into_inner();

    Mock::given(method("GET"))
        .and(path(link_path))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("location", format!("{}/cdn/book.zip", store_server.uri())),
        )
        .mount(&store_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/book.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip_bytes))
        .mount(&store_server)
        .await;

    Mock::given(method("GET"))
        .and(path(PRODUCTS_PATH))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "Id": "99",
                "Type": "owned",
                "ProductName": "Owned Title"
            }])),
        )
        .mount(&access)
        .await;

    let credentials = serde_json::to_value(stored_auth("u@ex.com")).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let fetch = guest_fetch_title(
        &access.uri(),
        &store_server.uri(),
        &credentials,
        "99",
        cache.path(),
        GraphicAudioAccess::Zip,
        GraphicAudioBitrate::Hi,
        GraphicAudioContainer::Auto,
        Some(&test_password()),
    )
    .await
    .unwrap();
    assert!(
        fetch.m4b_path.is_some(),
        "expected m4b_path from Magento ZIP"
    );
    let bytes = std::fs::read(fetch.m4b_path.unwrap()).unwrap();
    assert!(bytes.starts_with(b"ftyp") || bytes.windows(4).any(|w| w == b"ftyp"));
}

#[tokio::test]
async fn browser_player_guest_fetch() {
    let store_server = MockServer::start().await;
    let access = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/customer/account/login/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<input name="form_key" type="hidden" value="fk123"/>"#),
        )
        .mount(&store_server)
        .await;
    Mock::given(method("POST"))
        .and(path("/customer/account/loginPost/"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/customer/account/"))
        .mount(&store_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/customer/account/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<a href="/customer/account/logout/">Log Out</a>"#),
        )
        .mount(&store_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/library/index/content_library"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"<tr class="my-library-item" data-product-id="5273">
                <a href="/library/player/listen/title/demo-book/">Play</a>
               </tr>"#,
        ))
        .mount(&store_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/library/player/listen/title/demo-book/"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"<audio id="audio-player" src="{uri}/media/hi.m4a"></audio>"#,
            uri = store_server.uri()
        )))
        .mount(&store_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/media/hi.m4a"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ftypisombrowser"))
        .mount(&store_server)
        .await;

    Mock::given(method("GET"))
        .and(path(PRODUCTS_PATH))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "Id": "5273",
                "Type": "owned",
                "ProductName": "Demo Book"
            }])),
        )
        .mount(&access)
        .await;

    let credentials = serde_json::to_value(stored_auth("u@ex.com")).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let fetch = guest_fetch_title(
        &access.uri(),
        &store_server.uri(),
        &credentials,
        "5273",
        cache.path(),
        GraphicAudioAccess::Web,
        GraphicAudioBitrate::Hi,
        GraphicAudioContainer::Auto,
        Some(&test_password()),
    )
    .await
    .unwrap();
    assert_eq!(fetch.parts.len(), 1);
    assert!(std::fs::read(&fetch.parts[0].path)
        .unwrap()
        .starts_with(b"ftyp"));
}

/// A price query for GraphicAudio product 7.
fn priced_product() -> PurchaseHintOpts {
    PurchaseHintOpts {
        product_id: Some("7".into()),
        title: Some("Mistborn".into()),
        region: "us".into(),
        with_price: true,
        ..PurchaseHintOpts::default()
    }
}

#[tokio::test]
async fn a_product_page_gives_its_price() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/7"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<span data-price-amount="17.4" class="price"></span>"#),
        )
        .mount(&server)
        .await;
    let hint = GraphicAudioSource::new()
        .with_store_url(server.uri())
        .purchase_hint(&PurchaseHintOpts {
            title: Some("Mistborn".into()),
            ..priced_product()
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hint.price_cents, Some(1740));
}

#[tokio::test]
async fn a_429_on_a_product_page_reaches_the_host_and_other_failures_do_not() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/7"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "12"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/7"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let source = GraphicAudioSource::new().with_store_url(server.uri());
    let limited = source.purchase_hint(&priced_product()).await;
    assert!(
        matches!(limited, Err(SourceError::RateLimited(Some(w))) if w.as_secs() == 12),
        "{limited:?}"
    );
    let failed = source
        .purchase_hint(&priced_product())
        .await
        .unwrap()
        .unwrap();
    assert!(failed.price_cents.is_none());
}

/// The search is built from the instance settings document, so its
/// `store_url` override reaches the mock as it does for scans and fetches.
#[tokio::test]
async fn search_with_a_zero_limit_returns_the_default_page() {
    let server = MockServer::start().await;
    let items: String = (0..25)
        .map(|i| {
            format!(
                r#"<li class="item product product-item" data-sku="SKU{i}">
                  <a href="{base}/title-{i}.html" class="product">
                    <h2 class="product name product-item-name">Title {i}</h2>
                  </a>
                  <div class="price" data-product-id="{id}"></div>
                </li>"#,
                base = server.uri(),
                id = 7000 + i
            )
        })
        .collect();
    let html = format!(r#"<ol class="products list items product-items">{items}</ol>"#);
    Mock::given(method("GET"))
        .and(path("/catalogsearch/result/"))
        .and(query_param("q", "title"))
        .respond_with(ResponseTemplate::new(200).set_body_string(html))
        .mount(&server)
        .await;
    let source = GraphicAudioSource::from_config(&serde_json::json!({ "store_url": server.uri() }));
    let hits = source
        .search_catalog(&CatalogSearchOpts {
            query: "title".into(),
            limit: 0,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), DEFAULT_CATALOG_SEARCH_LIMIT);
    assert_eq!(hits[0].title, "Title 0");
}

/// A search results grid listing `titles` (product ids from 9000).
fn grid(server: &MockServer, titles: &[&str]) -> String {
    let items: String = titles
        .iter()
        .enumerate()
        .map(|(i, title)| {
            format!(
                r#"<li class="item product product-item">
                  <a href="{base}/p-{i}.html" class="product">
                    <h2 class="product name product-item-name">{title}</h2>
                  </a>
                  <div class="price" data-product-id="{id}"></div>
                </li>"#,
                base = server.uri(),
                id = 9000 + i
            )
        })
        .collect();
    format!(r#"<ol class="products list items product-items">{items}</ol>"#)
}

/// Mounts the search answer for exactly `q`, expecting `calls` requests.
async fn mount_grid(server: &MockServer, q: &str, titles: &[&str], calls: u64) {
    Mock::given(method("GET"))
        .and(path("/catalogsearch/result/"))
        .and(query_param("q", q))
        .respond_with(ResponseTemplate::new(200).set_body_string(grid(server, titles)))
        .expect(calls)
        .mount(server)
        .await;
}

/// The catalog's alphabetical listing, which the store sends for a query it
/// cannot match.
const CATALOG_LISTING: &[&str] = &[
    "1632",
    "A Call to Arms",
    "Abaddon's Gate",
    "Age of Aztec",
    "Alloy of Law",
    "Ancillary Justice",
];

/// A query with punctuation and an author's name goes out as plain words;
/// when the store answers with its catalog listing, the search asks again
/// without the trailing word and returns the real matches.
#[tokio::test]
async fn search_drops_punctuation_and_a_trailing_author_for_the_catalog_listing() {
    let server = MockServer::start().await;
    mount_grid(
        &server,
        "Mistborn The Final Empire Sanderson",
        CATALOG_LISTING,
        1,
    )
    .await;
    mount_grid(
        &server,
        "Mistborn The Final Empire",
        &[
            "Mistborn 1: The Final Empire 1 of 3",
            "Mistborn 1: The Final Empire 2 of 3",
        ],
        1,
    )
    .await;
    let source = GraphicAudioSource::new().with_store_url(server.uri());
    let hits = source
        .search_catalog(&CatalogSearchOpts {
            query: "Mistborn: The Final Empire Sanderson".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(
        titles,
        vec![
            "Mistborn 1: The Final Empire 1 of 3",
            "Mistborn 1: The Final Empire 2 of 3"
        ]
    );
}

/// A shortened query's answer is judged by the words sent for it: six
/// Mistborn parts in title order answer "Mistborn Brandon" even though
/// each holds only one of the full query's three telling words.
#[tokio::test]
async fn a_shortened_query_is_judged_by_its_own_words() {
    let server = MockServer::start().await;
    mount_grid(&server, "Mistborn Brandon Sanderson", CATALOG_LISTING, 1).await;
    let parts = [
        "Mistborn 1: The Final Empire 1 of 3",
        "Mistborn 1: The Final Empire 2 of 3",
        "Mistborn 1: The Final Empire 3 of 3",
        "Mistborn 2: The Well of Ascension 1 of 3",
        "Mistborn 2: The Well of Ascension 2 of 3",
        "Mistborn 2: The Well of Ascension 3 of 3",
    ];
    mount_grid(&server, "Mistborn Brandon", &parts, 1).await;
    let hits = GraphicAudioSource::new()
        .with_store_url(server.uri())
        .search_catalog(&CatalogSearchOpts {
            query: "Mistborn Brandon Sanderson".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), parts.len(), "{hits:?}");
}

/// A shortened query left with only common or short words is not sent, so
/// the listing it would get is never taken for matches.
#[tokio::test]
async fn a_shortened_query_without_telling_words_is_not_sent() {
    let server = MockServer::start().await;
    mount_grid(&server, "The Sanderson", CATALOG_LISTING, 1).await;
    mount_grid(&server, "The", CATALOG_LISTING, 0).await;
    let hits = GraphicAudioSource::new()
        .with_store_url(server.uri())
        .search_catalog(&CatalogSearchOpts {
            query: "The Sanderson".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(hits.is_empty(), "{hits:?}");
}

/// When every shorter query still gets the catalog listing, the search
/// stops after its attempts and answers nothing rather than the listing. An
/// author search is sent once and its answer kept, since grid titles carry
/// no names.
#[tokio::test]
async fn search_answers_nothing_when_every_attempt_gets_the_catalog_listing() {
    let server = MockServer::start().await;
    mount_grid(&server, "Final Empire Sanderson Novel", CATALOG_LISTING, 1).await;
    mount_grid(&server, "Final Empire Sanderson", CATALOG_LISTING, 1).await;
    mount_grid(&server, "Final Empire", CATALOG_LISTING, 1).await;
    mount_grid(
        &server,
        "Brandon Sanderson",
        &["Alloy of Law", "Mistborn 1: The Final Empire 1 of 3"],
        1,
    )
    .await;
    let source = GraphicAudioSource::new().with_store_url(server.uri());
    let hits = source
        .search_catalog(&CatalogSearchOpts {
            query: "Final Empire, Sanderson (Novel)".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(hits.is_empty(), "{hits:?}");

    let by_author = source
        .search_catalog(&CatalogSearchOpts {
            query: "Brandon Sanderson".into(),
            field: Some(bookclerk_storefront::CatalogSearchField::Author),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(by_author.len(), 2, "{by_author:?}");
}

/// Mounts page `p` (2 or later) of the search answer for exactly `q`,
/// expecting `calls` requests.
async fn mount_later_page(server: &MockServer, q: &str, p: &str, titles: &[&str], calls: u64) {
    Mock::given(method("GET"))
        .and(path("/catalogsearch/result/"))
        .and(query_param("q", q))
        .and(query_param("p", p))
        .respond_with(ResponseTemplate::new(200).set_body_string(grid(server, titles)))
        .expect(calls)
        .mount(server)
        .await;
}

/// A later page settles the query on page 1 first, then asks for that page
/// with the shortened query page 1 settled on; the full query's later page
/// is never asked, even when it would hold a matching title.
#[tokio::test]
async fn a_later_page_asks_the_query_page_one_settled_on() {
    let server = MockServer::start().await;
    mount_later_page(
        &server,
        "Mistborn Sanderson",
        "2",
        &["Mistborn 2: The Well of Ascension 1 of 3"],
        0,
    )
    .await;
    mount_later_page(
        &server,
        "Mistborn",
        "2",
        &["Mistborn 3: The Hero of Ages 1 of 3"],
        1,
    )
    .await;
    // Page 1 asks carry no `p`; the later-page mocks above need one.
    mount_grid(&server, "Mistborn Sanderson", CATALOG_LISTING, 1).await;
    mount_grid(
        &server,
        "Mistborn",
        &["Mistborn 1: The Final Empire 1 of 3"],
        1,
    )
    .await;
    let hits = GraphicAudioSource::new()
        .with_store_url(server.uri())
        .search_catalog(&CatalogSearchOpts {
            query: "Mistborn Sanderson".into(),
            page: 2,
            ..Default::default()
        })
        .await
        .unwrap();
    let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(titles, vec!["Mistborn 3: The Hero of Ages 1 of 3"]);
}

/// A later page that looks like the catalog listing answers nothing, even
/// when page 1 matched.
#[tokio::test]
async fn a_later_page_that_is_the_catalog_listing_answers_nothing() {
    let server = MockServer::start().await;
    mount_later_page(&server, "Mistborn", "3", CATALOG_LISTING, 1).await;
    mount_grid(
        &server,
        "Mistborn",
        &["Mistborn 1: The Final Empire 1 of 3"],
        1,
    )
    .await;
    let hits = GraphicAudioSource::new()
        .with_store_url(server.uri())
        .search_catalog(&CatalogSearchOpts {
            query: "Mistborn".into(),
            page: 3,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(hits.is_empty(), "{hits:?}");
}

/// A catalog detail lookup reads the product page into a full record; a
/// page for another product, a missing page, or an id that is not numeric
/// gives none.
#[tokio::test]
async fn catalog_detail_reads_the_product_page() {
    let server = MockServer::start().await;
    let page = include_str!("fixtures/product-1716.html");
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/1716"))
        .respond_with(ResponseTemplate::new(200).set_body_string(page))
        .mount(&server)
        .await;
    // A redirect target that is another product's page.
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/42"))
        .respond_with(ResponseTemplate::new(200).set_body_string(page))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/7"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let source = GraphicAudioSource::new().with_store_url(server.uri());

    let hit = source.catalog_detail(" 1716 ").await.unwrap().unwrap();
    assert_eq!(hit.product_id, "1716");
    assert_eq!(hit.authors().as_deref(), Some("Brandon Sanderson"));
    assert_eq!(hit.isbn().as_deref(), Some("9781648812989"));
    assert!(hit.description.is_some());

    assert!(source.catalog_detail("42").await.unwrap().is_none());
    assert!(source.catalog_detail("7").await.is_err());
    assert!(source.catalog_detail("../admin").await.unwrap().is_none());
    assert!(source.catalog_detail("").await.unwrap().is_none());
    let asked = server.received_requests().await.unwrap();
    assert_eq!(asked.len(), 3, "only numeric ids reach the store");
}

/// A title lookup reads each matching search result's product page once and
/// answers it as a priced record with its ISBN and cast, so the host can
/// place it; a result whose title does not match is not fetched.
#[tokio::test]
async fn a_title_lookup_returns_matching_listings_as_priced_records() {
    let server = MockServer::start().await;
    let item = |id: u32, title: &str| {
        format!(
            r#"<li class="item product product-item" data-sku="SKU{id}">
              <a href="{base}/catalog/product/view/id/{id}" class="product">
                <h2 class="product name product-item-name">{title}</h2>
              </a>
              <div class="price" data-product-id="{id}"></div>
            </li>"#,
            base = server.uri()
        )
    };
    let html = format!(
        r#"<ol class="products list items product-items">{}{}</ol>"#,
        item(1716, "Mistborn 1: The Final Empire 1 of 3"),
        item(9999, "Warbreaker 1 of 3")
    );
    Mock::given(method("GET"))
        .and(path("/catalogsearch/result/"))
        .and(query_param(
            "q",
            "Mistborn 1: The Final Empire 1 of 3 Brandon Sanderson",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_string(html))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/1716"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(include_str!("fixtures/product-1716.html")),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/catalog/product/view/id/9999"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let answer = GraphicAudioSource::new()
        .with_store_url(server.uri())
        .purchase_answer(&PurchaseHintOpts {
            title: Some("Mistborn 1: The Final Empire 1 of 3".into()),
            authors: Some("Brandon Sanderson".into()),
            region: "us".into(),
            with_price: true,
            lookup: PriceLookup::Title,
            ..PurchaseHintOpts::default()
        })
        .await
        .unwrap();
    assert_eq!(answer.records.len(), 1);
    let listing = &answer.records[0];
    assert_eq!(listing.record.product_id, "1716");
    assert_eq!(listing.record.isbn().as_deref(), Some("9781648812989"));
    assert!(listing.record.narrators().is_some());
    assert_eq!(listing.hint.price_cents, Some(990));
    assert_eq!(listing.hint.price_label.as_deref(), Some("$9.90"));
    let pick = answer.hint.unwrap();
    assert_eq!(pick.product_id, "1716");
    assert_eq!(pick.price_cents, Some(990));

    // A product lookup keeps the bare answer, with no records.
    let product = GraphicAudioSource::new()
        .with_store_url(server.uri())
        .purchase_answer(&PurchaseHintOpts {
            product_id: Some("1716".into()),
            lookup: PriceLookup::Product,
            ..PurchaseHintOpts::default()
        })
        .await
        .unwrap();
    assert!(product.records.is_empty());
    assert_eq!(product.hint.unwrap().product_id, "1716");
}
