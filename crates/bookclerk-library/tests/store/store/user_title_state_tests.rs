
use super::*;
use crate::models::UserRole;
use crate::test_support::{sqlite, Profile};

/// A catalog work for `title`.
async fn work(store: &LibraryStore, title: &str) -> String {
    store
        .work_for_wish(&crate::TitleQuery {
            title,
            authors: Some("Ursula K. Le Guin"),
            ..crate::TitleQuery::default()
        })
        .await
        .unwrap()
        .0
}

#[tokio::test]
async fn an_edit_keeps_clears_and_sets_fields_and_skips_unknown_works() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let ana = store
            .create_user(UserRole::Owner, Some("Ana"), None)
            .await
            .unwrap();
        let left_hand = work(store, "The Left Hand of Darkness").await;

        let first = store
            .edit_user_title_state(
                ana.id,
                &left_hand,
                &UserStateEdit {
                    is_finished: Some(true),
                    rating_overall: FieldEdit::Set(4.5),
                    rating_story: FieldEdit::Set(5.0),
                    tags: FieldEdit::Set("classic reread".into()),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert!(first.is_finished, "{name}");
        assert_eq!(first.rating_overall, Some(4.5), "{name}");
        assert_eq!(first.rating_performance, None, "{name}");
        assert_eq!(first.rating_story, Some(5.0), "{name}");
        assert_eq!(first.tags.as_deref(), Some("classic reread"), "{name}");

        let second = store
            .edit_user_title_state(
                ana.id,
                &left_hand,
                &UserStateEdit {
                    rating_overall: FieldEdit::Clear,
                    rating_performance: FieldEdit::Set(3.0),
                    tags: FieldEdit::Clear,
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert!(second.is_finished, "{name}: kept");
        assert_eq!(second.rating_overall, None, "{name}: cleared");
        assert_eq!(second.rating_performance, Some(3.0), "{name}: set");
        assert_eq!(second.rating_story, Some(5.0), "{name}: kept");
        assert_eq!(second.tags, None, "{name}: cleared");
        let tag_rows = crate::entities::user_work_tags::Entity::find()
            .filter(crate::entities::user_work_tags::Column::UserId.eq(ana.id))
            .all(store.db())
            .await
            .unwrap();
        assert!(tag_rows.is_empty(), "{name}: tag rows cleared");

        let before_missing = store.browse_revision().await.unwrap();
        let missing = store
            .edit_user_title_state(
                ana.id,
                "no-such-work",
                &UserStateEdit {
                    is_finished: Some(true),
                    tags: FieldEdit::Set("ghost".into()),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(missing, None, "{name}: unknown work writes nothing");
        assert_eq!(
            store.browse_revision().await.unwrap(),
            before_missing,
            "{name}: a missing work leaves conditional browse pages current"
        );
        let tag_rows = crate::entities::user_work_tags::Entity::find()
            .filter(crate::entities::user_work_tags::Column::UserId.eq(ana.id))
            .all(store.db())
            .await
            .unwrap();
        assert!(
            tag_rows.is_empty(),
            "{name}: no tag row for an unknown work"
        );
    }
}

#[tokio::test]
async fn each_user_keeps_their_own_state_and_unset_fields_are_kept() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let ana = store
            .create_user(UserRole::Owner, Some("Ana"), None)
            .await
            .unwrap();
        let ben = store
            .create_user(UserRole::Member, Some("Ben"), None)
            .await
            .unwrap();
        let left_hand = work(store, "The Left Hand of Darkness").await;
        let dispossessed = work(store, "The Dispossessed").await;

        store
            .set_user_title_state(
                ana.id,
                &left_hand,
                &UserBookFields {
                    rating_overall: Some(5.0),
                    tags: Some("classics".into()),
                    ..UserBookFields::default()
                },
            )
            .await
            .unwrap();
        // A later write of one field keeps the others.
        store
            .set_user_title_state(
                ana.id,
                &left_hand,
                &UserBookFields {
                    is_finished: Some(true),
                    ..UserBookFields::default()
                },
            )
            .await
            .unwrap();
        store
            .set_user_title_state(
                ben.id,
                &left_hand,
                &UserBookFields {
                    rating_overall: Some(2.0),
                    rating_performance: Some(3.0),
                    rating_story: Some(1.5),
                    ..UserBookFields::default()
                },
            )
            .await
            .unwrap();
        store
            .set_user_title_state(ana.id, &dispossessed, &UserBookFields::default())
            .await
            .unwrap();

        let states = store
            .user_title_states(&[ana.id, ben.id, ana.id])
            .await
            .unwrap();
        assert_eq!(states.len(), 3, "{name}: {states:?}");
        let of = |user: i64, work: &str| {
            states
                .iter()
                .find(|s| s.user_id == user && s.work_id == work)
                .unwrap_or_else(|| panic!("{name}: {user} {work}"))
                .clone()
        };
        let ana_left = of(ana.id, &left_hand);
        assert!(ana_left.is_finished, "{name}");
        assert_eq!(ana_left.rating_overall, Some(5.0), "{name}");
        assert_eq!(ana_left.tags.as_deref(), Some("classics"), "{name}");
        let ben_left = of(ben.id, &left_hand);
        assert!(!ben_left.is_finished, "{name}: Ben's state is his own");
        assert_eq!(ben_left.rating_overall, Some(2.0), "{name}");
        assert_eq!(ben_left.rating_performance, Some(3.0), "{name}");
        assert_eq!(ben_left.rating_story, Some(1.5), "{name}");
        let fresh = of(ana.id, &dispossessed);
        assert!(!fresh.is_finished && fresh.rating_overall.is_none() && fresh.tags.is_none());
        assert!(store.user_title_states(&[]).await.unwrap().is_empty());

        // Deleting a user deletes their state.
        store.delete_user(ben.id).await.unwrap();
        let left: Vec<i64> = store
            .user_title_states(&[ana.id, ben.id])
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.user_id)
            .collect();
        assert_eq!(left, vec![ana.id, ana.id], "{name}");
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

#[tokio::test]
async fn imported_user_fields_reach_the_user_linked_to_the_account() {
    let kit = sqlite::memory(Profile::ALL[0]).await;
    let store = kit.store();
    store
        .upsert_account("audible", "shared", "us", None, true, "audible")
        .await
        .unwrap();
    let book = store
        .upsert_book(&crate::NewBook::minimal(
            "B00SHARED1",
            "shared",
            "us",
            "Shared",
        ))
        .await
        .unwrap();
    let ana = store
        .create_user(UserRole::Owner, Some("Ana"), None)
        .await
        .unwrap();
    let ben = store
        .create_user(UserRole::Member, Some("Ben"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(ana.id, Some("Ana"))
        .await
        .unwrap();
    store
        .ensure_local_portal_identity(ben.id, Some("Ben"))
        .await
        .unwrap();
    store
        .link_account(identity.id, "audible", "shared", "audible")
        .await
        .unwrap();
    assert_eq!(
        store
            .users_linked_to_account("audible", "shared")
            .await
            .unwrap(),
        vec![ana.id]
    );

    store
        .update_user_fields(
            &book.holding_id,
            "shared",
            &UserBookFields {
                is_finished: Some(true),
                ..UserBookFields::default()
            },
        )
        .await
        .unwrap();
    let work = store
        .work_of_holding(&book.holding_id)
        .await
        .unwrap()
        .unwrap();
    let states = store.user_title_states(&[ana.id, ben.id]).await.unwrap();
    assert_eq!(states.len(), 1, "{states:?}");
    assert_eq!(states[0].user_id, ana.id);
    assert_eq!(states[0].work_id, work);
    assert!(states[0].is_finished);
}

/// One person's state for chosen works reads under every profile, the
/// one-row Minimum included, and leaves out other people's rows and
/// works they never touched.
#[tokio::test]
async fn one_persons_state_for_chosen_works_reads_under_every_profile() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let ana = store
            .create_user(UserRole::Owner, Some("Ana"), None)
            .await
            .unwrap();
        let ben = store
            .create_user(UserRole::Member, Some("Ben"), None)
            .await
            .unwrap();
        let titles = [
            "The Left Hand of Darkness",
            "The Dispossessed",
            "The Lathe of Heaven",
        ];
        let mut works = Vec::new();
        for title in titles {
            works.push(work(store, title).await);
        }
        for (user, finished) in [(ana.id, true), (ben.id, false)] {
            for work in &works[..2] {
                store
                    .set_user_title_state(
                        user,
                        work,
                        &UserBookFields {
                            is_finished: Some(finished),
                            tags: Some(format!("tag-{user}")),
                            ..UserBookFields::default()
                        },
                    )
                    .await
                    .unwrap();
            }
        }
        let mut asked = works.clone();
        asked.push(works[0].clone());
        let states = store
            .user_title_states_of_works(ana.id, &asked)
            .await
            .unwrap();
        assert_eq!(states.len(), 2, "{name}");
        assert!(
            states
                .iter()
                .all(|state| state.user_id == ana.id && state.is_finished),
            "{name}"
        );
        let mut read: Vec<&str> = states.iter().map(|s| s.work_id.as_str()).collect();
        read.sort_unstable();
        let mut expected: Vec<&str> = works[..2].iter().map(String::as_str).collect();
        expected.sort_unstable();
        assert_eq!(read, expected, "{name}");
        assert!(store
            .user_title_states_of_works(ana.id, &[])
            .await
            .unwrap()
            .is_empty());
    }
}

/// A store account belongs to one identity (`account_links` is
/// exclusive), so the lookup reads at most one link and one identity and
/// fits every profile, including the minimum's one row per statement.
#[tokio::test]
async fn the_linked_user_is_found_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        store
            .upsert_account("audible", "shared", "us", None, true, "audible")
            .await
            .unwrap();
        let mut users = Vec::new();
        let mut identities = Vec::new();
        for who in ["Ana", "Ben"] {
            let user = store
                .create_user(UserRole::Member, Some(who), None)
                .await
                .unwrap();
            identities.push(
                store
                    .ensure_local_portal_identity(user.id, Some(who))
                    .await
                    .unwrap()
                    .id,
            );
            users.push(user.id);
        }
        store
            .link_account(identities[0], "audible", "shared", "audible")
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert!(
            store
                .link_account(identities[1], "audible", "shared", "audible")
                .await
                .is_err(),
            "{name}: a second identity may not link the same account"
        );
        assert_eq!(
            store
                .users_linked_to_account("audible", "shared")
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}")),
            vec![users[0]],
            "{name}"
        );
        assert!(store
            .users_linked_to_account("audible", "other")
            .await
            .unwrap()
            .is_empty());
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}
