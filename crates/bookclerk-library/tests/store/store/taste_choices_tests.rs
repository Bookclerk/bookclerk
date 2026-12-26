//! Taste choice tests: parsing, storage, bounds and forgetting, under
//! every database profile.

use super::*;
use crate::test_support::Profile;

/// An empty library store under `profile`.
async fn store_under(profile: Profile) -> LibraryStore {
    crate::test_support::sqlite::memory(profile)
        .await
        .into_store()
}

/// An axis id.
fn axis(tail: &str) -> TasteAxisId {
    TasteAxisId::parse(&format!("ax_{tail}")).unwrap()
}

/// A work id.
fn work(id: &str) -> TasteWorkId {
    TasteWorkId::parse(id).unwrap()
}

#[test]
fn ids_are_parsed_strictly() {
    assert!(TasteAxisId::parse("ax_3f9c1d2e4a").is_some());
    assert!(TasteAxisId::parse("ax_0").is_some());
    for bad in [
        "",
        "ax_",
        "ax-3f",
        "3f9c1d2e4a",
        "ax_3f 9c",
        "ax_../x",
        &"ax_".repeat(20),
    ] {
        assert!(TasteAxisId::parse(bad).is_none(), "{bad}");
    }
    assert!(TasteWorkId::parse("0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b").is_some());
    for bad in ["", "a b", "a/b", "a'b", &"a".repeat(65)] {
        assert!(TasteWorkId::parse(bad).is_none(), "{bad}");
    }
}

#[test]
fn names_are_tidied_and_bounded() {
    assert_eq!(clean_name("  Cosy   mysteries ").unwrap(), "Cosy mysteries");
    assert!(clean_name("   ").is_err());
    assert!(clean_name(&"x".repeat(MAX_TASTE_AXIS_NAME_CHARS + 1)).is_err());
    assert!(clean_name(&"é".repeat(MAX_TASTE_AXIS_NAME_CHARS)).is_ok());
    assert!(clean_name("a\u{7}b").is_err());
}

#[test]
fn the_build_key_follows_only_what_changes_the_build() {
    let base = TasteChoices::default();
    let mut renamed = base.clone();
    renamed.axes.push(TasteAxisChoice {
        axis_id: axis("1"),
        name: Some("Mine".into()),
        importance: TasteImportance::More,
    });
    assert_eq!(base.build_key(), renamed.build_key());
    let mut excluded = base.clone();
    excluded.excluded.insert("w1".into());
    assert_ne!(base.build_key(), excluded.build_key());
    let mut off = base.clone();
    off.library_prior = LibraryPrior::Off;
    assert_ne!(base.build_key(), off.build_key());
    assert_ne!(excluded.build_key(), off.build_key());
    assert_eq!(base.build_key().len(), 16);
}

#[tokio::test]
async fn choices_round_trip() {
    for profile in Profile::ALL {
        choices_round_trip_under(profile).await;
    }
}

/// [`choices_round_trip`] under one profile.
async fn choices_round_trip_under(profile: Profile) {
    let store = store_under(profile).await;
    let alice = DiscoverSubject::User(1);
    let bob = DiscoverSubject::User(2);
    assert!(store.taste_choices(&alice).await.unwrap().is_empty());

    let named = store
        .set_taste_axis_choice(
            &alice,
            &axis("a"),
            TasteAxisChange {
                name: Some(Some(" Cosy  mysteries ".into())),
                importance: None,
            },
            &[],
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(named.name.as_deref(), Some("Cosy mysteries"));
    assert_eq!(named.importance, TasteImportance::Usual);
    // A later change keeps what it does not name.
    let weighted = store
        .set_taste_axis_choice(
            &alice,
            &axis("a"),
            TasteAxisChange {
                name: None,
                importance: Some(TasteImportance::More),
            },
            &[],
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(weighted.name.as_deref(), Some("Cosy mysteries"));
    assert_eq!(weighted.importance, TasteImportance::More);

    // What weighs a list is the axes alone.
    let weights = store.taste_weights(&alice).await.unwrap();
    assert_eq!(
        weights.axes,
        store.taste_choices(&alice).await.unwrap().axes
    );
    assert_eq!(weights.axes.len(), 1);
    assert!(store.taste_weights(&bob).await.unwrap().is_empty());

    assert!(store
        .set_taste_exclusion(&alice, &work("w1"), true)
        .await
        .unwrap());
    // Leaving a work out twice changes nothing.
    assert!(!store
        .set_taste_exclusion(&alice, &work("w1"), true)
        .await
        .unwrap());
    assert!(store
        .set_taste_library_prior(&alice, LibraryPrior::Off)
        .await
        .unwrap());

    let read = store.taste_choices(&alice).await.unwrap();
    assert_eq!(read.axes, vec![weighted]);
    assert_eq!(read.excluded.iter().collect::<Vec<_>>(), vec!["w1"]);
    assert_eq!(read.library_prior, LibraryPrior::Off);
    assert!(read.changed_at.is_some());
    assert!(read.axis("ax_a").is_some());
    // Another patron's choices are their own.
    assert!(store.taste_choices(&bob).await.unwrap().is_empty());

    // Back at the profile's name and the usual weight, the choice goes.
    let gone = store
        .set_taste_axis_choice(
            &alice,
            &axis("a"),
            TasteAxisChange {
                name: Some(None),
                importance: Some(TasteImportance::Usual),
            },
            &[],
        )
        .await
        .unwrap();
    assert!(gone.is_none());
    assert!(store
        .set_taste_exclusion(&alice, &work("w1"), false)
        .await
        .unwrap());
    let read = store.taste_choices(&alice).await.unwrap();
    assert!(read.axes.is_empty() && read.excluded.is_empty());

    assert!(store.reset_taste_choices(&alice).await.unwrap());
    let read = store.taste_choices(&alice).await.unwrap();
    assert!(read.is_empty());
    // The reset is recorded so a profile built before it is out of date.
    assert!(read.changed_at.is_some());
    // Nothing to reset: nothing to build again.
    store
        .set_taste_axis_choice(
            &alice,
            &axis("b"),
            TasteAxisChange {
                name: Some(Some("Mine".into())),
                importance: None,
            },
            &[],
        )
        .await
        .unwrap();
    assert!(!store.reset_taste_choices(&alice).await.unwrap());
    assert!(store.taste_choices(&alice).await.unwrap().axes.is_empty());
}

#[tokio::test]
async fn choices_are_bounded() {
    for profile in Profile::ALL {
        choices_are_bounded_under(profile).await;
    }
}

/// [`choices_are_bounded`] under one profile.
async fn choices_are_bounded_under(profile: Profile) {
    let store = store_under(profile).await;
    let alice = DiscoverSubject::User(1);
    let renamed = || TasteAxisChange {
        name: Some(Some("Mine".into())),
        importance: None,
    };
    let full = usize::try_from(MAX_TASTE_AXIS_CHOICES).unwrap();
    let ids: Vec<TasteAxisId> = (0..full).map(|n| axis(&format!("{n:03}"))).collect();
    for id in &ids {
        store
            .set_taste_axis_choice(&alice, id, renamed(), &ids)
            .await
            .unwrap();
    }
    // Every kept choice is on a current axis: no room is made.
    let refused = store
        .set_taste_axis_choice(&alice, &axis("new"), renamed(), &ids)
        .await;
    assert!(matches!(refused, Err(LibraryError::Invalid(_))));
    // With all but two of those axes gone, their choices make room.
    let current = vec![ids[0].clone(), ids[1].clone(), axis("new")];
    store
        .set_taste_axis_choice(&alice, &axis("new"), renamed(), &current)
        .await
        .unwrap();
    let kept: Vec<String> = store
        .taste_choices(&alice)
        .await
        .unwrap()
        .axes
        .into_iter()
        .map(|choice| choice.axis_id.as_str().to_string())
        .collect();
    assert_eq!(kept, vec!["ax_000", "ax_001", "ax_new"]);
    // An existing choice changes whatever the count.
    store
        .set_taste_axis_choice(&alice, &ids[0], renamed(), &[])
        .await
        .unwrap();

    for n in 0..MAX_TASTE_EXCLUSIONS {
        store
            .set_taste_exclusion(&alice, &work(&format!("w{n}")), true)
            .await
            .unwrap();
    }
    let refused = store
        .set_taste_exclusion(&alice, &work("one-more"), true)
        .await;
    assert!(matches!(refused, Err(LibraryError::Invalid(_))));
    let read = store.taste_choices(&alice).await.unwrap();
    assert_eq!(
        u64::try_from(read.excluded.len()).unwrap(),
        MAX_TASTE_EXCLUSIONS
    );
}

#[tokio::test]
async fn a_forgotten_subject_takes_its_choices() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let alice = DiscoverSubject::Portal(7);
        store
            .set_taste_exclusion(&alice, &work("w1"), true)
            .await
            .unwrap();
        store
            .set_taste_axis_choice(
                &alice,
                &axis("a"),
                TasteAxisChange {
                    name: None,
                    importance: Some(TasteImportance::Less),
                },
                &[],
            )
            .await
            .unwrap();
        store.forget_discover_subject(&alice).await.unwrap();
        let read = store.taste_choices(&alice).await.unwrap();
        assert!(read.is_empty() && read.changed_at.is_none());
    }
}
