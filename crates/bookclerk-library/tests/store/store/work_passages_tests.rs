use sea_orm::{ActiveModelTrait, ActiveValue::Set};

use super::*;
use crate::entities::{edition_identifiers, editions, embeddings};
use crate::store::NewVector;

fn at() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-15T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn space(model: &str) -> VectorSpace {
    VectorSpace {
        model: model.into(),
        revision: "r1".into(),
        packs: "en".into(),
    }
}

fn source() -> StoredPassage {
    StoredPassage {
        provider: "wikipedia".into(),
        language: "en".into(),
        revision: "123".into(),
        source_url: "https://en.wikipedia.org/w/index.php?oldid=123".into(),
        licence: "CC-BY-SA-4.0".into(),
        title: "Dune (novel)".into(),
        text: "Paul Atreides follows his family to Arrakis.".into(),
    }
}

/// Adds work `id` with one audio edition in `language`, carrying
/// `isbn` when given.
async fn add_work(store: &LibraryStore, id: &str, language: &str, isbn: Option<&str>) {
    let now = stamp(at());
    works::ActiveModel {
        id: Set(id.into()),
        kind: Set("book".into()),
        title: Set(format!("Title {id}")),
        match_key: Set(id.into()),
        created_at: Set(now.clone()),
        updated_at: Set(now.clone()),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    expressions::ActiveModel {
        id: Set(format!("{id}-x")),
        work_id: Set(id.into()),
        kind: Set("narration".into()),
        language: Set(Some(language.into())),
        abridgement: Set("unabridged".into()),
        credit_key: Set(String::new()),
        created_at: Set(now.clone()),
        updated_at: Set(now.clone()),
    }
    .insert(store.db())
    .await
    .unwrap();
    editions::ActiveModel {
        id: Set(format!("{id}-e")),
        expression_id: Set(format!("{id}-x")),
        media_kind: Set("audio".into()),
        title: Set(format!("Title {id}")),
        created_at: Set(now.clone()),
        updated_at: Set(now.clone()),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
    if let Some(isbn) = isbn {
        edition_identifiers::ActiveModel {
            vouched: Set(1),
            edition_id: Set(format!("{id}-e")),
            scheme: Set("isbn".into()),
            value: Set(isbn.into()),
            marketplace: Set(String::new()),
            strength: Set("weak".into()),
            strong_key: Set(None),
            created_at: Set(now),
        }
        .insert(store.db())
        .await
        .unwrap();
    }
}

async fn narratives(store: &LibraryStore) -> u64 {
    use sea_orm::{EntityTrait, PaginatorTrait, QueryFilter};
    embeddings::Entity::find()
        .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_NARRATIVE))
        .count(store.db())
        .await
        .unwrap()
}

#[test]
fn backoff_doubles_up_to_a_day() {
    assert_eq!(passage_backoff(1), Duration::minutes(5));
    assert_eq!(passage_backoff(2), Duration::minutes(10));
    assert_eq!(passage_backoff(9), Duration::minutes(1280));
    assert_eq!(passage_backoff(10), Duration::days(1));
    assert_eq!(passage_backoff(u32::MAX), Duration::days(1));
}

#[tokio::test]
async fn works_come_due_once_and_again_after_their_answer_ages() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        add_work(&store, "w1", "en", Some("9780441013593")).await;
        add_work(&store, "w2", "DE", None).await;
        add_work(&store, "w3", "en", None).await;
        let model = space("@embed/m");

        let due = store
            .works_due_for_passages(&model, at(), 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 3, "{profile:?}");
        assert_eq!(due[0].work_id, "w1");
        assert_eq!(due[0].title, "Title w1");
        assert_eq!(due[0].identifiers.len(), 1);
        assert_eq!(due[0].identifiers[0].value, "9780441013593");
        assert_eq!(due[1].languages, ["de"]);
        assert!(due[1].identifiers.is_empty());
        let limited = store.works_due_for_passages(&model, at(), 2).await.unwrap();
        assert_eq!(limited.len(), 2, "{profile:?}");

        let by = |id: &str| due.iter().find(|w| w.work_id == id).unwrap().clone();
        store
            .put_vectors(
                VECTOR_KIND_NARRATIVE,
                &model,
                1,
                &[
                    NewVector {
                        target_id: "w1",
                        vector: &1.0f32.to_le_bytes(),
                        text_hash: "wikipedia en:123",
                    },
                    NewVector {
                        target_id: "w2",
                        vector: &1.0f32.to_le_bytes(),
                        text_hash: "wikipedia de:9",
                    },
                ],
            )
            .await
            .unwrap();
        store
            .record_work_passages(
                &[
                    (by("w1"), WorkPassageOutcome::Found(source())),
                    (by("w2"), WorkPassageOutcome::None),
                    (by("w3"), WorkPassageOutcome::Failed),
                ],
                &model,
                at(),
            )
            .await
            .unwrap();
        // Nothing found drops the work's narrative vector.
        assert_eq!(narratives(&store).await, 1, "{profile:?}");
        assert!(store
            .works_due_for_passages(&model, at(), 10)
            .await
            .unwrap()
            .is_empty());
        let sources = store
            .stored_work_passages(&["w1".into(), "w2".into()])
            .await
            .unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources["w1"], source());

        // The failure is due after its backoff, with its attempt.
        let later = at() + Duration::minutes(5);
        let due = store
            .works_due_for_passages(&model, later, 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 1, "{profile:?}");
        assert_eq!(due[0].work_id, "w3");
        assert_eq!(due[0].attempts, 1);
        store
            .record_work_passages(
                &[(due[0].clone(), WorkPassageOutcome::Failed)],
                &model,
                later,
            )
            .await
            .unwrap();
        assert!(store
            .works_due_for_passages(&model, later + Duration::minutes(9), 10)
            .await
            .unwrap()
            .is_empty());

        // Another model reads the found summary again; the others wait.
        let other = space("@embed/other");
        let due = store
            .works_due_for_passages(&other, at(), 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 1, "{profile:?}");
        assert_eq!(due[0].work_id, "w1");
        // A failed refresh under the other model stops asking until
        // the backoff, and drops the stale found state.
        store
            .record_work_passages(
                &[(due[0].clone(), WorkPassageOutcome::Failed)],
                &other,
                at(),
            )
            .await
            .unwrap();
        assert!(store
            .works_due_for_passages(&other, at(), 10)
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .stored_work_passages(&["w1".into()])
            .await
            .unwrap()
            .is_empty());

        // Every answer is asked again after the refresh.
        let refresh = at() + PASSAGE_REFRESH;
        assert_eq!(
            store
                .works_due_for_passages(&model, refresh, 10)
                .await
                .unwrap()
                .len(),
            3,
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn passages_at_every_field_cap_record_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut outcomes = Vec::new();
        for i in 0..(RECORD_PASSAGES_PER_BATCH * 2 + 1) {
            let id = format!("w{i:02}");
            add_work(&store, &id, "en", None).await;
            let long = |c: char| c.to_string().repeat(2048);
            let wide = StoredPassage {
                provider: "wikipedia".into(),
                language: "en".into(),
                revision: long('9'),
                source_url: format!("https://{}", long('a')),
                licence: "CC-BY-SA-4.0".into(),
                title: long('é').chars().take(2048 / 2).collect(),
                // The ABI's `maxPassageBytes`, in two-byte characters.
                text: "ü".repeat(65_536 / 2),
            };
            outcomes.push((
                PassageWork {
                    work_id: id,
                    title: String::new(),
                    identifiers: Vec::new(),
                    languages: Vec::new(),
                    attempts: 0,
                },
                WorkPassageOutcome::Found(wide),
            ));
        }
        let model = space("@embed/m");
        store
            .record_work_passages(&outcomes, &model, at())
            .await
            .unwrap_or_else(|e| panic!("{profile:?}: {e}"));
        assert!(store
            .works_due_for_passages(&model, at(), 100)
            .await
            .unwrap()
            .is_empty());
        let stored = store
            .stored_work_passages(&["w00".to_string()])
            .await
            .unwrap();
        assert_eq!(stored["w00"].text.len(), 65_536, "{profile:?}");
    }
}

#[tokio::test]
async fn a_refresh_that_fails_keeps_the_found_summary() {
    let store = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0])
        .await
        .into_store();
    add_work(&store, "w1", "en", Some("9780441013593")).await;
    let model = space("@embed/m");
    let due = store
        .works_due_for_passages(&model, at(), 10)
        .await
        .unwrap();
    store
        .record_work_passages(
            &[(due[0].clone(), WorkPassageOutcome::Found(source()))],
            &model,
            at(),
        )
        .await
        .unwrap();
    let refresh = at() + PASSAGE_REFRESH;
    let due = store
        .works_due_for_passages(&model, refresh, 10)
        .await
        .unwrap();
    store
        .record_work_passages(
            &[(due[0].clone(), WorkPassageOutcome::Failed)],
            &model,
            refresh,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .stored_work_passages(&["w1".into()])
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn records_and_narratives_of_removed_works_are_pruned() {
    use sea_orm::EntityTrait;
    let store = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0])
        .await
        .into_store();
    add_work(&store, "w1", "en", None).await;
    let model = space("@embed/m");
    let due = store
        .works_due_for_passages(&model, at(), 10)
        .await
        .unwrap();
    store
        .record_work_passages(
            &[(due[0].clone(), WorkPassageOutcome::Found(source()))],
            &model,
            at(),
        )
        .await
        .unwrap();
    store
        .put_vectors(
            VECTOR_KIND_NARRATIVE,
            &model,
            1,
            &[NewVector {
                target_id: "w1",
                vector: &1.0f32.to_le_bytes(),
                text_hash: "wikipedia en:123",
            }],
        )
        .await
        .unwrap();
    editions::Entity::delete_many()
        .exec(store.db())
        .await
        .unwrap();
    expressions::Entity::delete_many()
        .exec(store.db())
        .await
        .unwrap();
    works::Entity::delete_many().exec(store.db()).await.unwrap();
    assert_eq!(store.prune_orphan_work_passages().await.unwrap(), 1);
    assert_eq!(store.prune_orphan_work_vectors().await.unwrap(), 1);
    assert_eq!(narratives(&store).await, 0);
}
