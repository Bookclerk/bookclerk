//! The library-wide sharing switch: on until changed, who may change it,
//! and what its bodies are.

use super::*;
use crate::models::UserRole;
use crate::test_support::{sqlite, Profile};
use crate::verify_patron_administrator;

#[tokio::test]
async fn the_switch_starts_on_and_an_administrator_turns_it_off() {
    for profile in Profile::ALL {
        let kit = sqlite::memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        assert!(patron_sharing(store).await.unwrap().places, "{name}");
        let admin = store
            .create_user(UserRole::Administrator, Some("Ada"), None)
            .await
            .unwrap();
        let actor = verify_patron_administrator(store, admin.id).await.unwrap();
        let change = |places| PatchPatronSharing {
            places,
            reviews: None,
            stats: None,
        };
        // Nothing to change changes nothing.
        assert!(
            change_patron_sharing(store, &actor, change(None))
                .await
                .unwrap()
                .places,
            "{name}"
        );
        let before = crate::live_revisions(store).await.unwrap();
        assert!(
            !change_patron_sharing(store, &actor, change(Some(false)))
                .await
                .unwrap()
                .places,
            "{name}"
        );
        let after = crate::live_revisions(store).await.unwrap();
        assert!(
            crate::changed_topics(&before, &after).contains(&LiveTopic::Playback),
            "{name}: open players read again"
        );
        let stored = patron_sharing(store).await.unwrap();
        assert!(
            !stored.places && stored.reviews && stored.stats,
            "{name}: only the one asked"
        );
        let reviews_off = PatchPatronSharing {
            places: None,
            reviews: Some(false),
            stats: None,
        };
        let stored = change_patron_sharing(store, &actor, reviews_off)
            .await
            .unwrap();
        assert!(!stored.places && !stored.reviews && stored.stats, "{name}");
        let stats_off = PatchPatronSharing {
            places: None,
            reviews: None,
            stats: Some(false),
        };
        let all = change_patron_sharing(store, &actor, stats_off)
            .await
            .unwrap();
        assert_eq!(
            (all.places, all.reviews, all.stats),
            (false, false, false),
            "{name}"
        );
        // A Member may not write it.
        let member = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap();
        assert!(verify_patron_administrator(store, member.id).await.is_err());
        let refused =
            change_patron_sharing(store, &ConfigActor::Scheduler, change(Some(true))).await;
        assert!(
            matches!(refused, Err(LibraryError::Forbidden(_))),
            "{name}: {refused:?}"
        );
        assert!(!patron_sharing(store).await.unwrap().places, "{name}");
    }
}

#[test]
fn a_document_of_another_schema_or_shape_is_refused() {
    let read = |json: &str| serde_json::from_str::<PatronSharing>(json);
    assert_eq!(read("{}").unwrap(), PatronSharing::default());
    assert!(!read(r#"{"places":false}"#).unwrap().places);
    // One stored before the stats had a switch leaves them on.
    assert!(read(r#"{"places":false}"#).unwrap().stats);
    assert!(read(r#"{"fly":false}"#).is_err());
}

#[test]
fn a_body_is_one_object_of_known_switches() {
    let read = |json: &str| parse_patron_sharing_patch(json.as_bytes()).map(|body| body.places);
    assert_eq!(read(r#"{"places":false}"#).unwrap(), Some(false));
    assert_eq!(read(r#"{"places":null}"#).unwrap(), None);
    assert_eq!(read("{}").unwrap(), None);
    let both = parse_patron_sharing_patch(br#"{"reviews":false,"places":true}"#).unwrap();
    assert_eq!((both.places, both.reviews), (Some(true), Some(false)));
    for refused in [
        "[true]",
        "true",
        r#"{"places":"off"}"#,
        r#"{"places":true,"places":true}"#,
        r#"{"fly":true}"#,
        "{",
    ] {
        assert!(
            matches!(read(refused), Err(LibraryError::Invalid(_))),
            "{refused}"
        );
    }
}
