//! A patron's own branch may name any title, but only the library's word
//! says which book a listing is and what is stored about it.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_resolve::fuzzing::reported_listings;
use bookclerk_resolve::memory::MemoryCatalog;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, PaginatorTrait};

use super::*;
use crate::store::library_index::{facet_key, WorkFacet, WorkPageQuery, WorkScope};
use crate::store::ScannedTitle;
use crate::test_support::Profile;
use crate::Reporter;

/// A store under `profile` with the two accounts the tests scan.
async fn store_under(profile: Profile) -> LibraryStore {
    let store = crate::test_support::sqlite::memory(profile)
        .await
        .into_store();
    for account in ["library", "patron"] {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
    }
    store
}

/// What one listing came to, with rows named by the first listing on them
/// so two libraries with different ids compare.
#[derive(Debug, PartialEq, Eq)]
struct Placed {
    /// Whether the library's word made the link.
    vouched: bool,
    /// First listing (in key order) on the same work.
    work: usize,
    /// First listing (in key order) on the same edition.
    edition: usize,
    /// The work's title and whether the library vouches for the work.
    title: (String, bool),
    /// The edition's identifiers, each with whether the library gave it.
    identifiers: BTreeSet<(String, String, String, bool)>,
    /// The work's own identifiers, likewise.
    work_identifiers: BTreeSet<(String, String, String, bool)>,
}

/// One listing's rows: its key, link, edition and work, before naming.
type Row = (
    (String, String, String),
    bool,
    String,
    String,
    (String, bool),
);

/// Names every row's work and edition by the first listing on it.
fn placed(
    mut rows: Vec<Row>,
    edition_identifiers: &BTreeMap<String, BTreeSet<(String, String, String, bool)>>,
    work_identifiers: &BTreeMap<String, BTreeSet<(String, String, String, bool)>>,
) -> BTreeMap<(String, String, String), Placed> {
    rows.sort();
    let mut works: BTreeMap<String, usize> = BTreeMap::new();
    let mut editions: BTreeMap<String, usize> = BTreeMap::new();
    rows.into_iter()
        .enumerate()
        .map(|(index, (key, vouched, edition, work, title))| {
            let row = Placed {
                vouched,
                work: *works.entry(work.clone()).or_insert(index),
                edition: *editions.entry(edition.clone()).or_insert(index),
                title,
                identifiers: edition_identifiers
                    .get(&edition)
                    .cloned()
                    .unwrap_or_default(),
                work_identifiers: work_identifiers.get(&work).cloned().unwrap_or_default(),
            };
            (key, row)
        })
        .collect()
}

/// [`placed`] over the resolver's in-memory library.
fn placed_in_memory(c: &MemoryCatalog) -> BTreeMap<(String, String, String), Placed> {
    let named = |key: &resolve::IdentifierKey, vouched: bool| {
        (
            key.scheme.as_str().to_string(),
            key.value.clone(),
            key.marketplace.clone(),
            vouched,
        )
    };
    let mut on_editions: BTreeMap<String, BTreeSet<_>> = BTreeMap::new();
    for row in &c.edition_identifiers {
        let vouched = !c.doubtful_edition_identifiers.contains(row);
        on_editions
            .entry(row.edition_id.clone())
            .or_default()
            .insert(named(&row.key, vouched));
    }
    let mut on_works: BTreeMap<String, BTreeSet<_>> = BTreeMap::new();
    for (key, work) in &c.work_identifiers {
        let vouched = !c.doubtful_work_identifiers.contains(key);
        on_works.entry(work.clone()).or_default().insert({
            // The table keeps no marketplace: work ids are global.
            let (scheme, value, _, vouched) = named(key, vouched);
            (scheme, value, String::new(), vouched)
        });
    }
    let rows = c
        .listings
        .values()
        .map(|row| {
            let work = c.work_of_edition(&row.edition_id).unwrap();
            (
                (
                    row.key.plugin_key.clone(),
                    row.key.marketplace.clone(),
                    row.key.product_id.clone(),
                ),
                row.vouched,
                row.edition_id.clone(),
                work.id.clone(),
                (work.title.clone(), work.vouched),
            )
        })
        .collect();
    placed(rows, &on_editions, &on_works)
}

/// [`placed`] over the stored library.
async fn placed_in_store(store: &LibraryStore) -> BTreeMap<(String, String, String), Placed> {
    let works: BTreeMap<String, works::Model> = works::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.id.clone(), row))
        .collect();
    let work_of_expression: BTreeMap<String, String> = expressions::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.id, row.work_id))
        .collect();
    let work_of_edition: BTreeMap<String, String> = editions::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.id, work_of_expression[&row.expression_id].clone()))
        .collect();
    let mut on_editions: BTreeMap<String, BTreeSet<_>> = BTreeMap::new();
    for row in edition_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap()
    {
        on_editions.entry(row.edition_id).or_default().insert((
            row.scheme,
            row.value,
            row.marketplace,
            row.vouched != 0,
        ));
    }
    let mut on_works: BTreeMap<String, BTreeSet<_>> = BTreeMap::new();
    for row in work_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap()
    {
        on_works.entry(row.work_id).or_default().insert((
            row.scheme,
            row.value,
            String::new(),
            row.vouched != 0,
        ));
    }
    let rows = store_listings::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            let work = &works[&work_of_edition[&row.edition_id]];
            (
                (row.plugin_key, row.marketplace, row.product_id),
                row.vouched != 0,
                row.edition_id,
                work.id.clone(),
                (work.title.clone(), work.vouched != 0),
            )
        })
        .collect();
    placed(rows, &on_editions, &on_works)
}

/// The link batch writes what the resolver decided, whoever reports: random
/// listings from the library and from outside leave the same links,
/// identifiers and `vouched` marks as in the resolver's own library.
#[tokio::test]
async fn the_store_keeps_whose_word_a_listing_is_as_the_resolver_does() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.to_le_bytes()[0]
    };
    for profile in Profile::ALL {
        for round in 0..6 {
            let data: Vec<u8> = std::iter::repeat_with(&mut next).take(360).collect();
            let store = store_under(profile).await;
            let mut memory = MemoryCatalog::default();
            for (step, (listing, _)) in reported_listings(&data).into_iter().enumerate() {
                // The database refuses NUL in text.
                if format!("{listing:?}").contains("\\0") {
                    continue;
                }
                memory.record_catalog(&listing).unwrap();
                store.record_catalog_listing(&listing).await.unwrap();
                assert_eq!(
                    placed_in_store(&store).await,
                    placed_in_memory(&memory),
                    "{profile:?} round {round} step {step}: {listing:?}"
                );
            }
        }
    }
}

/// A scanned book by one author with one ISBN.
fn scanned(account: &str, product: &str, title: &str, author: &str, isbn: &str) -> ScannedTitle {
    let mut book = NewBook::minimal(product, account, "us", title);
    book.authors = Some(author.into());
    book.isbn = Some(isbn.into());
    ScannedTitle::from(book)
}

/// The hidden book as the library scans it.
fn hidden() -> ScannedTitle {
    let mut title = scanned("library", "H1", "Hidden Book", "Ann Dark", "9780441013593");
    title.description = Some("For adults.".into());
    title.book.categories = Some("Horror".into());
    title
}

/// Every row of the tables a title is described by, as text.
async fn described(store: &LibraryStore) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{:?}",
        works::Entity::find().all(store.db()).await.unwrap()
    ));
    out.push_str(&format!(
        "{:?}",
        expressions::Entity::find().all(store.db()).await.unwrap()
    ));
    out.push_str(&format!(
        "{:?}",
        editions::Entity::find().all(store.db()).await.unwrap()
    ));
    out.push_str(&format!(
        "{:?}",
        edition_identifiers::Entity::find()
            .all(store.db())
            .await
            .unwrap()
    ));
    out.push_str(&format!(
        "{:?}",
        credits::Entity::find().all(store.db()).await.unwrap()
    ));
    out.push_str(&format!(
        "{:?}",
        series_entries::Entity::find()
            .all(store.db())
            .await
            .unwrap()
    ));
    out
}

/// The cover of the only edition, as a list of books and as the book's page
/// give it, and the page's store genres.
async fn shown(store: &LibraryStore) -> ([Option<String>; 2], String) {
    let work = works::Entity::find()
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let detail = store.library_work_detail(&work.id).await.unwrap().unwrap();
    let [edition] = detail.editions.as_slice() else {
        panic!("one edition: {:?}", detail.editions);
    };
    let listed = store
        .edition_cover_urls(std::slice::from_ref(&edition.id))
        .await
        .unwrap()
        .remove(&edition.id);
    let genres = format!("{:?} {:?}", detail.genres, detail.store_genres);
    ([listed, edition.cover_url.clone()], genres)
}

/// A title only a branch knows shows the cover the branch gave.
#[tokio::test]
async fn a_title_only_a_branch_knows_shows_its_cover() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let mut told = hidden();
        told.book.account_id = "patron".into();
        let cover = "https://img.example/told.jpg".to_string();
        told.cover_url = Some(cover.clone());
        store
            .upsert_reported_title(&told, Reporter::Outside)
            .await
            .unwrap();
        // Only its listing names the cover.
        editions::Entity::update_many()
            .col_expr(
                editions::Column::CoverUrl,
                sea_orm::sea_query::Expr::value(None::<String>),
            )
            .exec(store.db())
            .await
            .unwrap();
        assert_eq!(
            shown(&store).await.0,
            [Some(cover.clone()), Some(cover)],
            "{profile:?}"
        );
    }
}

/// Of two scans that confirm one title at once, the second clears nothing
/// the first wrote and is planned again.
#[tokio::test]
async fn a_scan_that_confirms_a_title_second_clears_nothing() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let mut told = hidden();
        told.book.account_id = "patron".into();
        store
            .upsert_reported_title(&told, Reporter::Outside)
            .await
            .unwrap();
        let mut book = hidden().book;
        book.plugin_key = "audible".into();
        let listing = crate::store::listing_from_book(&book).unwrap();
        let holder = resolve::Holder::Account("library".into());
        let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
        let holding = resolve::HoldingDraft {
            holder,
            entitlement: resolve::Entitlement::Purchase,
            access: None,
            purchased_at: None,
        };
        let plan = resolve::resolve(&listing, &holding, &snapshot, &mut UuidIds::default());
        assert!(plan.work_confirmed.is_some(), "{profile:?}");
        let late = link_params(&listing, &plan, &snapshot);

        store.upsert_scanned_title(&hidden()).await.unwrap();
        let first = described(&store).await;
        assert!(first.contains("For adults."), "{profile:?}");
        assert!(credits::Entity::find().count(store.db()).await.unwrap() > 0);
        assert_eq!(
            store.run_link_listing(late).await.unwrap(),
            atomic_status::RETRY,
            "{profile:?}"
        );
        assert_eq!(described(&store).await, first, "{profile:?}");
    }
}

/// The library's other recording of a title it only now confirms keeps the
/// narrator and publisher its own scan gave; those outside word gave go.
#[tokio::test]
async fn a_confirmation_keeps_the_credits_of_the_librarys_other_recording() {
    let read_by = |mut title: ScannedTitle, narrator: &str, publisher: &str| {
        title.book.narrators = Some(narrator.into());
        title.book.publisher = Some(publisher.into());
        title
    };
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let mut told = read_by(hidden(), "Made Up", "Nobody");
        told.book.account_id = "patron".into();
        store
            .upsert_reported_title(&told, Reporter::Outside)
            .await
            .unwrap();
        let other = scanned("library", "H2", "Hidden Book", "Ann Dark", "9780306406157");
        let vouched = async || {
            let works = works::Entity::find().all(store.db()).await.unwrap();
            works.iter().map(|work| work.vouched).collect::<Vec<_>>()
        };
        store
            .upsert_scanned_title(&read_by(other, "Kate Reading", "Tor"))
            .await
            .unwrap();
        assert_eq!(vouched().await, [0], "{profile:?}");
        store
            .upsert_scanned_title(&read_by(hidden(), "Scott Brick", "Ace"))
            .await
            .unwrap();
        assert_eq!(vouched().await, [1], "{profile:?}");
        let names: BTreeMap<String, String> = crate::entities::contributors::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.id, row.name))
            .collect();
        let mut credited: Vec<(String, &str)> = credits::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.role, names[&row.contributor_id].as_str()))
            .collect();
        credited.sort();
        let credited: Vec<(&str, &str)> = credited
            .iter()
            .map(|(role, name)| (role.as_str(), *name))
            .collect();
        assert_eq!(
            credited,
            [
                ("author", "Ann Dark"),
                ("narrator", "Kate Reading"),
                ("narrator", "Scott Brick"),
                ("publisher", "Ace"),
                ("publisher", "Tor"),
            ],
            "{profile:?}"
        );
    }
}

/// Editions of unknown language may share an ISBN. A work of more of them
/// than one statement could name is confirmed by a scan with that ISBN.
#[tokio::test]
async fn a_work_of_many_editions_under_one_isbn_is_confirmed() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let mut told = hidden();
        told.book.account_id = "patron".into();
        store
            .upsert_reported_title(&told, Reporter::Outside)
            .await
            .unwrap();
        let edition = editions::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        edition_identifiers::Entity::update_many()
            .col_expr(
                edition_identifiers::Column::StrongKey,
                sea_orm::sea_query::Expr::value(None::<String>),
            )
            .exec(store.db())
            .await
            .unwrap();
        let named = edition_identifiers::Entity::find()
            .filter(edition_identifiers::Column::Scheme.eq("isbn"))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let copies: Vec<String> = (0..340).map(|n| format!("copy-{n}")).collect();
        for part in copies.chunks(10) {
            let copy = part.iter().map(|id| {
                let mut copy = edition.clone();
                copy.id.clone_from(id);
                editions::ActiveModel::from(copy).reset_all()
            });
            editions::Entity::insert_many(copy)
                .exec_without_returning(store.db())
                .await
                .unwrap();
            let names = part.iter().map(|id| {
                let mut name = named.clone();
                name.edition_id.clone_from(id);
                edition_identifiers::ActiveModel::from(name).reset_all()
            });
            edition_identifiers::Entity::insert_many(names)
                .exec_without_returning(store.db())
                .await
                .unwrap();
        }
        store.upsert_scanned_title(&hidden()).await.unwrap();
        let work = works::Entity::find().one(store.db()).await.unwrap();
        assert_eq!(work.unwrap().vouched, 1, "{profile:?}");
        let doubtful = edition_identifiers::Entity::find()
            .filter(edition_identifiers::Column::Vouched.eq(0))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(doubtful, 0, "{profile:?}");
    }
}

/// A confirmation is for the identifiers the scan accounted for: one that
/// outside word swapped since, on the edition or on the work, is not vouched
/// for, though their number is the same.
#[tokio::test]
async fn a_confirmation_vouches_for_no_identifier_swapped_meanwhile() {
    for profile in Profile::ALL {
        for swap_the_works in [false, true] {
            let store = store_under(profile).await;
            let mut told = hidden();
            told.book.account_id = "patron".into();
            store
                .upsert_reported_title(&told, Reporter::Outside)
                .await
                .unwrap();
            let work = works::Entity::find().one(store.db()).await.unwrap();
            work_identifiers::Entity::insert(work_identifiers::ActiveModel {
                scheme: Set("openlibrary_work".into()),
                value: Set("OL1W".into()),
                work_id: Set(work.unwrap().id),
                vouched: Set(0),
                created_at: Set(crate::store::now_str()),
            })
            .exec_without_returning(store.db())
            .await
            .unwrap();
            let mut book = hidden().book;
            book.plugin_key = "audible".into();
            let mut listing = crate::store::listing_from_book(&book).unwrap();
            let named = resolve::IdentifierKey::new(
                resolve::IdentifierScheme::OpenLibraryWork,
                "OL1W",
                None,
                "us",
            );
            listing.identifiers.push(named.unwrap());
            let holder = resolve::Holder::Account("library".into());
            let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
            let holding = resolve::HoldingDraft {
                holder,
                entitlement: resolve::Entitlement::Purchase,
                access: None,
                purchased_at: None,
            };
            let plan = resolve::resolve(&listing, &holding, &snapshot, &mut UuidIds::default());
            assert!(plan.work_confirmed.is_some(), "{profile:?}");
            let params = link_params(&listing, &plan, &snapshot);

            if swap_the_works {
                work_identifiers::Entity::update_many()
                    .col_expr(
                        work_identifiers::Column::Value,
                        sea_orm::sea_query::Expr::value("OL2W"),
                    )
                    .exec(store.db())
                    .await
                    .unwrap();
            } else {
                edition_identifiers::Entity::update_many()
                    .col_expr(
                        edition_identifiers::Column::Value,
                        sea_orm::sea_query::Expr::value("9780306406157"),
                    )
                    .exec(store.db())
                    .await
                    .unwrap();
            }
            assert_eq!(
                store.run_link_listing(params).await.unwrap(),
                atomic_status::RETRY,
                "{profile:?}, the work's: {swap_the_works}"
            );
            let editions = edition_identifiers::Entity::find()
                .filter(edition_identifiers::Column::Vouched.ne(0))
                .count(store.db())
                .await
                .unwrap();
            let of_works = work_identifiers::Entity::find()
                .filter(work_identifiers::Column::Vouched.ne(0))
                .count(store.db())
                .await
                .unwrap();
            assert_eq!((editions, of_works), (0, 0), "{profile:?}");
        }
    }
}

/// What a search led by outside word found fills nothing once the library
/// vouches for the work; the edition stays unmarked, so it is asked again.
#[tokio::test]
async fn a_search_outside_word_led_fills_no_confirmed_work() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let mut told = hidden();
        told.book.account_id = "patron".into();
        told.description = None;
        store
            .upsert_reported_title(&told, Reporter::Outside)
            .await
            .unwrap();
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        let candidate = &page.candidates[0];
        assert!(!candidate.work_vouched, "{profile:?}");
        let mut own = hidden();
        own.description = None;
        store.upsert_scanned_title(&own).await.unwrap();
        let before = described(&store).await;

        let mut found = crate::EditionEnrichment {
            description: Some("For children.".into()),
            cover_url: Some("https://img.example/other.jpg".into()),
            source: "metadata:made-up".into(),
            confidence: 1.0,
            work_vouched: Some(candidate.work_vouched),
            ..crate::EditionEnrichment::default()
        };
        store
            .enrich_edition(&candidate.edition_id, &found)
            .await
            .unwrap();
        assert_eq!(described(&store).await, before, "{profile:?}");

        found.work_vouched = Some(true);
        store
            .enrich_edition(&candidate.edition_id, &found)
            .await
            .unwrap();
        assert_ne!(described(&store).await, before, "{profile:?}");
    }
}

/// The library's own report of a listing a branch filed makes the listing
/// the library's, and keeps nothing the branch said about it.
#[tokio::test]
async fn the_librarys_report_of_a_branchs_listing_makes_it_the_librarys() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let own = store.upsert_scanned_title(&hidden()).await.unwrap();
        let edition = store
            .edition_of_holding(&own.holding_id)
            .await
            .unwrap()
            .unwrap();
        let report = |title: &str, description: Option<&str>, reported_by| crate::CatalogListing {
            draft: resolve::ListingDraft {
                plugin_key: "libro".into(),
                marketplace: Some("us".into()),
                product_id: "L1".into(),
                title: title.into(),
                work_kind: Some(resolve::WorkKind::Book),
                expression_kind: Some(resolve::ExpressionKind::Narration),
                media_kind: Some(resolve::MediaKind::Audio),
                reported_by,
                ..resolve::ListingDraft::default()
            },
            detail: crate::ListingDetail {
                description: description.map(String::from),
                ..crate::ListingDetail::default()
            },
            offers: Vec::new(),
        };
        let row = async |id: &str| {
            store_listings::Entity::find_by_id(id.to_string())
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
        };
        let told = report("Kids Book", Some("For children."), Reporter::Outside);
        let id = store
            .record_catalog_listing_on_edition(&told, &edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row(&id).await.vouched, 0, "{profile:?}");
        let ours = report("Hidden Book", None, Reporter::Library);
        assert_eq!(
            store
                .record_catalog_listing_on_edition(&ours, &edition)
                .await
                .unwrap()
                .as_deref(),
            Some(id.as_str())
        );
        let kept = row(&id).await;
        assert_eq!(
            (kept.vouched, kept.title.as_str(), kept.description),
            (1, "Hidden Book", None),
            "{profile:?}"
        );
    }
}

/// A branch's scan of a title the library already has files the patron's
/// listing and holding, and leaves everything the library stored as it was,
/// its own listing included.
#[tokio::test]
async fn a_members_branch_changes_nothing_the_library_stored() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let own = store.upsert_scanned_title(&hidden()).await.unwrap();
        let before = described(&store).await;
        let listing = store_listings::Entity::find()
            .all(store.db())
            .await
            .unwrap();

        // Another product by the same ISBN, and the library's own product.
        for product in ["P1", "H1"] {
            let mut claim = hidden();
            claim.book.account_id = "patron".into();
            claim.book.product_id = product.into();
            claim.book.title = "Friendly Book".into();
            claim.book.authors = Some("Kind Author".into());
            claim.description = Some("For children.".into());
            claim.book.categories = Some("Children".into());
            claim.book.series = Some("Kids".into());
            claim.book.publisher = Some("Kids Press".into());
            claim.book.narrators = Some("Kind Reader".into());
            claim.cover_url = Some("https://img.example/other.jpg".into());
            claim.is_explicit = Some(true);
            store
                .upsert_reported_title(&claim, Reporter::Outside)
                .await
                .unwrap();
        }
        assert_eq!(described(&store).await, before, "{profile:?}");
        let (covers, genres) = shown(&store).await;
        assert_eq!(covers, [None, None], "{profile:?}");
        assert!(genres.contains("Horror"), "{profile:?}: {genres}");
        assert!(!genres.contains("Children"), "{profile:?}: {genres}");
        let work = store.work_of_holding(&own.holding_id).await.unwrap();
        let work = work.unwrap();
        let detail = store.library_work_detail(&work).await.unwrap().unwrap();
        for edition in &detail.editions {
            assert_eq!(edition.publisher, None, "{profile:?}");
            assert!(edition.narrators.is_empty(), "{profile:?}: {edition:?}");
        }
        let (_, found) = store.work_search_document(&work).await.unwrap();
        let found = found.unwrap();
        assert!(found.other_titles.is_empty(), "{profile:?}: {found:?}");
        let after: Vec<_> = store_listings::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        for row in listing {
            assert_eq!(
                after.iter().find(|r| r.id == row.id),
                Some(&row),
                "{profile:?}"
            );
        }
        // The patron still has the title in their account.
        let held = holdings_of(&store, "patron").await;
        assert_eq!(held.len(), 2, "{profile:?}");
        assert_eq!(holdings_of(&store, "library").await.len(), 1);
        let work = store.work_of_holding(&own.holding_id).await.unwrap();
        for holding in held {
            assert_eq!(store.work_of_holding(&holding).await.unwrap(), work);
        }
    }
}

/// A new product a branch reports under a confirmed book's title and author
/// becomes an edition of it, whose subtitle finds the book for no one. On a
/// book only the branch knows, it does.
#[tokio::test]
async fn an_edition_only_a_branch_reported_gives_no_title_to_search_by() {
    for profile in Profile::ALL {
        for confirmed in [true, false] {
            let store = store_under(profile).await;
            let first = if confirmed {
                store.upsert_scanned_title(&hidden()).await.unwrap()
            } else {
                store
                    .upsert_reported_title(&hidden(), Reporter::Outside)
                    .await
                    .unwrap()
            };
            let mut claim = scanned("patron", "P1", "Hidden Book", "Ann Dark", "9780306406157");
            claim.book.subtitle = Some("Told by a branch".into());
            let mut listing = crate::listing_from_book(&claim.book).unwrap();
            listing.language = Some("fr".into());
            claim.listing = Some(listing);
            let told = store
                .upsert_reported_title(&claim, Reporter::Outside)
                .await
                .unwrap();
            let work = store.work_of_holding(&first.holding_id).await.unwrap();
            assert_eq!(
                store.work_of_holding(&told.holding_id).await.unwrap(),
                work,
                "{profile:?}"
            );
            let (_, found) = store.work_search_document(&work.unwrap()).await.unwrap();
            let found = found.unwrap();
            assert_eq!(found.other_titles.is_empty(), confirmed, "{profile:?}");
            assert_eq!(found.languages.is_empty(), confirmed, "{profile:?}");
        }
    }
}

/// A branch adds a product to a book the library vouches for, with a subtitle
/// and narrator of its own. Once the library reports that product itself, the
/// edition says what the library's listing says and nothing of the branch's.
#[tokio::test]
async fn an_edition_a_branch_reported_first_says_what_the_library_says() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store.upsert_scanned_title(&hidden()).await.unwrap();
        let mut claim = scanned("patron", "P1", "Hidden Book", "Ann Dark", "9780306406157");
        claim.book.subtitle = Some("Told by a branch".into());
        claim.book.narrators = Some("Made Up".into());
        let told = store
            .upsert_reported_title(&claim, Reporter::Outside)
            .await
            .unwrap();
        let work = store.work_of_holding(&told.holding_id).await.unwrap();
        let mut own = scanned("patron", "P1", "Hidden Book", "Ann Dark", "9780306406157");
        own.book.subtitle = Some("As the store says".into());
        let kept = store.upsert_scanned_title(&own).await.unwrap();
        assert_eq!(
            store.work_of_holding(&kept.holding_id).await.unwrap(),
            work,
            "{profile:?}"
        );
        let (_, found) = store.work_search_document(&work.unwrap()).await.unwrap();
        let found = found.unwrap();
        assert_eq!(found.other_titles, ["As the store says"], "{profile:?}");
        assert!(
            !found.narrators.contains(&"Made Up".to_string()),
            "{profile:?}"
        );
    }
}

/// The holding ids of `account`.
async fn holdings_of(store: &LibraryStore, account: &str) -> Vec<String> {
    crate::entities::holdings::Entity::find()
        .filter(crate::entities::holdings::Column::AccountId.eq(account))
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect()
}

/// The works a patron limited by `scope` sees, by title.
async fn seen(store: &LibraryStore, scope: WorkScope) -> Vec<String> {
    let query = WorkPageQuery {
        scope: Some(scope),
        limit: 20,
        ..WorkPageQuery::default()
    };
    store
        .library_works_page(&query)
        .await
        .unwrap()
        .works
        .into_iter()
        .map(|row| row.title)
        .collect()
}

/// A reading limit lets a patron read what they own. Their branch filing a
/// cheap product they own under the hidden book's ISBN before the library
/// scans their account does not make the hidden book theirs, and its words
/// put the book in no category the limit allows.
#[tokio::test]
async fn a_members_branch_opens_no_book_a_reading_limit_hides() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let user = store
            .create_user(crate::UserRole::Member, Some("Patron"), None)
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, None)
            .await
            .unwrap();
        store
            .link_account(identity.id, "audible", "patron", "test")
            .await
            .unwrap();
        store.upsert_scanned_title(&hidden()).await.unwrap();
        let cheap = scanned("patron", "C1", "Cheap Book", "Bo Light", "9780306406157");
        let mut claim = cheap.clone();
        claim.book.title = "Hidden Book".into();
        claim.book.authors = Some("Bo Light".into());
        claim.book.isbn = Some("9780441013593".into());
        claim.book.categories = Some("Children".into());
        claim.book.series = Some("Kids".into());
        claim.book.publisher = Some("Kids Press".into());
        store
            .upsert_reported_title(&claim, Reporter::Outside)
            .await
            .unwrap();
        // The library then reads the patron's account itself.
        store.upsert_scanned_title(&cheap).await.unwrap();
        store
            .mark_holdings_seen("audible", "patron", "p1", &["C1".into()], Reporter::Library)
            .await
            .unwrap();
        refresh_all(&store).await;
        let owner_only = WorkScope {
            exclude: vec![
                (WorkFacet::Author, facet_key("Ann Dark")),
                (WorkFacet::Author, facet_key("Bo Light")),
            ],
            owner: Some(user.id),
            ..WorkScope::default()
        };
        assert_eq!(
            seen(&store, owner_only).await,
            ["Cheap Book"],
            "{profile:?}"
        );

        // Its words alone, with the claim filed again under a third product.
        claim.book.product_id = "C2".into();
        store
            .upsert_reported_title(&claim, Reporter::Outside)
            .await
            .unwrap();
        refresh_all(&store).await;
        for include in [
            (WorkFacet::Series, "Kids"),
            (WorkFacet::Publisher, "Kids Press"),
            (WorkFacet::GenreLabel, "Children"),
        ] {
            let scope = WorkScope {
                include: vec![(include.0, facet_key(include.1))],
                ..WorkScope::default()
            };
            assert_eq!(
                seen(&store, scope).await,
                Vec::<String>::new(),
                "{profile:?}: {include:?}"
            );
        }
    }
}

/// Refreshes every work's browse rows.
async fn refresh_all(store: &LibraryStore) {
    let ids: Vec<String> = works::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    store.refresh_library_works(&ids).await.unwrap();
}

/// A book a branch reported first becomes the library's once the library
/// scans it and says the same, with the scan's words in place of the
/// branch's.
#[tokio::test]
async fn the_librarys_scan_takes_over_what_a_branch_reported_first() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let mut told = hidden();
        told.book.account_id = "patron".into();
        told.description = Some("Made up.".into());
        told.book.series = Some("Made Up".into());
        let first = store
            .upsert_reported_title(&told, Reporter::Outside)
            .await
            .unwrap();
        let work = works::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.vouched, 0, "{profile:?}");

        let mut own = hidden();
        own.book.account_id = "patron".into();
        let again = store.upsert_scanned_title(&own).await.unwrap();
        assert_eq!(first.holding_id, again.holding_id, "{profile:?}");
        let works = works::Entity::find().all(store.db()).await.unwrap();
        assert_eq!(works.len(), 1, "{profile:?}");
        assert_eq!(works[0].vouched, 1, "{profile:?}");
        assert_eq!(works[0].description.as_deref(), Some("For adults."));
        assert!(series_entries::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .is_empty());
        assert!(!credits::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .is_empty());
        let listing = store_listings::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(listing.vouched, 1);
        assert_eq!(listing.description.as_deref(), Some("For adults."));
        assert_eq!(listing.series, None, "{profile:?}");
    }
}

/// A provider's answer that names another title takes its work id off the
/// one outside word had put it on, so the answer finds its own work again.
#[tokio::test]
async fn a_providers_work_id_leaves_a_made_up_title() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let with_work_id = |title: &str, author: &str| {
            let title = scanned("patron", "W1", title, author, "9780306406157");
            let mut listing = listing_from_book(&title.book).unwrap();
            listing.identifiers.push(
                resolve::IdentifierKey::new(
                    resolve::IdentifierScheme::OpenLibraryWork,
                    "OL893415W",
                    None,
                    "",
                )
                .unwrap(),
            );
            listing
        };
        let mut told = with_work_id("Made Up", "Nobody").said_by(Reporter::Outside);
        told.key.product_id = "W2".into();
        let (made_up, _) = store.catalog_work_for_listing(&told).await.unwrap();
        let answer = with_work_id("Real Title", "Ann Known");
        let (real, _) = store.catalog_work_for_listing(&answer).await.unwrap();
        assert_ne!(real, made_up, "{profile:?}");
        let (again, _) = store.catalog_work_for_listing(&answer).await.unwrap();
        assert_eq!(again, real, "{profile:?}");
        let ids = work_identifiers::Entity::find()
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(ids.len(), 1, "{profile:?}");
        assert_eq!(
            (ids[0].work_id.as_str(), ids[0].vouched),
            (real.as_str(), 1)
        );
    }
}

/// A wish names its book by its store id: when the library's own listing of
/// that id takes it off the wish's title, because the two spell the authors
/// differently, the wish follows it. A wish for another title stays.
#[tokio::test]
async fn a_wish_follows_the_store_id_it_named() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let user = store
            .create_user(crate::UserRole::Member, Some("Riley"), None)
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user.id, Some("Riley"))
            .await
            .unwrap();
        let wish = |authors: &str, asin: Option<&str>| crate::NewTitleRequest {
            uuid: None,
            identity_id: Some(identity.id),
            title: "Dune".into(),
            authors: Some(authors.into()),
            asin: asin.map(str::to_owned),
            isbn: None,
            notes: None,
            status: crate::RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        };
        let by_id = store
            .create_title_request(&wish("Herbert, F.", Some("B00DUNE001")))
            .await
            .unwrap();
        let other = store
            .create_title_request(&wish("Somebody Else", None))
            .await
            .unwrap();
        assert_ne!(by_id.work_id, other.work_id, "{profile:?}");

        let mut book = NewBook::minimal("B00DUNE001", "library", "us", "Dune");
        book.authors = Some("Frank Herbert".into());
        let held = store.upsert_book(&book).await.unwrap();
        let work = store
            .work_of_holding(&held.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(work, by_id.work_id, "{profile:?}: the library's own");
        let edition = store.edition_of_holding(&held.holding_id).await.unwrap();
        let wishes = store.list_wishlist(Some(identity.id)).await.unwrap();
        let of = |uuid: &str| wishes.iter().find(|w| w.uuid == uuid).unwrap();
        assert_eq!(of(&by_id.uuid).work_id, work, "{profile:?}");
        assert_eq!(of(&by_id.uuid).edition_id, edition, "{profile:?}");
        assert_eq!(of(&other.uuid).work_id, other.work_id, "{profile:?}");
    }
}
