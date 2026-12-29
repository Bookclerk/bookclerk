//! Taste row tests against a store under the kit, each under every
//! database profile.

use bookclerk_resolve as resolve;
use sea_orm::EntityTrait;

use super::TASTE_ROWS_LAYOUT_KEY;
use crate::entities::{taste_work_row_parts, taste_work_rows};
use crate::store::holdings::HoldingSelection;
use crate::store::{LibraryStore, NewBook};
use crate::store_support::batch;
use crate::store_support::LiveTopic;
use crate::test_support::{uncapped, Profile};

/// A store under the kit with `profile`'s capability advertisement,
/// holding the two test accounts.
async fn store_under(profile: Profile) -> LibraryStore {
    with_accounts(
        crate::test_support::sqlite::memory(profile)
            .await
            .into_store(),
    )
    .await
}

/// `store` with the two test accounts added.
async fn with_accounts(store: LibraryStore) -> LibraryStore {
    for account in ["acct-1", "acct-2"] {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
    }
    store
}

/// Scans `book` and returns its work id.
async fn scan(store: &LibraryStore, book: &NewBook) -> String {
    let saved = store.upsert_book(book).await.unwrap();
    store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .expect("a scanned title has a work")
}

/// A book of `account` with an author and a genre.
fn book(asin: &str, account: &str, title: &str) -> NewBook {
    let mut book = NewBook::minimal(asin, account, "us", title);
    book.authors = Some("Ann Author".into());
    book.categories = Some("Science Fiction".into());
    book
}

/// The `*held` counter as it stands.
async fn held(store: &LibraryStore) -> i64 {
    let reply = store
        .execute_host_batch(batch::request(
            "test-held-counter",
            vec![batch::query(
                "SELECT revision FROM discover_input_revisions WHERE fence_key = ?",
                vec![batch::text("*held")],
                1,
            )],
        ))
        .await
        .unwrap();
    match reply.statements[0]
        .rows
        .first()
        .and_then(|r| r.values.first())
    {
        Some(bookclerk_plugin_abi::DbValue::Int64(revision)) => *revision,
        _ => 0,
    }
}

/// Every stored row, read past the profile's result limits.
async fn rows(store: &LibraryStore) -> Vec<taste_work_rows::Model> {
    uncapped(taste_work_rows::Entity::find().all(store.db()))
        .await
        .unwrap()
}

/// Every stored later piece, read past the profile's result limits.
async fn pieces(store: &LibraryStore) -> Vec<taste_work_row_parts::Model> {
    uncapped(taste_work_row_parts::Entity::find().all(store.db()))
        .await
        .unwrap()
}

/// The rows hold what the full read of the library holds, and once their
/// build is recorded the titles are read from them.
#[tokio::test]
async fn the_rows_hold_what_the_library_read_holds_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        let hobbit = scan(&store, &book("B001", "acct-1", "The Hobbit")).await;
        let again = scan(&store, &book("B001", "acct-2", "The Hobbit")).await;
        assert_eq!(hobbit, again, "{name}");
        let mut series = book("B002", "acct-1", "Dune");
        series.series = Some("Dune".into());
        series.series_index = Some("1".into());
        series.narrators = Some("Nat Narrator".into());
        let dune = scan(&store, &series).await;
        let changed = store
            .refresh_taste_work_rows(&[hobbit.clone(), dune.clone()])
            .await
            .unwrap();
        assert_eq!(changed, 2, "{name}");

        let from_model = store.read_taste_titles().await.unwrap();
        assert_eq!(from_model.len(), 2, "{name}");
        let stored = store.read_taste_rows().await.unwrap();
        assert!(stored.wrong.is_empty(), "{name}: {:?}", stored.wrong);
        assert_eq!(stored.titles, from_model, "{name}");
        let both = from_model
            .iter()
            .find(|title| title.work_id == hobbit)
            .unwrap();
        assert_eq!(both.holders.len(), 2, "{name}");
        // One work's titles are the library's titles for that work.
        assert_eq!(
            store
                .taste_titles_of(std::slice::from_ref(&dune))
                .await
                .unwrap(),
            from_model
                .iter()
                .filter(|title| title.work_id == dune)
                .cloned()
                .collect::<Vec<_>>(),
            "{name}"
        );

        // Until a build is recorded the titles come from the model.
        assert!(!store.taste_rows_built().await.unwrap(), "{name}");
        assert_eq!(store.taste_titles().await.unwrap(), from_model, "{name}");
        store.finish_library_index_build().await.unwrap();
        assert!(store.taste_rows_built().await.unwrap(), "{name}");
        assert!(store.library_index_built().await.unwrap(), "{name}");
        assert_eq!(store.taste_titles().await.unwrap(), from_model, "{name}");
    }
}

/// The held counter moves when a held title is added, changed or removed,
/// and stands still when a refresh derives the same title again.
#[tokio::test]
async fn the_held_counter_moves_only_with_a_title_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        let work = scan(&store, &book("B010", "acct-1", "Anathem")).await;
        let ids = [work.clone()];
        let start = held(&store).await;
        assert_eq!(store.refresh_taste_work_rows(&ids).await.unwrap(), 1);
        assert_eq!(held(&store).await, start + 1, "{name}: a book added");

        // The same title again: the stamp moves, the counter does not.
        let stamp = rows(&store).await[0].refreshed_at.clone();
        assert_eq!(store.refresh_taste_work_rows(&ids).await.unwrap(), 0);
        assert_eq!(held(&store).await, start + 1, "{name}: nothing changed");
        assert!(rows(&store).await[0].refreshed_at > stamp, "{name}");

        // Another account holds it: who holds a work is part of its title,
        // and the scan of a title with a held row refreshes that row.
        scan(&store, &book("B010", "acct-2", "Anathem")).await;
        assert_eq!(held(&store).await, start + 2, "{name}: a second holder");
        assert_eq!(store.refresh_taste_work_rows(&ids).await.unwrap(), 0);
        assert_eq!(held(&store).await, start + 2, "{name}: refreshed already");

        // Nobody holds it any more: the row stays as the fence, empty.
        for account in ["acct-1", "acct-2"] {
            store
                .remove_account_holdings("audible", account, HoldingSelection::All)
                .await
                .unwrap();
        }
        assert_eq!(store.refresh_taste_work_rows(&ids).await.unwrap(), 1);
        assert_eq!(held(&store).await, start + 3, "{name}: the book removed");
        let left = rows(&store).await;
        assert_eq!(left.len(), 1, "{name}");
        assert_eq!(
            (left[0].held, left[0].parts, left[0].body.as_str()),
            (0, 0, ""),
            "{name}"
        );
        assert!(store.read_taste_rows().await.unwrap().titles.is_empty());
        assert_eq!(store.refresh_taste_work_rows(&ids).await.unwrap(), 0);
        assert_eq!(held(&store).await, start + 3, "{name}: still unheld");

        // A work nobody ever held keeps a fence row and moves nothing; an
        // id with no work writes nothing.
        assert_eq!(
            store
                .refresh_taste_work_rows(&["no-such-work".to_string()])
                .await
                .unwrap(),
            0
        );
        assert_eq!(rows(&store).await.len(), 1, "{name}");
    }
}

/// A title wider than one piece is stored in pieces, read back whole, and
/// its pieces go when a narrower title replaces it.
///
/// A title fits one piece of every adapter the host accepts, so the piece
/// path also runs under 1 KiB cells, which no adapter may advertise.
#[tokio::test]
async fn a_wide_title_is_stored_in_pieces_under_every_profile() {
    let mut narrow = bookclerk_plugin_abi::DbCapabilities::host_minimum();
    narrow.max_cell_bytes = 1_024;
    let mut kits = Vec::new();
    for profile in Profile::ALL {
        kits.push((
            profile.name(),
            crate::test_support::sqlite::memory(profile).await,
            false,
        ));
    }
    kits.push((
        "narrow cells",
        crate::test_support::sqlite::memory_with(narrow).await,
        true,
    ));
    for (name, kit, must_split) in kits {
        let store = with_accounts(kit.into_store()).await;
        let width = store.taste_row_piece_bytes();
        // An ordinary title is wider than a piece under narrow cells; a
        // store whose piece holds it keeps it in one.
        let mut wide = book(
            "B020",
            "acct-1",
            "A Title Long Enough To Need More Than One Piece Where Pieces Are Small",
        );
        wide.narrators = Some("Nora Narrator, Ned Narrator".into());
        wide.series = Some("The Wide Books".into());
        let work = scan(&store, &wide).await;
        let ids = [work.clone()];
        store.refresh_taste_work_rows(&ids).await.unwrap();
        let from_model = store.read_taste_titles().await.unwrap();
        assert_eq!(from_model.len(), 1, "{name}");
        let body = serde_json::to_string(&from_model[0]).unwrap();
        let expected = body.len().div_ceil(width);
        let head = rows(&store).await.remove(0);
        assert_eq!(
            usize::try_from(head.parts).unwrap(),
            expected,
            "{name}: {} bytes in pieces of {width}",
            body.len()
        );
        assert_eq!(pieces(&store).await.len(), expected - 1, "{name}");
        if must_split {
            assert!(expected > 1, "{name}: {} bytes fit {width}", body.len());
        }
        let stored = store.read_taste_rows().await.unwrap();
        assert!(stored.wrong.is_empty(), "{name}");
        assert_eq!(stored.titles, from_model, "{name}");

        // The same wide title again is written whole again and counts as
        // no change.
        let before = held(&store).await;
        assert_eq!(store.refresh_taste_work_rows(&ids).await.unwrap(), 0);
        assert_eq!(held(&store).await, before, "{name}");
        assert_eq!(
            store.read_taste_rows().await.unwrap().titles,
            from_model,
            "{name}"
        );

        // A piece lost: the row no longer matches its checksum.
        if expected > 1 {
            store
                .execute_host_batch(batch::request(
                    "test-lose-piece",
                    vec![batch::exec(
                        "DELETE FROM taste_work_row_parts WHERE work_id = ? AND seq = 1",
                        vec![batch::text(&work)],
                    )],
                ))
                .await
                .unwrap();
            let torn = store.read_taste_rows().await.unwrap();
            assert_eq!(torn.wrong, ids, "{name}");
            assert!(torn.titles.is_empty(), "{name}");
        }
    }
}

/// A row that does not match its checksum makes the read go to the
/// library's model, and is refreshed so the next read finds it right.
#[tokio::test]
async fn a_row_failing_its_checksum_is_read_from_the_library_and_repaired() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        let work = scan(&store, &book("B030", "acct-1", "Blindsight")).await;
        let other = scan(&store, &book("B031", "acct-1", "Echopraxia")).await;
        store
            .refresh_taste_work_rows(&[work.clone(), other])
            .await
            .unwrap();
        store.finish_library_index_build().await.unwrap();
        let right = store.read_taste_titles().await.unwrap();
        store
            .execute_host_batch(batch::request(
                "test-corrupt-row",
                vec![batch::exec(
                    "UPDATE taste_work_rows SET body = ? WHERE work_id = ?",
                    vec![batch::text("{\"work_id\":\"x\"}"), batch::text(&work)],
                )],
            ))
            .await
            .unwrap();
        let read = store.read_taste_rows().await.unwrap();
        assert_eq!(read.wrong, std::slice::from_ref(&work), "{name}");
        assert_eq!(read.titles.len(), 1, "{name}");
        assert_eq!(store.taste_titles().await.unwrap(), right, "{name}");
        let repaired = store.read_taste_rows().await.unwrap();
        assert!(repaired.wrong.is_empty(), "{name}");
        assert_eq!(repaired.titles, right, "{name}");
    }
}

/// A refresh that started before the row was last written does not
/// replace it.
#[tokio::test]
async fn a_row_stamped_later_is_not_replaced_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        let work = scan(&store, &book("B040", "acct-1", "Embassytown")).await;
        let ids = [work.clone()];
        store.refresh_taste_work_rows(&ids).await.unwrap();
        // A later refresh found nobody holding it.
        store
            .execute_host_batch(batch::request(
                "test-later-row",
                vec![batch::exec(
                    "UPDATE taste_work_rows SET held = 0, digest = '', parts = 0, body = '', \
                     refreshed_at = ? WHERE work_id = ?",
                    vec![
                        batch::text("9999-01-01T00:00:00.000000Z"),
                        batch::text(&work),
                    ],
                )],
            ))
            .await
            .unwrap();
        store.refresh_taste_work_rows(&ids).await.unwrap();
        let row = rows(&store).await.remove(0);
        assert_eq!(row.held, 0, "{name}");
        assert_eq!(row.refreshed_at, "9999-01-01T00:00:00.000000Z", "{name}");
    }
}

/// The fence reads the `library` topic until the rows have a build, then
/// the held counter, which a page index write alone does not move.
#[tokio::test]
async fn the_fence_follows_the_held_counter_once_the_rows_are_built() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        let work = scan(&store, &book("B050", "acct-1", "Excession")).await;
        let unbuilt = store.taste_input_fence_of("").await.unwrap();
        assert!(!unbuilt.held_rows_built(), "{name}");
        store.bump_live_topic(LiveTopic::Library).await.unwrap();
        let moved = store.taste_input_fence_of("").await.unwrap();
        assert_ne!(moved.library, unbuilt.library, "{name}: the topic counts");

        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        store.finish_library_index_build().await.unwrap();
        let built = store.taste_input_fence_of("").await.unwrap();
        assert!(built.held_rows_built(), "{name}");
        assert_eq!(built.library, held(&store).await, "{name}");
        // The page index is written again and its topic moves; nothing a
        // taste reads changed.
        store.bump_live_topic(LiveTopic::Library).await.unwrap();
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(
            store.taste_input_fence_of("").await.unwrap(),
            built,
            "{name}"
        );
        // A book added moves it.
        let added = scan(&store, &book("B051", "acct-1", "Matter")).await;
        store.refresh_library_works(&[added]).await.unwrap();
        let after = store.taste_input_fence_of("").await.unwrap();
        assert_eq!(after.library, built.library + 1, "{name}");
        assert_eq!(store.taste_titles().await.unwrap().len(), 2, "{name}");

        // A build of another layout does not count.
        store
            .execute_host_batch(batch::request(
                "test-old-layout",
                vec![batch::exec(
                    "UPDATE discover_input_revisions SET revision = ? WHERE fence_key = ?",
                    vec![batch::int(0), batch::text(TASTE_ROWS_LAYOUT_KEY)],
                )],
            ))
            .await
            .unwrap();
        assert!(!store.taste_rows_built().await.unwrap(), "{name}");
        assert!(!store.library_index_built().await.unwrap(), "{name}");
    }
}

/// The index rebuild fills the rows of every held work, and a finished
/// one records their build.
#[tokio::test]
async fn a_rebuild_fills_the_rows_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        scan(&store, &book("B060", "acct-1", "Ancillary Justice")).await;
        scan(&store, &book("B061", "acct-2", "Ancillary Sword")).await;
        let mut after = None;
        while let Some(last) = store
            .rebuild_library_index_page(after.as_deref())
            .await
            .unwrap()
        {
            after = Some(last);
        }
        store.finish_library_index_build().await.unwrap();
        let from_model = store.read_taste_titles().await.unwrap();
        assert_eq!(from_model.len(), 2, "{name}");
        assert_eq!(
            store.read_taste_rows().await.unwrap().titles,
            from_model,
            "{name}"
        );
        assert_eq!(store.taste_titles().await.unwrap(), from_model, "{name}");
    }
}

/// The stored title of `work`, read from the rows.
async fn stored_title(store: &LibraryStore, work: &str) -> crate::models::TasteTitle {
    let read = store.read_taste_rows().await.unwrap();
    assert!(read.wrong.is_empty());
    read.titles
        .into_iter()
        .find(|title| title.work_id == work)
        .expect("the work has a row")
}

/// A rescan that only corrects a held listing's categories announces no
/// library event, so the write itself brings the work's row up to date
/// and moves the held counter.
#[tokio::test]
async fn a_rescan_that_only_recategorises_refreshes_the_row() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let first = book("B00CAT0001", "acct-1", "Recategorised");
        let work = scan(&store, &first).await;
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(
            stored_title(&store, &work).await.categories.as_deref(),
            Some("Science Fiction"),
            "{profile:?}"
        );
        let before = held(&store).await;

        let mut corrected = first.clone();
        corrected.categories = Some("Fantasy".into());
        store.upsert_book(&corrected).await.unwrap();

        assert_eq!(
            stored_title(&store, &work).await.categories.as_deref(),
            Some("Fantasy"),
            "{profile:?}"
        );
        assert!(held(&store).await > before, "{profile:?}");

        // The same scan again changes nothing a taste reads.
        let settled = held(&store).await;
        store.upsert_book(&corrected).await.unwrap();
        assert_eq!(held(&store).await, settled, "{profile:?}");
    }
}

/// Store text filled on a held listing after it was resolved (its
/// subtitle here) reaches the work's row with the write.
#[tokio::test]
async fn store_text_filled_later_refreshes_the_row() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let work = scan(&store, &book("B00TXT0001", "acct-1", "Subtitled")).await;
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(stored_title(&store, &work).await.subtitle, None);
        let before = held(&store).await;

        let key = bookclerk_resolve::ListingKey {
            plugin_key: "audible".into(),
            marketplace: "us".into(),
            product_id: "B00TXT0001".into(),
        };
        let text = crate::ListingDetail {
            subtitle: Some("A Later Subtitle".into()),
            ..crate::ListingDetail::default()
        };
        assert_eq!(store.record_store_text(&[(key, text)]).await.unwrap(), 1);

        assert_eq!(
            stored_title(&store, &work).await.subtitle.as_deref(),
            Some("A Later Subtitle"),
            "{profile:?}"
        );
        assert!(held(&store).await > before, "{profile:?}");
    }
}

/// An enrichment that fills only subjects, with no cover to write,
/// still brings the work's stored row up to date.
#[tokio::test]
async fn a_metadata_only_enrichment_refreshes_the_row() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let work = scan(&store, &book("B00ENR0001", "acct-1", "Enriched")).await;
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        let title = stored_title(&store, &work).await;
        assert_eq!(title.subjects, None, "{profile:?}");
        assert_eq!(title.cover_url, None, "{profile:?}");
        let before = held(&store).await;

        store
            .enrich_edition(
                &title.edition_id,
                &crate::store::EditionEnrichment {
                    subjects: Some("Space Opera".into()),
                    source: "test".into(),
                    confidence: 1.0,
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(
            stored_title(&store, &work).await.subjects.as_deref(),
            Some("Space Opera"),
            "{profile:?}"
        );
        assert!(held(&store).await > before, "{profile:?}");
    }
}

/// A cover filled later for a held podcast episode refreshes the row
/// stored under the episode's own work, not only its show's.
#[tokio::test]
async fn a_cover_filled_later_refreshes_an_episodes_own_row() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let mut show = NewBook::minimal("B0SHOW0001", "acct-1", "us", "Show");
        show.content_kind = "podcast".into();
        let show_work = scan(&store, &show).await;
        let mut episode = NewBook::minimal("B0EPIS0001", "acct-1", "us", "Episode 1");
        episode.content_kind = "episode".into();
        episode.series_asin = Some("B0SHOW0001".into());
        let work = scan(&store, &episode).await;
        assert_ne!(work, show_work, "{profile:?}");
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(stored_title(&store, &work).await.cover_url, None);
        let before = held(&store).await;

        let key = bookclerk_resolve::ListingKey {
            plugin_key: "audible".into(),
            marketplace: "us".into(),
            product_id: "B0EPIS0001".into(),
        };
        let text = crate::ListingDetail {
            cover_url: Some("https://covers.example/episode.jpg".into()),
            ..crate::ListingDetail::default()
        };
        assert_eq!(store.record_store_text(&[(key, text)]).await.unwrap(), 1);

        assert_eq!(
            stored_title(&store, &work).await.cover_url.as_deref(),
            Some("https://covers.example/episode.jpg"),
            "{profile:?}"
        );
        assert!(held(&store).await > before, "{profile:?}");
    }
}

/// A series id learned for a held book, by a rescan or by a metadata
/// update of the one title, is store text no library event announces: the
/// write refreshes the book's row.
#[tokio::test]
async fn a_series_id_learned_for_one_title_refreshes_the_row() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let first = book("B00SER0001", "acct-1", "In A Series");
        let work = scan(&store, &first).await;
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(stored_title(&store, &work).await.series_store_id, None);
        let before = held(&store).await;

        let mut rescanned = first.clone();
        rescanned.series_asin = Some("B00SERIES1".into());
        store.upsert_book(&rescanned).await.unwrap();
        assert_eq!(
            stored_title(&store, &work).await.series_store_id.as_deref(),
            Some("B00SERIES1"),
            "{profile:?}"
        );
        let rescan = held(&store).await;
        assert!(rescan > before, "{profile:?}");

        let mut updated = rescanned.clone();
        updated.series_asin = Some("B00SERIES2".into());
        store
            .update_book_metadata(&updated, crate::Reporter::Library)
            .await
            .unwrap();
        assert_eq!(
            stored_title(&store, &work).await.series_store_id.as_deref(),
            Some("B00SERIES2"),
            "{profile:?}"
        );
        assert!(held(&store).await > rescan, "{profile:?}");
    }
}

/// A store under the kit holding `count` scanned books of `acct-1` with
/// their rows refreshed and the rows' build recorded, and those works.
async fn built_library(
    profile: Profile,
    count: usize,
) -> (crate::test_support::ProfileStore, Vec<String>) {
    let library = crate::test_support::sqlite::memory(profile).await;
    let store = library.store();
    for account in ["acct-1", "acct-2"] {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
    }
    let mut works = Vec::new();
    for n in 0..count {
        let title = format!("Shelf Book {n}");
        works.push(scan(store, &book(&format!("B9{n:05}"), "acct-1", &title)).await);
    }
    store.refresh_taste_work_rows(&works).await.unwrap();
    store.finish_library_index_build().await.unwrap();
    (library, works)
}

/// Once a process has read the rows, a book added, changed or removed
/// costs a build the rows that changed, whatever the library's size, and
/// the titles still read as the library's.
#[tokio::test]
async fn a_build_reads_only_the_rows_changed_since_its_last_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let mut costs = Vec::new();
        for count in [5usize, 40] {
            let (library, works) = built_library(profile, count).await;
            let store = library.store();
            // The first read of a process reads every row.
            assert_eq!(store.taste_titles().await.unwrap().len(), count, "{name}");

            // Nothing changed: the counter is read and no row.
            let before = library.read_tally();
            assert_eq!(store.taste_titles().await.unwrap().len(), count, "{name}");
            let idle = library.read_tally().since(&before);

            // A book added. Its row is asked for the way its event does.
            let added = scan(store, &book("B800001", "acct-1", "A New Arrival")).await;
            store
                .refresh_taste_work_rows(std::slice::from_ref(&added))
                .await
                .unwrap();
            let before = library.read_tally();
            let titles = store.taste_titles().await.unwrap();
            let one = library.read_tally().since(&before);
            assert_eq!(titles.len(), count + 1, "{name}");
            // The one row, and its later pieces where the profile cuts a
            // title into several.
            assert!(
                (1..=4).contains(&one.rows) && idle.rows == 0,
                "{name}: one new book among {count} cost {one:?}, an idle read {idle:?}"
            );
            assert_eq!(titles, store.read_taste_titles().await.unwrap(), "{name}");
            // Bytes follow the row's own width, which is not the library's.
            costs.push((idle.statements, idle.rows, one.statements, one.rows));

            // A title changed and another no longer held, between two
            // reads: both reach the kept titles, in work id order.
            let mut corrected = book("B800001", "acct-1", "A New Arrival");
            corrected.categories = Some("Fantasy".into());
            store.upsert_book(&corrected).await.unwrap();
            let elsewhere = scan(store, &book("B800002", "acct-2", "Held Elsewhere")).await;
            store
                .remove_account_holdings("audible", "acct-2", HoldingSelection::All)
                .await
                .unwrap();
            store
                .remove_account_holdings("audible", "acct-1", HoldingSelection::All)
                .await
                .unwrap();
            let again = scan(store, &book("B800001", "acct-2", "A New Arrival")).await;
            assert_eq!(again, added, "{name}");
            let mut all = works.clone();
            all.push(added.clone());
            all.push(elsewhere);
            store.refresh_taste_work_rows(&all).await.unwrap();
            let before = library.read_tally();
            let titles = store.taste_titles().await.unwrap();
            let changed = library.read_tally().since(&before);
            assert_eq!(titles, store.read_taste_titles().await.unwrap(), "{name}");
            assert_eq!(titles.len(), 1, "{name}");
            assert_eq!(titles[0].work_id, added, "{name}");
            // Every row changed, so every row was read: no fewer than one
            // each, no more than a new book's cost each.
            let every = u64::try_from(count + 2).unwrap();
            assert!(
                (every - 1..=every * one.rows).contains(&changed.rows),
                "{name}: {changed:?}"
            );
        }
        assert_eq!(costs[0], costs[1], "{name}: reads grew with the library");
    }
}

/// A changed row that fails its checksum is read from the library for
/// that work alone, and repaired.
#[tokio::test]
async fn a_changed_row_failing_its_checksum_is_read_for_that_work_alone() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (library, _) = built_library(profile, 6).await;
        let store = library.store();
        assert_eq!(store.taste_titles().await.unwrap().len(), 6, "{name}");
        let added = scan(store, &book("B810001", "acct-1", "Torn In Transit")).await;
        store
            .refresh_taste_work_rows(std::slice::from_ref(&added))
            .await
            .unwrap();
        store
            .execute_host_batch(batch::request(
                "test-corrupt-changed-row",
                vec![batch::exec(
                    "UPDATE taste_work_rows SET body = ? WHERE work_id = ?",
                    vec![batch::text("{\"work_id\":\"x\"}"), batch::text(&added)],
                )],
            ))
            .await
            .unwrap();
        let right = store.read_taste_titles().await.unwrap();
        assert_eq!(right.len(), 7, "{name}");
        assert_eq!(store.taste_titles().await.unwrap(), right, "{name}");
        let repaired = store.read_taste_rows().await.unwrap();
        assert!(repaired.wrong.is_empty(), "{name}");
        assert_eq!(repaired.titles, right, "{name}");
    }
}

/// A row is marked with the held counter's value when its held title
/// changes, and keeps its mark when a refresh derives the same title.
#[tokio::test]
async fn a_row_carries_the_counter_of_its_last_change_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        let work = scan(&store, &book("B820001", "acct-1", "Marked")).await;
        let other = scan(&store, &book("B820002", "acct-1", "Unmarked")).await;
        let ids = [work.clone(), other.clone()];
        store.refresh_taste_work_rows(&ids).await.unwrap();
        let at = held(&store).await;
        let marks = |rows: Vec<taste_work_rows::Model>| -> Vec<i64> {
            let mut rows = rows;
            rows.sort_by_key(|row| row.rev);
            rows.into_iter().map(|row| row.rev).collect()
        };
        // Two works changed in one refresh: one counter value each.
        assert_eq!(marks(rows(&store).await), [at - 1, at], "{name}");
        store.refresh_taste_work_rows(&ids).await.unwrap();
        assert_eq!(marks(rows(&store).await), [at - 1, at], "{name}");
        assert!(store
            .read_taste_rows_after(at)
            .await
            .unwrap()
            .titles
            .is_empty());

        store
            .remove_account_holdings("audible", "acct-1", HoldingSelection::All)
            .await
            .unwrap();
        store
            .refresh_taste_work_rows(std::slice::from_ref(&work))
            .await
            .unwrap();
        let after = store.read_taste_rows_after(at).await.unwrap();
        assert_eq!(after.gone, std::slice::from_ref(&work), "{name}");
        assert!(after.titles.is_empty() && after.wrong.is_empty(), "{name}");
        assert_eq!(held(&store).await, at + 1, "{name}");
    }
}

/// The works marked for a taste row refresh, in work id order.
async fn marked(store: &LibraryStore) -> Vec<String> {
    let mut works: Vec<String> =
        uncapped(crate::entities::taste_row_marks::Entity::find().all(store.db()))
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.work_id)
            .collect();
    works.sort();
    works
}

/// A minute from now: every mark written so far is older.
fn after_every_mark() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now() + chrono::Duration::minutes(1)
}

/// A refresh that fails after its write committed is done again by the
/// heartbeat's pass over the marks, with no other write to the work:
/// store text filled later, a rescan that only corrects the categories
/// (the link batch) and a metadata fill. A refresh that succeeds leaves
/// no mark.
#[tokio::test]
async fn a_refresh_that_fails_after_its_write_is_done_again_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        for account in ["acct-1", "acct-2"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
        }
        let first = book("B00MRK0001", "acct-1", "Marked");
        let work = scan(store, &first).await;
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert!(marked(store).await.is_empty(), "{name}");
        // Every refresh batch writes the work's row first.
        let fail_refresh = || {
            kit.aim_faults_at(Some("INSERT OR IGNORE INTO taste_work_rows"));
            kit.lock_next_requests(1);
        };

        // Store text filled later.
        let key = bookclerk_resolve::ListingKey {
            plugin_key: "audible".into(),
            marketplace: "us".into(),
            product_id: "B00MRK0001".into(),
        };
        let text = crate::ListingDetail {
            subtitle: Some("A Later Subtitle".into()),
            ..crate::ListingDetail::default()
        };
        fail_refresh();
        assert!(
            store.record_store_text(&[(key, text)]).await.is_err(),
            "{name}"
        );
        kit.aim_faults_at(None);
        assert_eq!(stored_title(store, &work).await.subtitle, None, "{name}");
        assert_eq!(marked(store).await, std::slice::from_ref(&work), "{name}");
        // A pass whose cutoff is older than the mark leaves it to the
        // write's own refresh.
        let early = chrono::Utc::now() - chrono::Duration::minutes(1);
        assert_eq!(store.refresh_marked_taste_rows(early).await.unwrap(), 0);
        assert_eq!(
            store
                .refresh_marked_taste_rows(after_every_mark())
                .await
                .unwrap(),
            1,
            "{name}"
        );
        assert_eq!(
            stored_title(store, &work).await.subtitle.as_deref(),
            Some("A Later Subtitle"),
            "{name}"
        );
        assert!(marked(store).await.is_empty(), "{name}");

        // A rescan that only corrects the categories.
        let mut corrected = first.clone();
        corrected.categories = Some("Fantasy".into());
        fail_refresh();
        assert!(store.upsert_book(&corrected).await.is_err(), "{name}");
        kit.aim_faults_at(None);
        assert_eq!(
            stored_title(store, &work).await.categories.as_deref(),
            Some("Science Fiction"),
            "{name}"
        );
        assert_eq!(marked(store).await, std::slice::from_ref(&work), "{name}");
        store
            .refresh_marked_taste_rows(after_every_mark())
            .await
            .unwrap();
        assert_eq!(
            stored_title(store, &work).await.categories.as_deref(),
            Some("Fantasy"),
            "{name}"
        );
        assert!(marked(store).await.is_empty(), "{name}");

        // A metadata fill, which the next metadata run would skip.
        let edition = stored_title(store, &work).await.edition_id;
        let fill = crate::store::EditionEnrichment {
            subjects: Some("Space Opera".into()),
            source: "test".into(),
            confidence: 1.0,
            ..Default::default()
        };
        fail_refresh();
        assert!(
            store.enrich_edition(&edition, &fill).await.is_err(),
            "{name}"
        );
        kit.aim_faults_at(None);
        assert_eq!(stored_title(store, &work).await.subjects, None, "{name}");
        store
            .refresh_marked_taste_rows(after_every_mark())
            .await
            .unwrap();
        assert_eq!(
            stored_title(store, &work).await.subjects.as_deref(),
            Some("Space Opera"),
            "{name}"
        );
        assert!(marked(store).await.is_empty(), "{name}");

        // Writes whose refresh succeeds leave no mark.
        store.upsert_book(&first).await.unwrap();
        store.enrich_edition(&edition, &fill).await.unwrap();
        assert!(marked(store).await.is_empty(), "{name}");

        // A write that commits while a refresh runs, after the refresh
        // read the marks and the work, keeps its mark though its time is
        // older than the refresh's stamp.
        let mut renamed = first.clone();
        renamed.categories = Some("Horror".into());
        fail_refresh();
        assert!(store.upsert_book(&renamed).await.is_err(), "{name}");
        let seen = store
            .taste_row_mark_tokens(std::slice::from_ref(&work))
            .await
            .unwrap();
        renamed.categories = Some("Mystery".into());
        fail_refresh();
        assert!(store.upsert_book(&renamed).await.is_err(), "{name}");
        kit.aim_faults_at(None);
        // The refresh that read the first mark, finishing after the
        // second write.
        store
            .refresh_taste_work_rows_seeing(std::slice::from_ref(&work), &seen)
            .await
            .unwrap();
        assert_eq!(marked(store).await, std::slice::from_ref(&work), "{name}");
        store
            .refresh_marked_taste_rows(after_every_mark())
            .await
            .unwrap();
        assert_eq!(
            stored_title(store, &work).await.categories.as_deref(),
            Some("Mystery"),
            "{name}"
        );
        assert!(marked(store).await.is_empty(), "{name}");
    }
}

/// A catalog title nobody holds marks nothing: there is no row to keep.
#[tokio::test]
async fn a_catalog_title_nobody_holds_marks_nothing_under_every_profile() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let listing = crate::CatalogListing {
            draft: bookclerk_resolve::ListingDraft {
                plugin_key: "audible".into(),
                marketplace: Some("us".into()),
                product_id: "B00CAT0001".into(),
                title: "Unheld".into(),
                work_kind: Some(bookclerk_resolve::WorkKind::Book),
                expression_kind: Some(bookclerk_resolve::ExpressionKind::Narration),
                media_kind: Some(bookclerk_resolve::MediaKind::Audio),
                ..bookclerk_resolve::ListingDraft::default()
            },
            detail: crate::ListingDetail {
                subtitle: Some("Sold, not held".into()),
                ..crate::ListingDetail::default()
            },
            offers: Vec::new(),
        };
        let recorded = store
            .record_catalog_listings(std::slice::from_ref(&listing))
            .await
            .unwrap();
        assert!(recorded.ids[0].is_some(), "{profile:?}");
        assert!(marked(&store).await.is_empty(), "{profile:?}");
    }
}

/// A store's listing of `product`, as the stores that type every audiobook
/// as a narration give it unless `kind` says otherwise.
fn recording(
    product: &str,
    title: &str,
    subtitle: Option<&str>,
    narrators: &[&str],
    kind: resolve::ExpressionKind,
) -> resolve::Listing {
    resolve::Listing::from_draft(&resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(kind),
        media_kind: Some(resolve::MediaKind::Audio),
        title: title.into(),
        subtitle: subtitle.map(Into::into),
        credits: narrators
            .iter()
            .map(|name| ((*name).into(), resolve::CreditRole::Narrator, None))
            .collect(),
        identifiers: vec![(resolve::IdentifierScheme::Asin, product.into(), None)],
        ..resolve::ListingDraft::default()
    })
    .unwrap()
}

/// `acct-1`'s holding of a title under `entitlement`, as a scan reports it.
fn held_under(entitlement: resolve::Entitlement) -> resolve::HoldingDraft {
    resolve::HoldingDraft {
        holder: resolve::Holder::Account("acct-1".into()),
        entitlement,
        access: Some(resolve::HoldingAccess::Available),
        purchased_at: None,
    }
}

/// A held dramatisation is told by its kind, its title, its subtitle or a
/// full-cast credit, and its row says whether someone bought it. A
/// membership title bought later says so after the next scan, though such
/// a scan announces no library event.
#[tokio::test]
async fn a_row_says_which_recordings_are_held_and_how_under_every_profile() {
    use crate::models::HeldAs;
    use resolve::{Entitlement, ExpressionKind};

    for profile in Profile::ALL {
        let name = profile.name();
        let store = store_under(profile).await;
        let narration = ExpressionKind::Narration;
        let plain = recording("B0PLAIN001", "Plain", None, &["Nat Narrator"], narration);
        let expected = [
            (
                plain.clone(),
                Entitlement::Plus,
                None,
                Some(HeldAs::Included),
            ),
            (
                recording(
                    "B0TYPED001",
                    "Typed",
                    None,
                    &[],
                    ExpressionKind::Dramatisation,
                ),
                Entitlement::Purchase,
                Some(HeldAs::Bought),
                None,
            ),
            (
                recording(
                    "B0TITLE001",
                    "Titled [Dramatized Adaptation]",
                    None,
                    &[],
                    narration,
                ),
                Entitlement::Plus,
                Some(HeldAs::Included),
                None,
            ),
            (
                recording(
                    "B0SUBTI001",
                    "Subtitled",
                    Some("An Audible Original Drama"),
                    &["Nat Narrator"],
                    narration,
                ),
                Entitlement::Purchase,
                Some(HeldAs::Bought),
                None,
            ),
            (
                recording("B0CASTS001", "Credited", None, &["full cast"], narration),
                Entitlement::Plus,
                Some(HeldAs::Included),
                None,
            ),
        ];
        let mut works = Vec::new();
        for (listing, entitlement, ..) in &expected {
            store
                .record_listing(listing, &held_under(*entitlement))
                .await
                .unwrap();
            // A scan writes the store's text beside the listing.
            let narrators: Vec<String> = listing.credits.iter().map(|c| c.name.clone()).collect();
            let text = crate::ListingDetail {
                subtitle: listing.subtitle.clone(),
                narrators: (!narrators.is_empty()).then(|| narrators.join(", ")),
                ..crate::ListingDetail::default()
            };
            store
                .record_store_text(&[(listing.key.clone(), text)])
                .await
                .unwrap();
        }
        for title in store.read_taste_titles().await.unwrap() {
            works.push(title.work_id);
        }
        assert_eq!(works.len(), expected.len(), "{name}");
        store.refresh_library_works(&works).await.unwrap();

        let titles = store.read_taste_rows().await.unwrap().titles;
        let of = |titles: &[crate::models::TasteTitle], wanted: &str| {
            let title = titles.iter().find(|title| title.title == wanted);
            let title = title.unwrap_or_else(|| panic!("{name}: no {wanted}"));
            // The one account holds what the library holds.
            assert_eq!(
                (title.holders[0].dramatised, title.holders[0].narrated),
                (title.dramatised, title.narrated),
                "{name}: {wanted}"
            );
            (title.dramatised, title.narrated)
        };
        for (listing, _, dramatised, narrated) in &expected {
            assert_eq!(
                of(&titles, &listing.title),
                (*dramatised, *narrated),
                "{name}: {}",
                listing.title
            );
        }

        store
            .record_listing(&plain, &held_under(Entitlement::Purchase))
            .await
            .unwrap();
        let titles = store.read_taste_rows().await.unwrap().titles;
        assert_eq!(of(&titles, "Plain"), (None, Some(HeldAs::Bought)), "{name}");
    }
}
