//! Tests that a catalog answer resolved through rows read ahead
//! (`ListingPage`) stores what
//! its titles would have stored one by one, and reads the library a fixed
//! number of times rather than once per title.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_resolve as resolve;
use sea_orm::EntityTrait;

use super::{CatalogListing, ListingDetail};
use crate::entities::{editions, expressions, store_listings, works};
use crate::store::listing_reads::ListingPage;
use crate::test_support::{uncapped, Profile};
use crate::LibraryStore;

/// A catalog title of store `plugin` with product id `product`, by Ann
/// Author, with `isbn` as its edition identifier when one is given.
fn title(plugin: &str, product: &str, name: &str, isbn: Option<&str>) -> CatalogListing {
    CatalogListing {
        draft: resolve::ListingDraft {
            plugin_key: plugin.to_string(),
            marketplace: Some(String::from("us")),
            product_id: product.to_string(),
            title: name.to_string(),
            identifiers: isbn
                .map(|isbn| (resolve::IdentifierScheme::Isbn, isbn.to_string(), None))
                .into_iter()
                .collect(),
            credits: vec![
                (
                    String::from("Ann Author"),
                    resolve::CreditRole::Author,
                    None,
                ),
                (
                    String::from("Ned Narrator"),
                    resolve::CreditRole::Narrator,
                    None,
                ),
            ],
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            ..resolve::ListingDraft::default()
        },
        detail: ListingDetail {
            authors: Some(String::from("Ann Author")),
            ..ListingDetail::default()
        },
        offers: Vec::new(),
    }
}

/// An answer whose titles bear on one another: plain titles, one work sold
/// by two stores, one edition (a shared ISBN) sold by two stores, a second
/// recording of a work listed earlier, and one title listed twice.
fn entangled_answer() -> Vec<CatalogListing> {
    let mut answer: Vec<CatalogListing> = (0..6)
        .map(|n| {
            title(
                "libro",
                &format!("978000000010{n}"),
                &format!("Plain {n}"),
                Some(&format!("978000000010{n}")),
            )
        })
        .collect();
    // One work, two stores, no shared identifier: joined by the work match.
    answer.push(title(
        "libro",
        "9780000000201",
        "Shared Work",
        Some("9780000000201"),
    ));
    answer.push(title("chirp", "ch-201", "Shared Work", None));
    // One edition, two stores: joined by the ISBN.
    answer.push(title(
        "libro",
        "9780000000301",
        "Shared Edition",
        Some("9780000000301"),
    ));
    answer.push(title(
        "chirp",
        "ch-301",
        "Shared Edition",
        Some("9780000000301"),
    ));
    // A dramatisation of a work first stored earlier in the answer.
    let mut drama = title("chirp", "ch-100-drama", "Plain 0", None);
    drama.draft.expression_kind = Some(resolve::ExpressionKind::Dramatisation);
    drama.draft.credits.truncate(1);
    answer.push(drama);
    // The same product twice.
    answer.push(title(
        "libro",
        "9780000000101",
        "Plain 1",
        Some("9780000000101"),
    ));
    answer
}

/// What an answer left in the library, in terms that do not depend on the
/// ids minted: the row counts, and which listings share a work, an
/// expression and an edition.
#[derive(Debug, PartialEq, Eq)]
struct Shape {
    /// Works, expressions, editions and listings stored.
    counts: [usize; 4],
    /// Listings (store and product id) grouped by the work they reach.
    by_work: BTreeSet<BTreeSet<(String, String)>>,
    /// Listings grouped by the expression they reach.
    by_expression: BTreeSet<BTreeSet<(String, String)>>,
    /// Listings grouped by the edition they sell.
    by_edition: BTreeSet<BTreeSet<(String, String)>>,
}

/// Reads the [`Shape`] of `store`'s library.
async fn shape(store: &LibraryStore) -> Shape {
    let db = store.db();
    let works = uncapped(works::Entity::find().all(db)).await.unwrap();
    let expressions = uncapped(expressions::Entity::find().all(db)).await.unwrap();
    let editions = uncapped(editions::Entity::find().all(db)).await.unwrap();
    let listings = uncapped(store_listings::Entity::find().all(db))
        .await
        .unwrap();
    let expression_of: BTreeMap<&str, &str> = editions
        .iter()
        .map(|e| (e.id.as_str(), e.expression_id.as_str()))
        .collect();
    let work_of: BTreeMap<&str, &str> = expressions
        .iter()
        .map(|x| (x.id.as_str(), x.work_id.as_str()))
        .collect();
    let mut by_work: BTreeMap<&str, BTreeSet<(String, String)>> = BTreeMap::new();
    let mut by_expression: BTreeMap<&str, BTreeSet<(String, String)>> = BTreeMap::new();
    let mut by_edition: BTreeMap<&str, BTreeSet<(String, String)>> = BTreeMap::new();
    for listing in &listings {
        let name = (listing.plugin_key.clone(), listing.product_id.clone());
        let expression = expression_of[listing.edition_id.as_str()];
        by_edition
            .entry(listing.edition_id.as_str())
            .or_default()
            .insert(name.clone());
        by_expression
            .entry(expression)
            .or_default()
            .insert(name.clone());
        by_work.entry(work_of[expression]).or_default().insert(name);
    }
    Shape {
        counts: [
            works.len(),
            expressions.len(),
            editions.len(),
            listings.len(),
        ],
        by_work: by_work.into_values().collect(),
        by_expression: by_expression.into_values().collect(),
        by_edition: by_edition.into_values().collect(),
    }
}

/// An answer whose titles share works, editions and products stores the
/// same library whether it is recorded as one answer, whose rows are read
/// ahead, or title by title, each reading its own rows.
#[tokio::test]
async fn an_answer_stores_what_its_titles_would_one_by_one() {
    for profile in Profile::ALL {
        let together = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let apart = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let answer = entangled_answer();
        let recorded = together.record_catalog_listings(&answer).await.unwrap();
        assert!(recorded.ids.iter().all(Option::is_some), "{profile:?}");
        assert_eq!(recorded.unresolved, 0, "{profile:?}");
        for one in &answer {
            apart
                .record_catalog_listings(std::slice::from_ref(one))
                .await
                .unwrap();
        }
        let got = shape(&together).await;
        assert_eq!(got, shape(&apart).await, "{profile:?}");
        // The fixture's joins did happen: 8 works for 11 products.
        assert_eq!((got.counts[0], got.counts[3]), (8, 11), "{profile:?}");
    }
}

/// A second answer naming works, editions and listings the first stored
/// resolves onto them from the rows read ahead.
#[tokio::test]
async fn an_answer_joins_what_an_earlier_answer_stored() {
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let answer = entangled_answer();
        let (first, second) = answer.split_at(7);
        store.record_catalog_listings(first).await.unwrap();
        store.record_catalog_listings(second).await.unwrap();
        let apart = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        for one in &answer {
            apart
                .record_catalog_listings(std::slice::from_ref(one))
                .await
                .unwrap();
        }
        assert_eq!(shape(&store).await, shape(&apart).await, "{profile:?}");
    }
}

/// Plain new titles, none bearing on another.
fn plain_answer(count: usize) -> Vec<CatalogListing> {
    (0..count)
        .map(|n| {
            let isbn = format!("9780000{n:06}");
            title("libro", &isbn, &format!("Plain {n}"), Some(&isbn))
        })
        .collect()
}

/// The reads of an answer of new titles do not grow with the answer: its
/// rows are read ahead in a fixed number of statements, where each title
/// once read its own.
#[tokio::test]
async fn an_answer_of_new_titles_is_read_ahead_not_title_by_title() {
    /// Read statements an answer may cost under the first-party profile,
    /// whatever its size: the stored listings, the rows read ahead and the
    /// covered works' refresh.
    const BUDGET: u64 = 40;
    let mut costs = Vec::new();
    for count in [20usize, 60] {
        let library = crate::test_support::sqlite::memory(Profile::FirstParty).await;
        let before = library.read_tally();
        let recorded = library
            .store()
            .record_catalog_listings(&plain_answer(count))
            .await
            .unwrap();
        assert!(recorded.ids.iter().all(Option::is_some));
        let cost = library.read_tally().since(&before);
        assert!(
            cost.statements <= BUDGET,
            "{count} titles cost {} read statements",
            cost.statements
        );
        costs.push(cost.statements);
    }
    assert_eq!(costs[0], costs[1], "reads grew with the answer: {costs:?}");
}

/// The writes of an answer of new titles share batches: each title's link
/// rides in a batch with the others' instead of a batch of its own, so the
/// batches an answer costs grow far slower than its titles.
#[tokio::test]
async fn an_answer_of_new_titles_shares_its_write_batches() {
    for profile in Profile::ALL {
        let mut costs = Vec::new();
        for count in [20usize, 60] {
            let library = crate::test_support::sqlite::memory(profile).await;
            let before = library.batch_sizes().len();
            let recorded = library
                .store()
                .record_catalog_listings(&plain_answer(count))
                .await
                .unwrap();
            assert!(recorded.ids.iter().all(Option::is_some), "{profile:?}");
            assert_eq!(recorded.unresolved, 0, "{profile:?}");
            costs.push(library.batch_sizes().len() - before);
        }
        // Each title once cost its link and its credit batch: 122 batches
        // for 60 titles under the first-party profile, against 10 now.
        assert!(
            costs[1] * 2 < 60,
            "{profile:?}: 60 titles cost {} write batches",
            costs[1]
        );
        assert!(
            costs[1] < costs[0] * 3,
            "{profile:?}: write batches grew with the answer: {costs:?}"
        );
    }
}

/// Mints ids `id-0`, `id-1`, … for a plan made in a test.
#[derive(Default)]
struct CountedIds(usize);

impl resolve::IdSource for CountedIds {
    fn next_id(&mut self, _kind: resolve::EntityKind) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }

    fn edition_id(&mut self, key: &resolve::listing::ListingKey) -> String {
        crate::edition_id_for_listing(key)
    }
}

/// Once a page has written a listing, a later listing sharing its listing
/// key, an identifier or its work match key no longer reads from the rows
/// read ahead, nor does one whose snapshot holds a row the write created;
/// an unrelated listing still does.
#[test]
fn a_page_stops_serving_listings_its_writes_bear_on() {
    let parse = |listing: &CatalogListing| resolve::Listing::from_draft(&listing.draft).unwrap();
    let written = parse(&title(
        "libro",
        "9780000000201",
        "Shared Work",
        Some("9780000000201"),
    ));
    let same_work = parse(&title("chirp", "ch-201", "Shared Work", None));
    let same_isbn = parse(&title(
        "chirp",
        "ch-202",
        "Another Title",
        Some("9780000000201"),
    ));
    let same_product = parse(&title("libro", "9780000000201", "Renamed", None));
    let unrelated = parse(&title(
        "chirp",
        "ch-900",
        "Unrelated",
        Some("9780000000900"),
    ));

    let mut page = ListingPage::default();
    for listing in [&written, &same_work, &same_isbn, &same_product, &unrelated] {
        assert!(page.keys_unwritten(listing));
    }
    let empty = resolve::Snapshot::default();
    let plan = resolve::resolve_catalog(&written, &empty, &mut CountedIds::default());
    let work = plan.new_work.clone().expect("a first listing makes a work");
    let edition = plan.new_edition.clone().expect("and an edition");
    assert_eq!(page.derived_edition_stored(&edition.id), None);
    page.note_written(&written, &empty, &plan);

    assert!(!page.keys_unwritten(&same_work), "the work match key");
    assert!(!page.keys_unwritten(&same_isbn), "an edition identifier");
    assert!(!page.keys_unwritten(&same_product), "the listing key");
    assert!(page.keys_unwritten(&unrelated));
    assert_eq!(page.derived_edition_stored(&edition.id), Some(true));

    assert!(page.rows_unwritten(&empty));
    let reaches_the_work = resolve::Snapshot {
        works: vec![work],
        ..resolve::Snapshot::default()
    };
    assert!(!page.rows_unwritten(&reaches_the_work));
    let reaches_the_edition = resolve::Snapshot {
        editions: vec![edition],
        ..resolve::Snapshot::default()
    };
    assert!(!page.rows_unwritten(&reaches_the_edition));
}

/// Store text wider than the session's cell cap is bounded when it is
/// written, so the listing still reads back in full (#1076): prose keeps
/// what fits, cut at a character boundary; a token that would not fit is
/// left out.
#[tokio::test]
async fn wide_listing_text_is_bounded_to_a_cell_when_written() {
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        // Only a cell cap well under the request limit can be exceeded by
        // one listing's text; wider caps (or none) leave nothing to bound.
        let cap = usize::try_from(store.db_capabilities().max_cell_bytes).unwrap();
        if cap == 0 || cap > 16 * 1024 {
            continue;
        }
        let mut wide = title("store-a", "P-WIDE", "Wide", None);
        // Two-byte characters, so a byte cut could land inside one.
        wide.detail.description = Some("é".repeat(cap));
        wide.detail.language = Some("x".repeat(cap + 1));
        let recorded = store
            .record_catalog_listings(std::slice::from_ref(&wide))
            .await
            .unwrap();
        let id = recorded.ids[0].clone().expect("recorded");
        let read = store.catalog_listings(&[id]).await.unwrap();
        let description = read[0].detail.description.clone().expect("description");
        assert!(description.len() <= cap, "{profile:?}");
        assert!(description.len() + 1 >= cap, "{profile:?}: kept what fits");
        assert!(description.chars().all(|c| c == 'é'), "{profile:?}");
        assert_eq!(read[0].detail.language, None, "{profile:?}");
    }
}

/// Reading stored listings back costs a few statements whether the answer
/// named 100 titles or 300: each lookup binds as many ids as the backend
/// admits instead of the D1-era 90, so no read is cut per 90 ids.
#[tokio::test]
async fn reading_listings_back_does_not_grow_per_ninety_ids() {
    for profile in Profile::ALL {
        let mut costs = Vec::new();
        for count in [100usize, 300] {
            let library = crate::test_support::sqlite::memory(profile).await;
            let recorded = library
                .store()
                .record_catalog_listings(&plain_answer(count))
                .await
                .unwrap();
            let ids: Vec<String> = recorded.ids.into_iter().flatten().collect();
            assert_eq!(ids.len(), count, "{profile:?}");
            let before = library.read_tally();
            let read = library.store().catalog_listings(&ids).await.unwrap();
            assert_eq!(read.len(), count, "{profile:?}");
            costs.push(library.read_tally().since(&before).statements);
        }
        // The D1-era 90-id lookups cost four statements per lookup for 300
        // listings, about 13 in all. Under the minimum profile a 300-row
        // reply can pass the 128 KiB result cap and is read again in
        // halves, so only the first-party profile stays flat.
        if profile == Profile::FirstParty {
            assert_eq!(costs[0], costs[1], "{profile:?}: reads grew: {costs:?}");
        }
        assert!(
            costs[1] <= 8,
            "{profile:?}: 300 listings cost {costs:?} reads"
        );
    }
}
