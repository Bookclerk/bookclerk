use super::*;
use crate::test_support::Profile;
use bookclerk_plugin_abi::DbCapabilities;
use sea_orm::PaginatorTrait as _;

#[test]
fn subject_keys_round_trip() {
    for subject in [
        DiscoverSubject::Operator,
        DiscoverSubject::User(7),
        DiscoverSubject::Portal(0),
    ] {
        assert_eq!(DiscoverSubject::parse(&subject.key()), Some(subject));
    }
    for bad in [
        "",
        "user:",
        "user:-1",
        "user:x",
        "portal:1.5",
        "other:1",
        "Operator",
    ] {
        assert_eq!(DiscoverSubject::parse(bad), None, "{bad}");
    }
}

#[test]
fn seed_scope_round_trips() {
    for scope in [SeedScope::Own, SeedScope::Household] {
        assert_eq!(SeedScope::parse(scope.as_str()), Some(scope));
    }
    assert_eq!(SeedScope::parse("mine"), None);
}

/// An empty in-memory library with the host schema.
async fn store() -> LibraryStore {
    LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    )
}

/// Catalog listings for `products` (one store, `us`), recorded into the
/// pool, as candidate references whose origin is the product id.
async fn refs(store: &LibraryStore, products: &[&str]) -> Vec<CandidateRef> {
    let listings: Vec<crate::CatalogListing> = products
        .iter()
        .map(|p| crate::CatalogListing {
            draft: bookclerk_resolve::ListingDraft {
                plugin_key: String::from("libro"),
                marketplace: Some(String::from("us")),
                product_id: (*p).to_string(),
                title: format!("Title {p}"),
                credits: vec![(
                    format!("Author {p}"),
                    bookclerk_resolve::CreditRole::Author,
                    None,
                )],
                work_kind: Some(bookclerk_resolve::WorkKind::Book),
                expression_kind: Some(bookclerk_resolve::ExpressionKind::Narration),
                media_kind: Some(bookclerk_resolve::MediaKind::Audio),
                ..bookclerk_resolve::ListingDraft::default()
            },
            detail: crate::ListingDetail::default(),
            offers: Vec::new(),
        })
        .collect();
    store
        .record_catalog_listings(&listings)
        .await
        .unwrap()
        .ids
        .into_iter()
        .zip(products)
        .map(|(id, p)| CandidateRef {
            listing_id: id.unwrap(),
            origin: (*p).to_string(),
            seed_title: None,
            seed_categories: None,
            starter_genre: None,
        })
        .collect()
}

/// Store call hits for listing references, in order.
fn hits(refs: &[CandidateRef]) -> Vec<StoreCallHit> {
    refs.iter()
        .map(|r| StoreCallHit {
            listing_id: r.listing_id.clone(),
            origin: r.origin.clone(),
            rank_hint: None,
        })
        .collect()
}

/// Stands in for the database plugin's atomic batch: applies each host
/// batch on the open connection without `BEGIN`, and records how many
/// statements every batch carried.
struct RecordingBatches {
    /// The store's own connection.
    db: sea_orm::DatabaseConnection,
    /// Statement count of each batch, in the order they arrived.
    sizes: std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
}

#[async_trait::async_trait]
impl crate::TypedAtomicExec for RecordingBatches {
    async fn execute_typed(
        &self,
        envelope: bookclerk_db_exec::AdapterExecuteRequest,
    ) -> std::result::Result<bookclerk_plugin_abi::ExecuteReply, bookclerk_plugin_abi::PluginError>
    {
        self.sizes
            .lock()
            .unwrap()
            .push(envelope.request.statements.len());
        bookclerk_db_exec::execute_typed_on_open_connection(
            &self.db,
            &envelope,
            bookclerk_db_exec::ExecCaps::from(8u32),
            bookclerk_db_exec::AtomicSession::from_deadline(None),
        )
        .await
        .map_err(|err| bookclerk_plugin_abi::PluginError::unavailable(err.to_string()))
    }
}

/// A store whose host batches go through [`RecordingBatches`], with
/// `caps` as the plugin's advertised limits.
async fn batch_store(
    caps: DbCapabilities,
) -> (LibraryStore, std::sync::Arc<std::sync::Mutex<Vec<usize>>>) {
    let store = store().await.with_db_capabilities(caps);
    let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let exec = RecordingBatches {
        db: store.db().clone(),
        sizes: sizes.clone(),
    };
    (store.with_typed_exec(std::sync::Arc::new(exec)), sizes)
}

#[tokio::test]
async fn candidates_replace_per_store_and_subject() {
    let store = store().await;
    let alice = DiscoverSubject::User(1);
    let bob = DiscoverSubject::User(2);
    assert!(store
        .newest_discover_candidate_fetch(&alice)
        .await
        .unwrap()
        .is_none());
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Own,
            &refs(&store, &["a", "b"]).await,
        )
        .await
        .unwrap();
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("chirp"),
            SeedScope::Own,
            &refs(&store, &["c"]).await,
        )
        .await
        .unwrap();
    store
        .replace_discover_candidates(
            &bob,
            CandidateStore::standalone("libro"),
            SeedScope::Household,
            &refs(&store, &["z"]).await,
        )
        .await
        .unwrap();
    // A new answer from one store replaces only that store's rows.
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Own,
            &refs(&store, &["d"]).await,
        )
        .await
        .unwrap();

    let mut keys: Vec<(String, String)> = store
        .list_discover_candidates(&alice)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.source, c.listing.product_id))
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            (String::from("chirp"), String::from("c")),
            (String::from("libro"), String::from("d")),
        ]
    );
    // A window reads only the subject's own rows for the named products.
    let window: Vec<(String, String)> = store
        .list_discover_candidates_for_products(
            &alice,
            &[String::from("c"), String::from("z"), String::from("a")],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.source, c.listing.product_id))
        .collect();
    assert_eq!(window, vec![(String::from("chirp"), String::from("c"))]);
    assert!(store
        .list_discover_candidates_for_products(&alice, &[])
        .await
        .unwrap()
        .is_empty());
    let bob_rows = store.list_discover_candidates(&bob).await.unwrap();
    assert_eq!(bob_rows.len(), 1);
    assert_eq!(bob_rows[0].seed_scope, SeedScope::Household);
    assert_eq!(bob_rows[0].origin, "z");
    assert_eq!(bob_rows[0].listing.title, "Title z");
    // Candidate rows alone do not mark a fetch; finishing one does, even
    // when it stored nothing, and a later finish moves the mark.
    assert!(store
        .newest_discover_candidate_fetch(&alice)
        .await
        .unwrap()
        .is_none());
    let first = Utc::now() - chrono::Duration::hours(2);
    store.mark_discover_fetch(&alice, first).await.unwrap();
    let later = Utc::now();
    store.mark_discover_fetch(&alice, later).await.unwrap();
    assert_eq!(
        store
            .newest_discover_candidate_fetch(&alice)
            .await
            .unwrap()
            .map(|t| t.timestamp()),
        Some(later.timestamp())
    );
    assert!(store
        .newest_discover_candidate_fetch(&bob)
        .await
        .unwrap()
        .is_none());
}

/// External database adapters refuse interactive transactions, so the
/// write must not open one: a refused `begin` leaves it working. The
/// writes go to the plugin as atomic batches instead.
#[tokio::test]
async fn candidates_replace_without_an_interactive_transaction() {
    let (store, sizes) = batch_store(DbCapabilities::advertised_sqlite()).await;
    let alice = DiscoverSubject::User(1);
    let pool = refs(&store, &["a", "b", "c"]).await;
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Own,
            &pool[..2],
        )
        .await
        .unwrap();
    let mut again = vec![pool[1].clone(), pool[2].clone(), pool[2].clone()];
    again[0].origin = String::from("b2");
    again[2].origin = String::from("c2");
    sizes.lock().unwrap().clear();
    crate::inject_begin_failures(1);
    let replaced = store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Household,
            &again,
        )
        .await;
    let unused_injection = crate::consume_begin_injection();
    replaced.unwrap();
    assert!(unused_injection, "the write opened a transaction");
    // Two upsert pairs plus the delete, in one batch.
    assert_eq!(*sizes.lock().unwrap(), vec![5]);
    let mut got: Vec<(String, String, SeedScope)> = store
        .list_discover_candidates(&alice)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.listing.product_id, c.origin, c.seed_scope))
        .collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        got,
        vec![
            (String::from("b"), String::from("b2"), SeedScope::Household),
            (String::from("c"), String::from("c2"), SeedScope::Household),
        ]
    );
}

/// A list longer than one batch is split by the plugin's statement cap,
/// and the replace still keeps only the new rows of that store.
#[tokio::test]
async fn candidates_replace_in_batches_past_the_statement_cap() {
    let mut caps = DbCapabilities::advertised_sqlite();
    caps.max_statements = bookclerk_plugin_abi::HOST_MIN_STATEMENTS;
    let (store, sizes) = batch_store(caps).await;
    let alice = DiscoverSubject::User(1);
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Own,
            &refs(&store, &["old", "kept"]).await,
        )
        .await
        .unwrap();
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("chirp"),
            SeedScope::Own,
            &refs(&store, &["other"]).await,
        )
        .await
        .unwrap();
    let names: Vec<String> = (0..160).map(|i| format!("n{i:03}")).collect();
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut fresh = refs(&store, &["kept"]).await;
    fresh.extend(refs(&store, &name_refs).await);
    sizes.lock().unwrap().clear();
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Household,
            &fresh,
        )
        .await
        .unwrap();

    // 161 upsert pairs and the delete: 323 statements in batches of at most 100.
    let sent = sizes.lock().unwrap().clone();
    assert_eq!(sent.iter().sum::<usize>(), 323);
    assert!(sent.len() >= 4, "{sent:?}");
    assert!(sent.iter().all(|n| *n <= 100), "{sent:?}");
    let listed = store.list_discover_candidates(&alice).await.unwrap();
    let mut libro: Vec<&str> = listed
        .iter()
        .filter(|c| c.source == "libro")
        .map(|c| c.listing.product_id.as_str())
        .collect();
    libro.sort_unstable();
    assert_eq!(libro.len(), 161);
    assert!(!libro.contains(&"old"));
    assert!(libro.contains(&"kept"));
    assert!(listed
        .iter()
        .filter(|c| c.source == "libro")
        .all(|c| c.seed_scope == SeedScope::Household));
    assert_eq!(
        listed.iter().filter(|c| c.source == "chirp").count(),
        1,
        "another store's rows are untouched"
    );
}

/// A stored feed larger than one inline result reads back whole and is
/// still replaced, since the write does not load the old row.
#[tokio::test]
async fn a_large_feed_reads_back_and_is_replaced() {
    let store = store().await;
    let alice = DiscoverSubject::User(1);
    let quoted = "\"".repeat(150_000);
    store
        .put_discover_feed(&alice, &quoted, SeedScope::Own, None)
        .await
        .unwrap();
    let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
    assert_eq!(feed.feed_json, quoted);
    store
        .put_discover_feed(&alice, "{}", SeedScope::Own, None)
        .await
        .unwrap();
    let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
    assert_eq!(feed.feed_json, "{}");
}

/// A feed wider than one piece the database plugin carries is stored
/// in pieces and reads back whole under every database profile; a
/// smaller feed written after it drops the pieces, and forgetting the
/// subject drops them too.
/// With no result limits from the plugin, pieces are read in pages of
/// the most rows a keyset page takes.
#[tokio::test]
async fn a_feed_in_pieces_reads_back_when_the_plugin_sets_no_result_limits() {
    use crate::test_support::{sqlite, Profile};
    let caps = bookclerk_plugin_abi::DbCapabilities {
        max_result_rows: 0,
        max_result_bytes: 0,
        ..bookclerk_plugin_abi::DbCapabilities::advertised_sqlite()
    };
    let store = sqlite::memory(Profile::FirstParty)
        .await
        .into_store()
        .with_db_capabilities(caps);
    assert_eq!(super::super::keyset::result_page(&store), 256);
    let alice = DiscoverSubject::User(1);
    let wide = "w".repeat(3 * crate::store_support::chunk_bytes(store.db_capabilities()));
    store
        .put_discover_feed(&alice, &wide, SeedScope::Own, None)
        .await
        .unwrap();
    let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
    assert_eq!(feed.feed_json, wide);
}

#[tokio::test]
async fn a_feed_wider_than_a_piece_is_stored_in_pieces_under_every_profile() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);
        // Multi-byte text, so a piece boundary can fall inside a character.
        let wide = "é\"".repeat(100_000);
        store
            .put_discover_feed(&alice, &wide, SeedScope::Household, None)
            .await
            .unwrap();
        let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
        assert_eq!(feed.feed_json, wide, "{name}");
        assert_eq!(feed.seed_scope, SeedScope::Household, "{name}");
        let pieces = discover_feed_parts::Entity::find()
            .count(store.db())
            .await
            .unwrap();
        assert!(pieces > 1, "{name}: stored in pieces");

        // A newer wide feed replaces the pieces, leaving only its own.
        let newer = "n".repeat(300_000);
        store
            .put_discover_feed(&alice, &newer, SeedScope::Own, None)
            .await
            .unwrap();
        let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
        assert_eq!(feed.feed_json, newer, "{name}");
        let versions: std::collections::BTreeSet<String> =
            crate::test_support::uncapped(discover_feed_parts::Entity::find().all(store.db()))
                .await
                .unwrap()
                .into_iter()
                .map(|piece| piece.version)
                .collect();
        assert_eq!(versions.len(), 1, "{name}: the older pieces are dropped");

        store
            .put_discover_feed(&alice, "{}", SeedScope::Own, None)
            .await
            .unwrap();
        let feed = store.get_discover_feed(&alice).await.unwrap().unwrap();
        assert_eq!(feed.feed_json, "{}", "{name}");
        assert_eq!(
            discover_feed_parts::Entity::find()
                .count(store.db())
                .await
                .unwrap(),
            0,
            "{name}: a feed stored whole leaves no pieces"
        );

        store
            .put_discover_feed(&alice, &wide, SeedScope::Own, None)
            .await
            .unwrap();
        store.forget_discover_subject(&alice).await.unwrap();
        assert!(store.get_discover_feed(&alice).await.unwrap().is_none());
        assert_eq!(
            discover_feed_parts::Entity::find()
                .count(store.db())
                .await
                .unwrap(),
            0,
            "{name}: forgetting the subject drops its pieces"
        );
    }
}

/// A feed whose pieces are not all there reads as no feed rather than
/// as a truncated one.
#[tokio::test]
async fn a_feed_missing_a_piece_reads_as_no_feed() {
    use crate::test_support::{sqlite, Profile};
    let store = sqlite::memory(Profile::Minimum).await.into_store();
    let alice = DiscoverSubject::User(1);
    store
        .put_discover_feed(&alice, &"x".repeat(200_000), SeedScope::Own, None)
        .await
        .unwrap();
    discover_feed_parts::Entity::delete_many()
        .filter(discover_feed_parts::Column::Seq.eq(1))
        .exec(store.db())
        .await
        .unwrap();
    assert!(store.get_discover_feed(&alice).await.unwrap().is_none());
}

#[tokio::test]
async fn a_refreshed_store_lists_after_an_older_fetch() {
    let store = store().await;
    let alice = DiscoverSubject::User(1);
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Own,
            &refs(&store, &["a"]).await,
        )
        .await
        .unwrap();
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("chirp"),
            SeedScope::Own,
            &refs(&store, &["b"]).await,
        )
        .await
        .unwrap();
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Own,
            &refs(&store, &["a"]).await,
        )
        .await
        .unwrap();
    let order: Vec<String> = store
        .list_discover_candidates(&alice)
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.source)
        .collect();
    assert_eq!(order, vec![String::from("chirp"), String::from("libro")]);
}

#[tokio::test]
async fn concurrent_answers_to_one_call_are_never_mixed() {
    let store = store().await;
    let day = chrono::Duration::hours(24);
    let pool = refs(&store, &["a", "b", "c", "d"]).await;
    let run = |statements: Vec<TypedDbStatement>| {
        let store = &store;
        async move { store.run_candidate_batch(statements).await.unwrap() }
    };
    let first =
        super::store_call_statements("k1", "libro", StoreCallKind::Daily, "w1", &hits(&pool[..2]));
    let second =
        super::store_call_statements("k1", "libro", StoreCallKind::Daily, "w2", &hits(&pool[2..]));
    // The second write claims the call while the first is between
    // batches: the first write's hits and its switch no longer apply.
    run(first.head).await;
    run(second.head).await;
    run(first.hits).await;
    run(vec![first.activate]).await;
    assert!(
        store
            .get_discover_store_call("k1", day)
            .await
            .unwrap()
            .is_none(),
        "a taken-over write never marks the answer fresh"
    );
    run(second.hits).await;
    run(vec![second.activate]).await;
    assert_eq!(
        store.get_discover_store_call("k1", day).await.unwrap(),
        Some(hits(&pool[2..]))
    );
    // A write taken over after its hits landed loses them to the new
    // claim, and its late switch changes nothing: the answer cached before
    // both still stands.
    let third =
        super::store_call_statements("k1", "libro", StoreCallKind::Daily, "w3", &hits(&pool[..1]));
    let fourth = super::store_call_statements(
        "k1",
        "libro",
        StoreCallKind::Daily,
        "w4",
        &hits(&pool[1..2]),
    );
    run(third.head).await;
    run(third.hits).await;
    run(fourth.head).await;
    run(vec![third.activate]).await;
    assert_eq!(
        store.get_discover_store_call("k1", day).await.unwrap(),
        Some(hits(&pool[2..]))
    );
    run(fourth.hits).await;
    run(vec![fourth.activate]).await;
    assert_eq!(
        store.get_discover_store_call("k1", day).await.unwrap(),
        Some(hits(&pool[1..2]))
    );
}

#[tokio::test]
async fn a_replacement_that_fails_part_way_keeps_the_earlier_answer() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        failed_replacement_under(kit.store()).await;
    }
}

/// [`a_replacement_that_fails_part_way_keeps_the_earlier_answer`] on one
/// database profile.
async fn failed_replacement_under(store: &LibraryStore) {
    use sea_orm::PaginatorTrait as _;
    let day = chrono::Duration::hours(24);
    let long_ago = Utc::now() - day;
    let pool = refs(store, &["a", "b", "c", "d"]).await;
    let keys = vec![String::from("k1")];
    store
        .put_discover_store_call("k1", "libro", StoreCallKind::Daily, &hits(&pool[..2]))
        .await
        .unwrap();
    // The replacement stops before its last batch, as after a database
    // error: both reads still give the earlier answer, whole and fresh.
    let failed = super::store_call_statements(
        "k1",
        "libro",
        StoreCallKind::Daily,
        "w-failed",
        &hits(&pool[1..]),
    );
    for part in [failed.head, failed.hits] {
        for statement in part {
            store.run_candidate_batch(vec![statement]).await.unwrap();
            assert_eq!(
                store.get_discover_store_call("k1", day).await.unwrap(),
                Some(hits(&pool[..2]))
            );
        }
    }
    let together = store.get_discover_store_calls(&keys, day).await.unwrap();
    assert_eq!(together.get("k1"), Some(&hits(&pool[..2])));
    // The prune leaves a write in progress its hits: it can still finish.
    let count = || async {
        discover_store_call_hits::Entity::find()
            .count(store.db())
            .await
            .unwrap()
    };
    store
        .prune_discover_store_calls(long_ago, long_ago)
        .await
        .unwrap();
    assert_eq!(count().await, 5);
    // The next write clears what the failed one left, and its answer, here
    // an empty one, takes over.
    store
        .put_discover_store_call("k1", "libro", StoreCallKind::Daily, &[])
        .await
        .unwrap();
    assert_eq!(
        store.get_discover_store_call("k1", day).await.unwrap(),
        Some(Vec::new())
    );
    let together = store.get_discover_store_calls(&keys, day).await.unwrap();
    assert_eq!(together.get("k1"), Some(&Vec::new()));
    // The replaced answer's hits go with the next prune.
    store
        .prune_discover_store_calls(long_ago, long_ago)
        .await
        .unwrap();
    assert_eq!(count().await, 0);
}

#[tokio::test]
async fn an_isbn_answer_outlives_the_daily_prune() {
    let store = store().await;
    let month = chrono::Duration::days(30);
    let pool = refs(&store, &["a"]).await;
    for (key, kind) in [
        ("daily", StoreCallKind::Daily),
        ("isbn", StoreCallKind::EditionLookup),
    ] {
        store
            .put_discover_store_call(key, "libro", kind, &hits(&pool))
            .await
            .unwrap();
        store
            .backdate_discover_store_call_for_test(key, Utc::now() - chrono::Duration::days(3))
            .await;
    }
    let day_ago = Utc::now() - chrono::Duration::days(1);
    let removed = store
        .prune_discover_store_calls(day_ago, Utc::now() - month)
        .await
        .unwrap();
    assert_eq!(removed, 1);
    assert!(store
        .get_discover_store_call("daily", month)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        store.get_discover_store_call("isbn", month).await.unwrap(),
        Some(hits(&pool))
    );
    let removed = store
        .prune_discover_store_calls(day_ago, day_ago)
        .await
        .unwrap();
    assert_eq!(removed, 1);
}

#[tokio::test]
async fn store_calls_read_together_match_reading_them_one_by_one() {
    for profile in crate::test_support::Profile::ALL {
        let kit = crate::test_support::sqlite::memory(profile).await;
        store_calls_read_together_under(kit.store()).await;
    }
}

/// [`store_calls_read_together_match_reading_them_one_by_one`] on one
/// database profile.
async fn store_calls_read_together_under(store: &LibraryStore) {
    let day = chrono::Duration::hours(24);
    let pool = refs(store, &["a", "b", "c", "d"]).await;
    store
        .put_discover_store_call("k1", "libro", StoreCallKind::Daily, &hits(&pool[..2]))
        .await
        .unwrap();
    let reversed: Vec<_> = pool.iter().rev().cloned().collect();
    store
        .put_discover_store_call("k2", "chirp", StoreCallKind::Daily, &hits(&reversed))
        .await
        .unwrap();
    // A write still in progress reads as expired.
    let partial =
        super::store_call_statements("k3", "libro", StoreCallKind::Daily, "w1", &hits(&pool[..1]));
    store.run_candidate_batch(partial.head).await.unwrap();
    store.run_candidate_batch(partial.hits).await.unwrap();
    let keys: Vec<String> = ["k1", "k2", "k3", "absent", "k1"]
        .iter()
        .map(|k| (*k).to_string())
        .collect();
    let together = store.get_discover_store_calls(&keys, day).await.unwrap();
    for key in &keys {
        assert_eq!(
            together.get(key).cloned(),
            store.get_discover_store_call(key, day).await.unwrap(),
            "{key}"
        );
    }
    assert_eq!(together.len(), 2, "{together:?}");
    assert!(store
        .get_discover_store_calls(&keys, chrono::Duration::zero())
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .get_discover_store_calls(&[], day)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn store_calls_are_cached_refreshed_and_pruned() {
    let store = store().await;
    let day = chrono::Duration::hours(24);
    let pool = refs(&store, &["a", "b", "c"]).await;
    assert!(store
        .get_discover_store_call("k1", day)
        .await
        .unwrap()
        .is_none());
    store
        .put_discover_store_call("k1", "libro", StoreCallKind::Daily, &hits(&pool[..2]))
        .await
        .unwrap();
    assert_eq!(
        store.get_discover_store_call("k1", day).await.unwrap(),
        Some(hits(&pool[..2]))
    );
    // A newer answer for the same call replaces the old one, in its order.
    let newer = vec![pool[2].clone(), pool[0].clone()];
    store
        .put_discover_store_call("k1", "libro", StoreCallKind::Daily, &hits(&newer))
        .await
        .unwrap();
    assert_eq!(
        store.get_discover_store_call("k1", day).await.unwrap(),
        Some(hits(&newer))
    );
    // Too old to reuse.
    assert!(store
        .get_discover_store_call("k1", chrono::Duration::seconds(-1))
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        store
            .prune_discover_store_calls(Utc::now() - day, Utc::now() - day)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .prune_discover_store_calls(Utc::now() + day, Utc::now() + day)
            .await
            .unwrap(),
        1
    );
    assert!(store
        .get_discover_store_call("k1", day)
        .await
        .unwrap()
        .is_none());
    use sea_orm::PaginatorTrait as _;
    assert_eq!(
        discover_store_call_hits::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        0,
        "the pruned call's hits went with it"
    );
}

#[tokio::test]
async fn a_deleted_subject_is_missing_and_forgotten() {
    let store = store().await;
    assert!(store
        .discover_subject_exists(&DiscoverSubject::Operator)
        .await
        .unwrap());
    assert!(!store
        .discover_subject_exists(&DiscoverSubject::User(41))
        .await
        .unwrap());
    assert!(!store
        .discover_subject_exists(&DiscoverSubject::Portal(42))
        .await
        .unwrap());
    let user = store
        .create_user(crate::models::UserRole::Member, Some("Ann"), None)
        .await
        .unwrap();
    let identity = store
        .upsert_portal_identity("oidc", "ann", Some("Ann"))
        .await
        .unwrap();
    assert!(store
        .discover_subject_exists(&DiscoverSubject::User(user.id))
        .await
        .unwrap());
    assert!(store
        .discover_subject_exists(&DiscoverSubject::Portal(identity.id))
        .await
        .unwrap());

    let gone = DiscoverSubject::User(41);
    let kept = DiscoverSubject::User(user.id);
    for subject in [&gone, &kept] {
        store
            .replace_discover_candidates(
                subject,
                CandidateStore::standalone("libro"),
                SeedScope::Own,
                &refs(&store, &["k"]).await,
            )
            .await
            .unwrap();
        store
            .put_discover_feed(subject, "{}", SeedScope::Own, None)
            .await
            .unwrap();
        store
            .mark_discover_fetch(subject, Utc::now())
            .await
            .unwrap();
    }
    store.forget_discover_subject(&gone).await.unwrap();
    assert!(store
        .list_discover_candidates(&gone)
        .await
        .unwrap()
        .is_empty());
    assert!(store.get_discover_feed(&gone).await.unwrap().is_none());
    assert!(store
        .newest_discover_candidate_fetch(&gone)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        store.list_discover_candidates(&kept).await.unwrap().len(),
        1
    );
    assert!(store.get_discover_feed(&kept).await.unwrap().is_some());
}

#[tokio::test]
async fn listings_walk_past_one_read_page() {
    let store = store().await;
    let alice = DiscoverSubject::User(1);
    let count = usize::try_from(DISCOVER_READ_PAGE).unwrap() * 2 + 3;
    let keys: Vec<String> = (0..count).map(|i| format!("k{i}")).collect();
    let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    store
        .replace_discover_candidates(
            &alice,
            CandidateStore::standalone("libro"),
            SeedScope::Own,
            &refs(&store, &key_refs).await,
        )
        .await
        .unwrap();
    let listed = store.list_discover_candidates(&alice).await.unwrap();
    assert_eq!(listed.len(), count);
    assert_eq!(listed[0].listing.product_id, "k0");
    assert_eq!(
        listed[count - 1].listing.product_id,
        format!("k{}", count - 1)
    );

    for id in 0..count {
        store
            .put_discover_feed(
                &DiscoverSubject::User(i64::try_from(id).unwrap()),
                "{}",
                SeedScope::Own,
                None,
            )
            .await
            .unwrap();
    }
    assert_eq!(
        store.list_discover_feed_subjects().await.unwrap().len(),
        count
    );
}

#[tokio::test]
async fn fetched_subjects_are_listed_with_and_without_a_feed() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        assert!(
            store
                .list_discover_fetched_subjects()
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
        // One subject more than a page of the listing holds under `profile`.
        let page = match profile.capabilities().max_result_rows {
            0 => DISCOVER_READ_PAGE,
            rows => DISCOVER_READ_PAGE.min(u64::from(rows)),
        };
        let count = 1 + i64::try_from(page).unwrap();
        for id in 1..=count {
            store
                .mark_discover_fetch(&DiscoverSubject::User(id), Utc::now())
                .await
                .unwrap();
        }
        store
            .put_discover_feed(&DiscoverSubject::User(2), "{}", SeedScope::Own, None)
            .await
            .unwrap();
        // A second fetch of one subject does not list it twice.
        store
            .mark_discover_fetch(&DiscoverSubject::User(1), Utc::now())
            .await
            .unwrap();
        let expected: Vec<DiscoverSubject> = (1..=count).map(DiscoverSubject::User).collect();
        assert_eq!(
            store.list_discover_fetched_subjects().await.unwrap(),
            expected,
            "{name}"
        );
    }
}

#[tokio::test]
async fn feeds_are_stored_per_subject_and_listed() {
    let store = store().await;
    assert!(store
        .list_discover_feed_subjects()
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .get_discover_feed(&DiscoverSubject::Operator)
        .await
        .unwrap()
        .is_none());
    let fetched = Utc::now() - chrono::Duration::minutes(5);
    store
        .put_discover_feed(&DiscoverSubject::Operator, "{}", SeedScope::Household, None)
        .await
        .unwrap();
    store
        .put_discover_feed(
            &DiscoverSubject::Portal(4),
            "{\"shelves\":[]}",
            SeedScope::Own,
            Some(fetched),
        )
        .await
        .unwrap();
    // Ranking again replaces the subject's feed.
    store
        .put_discover_feed(
            &DiscoverSubject::Operator,
            "{\"v\":2}",
            SeedScope::Household,
            Some(fetched),
        )
        .await
        .unwrap();

    let operator = store
        .get_discover_feed(&DiscoverSubject::Operator)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(operator.feed_json, "{\"v\":2}");
    assert_eq!(operator.seed_scope, SeedScope::Household);
    assert_eq!(
        operator.candidates_fetched_at.map(|t| t.timestamp()),
        Some(fetched.timestamp())
    );
    let mut subjects: Vec<String> = store
        .list_discover_feed_subjects()
        .await
        .unwrap()
        .iter()
        .map(DiscoverSubject::key)
        .collect();
    subjects.sort();
    assert_eq!(subjects, vec!["operator", "portal:4"]);
}

#[tokio::test]
async fn a_stored_taste_is_replaced_and_forgotten_with_its_subject() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let alice = DiscoverSubject::User(1);
        let bob = DiscoverSubject::User(2);
        assert_eq!(
            store.get_discover_taste(&alice).await.unwrap(),
            None,
            "{name}"
        );
        store
            .put_discover_taste(&alice, "{\"v\":1}", None, SeedScope::Household)
            .await
            .unwrap();
        store
            .put_discover_taste(&alice, "{\"v\":2}", Some("{\"p\":2}"), SeedScope::Own)
            .await
            .unwrap();
        store
            .put_discover_taste(&bob, "{}", None, SeedScope::Household)
            .await
            .unwrap();
        let got = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(got.taste_json, "{\"v\":2}", "{name}");
        assert_eq!(got.profile_json.as_deref(), Some("{\"p\":2}"), "{name}");
        assert_eq!(got.seed_scope, SeedScope::Own, "{name}");
        assert!(got.computed_at <= Utc::now(), "{name}");
        let bobs = store.get_discover_taste(&bob).await.unwrap().unwrap();
        assert_eq!(bobs.profile_json, None, "{name}");

        store.forget_discover_subject(&alice).await.unwrap();
        assert_eq!(
            store.get_discover_taste(&alice).await.unwrap(),
            None,
            "{name}"
        );
        assert!(
            store.get_discover_taste(&bob).await.unwrap().is_some(),
            "{name}"
        );
    }
}

/// The pieces of every stored taste profile.
async fn taste_pieces(store: &LibraryStore) -> Vec<discover_taste_parts::Model> {
    crate::test_support::uncapped(discover_taste_parts::Entity::find().all(store.db()))
        .await
        .unwrap()
}

/// The ids of every stored taste generation, active or not.
async fn taste_generations(store: &LibraryStore) -> BTreeSet<String> {
    crate::test_support::uncapped(discover_taste_generations::Entity::find().all(store.db()))
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.generation)
        .collect()
}

/// The generations that own at least one stored piece.
async fn pieced_generations(store: &LibraryStore) -> BTreeSet<String> {
    taste_pieces(store)
        .await
        .into_iter()
        .map(|piece| piece.generation)
        .collect()
}

/// A profile wider than one piece under every profile's limits, with
/// multi-byte text so a boundary can fall inside a character.
fn wide_profile(tag: char) -> String {
    format!("{tag}é\"").repeat(100_000)
}

/// A publication of `taste_json` with `profile_json`, built from
/// inputs digested as `digest`.
fn publication<'a>(
    taste_json: &'a str,
    profile_json: Option<&'a str>,
    digest: &str,
) -> TastePublication<'a> {
    TastePublication {
        taste_json,
        profile_json,
        scope: SeedScope::Own,
        built_from: TasteInputDigest::new(digest),
        built_at: TasteInputFence::default(),
    }
}

/// `subject`'s stored taste and the base a builder starting now
/// fences on.
async fn base_of(store: &LibraryStore, subject: &DiscoverSubject) -> TasteBase {
    TasteBase::of(store.get_discover_taste(subject).await.unwrap().as_ref())
}

/// Publishes `taste_json` with `profile_json` over `base`, with inputs
/// unchanged.
async fn publish(
    store: &LibraryStore,
    subject: &DiscoverSubject,
    base: TasteBase,
    taste_json: &str,
    profile_json: Option<&str>,
) -> TastePublished {
    store
        .publish_discover_taste(
            subject,
            base,
            publication(taste_json, profile_json, "inputs"),
            || async { Ok(TasteInputDigest::new("inputs")) },
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn a_wide_taste_profile_is_stored_whole_in_pieces_under_every_profile() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);
        let wide = wide_profile('a');
        let first = publish(&store, &alice, TasteBase::Absent, "{}", Some(&wide)).await;
        assert_eq!(first, TastePublished::Active(TasteRevision(1)), "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.profile_json.as_deref(), Some(wide.as_str()), "{name}");
        assert_eq!(taste.revision, TasteRevision(1), "{name}");
        assert_eq!(
            taste.input_digest,
            Some(TasteInputDigest::new("inputs")),
            "{name}"
        );
        assert!(taste_pieces(&store).await.len() > 1, "{name}: in pieces");

        // A newer wide profile becomes active; the older generation is
        // retired and kept for readers still part way through it.
        let newer = "n".repeat(300_000);
        let second = publish(
            &store,
            &alice,
            base_of(&store, &alice).await,
            "{}",
            Some(&newer),
        )
        .await;
        assert_eq!(second, TastePublished::Active(TasteRevision(2)), "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(
            taste.profile_json.as_deref(),
            Some(newer.as_str()),
            "{name}"
        );
        assert_eq!(
            pieced_generations(&store).await.len(),
            2,
            "{name}: in grace"
        );
        // Once the grace is over, only the active generation is left.
        store
            .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS)
            .await
            .unwrap();
        assert_eq!(
            pieced_generations(&store).await,
            BTreeSet::from([taste.generation.as_str().to_string()]),
            "{name}"
        );
        assert_eq!(taste_generations(&store).await.len(), 1, "{name}");

        // A profile that fits one piece, and a taste without one, are
        // stored with no pieces.
        let small = publish(
            &store,
            &alice,
            base_of(&store, &alice).await,
            "{}",
            Some("{\"small\":1}"),
        )
        .await;
        assert!(matches!(small, TastePublished::Active(_)), "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(
            taste.profile_json.as_deref(),
            Some("{\"small\":1}"),
            "{name}"
        );
        let none = publish(&store, &alice, base_of(&store, &alice).await, "{}", None).await;
        assert_eq!(none, TastePublished::Active(TasteRevision(4)), "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.profile_json, None, "{name}");
        store
            .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS)
            .await
            .unwrap();
        assert!(taste_pieces(&store).await.is_empty(), "{name}");

        // Forgetting the subject drops every generation and piece.
        let again = publish(
            &store,
            &alice,
            base_of(&store, &alice).await,
            "{}",
            Some(&wide),
        )
        .await;
        assert!(matches!(again, TastePublished::Active(_)), "{name}");
        store.forget_discover_subject(&alice).await.unwrap();
        assert!(store.get_discover_taste(&alice).await.unwrap().is_none());
        assert!(taste_pieces(&store).await.is_empty(), "{name}");
        assert!(taste_generations(&store).await.is_empty(), "{name}");
    }
}

/// Two writers that started from the same taste: whichever activates
/// first wins, the other is refused whatever order they staged in, and
/// the loser's generation is never named by the pointer.
#[tokio::test]
async fn of_two_racing_taste_writers_only_the_first_activation_wins() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);
        let (a, b) = (wide_profile('a'), wide_profile('b'));
        // Once over no taste, once over a stored one.
        for _ in 0..2 {
            let base = base_of(&store, &alice).await;
            let first = store
                .stage_taste_generation(
                    &alice,
                    &base,
                    &publication("{\"w\":\"a\"}", Some(&a), "i"),
                    now_ms(),
                )
                .await
                .unwrap();
            let second = store
                .stage_taste_generation(
                    &alice,
                    &base,
                    &publication("{\"w\":\"b\"}", Some(&b), "i"),
                    now_ms(),
                )
                .await
                .unwrap();
            // The writer that staged second activates first.
            let won = store
                .activate_taste_generation(&second, &base, &TasteInputFence::default(), now_ms())
                .await
                .unwrap();
            assert!(matches!(won, Activation::Active(_)), "{name}");
            let lost = store
                .activate_taste_generation(&first, &base, &TasteInputFence::default(), now_ms())
                .await
                .unwrap();
            assert_eq!(lost, Activation::Superseded, "{name}");
            store.withdraw_taste_generation(&first).await.unwrap();
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"w\":\"b\"}", "{name}");
            assert_eq!(taste.profile_json.as_deref(), Some(b.as_str()), "{name}");
            assert_eq!(taste.generation.as_str(), second.generation, "{name}");
            assert!(
                !taste_generations(&store).await.contains(&first.generation),
                "{name}: the loser is withdrawn"
            );
            assert!(
                !pieced_generations(&store).await.contains(&first.generation),
                "{name}"
            );
        }
        // The same race through the whole publish: the second is told.
        let base = base_of(&store, &alice).await;
        let won = publish(&store, &alice, base.clone(), "{\"w\":1}", Some(&a)).await;
        assert!(matches!(won, TastePublished::Active(_)), "{name}");
        let lost = publish(&store, &alice, base, "{\"w\":2}", Some(&b)).await;
        assert_eq!(lost, TastePublished::Superseded, "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.taste_json, "{\"w\":1}", "{name}");
        // A builder whose base no longer exists (the subject was
        // forgotten and stored again) cannot activate either.
        store.forget_discover_subject(&alice).await.unwrap();
        let fresh = publish(&store, &alice, TasteBase::Absent, "{\"w\":3}", None).await;
        assert_eq!(fresh, TastePublished::Active(TasteRevision(1)), "{name}");
        let stale = publish(
            &store,
            &alice,
            TasteBase::of(Some(&taste)),
            "{\"w\":4}",
            None,
        )
        .await;
        assert_eq!(stale, TastePublished::Superseded, "{name}");
        let late = publish(&store, &alice, TasteBase::Absent, "{\"w\":5}", None).await;
        assert_eq!(late, TastePublished::Superseded, "{name}");
    }
}

/// A reader that read the pointer before a writer replaced it still
/// reads the generation it was named whole through the grace; after
/// the grace that generation is gone and a fresh read takes the new one.
#[tokio::test]
async fn a_taste_reader_keeps_its_generation_through_a_write_and_sweep() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);
        let (old, new) = (wide_profile('o'), wide_profile('n'));
        let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", Some(&old)).await;
        // The reader has the pointer.
        let read = store.get_discover_taste(&alice).await.unwrap().unwrap();
        // A writer replaces it and sweeps.
        let replaced = publish(
            &store,
            &alice,
            TasteBase::of(Some(&read)),
            "{\"v\":2}",
            Some(&new),
        )
        .await;
        assert!(matches!(replaced, TastePublished::Active(_)), "{name}");
        store
            .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS - 1_000)
            .await
            .unwrap();
        // The reader goes on to the pieces: all there.
        let late = store
            .read_taste_generation(&alice.key(), &read.generation, read.revision)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(late.profile_json.as_deref(), Some(old.as_str()), "{name}");
        // Past the grace the retired generation is swept; a read of it
        // finds nothing and a fresh read takes the active one whole.
        store
            .sweep_taste_generations(&alice.key(), now_ms() + TASTE_READER_GRACE_MS)
            .await
            .unwrap();
        assert_eq!(
            store
                .read_taste_generation(&alice.key(), &read.generation, read.revision)
                .await
                .unwrap(),
            None,
            "{name}"
        );
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.taste_json, "{\"v\":2}", "{name}");
        assert_eq!(taste.profile_json.as_deref(), Some(new.as_str()), "{name}");
        assert_eq!(taste.revision, TasteRevision(2), "{name}");
    }
}

/// A rebuild that stops after staging, or part way through its pieces,
/// changes nothing a reader sees: the previous profile stays active and
/// whole, an incomplete generation cannot be activated, and a sweep
/// abandons the staged one only after the abandon age, never sooner,
/// and never the active one however old.
#[tokio::test]
async fn an_interrupted_taste_rebuild_leaves_the_previous_profile_in_use() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let (alice, bob) = (DiscoverSubject::User(1), DiscoverSubject::User(2));
        let (good, next) = (wide_profile('g'), wide_profile('x'));
        let _ = publish(&store, &bob, TasteBase::Absent, "{}", Some(&good)).await;
        let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", Some(&good)).await;
        let base = base_of(&store, &alice).await;
        let started = now_ms();

        // A write that stopped after staging (it never activated), and
        // one that stopped part way through its pieces.
        let stopped = store
            .stage_taste_generation(
                &alice,
                &base,
                &publication("{\"v\":2}", Some(&next), "i"),
                started,
            )
            .await
            .unwrap();
        let partial = store
            .stage_taste_generation(
                &alice,
                &base,
                &publication("{\"v\":3}", Some(&next), "i"),
                started,
            )
            .await
            .unwrap();
        discover_taste_parts::Entity::delete_many()
            .filter(discover_taste_parts::Column::Generation.eq(partial.generation.clone()))
            .filter(discover_taste_parts::Column::Seq.eq(1))
            .exec(store.db())
            .await
            .unwrap();
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.taste_json, "{\"v\":1}", "{name}");
        assert_eq!(taste.profile_json.as_deref(), Some(good.as_str()), "{name}");

        // The incomplete one is refused and changes nothing.
        let refused = store
            .activate_taste_generation(&partial, &base, &TasteInputFence::default(), now_ms())
            .await
            .unwrap();
        assert_eq!(refused, Activation::Superseded, "{name}");
        assert_eq!(base_of(&store, &alice).await, base, "{name}");

        // Before the abandon age a sweep (even past the reader grace)
        // keeps both: they may still be in flight.
        store
            .sweep_taste_generations(&alice.key(), started + TASTE_ABANDON_AFTER_MS - 1)
            .await
            .unwrap();
        let generations = taste_generations(&store).await;
        assert!(generations.contains(&stopped.generation), "{name}");
        assert!(generations.contains(&partial.generation), "{name}");

        // At the abandon age both go; the active ones stay, whatever
        // their age, and so does another subject's.
        store
            .sweep_taste_generations(&alice.key(), started + 10 * TASTE_ABANDON_AFTER_MS)
            .await
            .unwrap();
        let generations = taste_generations(&store).await;
        assert!(!generations.contains(&stopped.generation), "{name}");
        assert!(!generations.contains(&partial.generation), "{name}");
        let pieced = pieced_generations(&store).await;
        assert!(!pieced.contains(&stopped.generation), "{name}");
        assert!(!pieced.contains(&partial.generation), "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.profile_json.as_deref(), Some(good.as_str()), "{name}");
        let bobs = store.get_discover_taste(&bob).await.unwrap().unwrap();
        assert_eq!(bobs.profile_json.as_deref(), Some(good.as_str()), "{name}");

        // The stopped writer wakes up: its generation was abandoned, so
        // it cannot be activated and leaves nothing behind.
        let stale = store
            .activate_taste_generation(&stopped, &base, &TasteInputFence::default(), now_ms())
            .await
            .unwrap();
        assert_eq!(stale, Activation::Superseded, "{name}");
        assert_eq!(base_of(&store, &alice).await, base, "{name}");
    }
}

/// A staged generation records the base it was staged against, a
/// sweep leaves a staging younger than the abandon age alone while it
/// is waiting, and a build whose inputs changed while it ran is not
/// published.
#[tokio::test]
async fn a_taste_build_is_published_only_over_its_base_with_unchanged_inputs() {
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);
        let wide = wide_profile('w');
        let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", None).await;
        let base = base_of(&store, &alice).await;

        // Staged, then waiting past the reader grace but short of the
        // abandon age while another subject's sweep and its own run.
        let staged = store
            .stage_taste_generation(
                &alice,
                &base,
                &publication("{\"v\":2}", Some(&wide), "i"),
                now_ms(),
            )
            .await
            .unwrap();
        let row = discover_taste_generations::Entity::find()
            .filter(discover_taste_generations::Column::Generation.eq(staged.generation.clone()))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.base_generation, base.generation(), "{name}");
        store
            .sweep_taste_generations(&alice.key(), now_ms() + 2 * TASTE_READER_GRACE_MS)
            .await
            .unwrap();
        let live = store
            .activate_taste_generation(&staged, &base, &TasteInputFence::default(), now_ms())
            .await
            .unwrap();
        assert_eq!(live, Activation::Active(TasteRevision(2)), "{name}");

        // The inputs moved while the build ran: nothing is published
        // and the staged generation is withdrawn at once.
        store
            .bump_taste_inputs(super::super::taste_inputs::TasteInputKey::Catalog)
            .await
            .unwrap();
        let before = taste_generations(&store).await;
        let moved = store
            .publish_discover_taste(
                &alice,
                base_of(&store, &alice).await,
                publication("{\"v\":3}", Some(&wide), "inputs-at-start"),
                || async { Ok(TasteInputDigest::new("inputs-now")) },
            )
            .await
            .unwrap();
        assert_eq!(moved, TastePublished::InputsChanged, "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.taste_json, "{\"v\":2}", "{name}");
        assert_eq!(taste_generations(&store).await, before, "{name}");

        // An error while digesting leaves the active taste alone too.
        let failed = store
            .publish_discover_taste(
                &alice,
                base_of(&store, &alice).await,
                publication("{\"v\":4}", None, "i"),
                || async { Err(LibraryError::Unavailable("embedder".into())) },
            )
            .await;
        assert!(failed.is_err(), "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.taste_json, "{\"v\":2}", "{name}");
    }
}

/// A publication at the fence read now, with `digest` as its inputs.
async fn fenced<'a>(
    store: &LibraryStore,
    subject: &DiscoverSubject,
    taste_json: &'a str,
    digest: &str,
) -> TastePublication<'a> {
    TastePublication {
        built_at: store.taste_input_fence(subject).await.unwrap(),
        ..publication(taste_json, None, digest)
    }
}

/// A feed is stored only while what it was ranked by stands: a
/// ranking that read its inputs before a decision, or ranked by a
/// taste since replaced, does not store over a newer one, and its
/// pieces are dropped.
#[tokio::test]
async fn a_feed_ranked_before_a_change_is_not_stored_under_every_profile() {
    use super::super::taste_inputs::TasteInputKey;
    use crate::test_support::{sqlite, Profile};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);
        let guard = |inputs: TasteInputFence, profile: i64| FeedGuard {
            inputs,
            profile: TasteRevision(profile),
        };
        let put = |json: &'static str, guard: FeedGuard| {
            let store = &store;
            let alice = &alice;
            async move {
                store
                    .put_discover_feed_if_current(alice, json, SeedScope::Own, None, &guard, true)
                    .await
                    .unwrap()
            }
        };
        let stored = || async {
            store
                .get_discover_feed(&alice)
                .await
                .unwrap()
                .map(|feed| feed.feed_json)
        };
        let start = store.taste_input_fence(&alice).await.unwrap();
        assert_eq!(store.discover_taste_revision(&alice).await.unwrap(), None);
        // No taste at all: nothing it could have been ranked by.
        assert!(!put("{\"n\":0}", guard(start, 1)).await, "{name}");
        assert_eq!(stored().await, None, "{name}");

        let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", None).await;
        assert_eq!(
            store.discover_taste_revision(&alice).await.unwrap(),
            Some(TasteRevision(1)),
            "{name}"
        );
        // The first feed creates the row; the next replaces it.
        assert!(put("{\"n\":1}", guard(start, 1)).await, "{name}");
        assert!(put("{\"n\":2}", guard(start, 1)).await, "{name}");
        assert_eq!(stored().await.as_deref(), Some("{\"n\":2}"), "{name}");

        // Each decision counter refuses a ranking from before it, and
        // lets one from after it through; a catalog counter does not.
        let alice_key = alice.key();
        let mut at = start;
        for key in [
            TasteInputKey::Subject(&alice_key),
            TasteInputKey::Scope,
            TasteInputKey::Evidence,
        ] {
            store.bump_taste_inputs(key).await.unwrap();
            assert!(!put("{\"old\":1}", guard(at, 1)).await, "{name} {key:?}");
            assert_eq!(stored().await.as_deref(), Some("{\"n\":2}"), "{name}");
            at = store.taste_input_fence(&alice).await.unwrap();
            assert!(put("{\"n\":2}", guard(at, 1)).await, "{name} {key:?}");
        }
        store
            .bump_taste_inputs(TasteInputKey::Catalog)
            .await
            .unwrap();
        assert!(put("{\"n\":3}", guard(at, 1)).await, "{name}");
        // Someone else's choice is not this subject's.
        store
            .bump_taste_inputs(TasteInputKey::Subject("user:2"))
            .await
            .unwrap();
        assert!(put("{\"n\":3}", guard(at, 1)).await, "{name}");

        // A newer taste: the ranking by the older one finishes last
        // and is refused, wide feed and all.
        let base = base_of(&store, &alice).await;
        let _ = publish(&store, &alice, base, "{\"v\":2}", None).await;
        let at = store.taste_input_fence(&alice).await.unwrap();
        assert!(put("{\"n\":4}", guard(at, 2)).await, "{name}");
        let wide = "w".repeat(300_000);
        assert!(
            !store
                .put_discover_feed_if_current(
                    &alice,
                    &wide,
                    SeedScope::Own,
                    None,
                    &guard(at, 1),
                    true
                )
                .await
                .unwrap(),
            "{name}"
        );
        assert_eq!(stored().await.as_deref(), Some("{\"n\":4}"), "{name}");
        assert_eq!(
            discover_feed_parts::Entity::find()
                .count(store.db())
                .await
                .unwrap(),
            0,
            "{name}: the refused feed's pieces are dropped"
        );
        assert!(
            store
                .put_discover_feed_if_current(
                    &alice,
                    &wide,
                    SeedScope::Own,
                    None,
                    &guard(at, 2),
                    true
                )
                .await
                .unwrap(),
            "{name}"
        );
        assert_eq!(stored().await.as_deref(), Some(wide.as_str()), "{name}");
    }
}

/// The fence is checked by the statement that activates: a decision
/// made after the inputs were verified, and before activation, keeps
/// the generation from becoming active, whichever decision it is, and
/// the last good generation stays.
#[tokio::test]
async fn a_decision_after_verification_refuses_the_activation_under_every_profile() {
    use super::super::taste_inputs::TasteInputKey;
    use crate::test_support::{sqlite, Profile};
    use crate::{LibraryPrior, TasteWorkId};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);
        let _ = publish(&store, &alice, TasteBase::Absent, "{\"v\":1}", None).await;
        let work = TasteWorkId::parse("w1").unwrap();
        for step in 0..5 {
            let base = base_of(&store, &alice).await;
            let before = taste_generations(&store).await;
            let staged = store
                .stage_taste_generation(
                    &alice,
                    &base,
                    &publication("{\"v\":2}", None, "i"),
                    now_ms(),
                )
                .await
                .unwrap();
            // Verified: the inputs are as the build read them.
            let verified = store.taste_input_fence(&alice).await.unwrap();
            // Then the person, or an administrator, decides.
            match step {
                0 => assert!(
                    store
                        .set_taste_exclusion(&alice, &work, true)
                        .await
                        .unwrap(),
                    "{name}"
                ),
                1 => assert!(
                    store
                        .set_taste_library_prior(&alice, LibraryPrior::Off)
                        .await
                        .unwrap(),
                    "{name}"
                ),
                2 => assert!(store.reset_taste_choices(&alice).await.unwrap(), "{name}"),
                3 => store.bump_taste_inputs(TasteInputKey::Scope).await.unwrap(),
                _ => store
                    .bump_taste_inputs(TasteInputKey::Evidence)
                    .await
                    .unwrap(),
            }
            let refused = store
                .activate_taste_generation(&staged, &base, &verified, now_ms())
                .await
                .unwrap();
            assert_eq!(refused, Activation::InputsMoved, "{name} step {step}");
            store.withdraw_taste_generation(&staged).await.unwrap();
            let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
            assert_eq!(taste.taste_json, "{\"v\":1}", "{name} step {step}");
            assert_eq!(
                taste_generations(&store).await,
                before,
                "{name} step {step}"
            );
        }
        // Another person's choice is no input of hers.
        let base = base_of(&store, &alice).await;
        let staged = store
            .stage_taste_generation(
                &alice,
                &base,
                &publication("{\"v\":2}", None, "i"),
                now_ms(),
            )
            .await
            .unwrap();
        let verified = store.taste_input_fence(&alice).await.unwrap();
        assert!(
            store
                .set_taste_exclusion(&DiscoverSubject::User(2), &work, true)
                .await
                .unwrap(),
            "{name}"
        );
        // Nor does a catalog write keep a verified taste back.
        store
            .bump_taste_inputs(TasteInputKey::Catalog)
            .await
            .unwrap();
        let live = store
            .activate_taste_generation(&staged, &base, &verified, now_ms())
            .await
            .unwrap();
        assert_eq!(live, Activation::Active(TasteRevision(2)), "{name}");
        // The fence is on the generation, and the catalog write
        // after it shows a reader the taste is from before it.
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.input_fence, Some(verified), "{name}");
        let now = store.taste_input_fence(&alice).await.unwrap();
        assert!(now.same_decisions(&verified), "{name}");
        assert_ne!(now, verified, "{name}");
    }
}

/// A publication reads its inputs again only when a revision moved,
/// verifies again when a decision lands between its verification and
/// its activation, and gives up, leaving the active taste alone, when
/// they keep landing.
#[tokio::test]
async fn a_publication_verifies_again_when_a_decision_lands_under_every_profile() {
    use super::super::taste_inputs::TasteInputKey;
    use crate::test_support::{sqlite, Profile};
    use crate::TasteWorkId;
    use std::sync::atomic::{AtomicUsize, Ordering};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = sqlite::memory(profile).await.into_store();
        let alice = DiscoverSubject::User(1);

        // Nothing moved: the inputs are not read again.
        let asked = AtomicUsize::new(0);
        let first = store
            .publish_discover_taste(
                &alice,
                TasteBase::Absent,
                fenced(&store, &alice, "{\"v\":1}", "a").await,
                || async {
                    asked.fetch_add(1, Ordering::SeqCst);
                    Ok(TasteInputDigest::new("a"))
                },
            )
            .await
            .unwrap();
        assert_eq!(first, TastePublished::Active(TasteRevision(1)), "{name}");
        assert_eq!(asked.load(Ordering::SeqCst), 0, "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(
            taste.input_fence,
            Some(store.taste_input_fence(&alice).await.unwrap()),
            "{name}"
        );

        // The catalog moved while it was built and the digest is the
        // same; a work is left out right after that verification.
        // The activation refuses, the inputs are read again, and
        // they are no longer what was built from.
        let publication = fenced(&store, &alice, "{\"v\":2}", "a").await;
        store
            .bump_taste_inputs(TasteInputKey::Catalog)
            .await
            .unwrap();
        let asked = AtomicUsize::new(0);
        let work = TasteWorkId::parse("w1").unwrap();
        let before = taste_generations(&store).await;
        let moved = store
            .publish_discover_taste(
                &alice,
                base_of(&store, &alice).await,
                publication,
                || async {
                    if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                        store.set_taste_exclusion(&alice, &work, true).await?;
                        Ok(TasteInputDigest::new("a"))
                    } else {
                        Ok(TasteInputDigest::new("a without w1"))
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(moved, TastePublished::InputsChanged, "{name}");
        assert_eq!(asked.load(Ordering::SeqCst), 2, "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.taste_json, "{\"v\":1}", "{name}");
        assert_eq!(taste_generations(&store).await, before, "{name}");

        // Decisions that do not change the digest and land once: the
        // second verification activates.
        let publication = fenced(&store, &alice, "{\"v\":3}", "b").await;
        store
            .bump_taste_inputs(TasteInputKey::Catalog)
            .await
            .unwrap();
        let asked = AtomicUsize::new(0);
        let landed = store
            .publish_discover_taste(
                &alice,
                base_of(&store, &alice).await,
                publication,
                || async {
                    if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                        store.bump_taste_inputs(TasteInputKey::Evidence).await?;
                    }
                    Ok(TasteInputDigest::new("b"))
                },
            )
            .await
            .unwrap();
        assert_eq!(landed, TastePublished::Active(TasteRevision(2)), "{name}");
        assert_eq!(asked.load(Ordering::SeqCst), 2, "{name}");
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(
            taste.input_fence,
            Some(store.taste_input_fence(&alice).await.unwrap()),
            "{name}"
        );

        // They land every time: it gives up after a few rounds.
        let publication = fenced(&store, &alice, "{\"v\":4}", "c").await;
        store
            .bump_taste_inputs(TasteInputKey::Catalog)
            .await
            .unwrap();
        let asked = AtomicUsize::new(0);
        let before = taste_generations(&store).await;
        let busy = store
            .publish_discover_taste(
                &alice,
                base_of(&store, &alice).await,
                publication,
                || async {
                    asked.fetch_add(1, Ordering::SeqCst);
                    store.bump_taste_inputs(TasteInputKey::Scope).await?;
                    Ok(TasteInputDigest::new("c"))
                },
            )
            .await
            .unwrap();
        assert_eq!(busy, TastePublished::InputsChanged, "{name}");
        assert_eq!(
            asked.load(Ordering::SeqCst),
            TASTE_VERIFY_ATTEMPTS,
            "{name}"
        );
        let taste = store.get_discover_taste(&alice).await.unwrap().unwrap();
        assert_eq!(taste.taste_json, "{\"v\":3}", "{name}");
        assert_eq!(taste_generations(&store).await, before, "{name}");
    }
}
