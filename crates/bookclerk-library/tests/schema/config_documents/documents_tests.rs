use sea_orm::EntityTrait;

use super::*;
use crate::secrets::EncryptedSecretRecord;
use crate::test_support::{sqlite, uncapped, Profile};

/// A JSON document of about `bytes` bytes, multibyte so a piece's byte
/// and character counts differ.
/// The host minimums with 1 KiB cells: a configuration document fits one
/// cell of every adapter, so only caps no adapter may advertise reach
/// the piece path.
fn narrow_cells() -> bookclerk_plugin_abi::DbCapabilities {
    let mut caps = bookclerk_plugin_abi::DbCapabilities::host_minimum();
    caps.max_cell_bytes = 1_024;
    caps
}

fn wide_document(bytes: usize) -> String {
    let mut note = String::new();
    while note.len() < bytes {
        note.push_str("é—x");
    }
    serde_json::json!({ "note": note }).to_string()
}

/// Every stored piece of `key`'s document, in key order.
async fn pieces(
    store: &LibraryStore,
    key: &DocumentKey,
) -> Vec<configuration_document_parts::Model> {
    let mut rows = uncapped(configuration_document_parts::Entity::find().all(store.db()))
        .await
        .unwrap();
    rows.retain(|row| row.namespace == key.namespace);
    rows.sort_by(|a, b| (&a.parts_id, a.seq).cmp(&(&b.parts_id, b.seq)));
    rows
}

/// The operator that writes the test documents.
fn operator() -> ConfigActor {
    ConfigActor::Operator { id: "cli".into() }
}

#[tokio::test]
async fn a_document_wider_than_a_piece_is_stored_in_pieces_under_every_profile() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let kit = sqlite::memory(profile).await;
        let store = kit.into_store();
        let key = DocumentKey::library("test.wide");
        let width = super::super::chunk_bytes(store.db_capabilities());
        let wide = wide_document(
            width
                .saturating_mul(3)
                .min(MAX_CONFIGURATION_DOCUMENT_BYTES - 64),
        );
        let stored = import_if_absent(&store, &operator(), &key, 1, &wide, "op-import")
            .await
            .unwrap();
        assert_eq!(stored.document_json, wide, "{name}");
        let row = uncapped(
            configuration_documents::Entity::find_by_id((
                key.scope_type.clone(),
                key.scope_id.clone(),
                key.namespace.clone(),
            ))
            .one(store.db()),
        )
        .await
        .unwrap()
        .unwrap();
        let first = pieces(&store, &key).await;
        if wide.len() > width {
            assert!(row.document_json.starts_with("op-import:"), "{name}");
            assert_eq!(
                i64::try_from(first.len()).unwrap(),
                row.document_parts,
                "{name}"
            );
            assert!(
                first.iter().all(|piece| piece.body.len() <= width),
                "{name}"
            );
        } else {
            assert_eq!(row.document_parts, 0, "{name}");
            assert!(first.is_empty(), "{name}");
        }

        // A wider replacement goes in under its own operation; the
        // earlier pieces are dropped once the row names the new ones.
        let wider = wide_document(
            width
                .saturating_mul(4)
                .min(MAX_CONFIGURATION_DOCUMENT_BYTES - 64),
        );
        let outcome = replace_document(&store, &operator(), &key, 1, 1, &wider, "op-wider")
            .await
            .unwrap();
        let ReplaceOutcome::Applied(applied) = outcome else {
            panic!("{name}: {outcome:?}");
        };
        assert_eq!(applied.document_json, wider, "{name}");
        assert!(
            pieces(&store, &key)
                .await
                .iter()
                .all(|piece| piece.parts_id.starts_with("op-wider:")),
            "{name}"
        );

        // A replacement that loses its revision check leaves the
        // stored document and drops the pieces it staged.
        let lost = replace_document(&store, &operator(), &key, 1, 1, &wide, "op-lost")
            .await
            .unwrap();
        assert_eq!(
            lost,
            ReplaceOutcome::Conflict {
                current_revision: 2
            },
            "{name}"
        );
        assert!(
            pieces(&store, &key)
                .await
                .iter()
                .all(|piece| piece.parts_id.starts_with("op-wider:")),
            "{name}"
        );
        assert_eq!(
            load_document(&store, &key)
                .await
                .unwrap()
                .unwrap()
                .document_json,
            wider,
            "{name}"
        );

        // An inline replacement drops every piece.
        let small = r#"{"note":"small"}"#;
        let outcome = replace_document(&store, &operator(), &key, 1, 2, small, "op-small")
            .await
            .unwrap();
        assert!(matches!(outcome, ReplaceOutcome::Applied(_)), "{name}");
        assert!(pieces(&store, &key).await.is_empty(), "{name}");
        assert_eq!(
            load_document(&store, &key)
                .await
                .unwrap()
                .unwrap()
                .document_json,
            small,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_replacement_that_loses_after_staging_keeps_other_writers_pieces() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let store = sqlite::memory(profile).await.into_store();
        let key = DocumentKey::library("test.wide");
        let width = super::super::chunk_bytes(store.db_capabilities());
        let first = wide_document(width.saturating_mul(3).min(8_000));
        let losing = wide_document(width.saturating_mul(3).min(8_000) + 7);
        let winning = wide_document(width.saturating_mul(3).min(8_000) + 13);
        import_if_absent(&store, &operator(), &key, 1, &first, "op-import")
            .await
            .unwrap();
        // The losing write reads revision 1, stages its pieces and
        // pauses before its swap.
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        arm_staged_pause(EmptyReceiptPause {
            operation_id: "op-race-lost".into(),
            arrived: arrived_tx,
            release: release_rx,
        })
        .await;
        let loser_store = store.clone();
        let loser_key = key.clone();
        let loser = bookclerk_config::task::spawn(async move {
            replace_document(
                &loser_store,
                &operator(),
                &loser_key,
                1,
                1,
                &losing,
                "op-race-lost",
            )
            .await
        });
        arrived_rx
            .await
            .expect("the losing write stages its pieces");
        // Another write commits revision 2 meanwhile.
        let won = replace_document(&store, &operator(), &key, 1, 1, &winning, "op-race-won")
            .await
            .unwrap();
        assert!(matches!(won, ReplaceOutcome::Applied(_)), "{name}: {won:?}");
        // A third write reads revision 2 and stages its pieces before the
        // losing write cleans up.
        let third_body = wide_document(width.saturating_mul(3).min(8_000) + 19);
        let (third_arrived_tx, third_arrived_rx) = tokio::sync::oneshot::channel();
        let (third_release_tx, third_release_rx) = tokio::sync::oneshot::channel();
        arm_staged_pause(EmptyReceiptPause {
            operation_id: "op-race-third".into(),
            arrived: third_arrived_tx,
            release: third_release_rx,
        })
        .await;
        let third = {
            let (store, key, body) = (store.clone(), key.clone(), third_body.clone());
            bookclerk_config::task::spawn(async move {
                replace_document(&store, &operator(), &key, 1, 2, &body, "op-race-third").await
            })
        };
        third_arrived_rx
            .await
            .expect("the third write stages its pieces");
        release_tx.send(()).expect("release the losing write");
        let lost = loser.await.unwrap().unwrap();
        assert!(
            matches!(
                lost,
                ReplaceOutcome::Conflict {
                    current_revision: 2
                }
            ),
            "{name}: {lost:?}"
        );
        // The winner reads back whole.
        let loaded = load_document(&store, &key).await.unwrap().unwrap();
        assert_eq!(loaded.revision, 2, "{name}");
        assert_eq!(loaded.document_json, winning, "{name}");
        // The third write's staged pieces outlived the loser's clean-up:
        // it commits and reads back whole, and only its pieces remain.
        third_release_tx.send(()).expect("release the third write");
        let applied = third.await.unwrap().unwrap();
        assert!(
            matches!(applied, ReplaceOutcome::Applied(_)),
            "{name}: {applied:?}"
        );
        let loaded = load_document(&store, &key).await.unwrap().unwrap();
        assert_eq!(loaded.revision, 3, "{name}");
        assert_eq!(loaded.document_json, third_body, "{name}");
        let sets: std::collections::BTreeSet<String> = pieces(&store, &key)
            .await
            .into_iter()
            .map(|piece| piece.parts_id)
            .collect();
        if third_body.len() > width {
            assert_eq!(sets.len(), 1, "{name}: {sets:?}");
            assert!(
                sets.iter().all(|id| id.starts_with("op-race-third:")),
                "{name}: {sets:?}"
            );
        } else {
            assert!(sets.is_empty(), "{name}: {sets:?}");
        }
    }
}

#[tokio::test]
async fn a_failed_piece_batch_drops_the_pieces_it_staged() {
    let kit = sqlite::memory_with(narrow_cells()).await;
    let store = kit.store();
    let key = DocumentKey::library("test.wide");
    let width = super::super::chunk_bytes(store.db_capabilities());
    let wide = wide_document(
        width
            .saturating_mul(40)
            .min(MAX_CONFIGURATION_DOCUMENT_BYTES - 64),
    );
    kit.lose_next_replies(1);
    let err = import_if_absent(store, &operator(), &key, 1, &wide, "op-import")
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
    assert!(pieces(store, &key).await.is_empty());
    assert!(load_document(store, &key).await.unwrap().is_none());
}

#[tokio::test]
async fn a_failed_publication_keeps_only_the_named_pieces_under_every_profile() {
    for profile in Profile::ALL {
        for lost_reply in [false, true] {
            let name = format!("{profile:?} lost_reply={lost_reply}");
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let key = DocumentKey::library("test.wide");
            let width = super::super::chunk_bytes(store.db_capabilities());
            let first = wide_document(width.saturating_mul(3).min(8_000));
            let second = wide_document(width.saturating_mul(3).min(8_000) + 11);
            let fail_next = |prefix: &str| {
                kit.aim_faults_at(Some(prefix));
                if lost_reply {
                    kit.lose_next_replies(1);
                } else {
                    kit.lock_next_requests(1);
                }
            };
            // Only the import's own batch fails; its pieces were staged.
            fail_next("INSERT OR IGNORE INTO configuration_documents");
            let err = import_if_absent(store, &operator(), &key, 1, &first, "op-import")
                .await
                .unwrap_err();
            kit.aim_faults_at(None);
            assert!(
                matches!(err, LibraryError::Unavailable(_)),
                "{name}: {err:?}"
            );
            let loaded = load_document(store, &key).await.unwrap();
            if lost_reply {
                assert_eq!(loaded.unwrap().document_json, first, "{name}");
            } else {
                assert!(loaded.is_none(), "{name}");
                assert!(pieces(store, &key).await.is_empty(), "{name}");
                import_if_absent(store, &operator(), &key, 1, &first, "op-import")
                    .await
                    .unwrap();
            }
            // Only the replacement's swap fails.
            fail_next("INSERT OR IGNORE INTO bookclerk_slots");
            let err = replace_document(store, &operator(), &key, 1, 1, &second, "op-second")
                .await
                .unwrap_err();
            kit.aim_faults_at(None);
            assert!(
                matches!(err, LibraryError::Unavailable(_)),
                "{name}: {err:?}"
            );
            let loaded = load_document(store, &key).await.unwrap().unwrap();
            let (revision, body, set) = if lost_reply {
                (2, &second, "op-second:")
            } else {
                (1, &first, "op-import:")
            };
            assert_eq!(loaded.revision, revision, "{name}");
            assert_eq!(&loaded.document_json, body, "{name}");
            let sets: std::collections::BTreeSet<String> = pieces(store, &key)
                .await
                .into_iter()
                .map(|piece| piece.parts_id)
                .collect();
            if body.len() > width {
                assert_eq!(sets.len(), 1, "{name}: {sets:?}");
                assert!(
                    sets.iter().all(|id| id.starts_with(set)),
                    "{name}: {sets:?}"
                );
            } else {
                assert!(sets.is_empty(), "{name}: {sets:?}");
            }
        }
    }
}

#[tokio::test]
async fn a_write_whose_pieces_vanished_before_its_swap_names_nothing() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let store = sqlite::memory(profile).await.into_store();
        let key = DocumentKey::library("test.wide");
        let width = super::super::chunk_bytes(store.db_capabilities());
        let wide = wide_document(width.saturating_mul(3).min(8_000));
        if wide.len() <= width {
            continue;
        }
        // Each write's staged pieces are dropped while it is paused before
        // its swap, as a clean-up that ran ahead of a late swap would.
        let paused = |operation_id: &str| {
            let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            let pause = EmptyReceiptPause {
                operation_id: operation_id.into(),
                arrived: arrived_tx,
                release: release_rx,
            };
            (pause, arrived_rx, release_tx)
        };
        let drop_staged = |prefix: &'static str| {
            let store = store.clone();
            async move {
                uncapped(
                    configuration_document_parts::Entity::delete_many()
                        .filter(configuration_document_parts::Column::PartsId.starts_with(prefix))
                        .exec(store.db()),
                )
                .await
                .unwrap();
            }
        };

        let (pause, arrived, release) = paused("op-vanish-import");
        arm_staged_pause(pause).await;
        let writer = {
            let (store, key, wide) = (store.clone(), key.clone(), wide.clone());
            bookclerk_config::task::spawn(async move {
                import_if_absent(&store, &operator(), &key, 1, &wide, "op-vanish-import").await
            })
        };
        arrived.await.expect("the import stages its pieces");
        drop_staged("op-vanish-import:").await;
        release.send(()).expect("release the import");
        assert!(writer.await.unwrap().is_err(), "{name}");
        assert!(
            load_document(&store, &key).await.unwrap().is_none(),
            "{name}"
        );

        import_if_absent(&store, &operator(), &key, 1, &wide, "op-import-2")
            .await
            .unwrap();
        let (pause, arrived, release) = paused("op-vanish-replace");
        arm_staged_pause(pause).await;
        let writer = {
            let (store, key) = (store.clone(), key.clone());
            let wider = wide_document(width.saturating_mul(3).min(8_000) + 5);
            bookclerk_config::task::spawn(async move {
                replace_document(&store, &operator(), &key, 1, 1, &wider, "op-vanish-replace").await
            })
        };
        arrived.await.expect("the replacement stages its pieces");
        drop_staged("op-vanish-replace:").await;
        release.send(()).expect("release the replacement");
        let outcome = writer.await.unwrap().unwrap();
        assert!(
            matches!(
                outcome,
                ReplaceOutcome::Conflict {
                    current_revision: 1
                }
            ),
            "{name}: {outcome:?}"
        );
        let loaded = load_document(&store, &key).await.unwrap().unwrap();
        assert_eq!(loaded.revision, 1, "{name}");
        assert_eq!(loaded.document_json, wide, "{name}");
    }
}

#[tokio::test]
async fn a_document_missing_a_piece_is_read_again_then_refused() {
    let store = sqlite::memory_with(narrow_cells()).await.into_store();
    let key = DocumentKey::library("test.wide");
    let width = super::super::chunk_bytes(store.db_capabilities());
    let wide = wide_document(width * 3);
    import_if_absent(&store, &operator(), &key, 1, &wide, "op-import")
        .await
        .unwrap();
    uncapped(
        configuration_document_parts::Entity::delete_many()
            .filter(configuration_document_parts::Column::Seq.eq(1))
            .exec(store.db()),
    )
    .await
    .unwrap();
    let err = load_document(&store, &key).await.unwrap_err();
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
}

/// A row that stands for one instance secret sealed as `ciphertext`.
fn sealed_row(name: &str, ciphertext: &[u8]) -> EncryptedSecretRecord {
    EncryptedSecretRecord {
        id: None,
        kind: "plugin_instance".into(),
        provider: Some("path:test".into()),
        account_type: "plugin_instance".into(),
        account_id: Some("instance-1".into()),
        name: name.into(),
        format: "sealed-v2".into(),
        ciphertext: ciphertext.to_vec(),
        kdf_algorithm: None,
        kdf_salt: None,
        kdf_m_cost: None,
        kdf_t_cost: None,
        kdf_p_cost: None,
        cipher_algorithm: Some("xchacha20poly1305".into()),
        cipher_nonce: Some(vec![7; 24]),
        created_at: String::new(),
        updated_at: String::new(),
    }
}

/// The stored ciphertext of the row [`sealed_row`] names.
async fn stored_ciphertext(store: &LibraryStore, name: &str) -> Option<Vec<u8>> {
    uncapped(crate::secrets::get_secret(
        store.db(),
        "plugin_instance",
        Some("path:test"),
        "plugin_instance",
        Some("instance-1"),
        name,
    ))
    .await
    .unwrap()
    .map(|record| record.ciphertext)
}

#[tokio::test]
async fn secrets_are_written_exactly_when_their_document_is_under_every_profile() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let key = DocumentKey::plugin_instance("instance-1");
        import_if_absent(store, &operator(), &key, 1, "{}", "op-import")
            .await
            .unwrap();
        let actor = operator();
        let write = |revision, operation_id, secrets| {
            replace_document_and_secrets(
                store,
                &actor,
                DocumentReplacement {
                    key: &key,
                    schema_version: 1,
                    expected_revision: revision,
                    document_json: "{}",
                    secrets,
                    operation_id,
                },
            )
        };

        let first = [sealed_row("a", b"a1"), sealed_row("b", b"b1")];
        let outcome = write(1, "op-first", &first).await.unwrap();
        assert!(matches!(outcome, ReplaceOutcome::Applied(_)), "{name}");
        assert_eq!(stored_ciphertext(store, "a").await.unwrap(), b"a1");
        assert_eq!(stored_ciphertext(store, "b").await.unwrap(), b"b1");

        // Replaced in place, while a secret the write leaves out stays.
        let second = [sealed_row("a", b"a2")];
        let outcome = write(2, "op-second", &second).await.unwrap();
        assert!(matches!(outcome, ReplaceOutcome::Applied(_)), "{name}");
        assert_eq!(stored_ciphertext(store, "a").await.unwrap(), b"a2");
        assert_eq!(stored_ciphertext(store, "b").await.unwrap(), b"b1");

        // A stale revision and a retry of an earlier write change nothing.
        let late = [sealed_row("a", b"late"), sealed_row("c", b"late")];
        let outcome = write(2, "op-stale", &late).await.unwrap();
        assert_eq!(
            outcome,
            ReplaceOutcome::Conflict {
                current_revision: 3
            },
            "{name}"
        );
        let outcome = write(1, "op-first", &first).await.unwrap();
        assert_eq!(outcome, ReplaceOutcome::Replayed { revision: 2 }, "{name}");
        // The same operation id cannot be used for other secrets.
        let err = write(1, "op-first", &late).await.unwrap_err();
        assert!(matches!(err, LibraryError::Conflict(_)), "{name}: {err:?}");

        // Neither the document nor a secret goes in when the batch fails.
        kit.aim_faults_at(Some("INSERT OR IGNORE INTO bookclerk_slots"));
        kit.lock_next_requests(1);
        let err = write(3, "op-failed", &late).await.unwrap_err();
        kit.aim_faults_at(None);
        assert!(
            matches!(err, LibraryError::Unavailable(_)),
            "{name}: {err:?}"
        );
        let loaded = load_document(store, &key).await.unwrap().unwrap();
        assert_eq!(loaded.revision, 3, "{name}");
        assert_eq!(stored_ciphertext(store, "a").await.unwrap(), b"a2");
        assert!(stored_ciphertext(store, "c").await.is_none(), "{name}");
    }
}

#[tokio::test]
async fn a_write_that_loses_at_the_swap_leaves_the_secrets() {
    for profile in Profile::ALL {
        let name = format!("{profile:?}");
        let store = sqlite::memory(profile).await.into_store();
        let key = DocumentKey::plugin_instance("instance-1");
        import_if_absent(&store, &operator(), &key, 1, "{}", "op-import")
            .await
            .unwrap();
        let actor = operator();
        let write = |operation_id, secrets| {
            replace_document_and_secrets(
                &store,
                &actor,
                DocumentReplacement {
                    key: &key,
                    schema_version: 1,
                    expected_revision: 1,
                    document_json: "{}",
                    secrets,
                    operation_id,
                },
            )
        };
        // Both read revision 1; only the first to commit may write a secret.
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        arm_staged_pause(EmptyReceiptPause {
            operation_id: "op-secret-lost".into(),
            arrived: arrived_tx,
            release: release_rx,
        })
        .await;
        let (lost, won) = ([sealed_row("a", b"lost")], [sealed_row("a", b"won")]);
        let (loser, ()) = tokio::join!(write("op-secret-lost", &lost), async {
            arrived_rx.await.expect("the losing write reads revision 1");
            let outcome = write("op-secret-won", &won).await.unwrap();
            assert!(matches!(outcome, ReplaceOutcome::Applied(_)), "{name}");
            release_tx.send(()).expect("release the losing write");
        });
        assert_eq!(
            loser.unwrap(),
            ReplaceOutcome::Conflict {
                current_revision: 2
            },
            "{name}"
        );
        assert_eq!(stored_ciphertext(&store, "a").await.unwrap(), b"won");
    }
}

#[tokio::test]
async fn secrets_too_large_for_one_request_are_refused_before_anything_is_saved() {
    let store = sqlite::memory(Profile::Minimum).await.into_store();
    let key = DocumentKey::plugin_instance("instance-1");
    import_if_absent(&store, &operator(), &key, 1, "{}", "op-import")
        .await
        .unwrap();
    let secrets: Vec<_> = (0..16)
        .map(|n| sealed_row(&format!("s{n}"), &[1; 17 * 1024]))
        .collect();
    let err = replace_document_and_secrets(
        &store,
        &operator(),
        DocumentReplacement {
            key: &key,
            schema_version: 1,
            expected_revision: 1,
            document_json: "{}",
            secrets: &secrets,
            operation_id: "op-large",
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, LibraryError::Invalid(_)), "{err:?}");
    let loaded = load_document(&store, &key).await.unwrap().unwrap();
    assert_eq!(loaded.revision, 1);
    assert!(stored_ciphertext(&store, "s0").await.is_none());
}
