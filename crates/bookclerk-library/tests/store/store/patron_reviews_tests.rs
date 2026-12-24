use crate::models::{UserRole, UserStatus};
use crate::store::personal_merge::Review;
use crate::test_support::{sqlite, Profile};
use crate::{FieldEdit, PatronShare, UserStateEdit};

#[tokio::test]
async fn other_active_patrons_written_reviews_are_listed_with_their_stars() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let mut users = Vec::new();
        for who in ["Ana", "Ben", "Cleo", "Dev"] {
            users.push(
                store
                    .create_user(UserRole::Member, Some(who), None)
                    .await
                    .unwrap()
                    .id,
            );
        }
        let [ana, ben, cleo, dev] = users[..] else {
            panic!("four users")
        };
        let mut works = Vec::new();
        for title in ["The Left Hand of Darkness", "The Dispossessed"] {
            works.push(
                store
                    .work_for_wish(&crate::TitleQuery {
                        title,
                        authors: Some("Ursula K. Le Guin"),
                        ..crate::TitleQuery::default()
                    })
                    .await
                    .unwrap()
                    .0,
            );
        }
        let review = |text: &str| Review {
            title: Some("Read it".into()),
            text: text.into(),
        };
        // Ana, Ben and Cleo wrote one; Dev only gave stars; another book's
        // review is not this one's.
        for (user, stars) in [(ana, 5.0), (ben, 4.5), (cleo, 1.0)] {
            store
                .edit_title_state_and_review(
                    user,
                    &works[0],
                    &UserStateEdit {
                        rating_overall: FieldEdit::Set(stars),
                        tags: FieldEdit::Set("private".into()),
                        ..UserStateEdit::default()
                    },
                    Some((Some(&review(&format!("By {user}"))), Some(false))),
                )
                .await
                .unwrap();
        }
        store
            .edit_title_state_and_review(
                dev,
                &works[0],
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(2.0),
                    ..UserStateEdit::default()
                },
                None,
            )
            .await
            .unwrap();
        store
            .write_user_review(ana, &works[1], Some(&review("Another book")), None)
            .await
            .unwrap();
        store
            .set_user_status(cleo, UserStatus::Disabled)
            .await
            .unwrap();
        store
            .link_portal_identity_to_user("oidc", "ben-1", ben, Some("Ben"))
            .await
            .unwrap();
        store
            .set_portal_identity_picture("oidc", "ben-1", Some("https://img.example/ben.png"))
            .await
            .unwrap();

        // The identity Ben chose, not his first one, is his picture.
        store
            .link_portal_identity_to_user("oidc", "ben-2", ben, Some("Ben"))
            .await
            .unwrap();
        store
            .set_portal_identity_picture("oidc", "ben-2", Some("https://img.example/ben-2.png"))
            .await
            .unwrap();
        let chosen = store
            .get_portal_identity("oidc", "ben-2")
            .await
            .unwrap()
            .expect("linked")
            .id;
        store
            .set_user_avatar_source(ben, Some(&format!("sso:{chosen}")))
            .await
            .unwrap();

        let all = store.patron_reviews(&works[0], None).await.unwrap();
        let by: Vec<Option<i64>> = all.iter().map(|r| r.author.user_id).collect();
        assert_eq!(by, [Some(ben), Some(ana)], "{name}: newest first");

        let seen = store.patron_reviews(&works[0], Some(ana)).await.unwrap();
        assert_eq!(seen.len(), 1, "{name}: not the asker's own");
        let ben_review = &seen[0];
        assert_eq!(ben_review.author.display_name.as_deref(), Some("Ben"));
        assert_eq!(
            ben_review.author.picture_url.as_deref(),
            Some("https://img.example/ben-2.png"),
            "{name}"
        );
        assert_eq!(ben_review.author.identity_id, Some(chosen), "{name}");
        assert_eq!(ben_review.review, review(&format!("By {ben}")), "{name}");
        assert_eq!(ben_review.rating_overall, Some(4.5), "{name}");
        assert_eq!(ben_review.rating_story, None, "{name}");

        // Hiding goes both ways, and hiding a place hides no review.
        store
            .set_shares(ana, &[(PatronShare::Places, false)])
            .await
            .unwrap();
        assert!(store.shares(ana, PatronShare::Reviews).await.unwrap());
        store
            .set_shares(ana, &[(PatronShare::Reviews, false)])
            .await
            .unwrap();
        for (reader, sees) in [(Some(ana), 0), (Some(ben), 0), (Some(dev), 1), (None, 1)] {
            let seen = store.patron_reviews(&works[0], reader).await.unwrap();
            assert_eq!(seen.len(), sees, "{name}: {reader:?}");
        }

        let none = store.patron_reviews("no-such-work", None).await.unwrap();
        assert!(none.is_empty(), "{name}");
    }
}
