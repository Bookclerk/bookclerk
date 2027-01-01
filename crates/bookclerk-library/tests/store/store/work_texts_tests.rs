use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::*;
use crate::test_support::{sqlite, uncapped, Profile};
use crate::{NewBook, WorkEnrichment};

/// Text of about `bytes` bytes, multibyte so a piece's byte and
/// character counts differ.
fn long_text(bytes: usize) -> String {
    let mut out = String::new();
    while out.len() < bytes {
        out.push_str("é—x ");
    }
    out
}

/// A store under `profile` holding one work; answers the work's id.
async fn one_work(profile: Profile) -> (LibraryStore, String) {
    let store = sqlite::memory(profile).await.into_store();
    store
        .upsert_account("audible", "a1", "us", None, true, "audible")
        .await
        .unwrap();
    let book = NewBook::minimal("B00X", "a1", "US", "Dune");
    let record = store.upsert_book(&book).await.unwrap();
    let work_id = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    (store, work_id)
}

/// Every stored piece, in key order.
async fn pieces(store: &LibraryStore) -> Vec<work_text_parts::Model> {
    let mut rows = uncapped(work_text_parts::Entity::find().all(store.db()))
        .await
        .unwrap();
    rows.sort_by(|a, b| (&a.version, &a.field, a.seq).cmp(&(&b.version, &b.field, b.seq)));
    rows
}

#[tokio::test]
async fn long_work_texts_are_stored_in_pieces_under_every_profile() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let (store, work_id) = one_work(profile).await;
        let piece = crate::store_support::chunk_bytes(store.db_capabilities());
        let description = long_text(piece.saturating_mul(3).min(12_000));
        let subjects = long_text(piece.min(900));
        let categories = String::from("Science Fiction");
        store
            .set_work_enrichment(
                &work_id,
                &WorkEnrichment {
                    description: Some(description.clone()),
                    subjects: Some(subjects.clone()),
                    categories: Some(categories.clone()),
                    cover_url: Some("https://covers.example/dune.jpg".into()),
                },
            )
            .await
            .unwrap();
        let work = store.get_work(&work_id).await.unwrap().unwrap();
        assert_eq!(
            work.description.as_deref(),
            Some(description.as_str()),
            "{name}"
        );
        assert_eq!(work.subjects.as_deref(), Some(subjects.as_str()), "{name}");
        assert_eq!(
            work.categories.as_deref(),
            Some(categories.as_str()),
            "{name}"
        );
        let row = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
            .await
            .unwrap()
            .unwrap();
        let stored = pieces(&store).await;
        if description.len() > piece {
            assert_eq!(row.description.as_deref(), Some(""), "{name}");
            assert!(row.text_version.is_some(), "{name}");
            assert!(stored.iter().all(|p| p.body.len() <= piece), "{name}");
            assert!(
                stored
                    .iter()
                    .all(|p| Some(&p.version) == row.text_version.as_ref()),
                "{name}"
            );
        } else {
            assert!(row.text_version.is_none(), "{name}");
            assert!(stored.is_empty(), "{name}");
        }
        // The row fits one reply under the profile.
        assert!(
            store.list_works_page(None, 10).await.unwrap().len() == 1,
            "{name}"
        );

        // A short description takes the texts inline again and drops
        // every piece.
        store
            .set_work_enrichment(
                &work_id,
                &WorkEnrichment {
                    description: Some("Spice.".into()),
                    subjects: Some("Desert".into()),
                    ..WorkEnrichment::default()
                },
            )
            .await
            .unwrap();
        let work = store.get_work(&work_id).await.unwrap().unwrap();
        assert_eq!(work.description.as_deref(), Some("Spice."), "{name}");
        assert_eq!(
            work.categories.as_deref(),
            Some(categories.as_str()),
            "{name}"
        );
        assert!(pieces(&store).await.is_empty(), "{name}");
    }
}

/// The editions `edition_updated` events name a new description of.
async fn described_events(store: &LibraryStore) -> Vec<String> {
    text_events(store, "description").await
}

/// The editions named in updates to a work's `field`.
async fn text_events(store: &LibraryStore, field: &str) -> Vec<String> {
    uncapped(
        crate::entities::domain_events::Entity::find()
            .filter(crate::entities::domain_events::Column::EventType.eq("edition_updated"))
            .all(store.db()),
    )
    .await
    .unwrap()
    .iter()
    .map(|event| serde_json::from_str::<serde_json::Value>(&event.payload).unwrap())
    .filter(|payload| payload["fields"] == serde_json::json!([field]))
    .map(|payload| payload["editionId"].as_str().unwrap().to_string())
    .collect()
}

#[tokio::test]
async fn a_new_description_of_a_held_work_is_announced_under_every_profile() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let (store, work_id) = one_work(profile).await;
        let describe = |text: Option<&str>, subjects: &str| WorkEnrichment {
            description: text.map(Into::into),
            subjects: Some(subjects.into()),
            ..WorkEnrichment::default()
        };
        assert!(described_events(&store).await.is_empty(), "{name}");
        store
            .set_work_enrichment(&work_id, &describe(Some("Spice."), "Desert"))
            .await
            .unwrap();
        let first = described_events(&store).await;
        assert_eq!(first.len(), 1, "{name}");
        // A subject-only change refreshes search once, without announcing
        // a new description or repeating the event on a retry.
        for _ in 0..2 {
            store
                .set_work_enrichment(&work_id, &describe(Some("Spice."), "Sand"))
                .await
                .unwrap();
        }
        assert_eq!(text_events(&store, "subjects").await, first, "{name}");
        store
            .set_work_enrichment(
                &work_id,
                &WorkEnrichment {
                    categories: Some("Science Fiction".into()),
                    ..WorkEnrichment::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(text_events(&store, "categories").await, first, "{name}");
        assert_eq!(described_events(&store).await, first, "{name}");
        store
            .set_work_enrichment(&work_id, &describe(Some("Spice and sand."), "Sand"))
            .await
            .unwrap();
        assert_eq!(described_events(&store).await.len(), 2, "{name}");
        // A work nobody holds is announced to nobody.
        store
            .remove_account_holdings("audible", "a1", crate::HoldingSelection::All)
            .await
            .unwrap();
        store
            .set_work_enrichment(&work_id, &describe(Some("Sand."), "Sand"))
            .await
            .unwrap();
        assert_eq!(described_events(&store).await.len(), 2, "{name}");
    }
}

#[tokio::test]
async fn a_write_over_a_changed_row_drops_what_it_staged() {
    let (store, work_id) = one_work(Profile::Minimum).await;
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    let stale = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
        .await
        .unwrap()
        .unwrap();
    store
        .set_work_enrichment(
            &work_id,
            &WorkEnrichment {
                description: Some("Spice.".into()),
                ..WorkEnrichment::default()
            },
        )
        .await
        .unwrap();
    let applied = store
        .swap_work_texts(
            &stale,
            &WorkTexts {
                description: Some(long_text(piece * 2)),
                ..WorkTexts::default()
            },
        )
        .await
        .unwrap();
    assert!(!applied);
    assert!(pieces(&store).await.is_empty());
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_eq!(work.description.as_deref(), Some("Spice."));
    assert!(!store
        .update_work_texts("no-such-work", |_| None)
        .await
        .unwrap());
}

#[tokio::test]
async fn long_categories_are_stored_in_pieces_and_read_back() {
    let (store, work_id) = one_work(Profile::Minimum).await;
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    let categories = long_text(piece * 2);
    store
        .set_work_enrichment(
            &work_id,
            &WorkEnrichment {
                categories: Some(categories.clone()),
                ..WorkEnrichment::default()
            },
        )
        .await
        .unwrap();
    let stored = pieces(&store).await;
    assert!(!stored.is_empty());
    assert!(stored.iter().all(|p| p.field == "categories"));
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_eq!(work.categories.as_deref(), Some(categories.as_str()));
}

#[tokio::test]
async fn a_row_read_before_its_texts_were_replaced_is_read_again() {
    let (store, work_id) = one_work(Profile::Minimum).await;
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    let enrich = |description: String| WorkEnrichment {
        description: Some(description),
        ..WorkEnrichment::default()
    };
    store
        .set_work_enrichment(&work_id, &enrich(long_text(piece * 2)))
        .await
        .unwrap();
    let stale = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
        .await
        .unwrap()
        .unwrap();
    let replacement = format!("{} Arrakis.", long_text(piece * 2));
    store
        .set_work_enrichment(&work_id, &enrich(replacement.clone()))
        .await
        .unwrap();
    let mut rows = [stale];
    store.complete_work_texts(&mut rows).await.unwrap();
    let [row] = rows;
    assert_eq!(row.description.as_deref(), Some(replacement.as_str()));
    assert!(row.text_version.is_none());
}

#[tokio::test]
async fn a_work_removed_while_its_texts_were_read_is_refused() {
    let (store, work_id) = one_work(Profile::Minimum).await;
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    store
        .set_work_enrichment(
            &work_id,
            &WorkEnrichment {
                description: Some(long_text(piece * 2)),
                ..WorkEnrichment::default()
            },
        )
        .await
        .unwrap();
    let read = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
        .await
        .unwrap()
        .unwrap();
    uncapped(work_text_parts::Entity::delete_many().exec(store.db()))
        .await
        .unwrap();
    uncapped(works::Entity::delete_by_id(work_id.clone()).exec(store.db()))
        .await
        .unwrap();
    let mut rows = [read];
    let err = store.complete_work_texts(&mut rows).await.unwrap_err();
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_work_that_keeps_changing_is_refused() {
    use sea_orm::sea_query::Expr;

    let (store, work_id) = one_work(Profile::Minimum).await;
    let db = store.db().clone();
    let err = store
        .update_work_texts(&work_id, |row| {
            // Another write changes the row after every read.
            let bumped = format!("{}+", row.updated_at);
            let id = row.id.clone();
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async {
                    works::Entity::update_many()
                        .col_expr(works::Column::UpdatedAt, Expr::value(bumped))
                        .filter(works::Column::Id.eq(id))
                        .exec(&db)
                        .await
                        .unwrap();
                });
            });
            Some(WorkTexts {
                description: Some("Spice.".into()),
                ..WorkTexts::default()
            })
        })
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Conflict(_)), "{err:?}");
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_ne!(work.description.as_deref(), Some("Spice."));
}

#[tokio::test]
async fn a_failed_staging_batch_drops_what_it_staged() {
    let kit = sqlite::memory(Profile::Minimum).await;
    let store = kit.store();
    store
        .upsert_account("audible", "a1", "us", None, true, "audible")
        .await
        .unwrap();
    let record = store
        .upsert_book(&NewBook::minimal("B00X", "a1", "US", "Dune"))
        .await
        .unwrap();
    let work_id = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    // The first staging batch is applied but its reply is lost.
    kit.lose_next_replies(1);
    let err = store
        .set_work_enrichment(
            &work_id,
            &WorkEnrichment {
                description: Some(long_text(piece * 40)),
                ..WorkEnrichment::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
    assert!(pieces(store).await.is_empty());
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert!(work.description.is_none());
}

#[tokio::test]
async fn texts_that_escape_wider_still_fit_one_reply_under_every_profile() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let (store, work_id) = one_work(profile).await;
        let piece = crate::store_support::chunk_bytes(store.db_capabilities());
        // Each text fits one cell as stored but takes twice its bytes,
        // or more, once a reply escapes it.
        let escaped = |fill: &str| {
            let mut text = String::from("\u{1}\"");
            while text.len() < piece.min(1_500) {
                text.push_str(fill);
            }
            text.truncate(piece.min(1_500));
            text
        };
        let texts = WorkEnrichment {
            description: Some(escaped("\\")),
            subjects: Some(escaped("\"")),
            categories: Some(escaped("\n")),
            cover_url: None,
        };
        store.set_work_enrichment(&work_id, &texts).await.unwrap();
        let work = store.get_work(&work_id).await.unwrap().unwrap();
        assert_eq!(work.description, texts.description, "{name}");
        assert_eq!(work.subjects, texts.subjects, "{name}");
        assert_eq!(work.categories, texts.categories, "{name}");
        let listed = store.list_works_page(None, 10).await.unwrap();
        assert_eq!(listed.len(), 1, "{name}");
    }
}

#[tokio::test]
async fn a_swap_never_names_a_version_missing_pieces() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let (store, work_id) = one_work(profile).await;
        let row = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
            .await
            .unwrap()
            .unwrap();
        // A swap that lands after its own clean-up dropped its pieces.
        let reply = store
            .execute_host_batch(batch::request(
                "work-texts-late",
                vec![batch::exec(
                    PUBLISH_SQL,
                    vec![
                        batch::text(""),
                        batch::text_opt(None),
                        batch::text_opt(None),
                        batch::text_opt(None),
                        batch::text("gone"),
                        batch::text(&now_str()),
                        batch::text(&row.id),
                        batch::text(&row.updated_at),
                        batch::text(""),
                        batch::text(&row.id),
                        batch::text("gone"),
                        batch::int(2),
                    ],
                )],
            ))
            .await
            .unwrap();
        assert_eq!(batch::rows_affected(&reply, 0), 0, "{name}");
        let after = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
            .await
            .unwrap()
            .unwrap();
        assert!(after.text_version.is_none(), "{name}");
        assert!(store.get_work(&work_id).await.is_ok(), "{name}");
    }
}

#[tokio::test]
async fn a_failed_publication_keeps_only_what_a_row_names() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        for lost_reply in [false, true] {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            store
                .upsert_account("audible", "a1", "us", None, true, "audible")
                .await
                .unwrap();
            let record = store
                .upsert_book(&NewBook::minimal("B00X", "a1", "US", "Dune"))
                .await
                .unwrap();
            let work_id = store
                .work_of_holding(&record.holding_id)
                .await
                .unwrap()
                .unwrap();
            let piece = crate::store_support::chunk_bytes(store.db_capabilities());
            let description = long_text(piece.saturating_mul(3).min(12_000));
            // Staging succeeds; only the batch that names the pieces
            // fails, before it applies or with its reply lost.
            kit.aim_faults_at(Some("UPDATE works SET description"));
            if lost_reply {
                kit.lose_next_replies(1);
            } else {
                kit.lock_next_requests(1);
            }
            let err = store
                .set_work_enrichment(
                    &work_id,
                    &WorkEnrichment {
                        description: Some(description.clone()),
                        ..WorkEnrichment::default()
                    },
                )
                .await
                .unwrap_err();
            kit.aim_faults_at(None);
            assert!(
                matches!(err, LibraryError::Unavailable(_)),
                "{name}: {err:?}"
            );
            let work = store.get_work(&work_id).await.unwrap().unwrap();
            let row = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
                .await
                .unwrap()
                .unwrap();
            let stored = pieces(store).await;
            if lost_reply {
                // The publication applied: its pieces stay and read back.
                assert_eq!(
                    work.description.as_deref(),
                    Some(description.as_str()),
                    "{name}"
                );
                if description.len() > piece {
                    assert!(!stored.is_empty(), "{name}");
                }
                assert!(
                    stored
                        .iter()
                        .all(|p| Some(&p.version) == row.text_version.as_ref()),
                    "{name}"
                );
            } else {
                // Nothing was published: the staged pieces are gone.
                assert!(work.description.is_none(), "{name}");
                assert!(row.text_version.is_none(), "{name}");
                assert!(stored.is_empty(), "{name}");
            }
        }
    }
}

#[tokio::test]
async fn a_losing_write_keeps_pieces_another_write_is_staging() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};

    let (store, work_id) = one_work(Profile::Minimum).await;
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    let stale = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
        .await
        .unwrap()
        .unwrap();
    store
        .set_work_enrichment(
            &work_id,
            &WorkEnrichment {
                description: Some("Spice.".into()),
                ..WorkEnrichment::default()
            },
        )
        .await
        .unwrap();
    // Another write has staged its pieces and not swapped yet.
    work_text_parts::ActiveModel {
        work_id: Set(work_id.clone()),
        version: Set("staging".into()),
        field: Set("description".into()),
        seq: Set(0),
        parts: Set(1),
        body: Set("Arrakis.".into()),
    }
    .insert(store.db())
    .await
    .unwrap();
    let applied = store
        .swap_work_texts(
            &stale,
            &WorkTexts {
                description: Some(long_text(piece * 2)),
                ..WorkTexts::default()
            },
        )
        .await
        .unwrap();
    assert!(!applied);
    let left = pieces(&store).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].version, "staging");
}

#[tokio::test]
async fn the_same_work_twice_is_completed_twice() {
    let (store, work_id) = one_work(Profile::Minimum).await;
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    let description = long_text(piece * 2);
    store
        .set_work_enrichment(
            &work_id,
            &WorkEnrichment {
                description: Some(description.clone()),
                ..WorkEnrichment::default()
            },
        )
        .await
        .unwrap();
    let row = uncapped(works::Entity::find_by_id(work_id.clone()).one(store.db()))
        .await
        .unwrap()
        .unwrap();
    let mut rows = [row.clone(), row.clone()];
    store.complete_work_texts(&mut rows).await.unwrap();
    for row in rows {
        assert_eq!(row.description.as_deref(), Some(description.as_str()));
    }
    // More copies than one lookup takes: the pieces are still read once.
    let mut rows = vec![row; store.wide_lookup_chunk() * 2 + 1];
    store.complete_work_texts(&mut rows).await.unwrap();
    for row in rows {
        assert_eq!(row.description.as_deref(), Some(description.as_str()));
    }
}

#[tokio::test]
async fn a_work_missing_a_piece_is_read_again_then_refused() {
    let (store, work_id) = one_work(Profile::Minimum).await;
    let piece = crate::store_support::chunk_bytes(store.db_capabilities());
    store
        .set_work_enrichment(
            &work_id,
            &WorkEnrichment {
                description: Some(long_text(piece * 3)),
                ..WorkEnrichment::default()
            },
        )
        .await
        .unwrap();
    uncapped(
        work_text_parts::Entity::delete_many()
            .filter(work_text_parts::Column::Seq.eq(1))
            .exec(store.db()),
    )
    .await
    .unwrap();
    let err = store.get_work(&work_id).await.unwrap_err();
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
}

/// Texts that fit a request of their own but not a shared batch are written
/// alone, and never cost the other works of the page theirs.
#[tokio::test]
async fn a_text_too_long_for_a_shared_batch_is_written_alone() {
    let (store, first) = one_work(Profile::ALL[0]).await;
    let record = store
        .upsert_book(&NewBook::minimal("B00Y", "a1", "US", "Emma"))
        .await
        .unwrap();
    let second = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    let mut caps = store.db_capabilities().clone();
    caps.max_request_bytes = 16 * 1024;
    let store = store.with_db_capabilities(caps);
    // From well within a shared batch to over what one request carries.
    for bytes in (12_000..17_000).step_by(250) {
        let changes = std::collections::BTreeMap::from([
            (first.clone(), "a".repeat(bytes)),
            (second.clone(), format!("Short {bytes}")),
        ]);
        store
            .update_many_work_texts(&changes, |_, description| {
                Some(WorkTexts {
                    description: Some(description.clone()),
                    ..WorkTexts::default()
                })
            })
            .await
            .unwrap();
        for (id, description) in &changes {
            let work = store.get_work(id).await.unwrap().unwrap();
            assert_eq!(work.description.as_ref(), Some(description), "{bytes}");
        }
    }
}

/// Works described together are announced like one described alone: once
/// each, and only those whose description is new and that someone holds.
#[tokio::test]
async fn new_descriptions_written_together_are_announced_under_every_profile() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let (store, first) = one_work(profile).await;
        let mut ids = vec![first];
        for (asin, title) in [("B00Y", "Emma"), ("B00Z", "Persuasion")] {
            let record = store
                .upsert_book(&NewBook::minimal(asin, "a1", "US", title))
                .await
                .unwrap();
            let work = store.work_of_holding(&record.holding_id).await.unwrap();
            ids.push(work.unwrap());
        }
        // The third is a work nobody holds any more.
        store
            .remove_account_holdings(
                "audible",
                "a1",
                crate::HoldingSelection::Products(&["B00Z".into()]),
            )
            .await
            .unwrap();
        let describe = |texts: [&str; 3]| {
            let changes: std::collections::BTreeMap<String, String> =
                ids.iter().cloned().zip(texts.map(String::from)).collect();
            let store = &store;
            async move {
                store
                    .update_many_work_texts(&changes, |_, description| {
                        Some(WorkTexts {
                            description: Some(description.clone()),
                            ..WorkTexts::default()
                        })
                    })
                    .await
                    .unwrap();
            }
        };
        describe(["Spice.", "Matches.", "Letters."]).await;
        let announced = described_events(&store).await;
        assert_eq!(announced.len(), 2, "{name}");
        assert_ne!(announced[0], announced[1], "{name}");
        describe(["Spice.", "Matchmaking.", "A letter."]).await;
        assert_eq!(described_events(&store).await.len(), 3, "{name}");
    }
}
