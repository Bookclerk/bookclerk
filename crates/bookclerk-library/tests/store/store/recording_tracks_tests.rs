use super::*;

/// A track of `kind`, unabridged unless `abridged`, in `language`.
fn track(kind: RecordingKind, abridged: bool, language: Option<&str>) -> RecordingTrack {
    RecordingTrack {
        kind,
        abridged,
        language: language.map(str::to_string),
    }
}

#[test]
fn an_expression_row_names_its_track() {
    let t = RecordingTrack::of_expression("dramatisation", "unknown", Some(" en ")).unwrap();
    assert_eq!(t, track(RecordingKind::Dramatisation, false, Some("en")));
    assert_eq!(t.key(), "dramatisation:full:en");
    let t = RecordingTrack::of_expression("narration", "abridged", Some("")).unwrap();
    assert_eq!(t.key(), "narration:abridged:*");
    let star = RecordingTrack::of_expression("narration", "abridged", Some("*")).unwrap();
    assert_eq!(star, t, "a literal star is no language");
    assert!(RecordingTrack::of_expression("hologram", "unabridged", None).is_none());
}

/// A recording of `track`, held or not, with `listings`.
fn recording(track: RecordingTrack, held: bool, listings: &[&str]) -> WorkRecording {
    WorkRecording {
        expression_id: format!("x-{}-{held}", track.key()),
        track: Some(track),
        held,
        listing_ids: listings.iter().map(|l| (*l).to_string()).collect(),
        titles: Vec::new(),
        published_at: None,
        evidence: BTreeSet::new(),
        kind: Some(bookclerk_resolve::ExpressionKind::Narration),
        media: BTreeSet::from([bookclerk_resolve::MediaKind::Audio]),
    }
}

#[test]
fn a_series_splits_into_tracks_by_kind() {
    let narrated = track(RecordingKind::Narration, false, Some("en"));
    let dramatised = track(RecordingKind::Dramatisation, false, Some("en"));
    let no_language = track(RecordingKind::Narration, false, None);
    let recordings = BTreeMap::from([
        (
            "w1".to_string(),
            vec![
                recording(narrated.clone(), true, &["l1"]),
                recording(dramatised.clone(), false, &["l2"]),
            ],
        ),
        (
            "w2".to_string(),
            vec![recording(no_language.clone(), false, &["l3"])],
        ),
        (
            "w3".to_string(),
            vec![
                recording(dramatised.clone(), false, &["l4"]),
                // Neither held nor listed: no card can show it.
                recording(narrated.clone(), false, &[]),
            ],
        ),
    ]);
    let groups = group_by_track(&recordings);
    let keys: Vec<String> = groups.iter().map(|g| g.track.key()).collect();
    assert_eq!(keys, vec!["dramatisation:full:en", "narration:full:en"]);
    let narration = &groups[1];
    assert_eq!(
        narration.works.keys().collect::<Vec<_>>(),
        vec!["w1", "w2"],
        "the recording with no language joins the English narration"
    );
    assert_eq!(narration.held(), 1);
    assert_eq!(groups[0].works["w3"].listing_ids, vec!["l4"]);
    assert_eq!(
        default_track(&groups),
        Some(1),
        "the held track opens first"
    );

    // Nothing held: the track with more works wins, then a narration.
    let unheld = BTreeMap::from([
        (
            "a".to_string(),
            vec![recording(dramatised.clone(), false, &["d1"])],
        ),
        ("b".to_string(), vec![recording(dramatised, false, &["d2"])]),
        (
            "c".to_string(),
            vec![recording(no_language, false, &["n1"])],
        ),
    ]);
    let groups = group_by_track(&unheld);
    assert_eq!(
        groups[default_track(&groups).unwrap()].track.kind,
        RecordingKind::Dramatisation
    );
    assert_eq!(groups[1].track.key(), "narration:full:*");
    assert_eq!(default_track(&[]), None);
}

#[test]
fn only_the_same_kind_satisfies_a_wish() {
    let narrated = track(RecordingKind::Narration, false, Some("en"));
    let dramatised = track(RecordingKind::Dramatisation, false, Some("en"));
    let abridged = track(RecordingKind::Narration, true, Some("en"));
    let german = track(RecordingKind::Narration, false, Some("de"));
    let unknown_language = track(RecordingKind::Narration, false, None);
    assert!(!wish_satisfied(
        Some(&dramatised),
        std::slice::from_ref(&narrated)
    ));
    assert!(!wish_satisfied(Some(&narrated), &[abridged]));
    assert!(!wish_satisfied(Some(&narrated), &[german]));
    assert!(wish_satisfied(
        Some(&narrated),
        std::slice::from_ref(&unknown_language)
    ));
    assert!(wish_satisfied(
        Some(&unknown_language),
        std::slice::from_ref(&narrated)
    ));
    assert!(wish_satisfied(
        Some(&dramatised),
        &[narrated.clone(), dramatised.clone()]
    ));
    assert!(wish_satisfied(None, &[narrated]));
    assert!(!wish_satisfied(None, &[]));
    assert!(HeldTracks::default().satisfy(None));
    assert!(!HeldTracks::default().satisfy(Some(&dramatised)));
}

/// A store over a fresh in-memory library under `profile`.
async fn store_under(profile: crate::test_support::Profile) -> LibraryStore {
    crate::test_support::sqlite::memory(profile)
        .await
        .into_store()
}

/// The GraphicAudio dramatisation of All Systems Red.
fn dramatised_listing() -> bookclerk_resolve::Listing {
    use bookclerk_resolve as resolve;
    let draft = resolve::ListingDraft {
        plugin_key: "graphicaudio".into(),
        marketplace: Some("us".into()),
        product_id: "GA-ASR".into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Dramatisation),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        abridgement: Some(resolve::Abridgement::Unabridged),
        title: "All Systems Red".into(),
        identifiers: vec![(
            resolve::IdentifierScheme::Isbn,
            "9781628517410".into(),
            None,
        )],
        credits: vec![("Martha Wells".into(), resolve::CreditRole::Author, None)],
        ..resolve::ListingDraft::default()
    };
    resolve::Listing::from_draft(&draft).unwrap()
}

/// A store listing of the narrated recording of the same book.
fn narrated_listing() -> bookclerk_resolve::Listing {
    narrated_listing_of("LIBRO-ASR", "All Systems Red", "9781250214720")
}

/// A narrated store listing of `title` by the same author, sold as
/// `product_id` under `isbn`.
fn narrated_listing_of(product_id: &str, title: &str, isbn: &str) -> bookclerk_resolve::Listing {
    use bookclerk_resolve as resolve;
    let draft = resolve::ListingDraft {
        plugin_key: "libro".into(),
        marketplace: Some("us".into()),
        product_id: product_id.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        abridgement: Some(resolve::Abridgement::Unabridged),
        title: title.into(),
        identifiers: vec![(resolve::IdentifierScheme::Isbn, isbn.into(), None)],
        credits: vec![("Martha Wells".into(), resolve::CreditRole::Author, None)],
        ..resolve::ListingDraft::default()
    };
    resolve::Listing::from_draft(&draft).unwrap()
}

#[tokio::test]
async fn owning_the_narrated_book_leaves_a_wish_for_the_dramatisation_open() {
    for profile in crate::test_support::Profile::ALL {
        let store = store_under(profile).await;
        store
            .upsert_account("audible", "acct-1", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = crate::NewBook::minimal("B0ASR", "acct-1", "us", "All Systems Red");
        book.authors = Some("Martha Wells".into());
        book.narrators = Some("Kevin R. Free".into());
        let saved = store.upsert_book(&book).await.unwrap();
        let work = store
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        store
            .record_catalog_listing(&dramatised_listing())
            .await
            .unwrap();

        let recordings = store
            .work_recordings(std::slice::from_ref(&work))
            .await
            .unwrap();
        let kinds: Vec<(Option<RecordingKind>, bool)> = recordings[&work]
            .iter()
            .map(|r| (r.track.as_ref().map(|t| t.kind), r.held))
            .collect();
        assert!(
            kinds.contains(&(Some(RecordingKind::Narration), true))
                && kinds.contains(&(Some(RecordingKind::Dramatisation), false)),
            "{profile:?}: {kinds:?}"
        );
        let held = store
            .held_tracks(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(held[&work].tracks.len(), 1, "{profile:?}");

        // A wish made on the dramatisation's store card is for that
        // track, and is not the same wish as one for the narration.
        let dramatised_edition = {
            use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
            let expression = recordings[&work]
                .iter()
                .find(|r| r.track.as_ref().map(|t| t.kind) == Some(RecordingKind::Dramatisation))
                .unwrap()
                .expression_id
                .clone();
            editions::Entity::find()
                .filter(editions::Column::ExpressionId.eq(expression))
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .id
        };
        let request = |title: &str| crate::NewTitleRequest {
            uuid: None,
            identity_id: None,
            title: title.into(),
            authors: Some("Martha Wells".into()),
            asin: None,
            isbn: None,
            notes: None,
            status: crate::RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        };
        let any = store
            .create_title_request(&request("All Systems Red"))
            .await
            .unwrap();
        assert_eq!(any.work_id, work, "{profile:?}");
        assert_eq!(any.recording, None);
        let wish = store
            .create_title_request_for(
                &request("All Systems Red"),
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(dramatised_edition.clone()),
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        // The wish for any recording takes the track once one is named.
        assert_eq!(wish.uuid, any.uuid, "{profile:?}");
        let wanted = wish.recording.clone().expect("the wish names its track");
        assert_eq!(wanted.kind, RecordingKind::Dramatisation);
        assert!(!held[&work].satisfy(Some(&wanted)), "{profile:?}");
        assert!(held[&work].satisfy(None));

        let queue = store.list_global_request_queue().await.unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].recording.as_ref(), Some(&wanted));
        // The work's one tracked entry takes wishes for any recording.
        assert!(!queue[0].own_track_only, "{profile:?}");
        assert_eq!(
            queue[0].entry_key(),
            format!("{work}#dramatisation:full:en"),
            "{profile:?}"
        );
        // The page reads only answer this wish on its own track.
        let ids = [work.clone()];
        let narrated = held[&work].tracks[0].clone();
        assert!(store
            .wished_among(&ids, None, Some(&narrated))
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .wished_among(&ids, None, Some(&wanted))
                .await
                .unwrap()
                .len(),
            1
        );

        // Once someone else wishes for the narration, the work is wished
        // in two tracks: a wish for any recording is an entry of its own
        // and neither tracked entry takes it.
        store
            .record_catalog_listing(&narrated_listing())
            .await
            .unwrap();
        let narrated_edition = {
            use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
            crate::entities::store_listings::Entity::find()
                .filter(crate::entities::store_listings::Column::ProductId.eq("LIBRO-ASR"))
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .edition_id
        };
        let bob = store
            .upsert_portal_identity("audiobookshelf", "u2", Some("bob"))
            .await
            .unwrap();
        let carol = store
            .upsert_portal_identity("audiobookshelf", "u3", Some("carol"))
            .await
            .unwrap();
        let narration = store
            .create_title_request_for(
                &crate::NewTitleRequest {
                    identity_id: Some(bob.id),
                    ..request("All Systems Red")
                },
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(narrated_edition.clone()),
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_eq!(
            narration.recording.as_ref().map(|t| t.kind),
            Some(RecordingKind::Narration),
            "{profile:?}"
        );
        store
            .create_title_request_for(
                &crate::NewTitleRequest {
                    identity_id: Some(carol.id),
                    ..request("All Systems Red")
                },
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: None,
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        let queue = store.list_global_request_queue().await.unwrap();
        let flags: BTreeMap<Option<RecordingKind>, bool> = queue
            .iter()
            .map(|e| (e.recording.as_ref().map(|t| t.kind), e.own_track_only))
            .collect();
        assert_eq!(
            flags,
            BTreeMap::from([
                (None, false),
                (Some(RecordingKind::Narration), true),
                (Some(RecordingKind::Dramatisation), true),
            ]),
            "{profile:?}: {queue:?}"
        );

        // The same person's wish for the dramatisation is a wish of its
        // own beside the narration; when the stores then place the
        // narration wish on the dramatised edition of the same work, it
        // folds into that wish instead of counting the person twice.
        let bob_dramatised = store
            .create_title_request_for(
                &crate::NewTitleRequest {
                    identity_id: Some(bob.id),
                    ..request("All Systems Red")
                },
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(dramatised_edition.clone()),
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_ne!(bob_dramatised.uuid, narration.uuid, "{profile:?}");
        let moved = store
            .repoint_title_request(
                &narration.uuid,
                &crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(dramatised_edition.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            moved,
            crate::Repointed::Folded(bob_dramatised.uuid.clone()),
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn a_typed_wish_wants_any_recording_and_a_fold_keeps_the_track() {
    for profile in crate::test_support::Profile::ALL {
        let store = store_under(profile).await;
        store
            .record_catalog_listing(&dramatised_listing())
            .await
            .unwrap();
        let (work, dramatised) = {
            use sea_orm::EntityTrait as _;
            let listing = crate::entities::store_listings::Entity::find()
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            let edition = editions::Entity::find_by_id(listing.edition_id.clone())
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            let expression =
                crate::entities::expressions::Entity::find_by_id(edition.expression_id.clone())
                    .one(store.db())
                    .await
                    .unwrap()
                    .unwrap();
            (expression.work_id, edition.id)
        };
        let request = |title: &str| crate::NewTitleRequest {
            uuid: None,
            identity_id: None,
            title: title.into(),
            authors: Some("Martha Wells".into()),
            asin: None,
            isbn: Some("9780000000001".into()),
            notes: None,
            status: crate::RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        };
        // A book typed in by title gets a catalog edition nobody picked:
        // the wish still wants any recording.
        let typed = store
            .create_title_request(&request("Artificial Condition"))
            .await
            .unwrap();
        assert!(typed.edition_id.is_some(), "{profile:?}");
        assert_eq!(typed.recording, None, "{profile:?}");

        // A wish for any recording of the dramatised work, then the typed
        // wish's lookups move it there: it folds, and the survivor takes
        // the dramatisation's track.
        let any = store
            .create_title_request_for(
                &request("All Systems Red"),
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: None,
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_eq!(any.recording, None);
        let moved = store
            .repoint_title_request(
                &typed.uuid,
                &crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(dramatised.clone()),
                },
            )
            .await
            .unwrap();
        assert!(
            matches!(&moved, crate::Repointed::Folded(u) if *u == any.uuid),
            "{profile:?}: {moved:?}"
        );
        let survivor = store
            .get_title_request_by_uuid(&any.uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            survivor.recording.map(|t| t.kind),
            Some(RecordingKind::Dramatisation),
            "{profile:?}"
        );

        // A refinement read before another changed the wish loses.
        assert!(matches!(
            store
                .refine_title_request(&any, Some(&dramatised))
                .await
                .unwrap(),
            crate::store::Refined::Kept(_) | crate::store::Refined::Lost
        ));
        let mut stale = any.clone();
        stale.edition_id = Some(String::from("another-edition"));
        assert!(
            matches!(
                store
                    .refine_title_request(&stale, Some(&dramatised))
                    .await
                    .unwrap(),
                crate::store::Refined::Lost
            ),
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn an_intake_pass_never_overwrites_a_track_named_after_its_read() {
    use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
    for profile in crate::test_support::Profile::ALL {
        let store = store_under(profile).await;
        store
            .record_catalog_listing(&dramatised_listing())
            .await
            .unwrap();
        store
            .record_catalog_listing(&narrated_listing())
            .await
            .unwrap();
        let edition_of = |product: &'static str| {
            let store = &store;
            async move {
                crate::entities::store_listings::Entity::find()
                    .filter(crate::entities::store_listings::Column::ProductId.eq(product))
                    .one(store.db())
                    .await
                    .unwrap()
                    .unwrap()
                    .edition_id
            }
        };
        let narrated = edition_of("LIBRO-ASR").await;
        let dramatised = {
            let listing = crate::entities::store_listings::Entity::find()
                .filter(crate::entities::store_listings::Column::ProductId.ne("LIBRO-ASR"))
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            listing.edition_id
        };
        let work = {
            let edition = editions::Entity::find_by_id(narrated.clone())
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            crate::entities::expressions::Entity::find_by_id(edition.expression_id)
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .work_id
        };
        let request = |title: &str| crate::NewTitleRequest {
            uuid: None,
            identity_id: None,
            title: title.into(),
            authors: Some("Martha Wells".into()),
            asin: None,
            isbn: Some("9780000000001".into()),
            notes: None,
            status: crate::RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        };
        let read = |uuid: String| {
            let store = &store;
            async move {
                crate::entities::title_requests::Entity::find()
                    .filter(crate::entities::title_requests::Column::Uuid.eq(uuid))
                    .one(store.db())
                    .await
                    .unwrap()
                    .unwrap()
            }
        };
        // The person names the narration while intake's lookups (which
        // placed the wish on the dramatisation) were running.
        let name_narration = |uuid: String| {
            let store = &store;
            let work = work.clone();
            let narrated = narrated.clone();
            async move {
                crate::entities::title_requests::Entity::update_many()
                    .col_expr(
                        crate::entities::title_requests::Column::WorkId,
                        sea_orm::sea_query::Expr::value(work),
                    )
                    .col_expr(
                        crate::entities::title_requests::Column::EditionId,
                        sea_orm::sea_query::Expr::value(narrated),
                    )
                    .filter(crate::entities::title_requests::Column::Uuid.eq(uuid))
                    .exec(store.db())
                    .await
                    .unwrap();
            }
        };
        let placed = crate::WishWork {
            work_id: work.clone(),
            edition_id: Some(dramatised.clone()),
        };

        let any = store
            .create_title_request_for(
                &request("All Systems Red"),
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: None,
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_eq!(any.recording, None, "{profile:?}");
        // The move: another person's wish, so no survivor of theirs can
        // take it. Intake's write misses and the named track stays.
        let bob = store
            .upsert_portal_identity("audiobookshelf", "u2", Some("bob"))
            .await
            .unwrap();
        let typed = store
            .create_title_request(&crate::NewTitleRequest {
                identity_id: Some(bob.id),
                ..request("Artificial Condition")
            })
            .await
            .unwrap();
        let stale = read(typed.uuid.clone()).await;
        let as_read = crate::WishWork {
            work_id: stale.work_id.clone(),
            edition_id: stale.edition_id.clone(),
        };
        name_narration(typed.uuid.clone()).await;
        // The production pass compares the wish with its pre-lookup
        // read before anything else.
        assert_eq!(
            store
                .repoint_title_request_as_read(&typed.uuid, &as_read, &placed)
                .await
                .unwrap(),
            crate::Repointed::Changed,
            "{profile:?}"
        );
        let moved = store.repoint_read_wish(stale, &placed).await.unwrap();
        assert_eq!(moved, crate::Repointed::Changed, "{profile:?}");
        let now = read(typed.uuid.clone()).await;
        assert_eq!(
            now.edition_id.as_deref(),
            Some(narrated.as_str()),
            "{profile:?}"
        );
        assert_eq!(now.status, "open", "{profile:?}");

        // The fold: the wish for any recording of the work (made before
        // the others) would take this one, but the cancel misses, so
        // neither wish changes.
        let second = store
            .create_title_request(&request("Rogue Protocol"))
            .await
            .unwrap();
        let stale = read(second.uuid.clone()).await;
        name_narration(second.uuid.clone()).await;
        let folded = store.repoint_read_wish(stale, &placed).await.unwrap();
        assert_eq!(folded, crate::Repointed::Changed, "{profile:?}");
        let now = read(second.uuid.clone()).await;
        assert_eq!(now.status, "open", "{profile:?}");
        assert_eq!(
            now.edition_id.as_deref(),
            Some(narrated.as_str()),
            "{profile:?}"
        );
        assert_ne!(second.uuid, any.uuid, "{profile:?}");
        let survivor = store
            .get_title_request_by_uuid(&any.uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(survivor.status, crate::RequestStatus::Open, "{profile:?}");
        assert_eq!(survivor.recording, None, "{profile:?}");
        assert_eq!(survivor.edition_id, any.edition_id, "{profile:?}");

        // The atomic fold: when the survivor changed after it was read,
        // the batch reopens the wish it cancelled, so neither changes.
        let third = store
            .create_title_request(&request("Exit Strategy"))
            .await
            .unwrap();
        let price = |cents| crate::models::TargetPrice {
            price_cents: cents,
            currency: String::from("USD"),
        };
        store
            .set_wish_target_price(&third.uuid, Some(&price(500)))
            .await
            .unwrap();
        let third_row = read(third.uuid.clone()).await;
        let mut stale_survivor = survivor.clone();
        stale_survivor.edition_id = Some(String::from("another-edition"));
        let fold = store
            .fold_into_survivor(&third_row, &stale_survivor, Some(&dramatised))
            .await
            .unwrap();
        assert_eq!(
            fold,
            crate::store::catalog_intake::Fold::SurvivorChanged,
            "{profile:?}"
        );
        assert_eq!(read(third.uuid.clone()).await.status, "open", "{profile:?}");
        let kept = read(any.uuid.clone()).await;
        assert_eq!(kept.edition_id, any.edition_id, "{profile:?}");
        assert_eq!(kept.target_price_cents, None, "{profile:?}");
        // A survivor read on another work misses the guard too, with or
        // without a track to take.
        let mut moved_survivor = survivor.clone();
        moved_survivor.work_id = String::from("another-work");
        for refine in [Some(dramatised.as_str()), None] {
            let fold = store
                .fold_into_survivor(&third_row, &moved_survivor, refine)
                .await
                .unwrap();
            assert_eq!(
                fold,
                crate::store::catalog_intake::Fold::SurvivorChanged,
                "{profile:?}"
            );
            assert_eq!(read(third.uuid.clone()).await.status, "open", "{profile:?}");
        }

        // With the survivor as read, it takes the track and the wish
        // is cancelled together.
        let fold = store
            .fold_into_survivor(&third_row, &survivor, Some(&dramatised))
            .await
            .unwrap();
        assert_eq!(
            fold,
            crate::store::catalog_intake::Fold::Done,
            "{profile:?}"
        );
        assert_eq!(
            read(third.uuid.clone()).await.status,
            "cancelled",
            "{profile:?}"
        );
        assert_eq!(
            read(any.uuid.clone()).await.edition_id.as_deref(),
            Some(dramatised.as_str()),
            "{profile:?}"
        );
        let waits = |cents| (Some(cents), Some(String::from("USD")));
        let kept = read(any.uuid.clone()).await;
        assert_eq!(
            (kept.target_price_cents, kept.target_price_currency),
            waits(500),
            "{profile:?}: the price goes on with the survivor"
        );

        // A wish naming an edition the pool cannot place yet does not
        // join the person's wish for a named recording: intake later
        // places it on the narration and the dramatised wish stays.
        let carol = store
            .upsert_portal_identity("audiobookshelf", "u3", Some("carol"))
            .await
            .unwrap();
        let carols = |title: &str| crate::NewTitleRequest {
            identity_id: Some(carol.id),
            ..request(title)
        };
        let carol_dramatised = store
            .create_title_request_for(
                &carols("All Systems Red"),
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(dramatised.clone()),
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        let carol_unplaced = store
            .create_title_request_for(
                &crate::NewTitleRequest {
                    isbn: Some("9781250214720".into()),
                    ..carols("All Systems Red")
                },
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: None,
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_ne!(carol_unplaced.uuid, carol_dramatised.uuid, "{profile:?}");
        let moved = store
            .repoint_title_request(
                &carol_unplaced.uuid,
                &crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(narrated.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(moved, crate::Repointed::Moved, "{profile:?}");
        assert_eq!(
            read(carol_dramatised.uuid.clone())
                .await
                .edition_id
                .as_deref(),
            Some(dramatised.as_str()),
            "{profile:?}"
        );

        // Two editions the pool cannot place yet stay two wishes: their
        // recordings may differ, so neither joins the other.
        let dave = store
            .upsert_portal_identity("audiobookshelf", "u4", Some("dave"))
            .await
            .unwrap();
        let unplaced = |isbn: Option<&str>, asin: Option<&str>| crate::NewTitleRequest {
            identity_id: Some(dave.id),
            isbn: isbn.map(str::to_string),
            asin: asin.map(str::to_string),
            ..request("All Systems Red")
        };
        let unknown = crate::WishWork {
            work_id: work.clone(),
            edition_id: None,
        };
        let first = store
            .create_title_request_for(
                &unplaced(Some("9781250214720"), None),
                Some(&unknown),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        let other = store
            .create_title_request_for(
                &unplaced(None, Some("B0UNPLACED1")),
                Some(&unknown),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_ne!(first.uuid, other.uuid, "{profile:?}");

        // An edition no store lists names no track either: a wish
        // naming it by ISBN does not join a wish for a named recording.
        let unlisted_listing =
            narrated_listing_of("LIBRO-ASR-UNLISTED", "All Systems Red", "9781250214737");
        store
            .record_catalog_listing(&unlisted_listing)
            .await
            .unwrap();
        let unlisted = edition_of("LIBRO-ASR-UNLISTED").await;
        crate::entities::store_listings::Entity::delete_many()
            .filter(crate::entities::store_listings::Column::ProductId.eq("LIBRO-ASR-UNLISTED"))
            .exec(store.db())
            .await
            .unwrap();
        let erin = store
            .upsert_portal_identity("audiobookshelf", "u5", Some("erin"))
            .await
            .unwrap();
        let erins = |title: &str| crate::NewTitleRequest {
            identity_id: Some(erin.id),
            ..request(title)
        };
        let erin_dramatised = store
            .create_title_request_for(
                &erins("All Systems Red"),
                Some(&placed),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        let erin_unlisted = store
            .create_title_request_for(
                &crate::NewTitleRequest {
                    isbn: Some("9781250214737".into()),
                    ..erins("All Systems Red")
                },
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: Some(unlisted.clone()),
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_ne!(erin_unlisted.uuid, erin_dramatised.uuid, "{profile:?}");

        // A refinement checks the work it read: a wish that moved to
        // another work meanwhile does not take this work's track.
        let frank = store
            .upsert_portal_identity("audiobookshelf", "u6", Some("frank"))
            .await
            .unwrap();
        let franks = store
            .create_title_request_for(
                &crate::NewTitleRequest {
                    identity_id: Some(frank.id),
                    isbn: None,
                    ..request("All Systems Red")
                },
                Some(&crate::WishWork {
                    work_id: work.clone(),
                    edition_id: None,
                }),
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        let other_book = narrated_listing_of("LIBRO-NE", "Network Effect", "9781250229861");
        store.record_catalog_listing(&other_book).await.unwrap();
        let other_work = {
            let edition = editions::Entity::find_by_id(edition_of("LIBRO-NE").await)
                .one(store.db())
                .await
                .unwrap()
                .unwrap();
            crate::entities::expressions::Entity::find_by_id(edition.expression_id)
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .work_id
        };
        assert_ne!(other_work, work, "{profile:?}");
        crate::entities::title_requests::Entity::update_many()
            .col_expr(
                crate::entities::title_requests::Column::WorkId,
                sea_orm::sea_query::Expr::value(other_work.clone()),
            )
            .filter(crate::entities::title_requests::Column::Uuid.eq(franks.uuid.clone()))
            .exec(store.db())
            .await
            .unwrap();
        assert!(
            matches!(
                store
                    .refine_title_request(&franks, Some(narrated.as_str()))
                    .await
                    .unwrap(),
                crate::store::Refined::Lost
            ),
            "{profile:?}"
        );
        let franks_now = read(franks.uuid.clone()).await;
        assert_eq!(franks_now.work_id, other_work, "{profile:?}");
        assert_eq!(franks_now.edition_id, None, "{profile:?}");
    }
}

#[tokio::test]
async fn each_held_edition_tells_its_own_download_and_listener() {
    for profile in crate::test_support::Profile::ALL {
        let store = store_under(profile).await;
        let name = profile.name();
        store
            .upsert_account("audible", "acct-1", "us", None, true, "audible")
            .await
            .unwrap();
        let mut full = crate::NewBook::minimal("B0FULL", "acct-1", "us", "All Systems Red");
        full.authors = Some("Martha Wells".into());
        let mut short = crate::NewBook::minimal("B0SHORT", "acct-1", "us", "All Systems Red");
        short.authors = Some("Martha Wells".into());
        short.is_abridged = true;
        let saved = store.upsert_book(&full).await.unwrap();
        store.upsert_book(&short).await.unwrap();
        // In the pool only: nobody holds it.
        store
            .record_catalog_listing(&dramatised_listing())
            .await
            .unwrap();
        let work = store
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        store
            .set_acquire_status(
                "B0FULL",
                "acct-1",
                crate::AcquireStatus::Acquired,
                Some("full.m4b"),
                None,
            )
            .await
            .unwrap();
        let user = store
            .create_user(crate::UserRole::Member, Some("robin"), None)
            .await
            .unwrap();
        let full_edition = store.acquire_titles_named(None, "B0FULL").await.unwrap()[0]
            .edition_id
            .clone();
        store
            .set_edition_progress(
                user.id,
                &full_edition,
                Some(&work),
                &crate::EditionProgressEdit {
                    position: crate::PlaybackMs::new(5_000),
                    duration: None,
                    finished: None,
                },
            )
            .await
            .unwrap();

        let works = [work.clone()];
        let held = store.held_editions(&works, Some(user.id)).await.unwrap();
        let editions = &held[&work];
        assert_eq!(editions.len(), 2, "{name}: {editions:?}");
        let (full, short): (Vec<_>, Vec<_>) =
            editions.iter().partition(|e| e.edition_id == full_edition);
        assert_eq!(full[0].acquire_status, crate::AcquireStatus::Acquired);
        assert!(full[0].is_audio && full[0].played, "{name}");
        assert_eq!(short[0].acquire_status, crate::AcquireStatus::NotAcquired);
        assert!(!short[0].played, "{name}");
        assert!(!short[0].answers(full[0].track.as_ref()), "{name}");
        assert!(short[0].answers(None));
        let furthest = crate::furthest_acquire(editions);
        assert_eq!(furthest, Some(crate::AcquireStatus::Acquired));

        let nobody = store.held_editions(&works, None).await.unwrap();
        assert!(nobody[&work].iter().all(|e| !e.played), "{name}");
        assert!(store.held_editions(&[], None).await.unwrap().is_empty());
    }
}
