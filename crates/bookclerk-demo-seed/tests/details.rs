//! The seed fills a lean search row with its storefront's details record,
//! exercised with a stand-in for a store's catalog-detail lookup whose search
//! rows are lean (Libro.fm's are).

// Test code: unwrap is fine here.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use bookclerk_demo_seed::with_details;
use bookclerk_source::records::{identifier, IdentifierScheme};
use bookclerk_source::{CatalogHit, SourceError};
use tokio::time::Instant;

/// A lean search row for `product_id`, as the search would return it.
fn lean(product_id: &str) -> CatalogHit {
    CatalogHit {
        product_id: product_id.into(),
        title: "Circe".into(),
        work_kind: bookclerk_source::records::WorkKind::Book,
        expression_kind: bookclerk_source::records::ExpressionKind::Narration,
        media_kind: bookclerk_source::records::MediaKind::Audio,
        ..CatalogHit::default()
    }
}

/// The store's full record of the book with `isbn`, keyed by that ISBN.
fn full(isbn: &str) -> CatalogHit {
    CatalogHit {
        identifiers: identifier(IdentifierScheme::Isbn, isbn, None)
            .into_iter()
            .collect(),
        publisher: Some("Hachette Audio".into()),
        price_cents: Some(3359),
        ..lean(isbn)
    }
}

/// A details lookup that answers `answer` after `delay`.
fn lookup(
    answer: bookclerk_source::Result<Option<CatalogHit>>,
    delay: Duration,
) -> impl FnOnce(
    String,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = bookclerk_source::Result<Option<CatalogHit>>>>,
> {
    move |_| {
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            answer
        })
    }
}

/// A deadline far enough away not to matter.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

#[tokio::test]
async fn a_lean_hit_takes_the_full_record() {
    let details = lookup(Ok(Some(full("9781478975311"))), Duration::ZERO);
    let hit = with_details(details, lean("9781478975311"), later()).await;
    assert_eq!(hit.publisher.as_deref(), Some("Hachette Audio"));
    assert_eq!(hit.price_cents, Some(3359));
}

#[tokio::test]
async fn the_hit_stays_when_details_name_another_product_or_miss() {
    // Details for another ISBN than the one searched.
    let details = lookup(Ok(Some(full("9780000000002"))), Duration::ZERO);
    let hit = with_details(details, lean("9781478975311"), later()).await;
    assert_eq!(hit.publisher, None);
    // Nothing found.
    let hit = with_details(
        lookup(Ok(None), Duration::ZERO),
        lean("not-an-isbn"),
        later(),
    )
    .await;
    assert_eq!(hit.product_id, "not-an-isbn");
}

#[tokio::test]
async fn the_hit_stays_when_details_fail_or_run_out_of_time() {
    let slow = lookup(Ok(Some(full("9781478975311"))), Duration::from_secs(5));
    let hit = with_details(
        slow,
        lean("9781478975311"),
        Instant::now() + Duration::from_millis(50),
    )
    .await;
    assert_eq!(hit.publisher, None);
    let failing = lookup(Err(SourceError::api("HTTP 503")), Duration::ZERO);
    let hit = with_details(failing, lean("9781478975311"), later()).await;
    assert_eq!(hit.title, "Circe");
    assert_eq!(hit.publisher, None);
}

#[tokio::test]
async fn a_slug_keyed_hit_takes_details_with_the_same_isbn() {
    let mut slugged = lean("9781478975311-circe");
    slugged.identifiers = identifier(IdentifierScheme::Isbn, "9781478975311", None)
        .into_iter()
        .collect();
    let details = lookup(Ok(Some(full("9781478975311"))), Duration::ZERO);
    let hit = with_details(details, slugged, later()).await;
    assert_eq!(hit.publisher.as_deref(), Some("Hachette Audio"));
    assert_eq!(hit.product_id, "9781478975311-circe");
}
