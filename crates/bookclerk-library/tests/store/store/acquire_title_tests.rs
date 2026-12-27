use super::*;
use crate::store::NewBook;

#[test]
fn case_variants_keep_the_given_spelling_first_and_drop_duplicates() {
    assert_eq!(case_variants("b0ABc"), vec!["b0ABc", "b0abc", "B0ABC"]);
    assert_eq!(case_variants("B0ABC"), vec!["B0ABC", "b0abc"]);
    assert_eq!(case_variants("9781"), vec!["9781"]);
}

#[test]
fn times_read_as_rfc3339_or_a_date() {
    assert_eq!(
        parse_time(Some("2024-03-01T10:00:00+02:00")).map(|t| t.to_rfc3339()),
        Some("2024-03-01T08:00:00+00:00".to_string())
    );
    assert_eq!(
        parse_time(Some("2024-03-01")).map(|t| t.to_rfc3339()),
        Some("2024-03-01T00:00:00+00:00".to_string())
    );
    assert_eq!(parse_time(Some("  ")), None);
    assert_eq!(parse_time(Some("March")), None);
    assert_eq!(parse_time(None), None);
}

#[tokio::test]
async fn titles_are_named_by_any_id_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        for account in ["acct", "other"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
            store
                .upsert_book(&NewBook::minimal("B0NAME001", account, "us", "Named"))
                .await
                .unwrap();
        }
        let mut isbn = NewBook::minimal("9780000000017", "acct", "us", "Printed");
        isbn.isbn = Some("9780000000017".into());
        let flat = store.upsert_book(&isbn).await.unwrap();
        let accounts = |titles: Vec<AcquireTitle>| {
            titles
                .into_iter()
                .map(|t| (t.account_id, t.product_id))
                .collect::<Vec<_>>()
        };

        let both = store.acquire_titles_named(None, "b0name001").await.unwrap();
        assert_eq!(both.len(), 2, "{name}");
        let mine = store
            .acquire_titles_named(Some("other"), "B0NAME001")
            .await
            .unwrap();
        assert_eq!(
            accounts(mine.clone()),
            vec![("other".to_string(), "B0NAME001".to_string())],
            "{name}"
        );
        let by_holding = store
            .acquire_titles_named(None, &mine[0].holding_id)
            .await
            .unwrap();
        assert_eq!(accounts(by_holding), accounts(mine), "{name}");
        let by_uuid = store
            .acquire_titles_named(None, &flat.holding_id)
            .await
            .unwrap();
        assert_eq!(
            accounts(by_uuid),
            vec![("acct".to_string(), "9780000000017".to_string())],
            "{name}"
        );
        assert!(store
            .acquire_titles_named(None, "B0NOTHERE")
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .acquire_titles_named(None, "  ")
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn the_view_carries_what_was_recorded_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        store
            .upsert_account("audible", "other", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B0VIEW001", "acct", "US", "Viewed");
        book.authors = Some("Ann Author".into());
        book.narrators = Some("Ned Narrator".into());
        book.series = Some("Saga".into());
        book.series_index = Some("2".into());
        book.series_asin = Some("B0SAGA".into());
        book.publisher = Some("House".into());
        book.categories = Some("Fantasy".into());
        book.length_minutes = Some(605);
        book.is_abridged = true;
        book.purchased_at = Some("2023-05-06T07:08:09Z".parse().unwrap());
        book.published_at = Some("2020-01-02T00:00:00Z".parse().unwrap());
        let flat = store.upsert_book(&book).await.unwrap();
        store
            .set_acquire_status(
                "B0VIEW001",
                "acct",
                AcquireStatus::Acquired,
                Some("Ann Author/Viewed.m4b"),
                None,
            )
            .await
            .unwrap();
        store
            .set_pdf_status("B0VIEW001", "acct", AcquireStatus::Queued, None)
            .await
            .unwrap();

        let view = store
            .acquire_title("audible", "acct", "US", "B0VIEW001")
            .await
            .unwrap()
            .unwrap();
        let name = profile.name();
        assert_eq!(view.holding_id, flat.holding_id, "{name}");
        assert_eq!(
            Some(view.edition_id.clone()),
            store.edition_of_holding(&flat.holding_id).await.unwrap()
        );
        assert_eq!(view.plugin_key, "audible");
        assert_eq!(view.account_id, "acct");
        assert_eq!(view.marketplace, "us");
        assert_eq!(view.product_id, "B0VIEW001");
        assert_eq!(view.asin.as_deref(), Some("B0VIEW001"), "{name}");
        assert_eq!(view.isbn, None);
        assert_eq!(view.asin_or_isbn(), "B0VIEW001");
        assert_eq!(view.title, book.title);
        assert_eq!(view.authors, book.authors);
        assert_eq!(view.narrators, book.narrators);
        assert_eq!(view.series, book.series);
        assert_eq!(view.series_index, book.series_index);
        assert_eq!(view.series_product_id, book.series_asin);
        assert_eq!(view.publisher, book.publisher);
        assert_eq!(view.categories, book.categories);
        assert_eq!(view.length_minutes, book.length_minutes, "{name}");
        assert_eq!(view.is_abridged, book.is_abridged);
        assert_eq!(view.content_kind, "book");
        assert_eq!(view.purchased_at, book.purchased_at, "{name}");
        assert!(
            view.added_at.is_some(),
            "{name}: the holding's first record"
        );
        assert_eq!(view.published_at, book.published_at, "{name}");
        assert_eq!(view.status, AcquireStatus::Acquired);
        assert_eq!(view.storage_key.as_deref(), Some("Ann Author/Viewed.m4b"));
        assert_eq!(view.pdf_status, AcquireStatus::Queued);
        assert_eq!(view.pdf_storage_key, None);
        assert!(view.acquired_here(), "{name}");
        assert!(view.pdf_acquired_here(), "{name}");

        // Another account of the store that does not hold it, and an
        // unknown product, have no view.
        assert_eq!(
            store
                .acquire_title("audible", "other", "us", "B0VIEW001")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .acquire_title("audible", "acct", "us", "B0NOPE")
                .await
                .unwrap(),
            None
        );
    }
}

#[tokio::test]
async fn an_isbn_store_title_names_its_isbn() {
    let kit = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0]).await;
    let store = kit.store();
    store
        .upsert_account("libro", "acct", "", None, true, "libro")
        .await
        .unwrap();
    let mut book = NewBook::minimal("9780000000019", "acct", "", "Printed");
    book.plugin_key = "libro".into();
    book.source = "libro".into();
    book.asin = None;
    book.isbn = Some("9780000000019".into());
    let flat = store.upsert_book(&book).await.unwrap();
    let view = store
        .acquire_title(&flat.plugin_key, "acct", "", "9780000000019")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(view.asin, flat.asin);
    assert_eq!(view.isbn, flat.isbn);
    assert_eq!(view.asin_or_isbn(), flat.asin_or_isbn());
    assert_eq!(view.status, AcquireStatus::NotAcquired);
    assert_eq!(view.storage_key, None);
}

#[tokio::test]
async fn a_podcast_episode_and_its_show_name_their_kinds() {
    let kit = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0]).await;
    let store = kit.store();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let mut show = NewBook::minimal("B0SHOW", "acct", "us", "Show");
    show.content_kind = "podcast".into();
    store.upsert_book(&show).await.unwrap();
    let mut episode = NewBook::minimal("B0EP0001", "acct", "us", "Episode 1");
    episode.content_kind = "episode".into();
    episode.series_asin = Some("B0SHOW".into());
    store.upsert_book(&episode).await.unwrap();
    let kind = |product: &'static str| {
        let store = store.clone();
        async move {
            store
                .acquire_title("audible", "acct", "us", product)
                .await
                .unwrap()
                .unwrap()
                .content_kind
        }
    };
    assert_eq!(kind("B0SHOW").await, "podcast");
    assert_eq!(kind("B0EP0001").await, "episode");

    // An episode whose show is not in the library yet is still one.
    let mut orphan = NewBook::minimal("B0EP0002", "acct", "us", "Episode 2");
    orphan.content_kind = "episode".into();
    orphan.series_asin = Some("B0NOSHOW".into());
    store.upsert_book(&orphan).await.unwrap();
    assert_eq!(kind("B0EP0002").await, "episode");
}

#[tokio::test]
async fn a_walk_of_pages_reads_every_held_title_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        for account in ["acct", "other"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
        }
        for product in ["B0PAGE001", "B0PAGE002", "B0PAGE003"] {
            store
                .upsert_book(&NewBook::minimal(product, "acct", "us", product))
                .await
                .unwrap();
        }
        // The other account holds one of the same products.
        store
            .upsert_book(&NewBook::minimal("B0PAGE002", "other", "us", "B0PAGE002"))
            .await
            .unwrap();

        let walk = |account: Option<&'static str>| {
            let store = store.clone();
            async move {
                let mut titles = Vec::new();
                let mut after = None;
                let mut pages = 0;
                loop {
                    let page = store
                        .acquire_titles_page(account, after.as_deref(), 2)
                        .await
                        .unwrap();
                    pages += 1;
                    titles.extend(page.titles);
                    match page.next {
                        Some(next) => after = Some(next),
                        None => break,
                    }
                }
                (titles, pages)
            }
        };

        let (all, pages) = walk(None).await;
        assert_eq!(all.len(), 4, "{name}");
        assert!(pages >= 2, "{name}: paged by two");
        for title in &all {
            let single = store
                .acquire_title(
                    &title.plugin_key,
                    &title.account_id,
                    &title.marketplace,
                    &title.product_id,
                )
                .await
                .unwrap();
            assert_eq!(single.as_ref(), Some(title), "{name}");
            assert_eq!(title.source, "audible", "{name}");
            assert!(!title.holding_id.is_empty(), "{name}");
        }
        let mut held: Vec<_> = all
            .iter()
            .map(|t| (t.account_id.as_str(), t.product_id.as_str()))
            .collect();
        held.sort_unstable();
        assert_eq!(
            held,
            vec![
                ("acct", "B0PAGE001"),
                ("acct", "B0PAGE002"),
                ("acct", "B0PAGE003"),
                ("other", "B0PAGE002"),
            ],
            "{name}"
        );

        let (other, _) = walk(Some("other")).await;
        assert_eq!(other.len(), 1, "{name}");
        assert_eq!(other[0].account_id, "other");
        // Two accounts' titles of one product share its edition.
        let shared: Vec<_> = all.iter().filter(|t| t.product_id == "B0PAGE002").collect();
        assert_eq!(shared[0].edition_id, shared[1].edition_id, "{name}");
        assert_ne!(shared[0].holding_id, shared[1].holding_id, "{name}");

        // A branch's holding is in the walk of what a stored copy may be
        // spread for, but never in the accounts' own or a named account's.
        for sql in [
            "INSERT INTO nodes (node_id, library_id, created_at, incarnation, \
               heartbeat_at, software_version, schema_state, compatible) VALUES \
               ('branch-1', 'c1', '2026-01-01T00:00:00Z', 'i', \
                '2026-01-01T00:00:00Z', 'v', 's', 1)"
                .to_string(),
            format!(
                "UPDATE holdings SET holder = 'node:branch-1', holder_kind = 'node', \
                   plugin_key = NULL, account_id = NULL, node_id = 'branch-1', \
                   share_ref = 'audible:B0PAGE002' WHERE id = '{}'",
                other[0].holding_id
            ),
        ] {
            sea_orm::ConnectionTrait::execute_unprepared(store.db(), &sql)
                .await
                .unwrap();
        }
        assert_eq!(walk(None).await.0.len(), 3, "{name}");
        let mut spread = Vec::new();
        let mut after = None;
        loop {
            let page = store
                .stored_titles_page(None, after.as_deref(), 2)
                .await
                .unwrap();
            spread.extend(page.titles);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(spread.len(), 4, "{name}");
        let branch: Vec<_> = spread.iter().filter(|t| t.held_by_branch()).collect();
        assert_eq!(branch.len(), 1, "{name}");
        assert_eq!(branch[0].holding_id, other[0].holding_id, "{name}");
        let named = store
            .stored_titles_page(Some("acct"), None, 64)
            .await
            .unwrap();
        assert_eq!(named.titles.len(), 3, "{name}");
        assert!(
            named.titles.iter().all(|t| t.account_id == "acct"),
            "{name}"
        );
    }
}
