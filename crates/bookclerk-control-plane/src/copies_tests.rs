//! A trusted branch is planned and granted the copy this library holds of
//! an edition; everyone else, and every edition without a copy, is not;
//! and a grant stops opening downloads the moment any of its conditions
//! ends.

use bookclerk_node_proto::{copy_granted_problem, CopyGrantedFrame, CopyRole, UploadProbe};
use sea_orm::EntityTrait;

use super::*;
use crate::models::{UserRole, UserStatus};
use crate::test_support::{sqlite::memory, Profile};
use crate::window_books::tests::{add_branch, hold, raw, BRANCH};

/// The ASIN of the edition the tests copy.
const ASIN: &str = "B0COPY0001";

/// The primary audio key of that edition.
const PRIMARY: &str = "Ann Author/Title/Title.m4b";

/// The listing a branch names that edition by.
fn listing(product_id: &str) -> CopyListing<'_> {
    CopyListing {
        store: "audible",
        marketplace: "us",
        product_id,
        languages: &[],
    }
}

/// A library where Riley's account holds [`ASIN`], acquired with a probed
/// primary audio file, a chapter, a cover, a PDF outside the title's
/// folder, and (on a second destination) a cover alone; answers Riley's
/// user id.
async fn library_with_a_copy(store: &LibraryStore) -> i64 {
    let riley = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    hold(store, riley, "riley-acct", &[ASIN.to_string()]).await;
    store
        .set_acquire_status(
            ASIN,
            "riley-acct",
            AcquireStatus::Acquired,
            Some(PRIMARY),
            None,
        )
        .await
        .unwrap();
    let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
    let owner = store
        .file_owner_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    for (destination, key, role) in [
        ("local", PRIMARY, FileRole::Audio),
        (
            "local",
            "Ann Author/Title/Chapters/01.mp3",
            FileRole::Chapter,
        ),
        ("local", "Ann Author/Title/cover.jpg", FileRole::Cover),
        ("local", "Ann Author/Elsewhere/notes.pdf", FileRole::Pdf),
        ("s3", "Ann Author/Title/cover.jpg", FileRole::Cover),
    ] {
        assert!(store
            .record_edition_file(destination, key, &owner, role)
            .await
            .unwrap());
    }
    assert!(store
        .set_edition_file_probe(
            "local",
            PRIMARY,
            &owner,
            &crate::FileProbe {
                content_type: "audio/mp4".into(),
                bitrate_kbps: Some(125),
                lossless: false,
                source_store: Some("audible".into()),
            },
            &[],
        )
        .await
        .unwrap());
    riley
}

/// The plan, or a panic naming what came instead.
async fn planned(store: &LibraryStore, node: &str) -> CopyPlan {
    match plan_copy(store, CopyHolder::Node(node), listing(ASIN))
        .await
        .unwrap()
    {
        CopyPlanned::Planned(plan) => plan,
        other => panic!("not planned: {other:?}"),
    }
}

/// A trusted branch is planned the edition's files on the destination
/// that holds its primary audio: the audio first, the rest in key order,
/// named below the title's folder, with what the probe found. Under every
/// database profile.
#[tokio::test]
async fn a_trusted_branch_is_planned_the_librarys_copy_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = library_with_a_copy(&store).await;
        add_branch(&store, BRANCH, riley).await;

        let plan = planned(&store, BRANCH).await;
        assert_eq!(plan.person, riley, "{name}");
        assert_eq!(plan.copy.content_type, "audio/mp4", "{name}");
        assert_eq!(plan.copy.bitrate_kbps, Some(125), "{name}");
        // The second destination holds no primary audio: not offered.
        assert_eq!(
            plan.destinations.keys().collect::<Vec<_>>(),
            ["local"],
            "{name}"
        );
        let files = &plan.destinations["local"];
        let listed: Vec<(&str, &str, CopyRole)> = files
            .iter()
            .map(|file| (file.key.as_str(), file.file.name.as_str(), file.file.role))
            .collect();
        assert_eq!(
            listed,
            [
                (PRIMARY, "Title.m4b", CopyRole::Audio),
                (
                    "Ann Author/Title/Chapters/01.mp3",
                    "Chapters/01.mp3",
                    CopyRole::Chapter
                ),
                ("Ann Author/Title/cover.jpg", "cover.jpg", CopyRole::Cover),
            ],
            "{name}: the PDF outside the title's folder is left out"
        );
        // Only the primary audio and parts play; a chapter file beside a
        // whole-book file does not.
        assert_eq!(
            files.iter().map(|file| file.file.track).collect::<Vec<_>>(),
            [Some(1), None, None],
            "{name}"
        );
        assert_eq!(
            (files[0].file.content_type.as_deref(), &files[0].file.probe),
            (
                Some("audio/mp4"),
                &Some(UploadProbe {
                    bitrate_kbps: Some(125),
                    lossless: false,
                    source_store: Some("audible".into()),
                    streams: Vec::new(),
                })
            ),
            "{name}"
        );
        assert_eq!(
            (&files[1].file.content_type, &files[1].file.probe),
            (&None, &None),
            "{name}: an unprobed chapter states nothing"
        );
        // The list is one a frame may carry.
        let sized: Vec<_> = files.iter().map(|file| file.file.clone()).collect();
        assert_eq!(
            copy_granted_problem(&CopyGrantedFrame {
                copy_id: "6f1c2b7e-0d4a-4e8b-9a51-2c3d4e5f6a7b",
                sealed_token: "t",
                expires_in_secs: 60,
                copy: &plan.copy,
                files: &sized,
            }),
            None,
            "{name}"
        );

        // Granted, downloaded, and found again by its token alone.
        let opened = open_copy(&store, CopyHolder::Node(BRANCH), &plan, "local", "owner-1")
            .await
            .unwrap()
            .expect("the plan lists that destination");
        assert_eq!(
            opened.expires_in_secs,
            u64::try_from(COPY_TOKEN_TTL_SECS).unwrap()
        );
        let download = authorize_copy(&store, &opened.copy_id, &opened.token)
            .await
            .unwrap()
            .expect("a live grant");
        assert_eq!(
            (
                download.serving_node_id.as_str(),
                download.destination.as_str()
            ),
            ("owner-1", "local"),
            "{name}"
        );
        assert_eq!(&download.files, files, "{name}");
    }
}

/// A member sees every book in the library, so a branch whose owner holds
/// no store account is still given another member's edition.
#[tokio::test]
async fn a_member_may_take_an_edition_another_member_provided() {
    let store = memory(Profile::ALL[0]).await.into_store();
    library_with_a_copy(&store).await;
    let sam = store
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .unwrap()
        .id;
    add_branch(&store, "sams-branch", sam).await;
    assert_eq!(planned(&store, "sams-branch").await.person, sam);
}

/// A person's patron scope decides which copies they may take and play:
/// a branch whose owner's scope hides the book is not found, its owner
/// may not play it, and a person keeps their own books whatever their
/// scope says. Under every database profile.
#[tokio::test]
async fn a_patron_scope_decides_the_copies_a_person_may_take_under_every_profile() {
    use crate::{set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = library_with_a_copy(&store).await;
        let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
        let work = store
            .work_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        store.refresh_library_works(&[work]).await.unwrap();
        let sam = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap()
            .id;
        add_branch(&store, "sams-branch", sam).await;
        add_branch(&store, BRANCH, riley).await;
        let no_ann = PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "Ann Author".into(),
                effect: RuleEffect::Exclude,
            }],
            explicit: Default::default(),
        };
        let edition = planned(&store, "sams-branch").await.edition_id;
        for person in [riley, sam] {
            set_patron_scope(&store, person, Some(no_ann.clone()))
                .await
                .unwrap();
        }

        assert_eq!(
            plan_copy(&store, CopyHolder::Node("sams-branch"), listing(ASIN))
                .await
                .unwrap(),
            CopyPlanned::NotFound,
            "{name}: outside Sam's scope"
        );
        assert!(
            plan_playback(&store, sam, &edition)
                .await
                .unwrap()
                .is_none(),
            "{name}: Sam may not play it either"
        );
        assert_eq!(planned(&store, BRANCH).await.person, riley, "{name}");
        assert!(
            plan_playback(&store, riley, &edition)
                .await
                .unwrap()
                .is_some(),
            "{name}: Riley's own book passes whatever the scope says"
        );
        set_patron_scope(&store, sam, None).await.unwrap();
        assert_eq!(
            planned(&store, "sams-branch").await.person,
            sam,
            "{name}: back to the library default, which hides nothing"
        );
    }
}

/// Anyone who is not a trusted branch is refused; an edition the library
/// does not list under that store, marketplace and product, or has not
/// acquired, is not found.
#[tokio::test]
async fn only_a_trusted_branch_is_answered_and_only_for_a_held_copy() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let riley = library_with_a_copy(&store).await;
    add_branch(&store, BRANCH, riley).await;
    hold(&store, riley, "riley-acct", &["B0NOTYET01".to_string()]).await;

    let ask = |node: &'static str, listing: CopyListing<'static>| {
        let store = store.clone();
        async move {
            plan_copy(&store, CopyHolder::Node(node), listing)
                .await
                .unwrap()
        }
    };
    assert_eq!(ask("nobody", listing(ASIN)).await, CopyPlanned::Refused);
    for (what, named) in [
        ("an unknown product", listing("B0UNKNOWN0")),
        ("not acquired", listing("B0NOTYET01")),
        (
            "another marketplace",
            CopyListing {
                marketplace: "uk",
                ..listing(ASIN)
            },
        ),
        (
            "another store",
            CopyListing {
                store: "libro",
                ..listing(ASIN)
            },
        ),
    ] {
        assert_eq!(ask(BRANCH, named).await, CopyPlanned::NotFound, "{what}");
    }

    // The primary audio's row gone: there is nothing to list.
    raw(
        &store,
        &format!("DELETE FROM edition_files WHERE storage_key = '{PRIMARY}'"),
    )
    .await;
    assert_eq!(ask(BRANCH, listing(ASIN)).await, CopyPlanned::NotFound);

    // A branch whose credential was revoked, and one whose owner was
    // disabled, are refused like a stranger.
    add_branch(&store, "revoked", riley).await;
    raw(
        &store,
        "UPDATE node_credentials SET revoked_at = '2026-01-01T00:00:00Z' WHERE node_id = 'revoked'",
    )
    .await;
    assert_eq!(ask("revoked", listing(ASIN)).await, CopyPlanned::Refused);
    store
        .set_user_status(riley, UserStatus::Disabled)
        .await
        .unwrap();
    assert_eq!(ask(BRANCH, listing(ASIN)).await, CopyPlanned::Refused);
}

/// A grant opens downloads only with its own token, and stops the moment
/// the token expires, the files change, the edition leaves the library,
/// the branch's trust ends, or its owner is disabled.
#[tokio::test]
async fn a_grant_is_checked_afresh_on_every_download() {
    /// A library with a live grant; answers the grant.
    async fn granted() -> (LibraryStore, OpenedCopy) {
        let store = memory(Profile::ALL[0]).await.into_store();
        let riley = library_with_a_copy(&store).await;
        add_branch(&store, BRANCH, riley).await;
        let plan = planned(&store, BRANCH).await;
        // A destination the plan does not list opens nothing.
        assert!(
            open_copy(&store, CopyHolder::Node(BRANCH), &plan, "s3", "owner-1")
                .await
                .unwrap()
                .is_none()
        );
        let opened = open_copy(&store, CopyHolder::Node(BRANCH), &plan, "local", "owner-1")
            .await
            .unwrap()
            .unwrap();
        (store, opened)
    }
    /// Whether the grant still opens a download.
    async fn live(store: &LibraryStore, opened: &OpenedCopy) -> bool {
        authorize_copy(store, &opened.copy_id, &opened.token)
            .await
            .unwrap()
            .is_some()
    }

    let (store, opened) = granted().await;
    assert!(live(&store, &opened).await);
    // Only the token's hash is stored.
    let row = copy_grants::Entity::find_by_id(opened.copy_id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(row.token_hash, *opened.token);
    assert_eq!(row.token_hash, crate::hash_token(&opened.token));
    // The log redaction knows it while the grant is held.
    let line = format!("token {}", opened.token.as_str());
    assert!(!bookclerk_config::redact_str(&line).contains(opened.token.as_str()));
    // Nor does the grant print it.
    let printed = format!("{opened:?}");
    assert!(printed.contains(&opened.copy_id) && !printed.contains(opened.token.as_str()));
    assert_eq!(
        (row.holder_kind.as_str(), row.holder_id.as_str()),
        ("node", BRANCH)
    );

    // Another token, another copy's id, and ids and tokens that are not
    // ones at all.
    let other = {
        let plan = planned(&store, BRANCH).await;
        open_copy(&store, CopyHolder::Node(BRANCH), &plan, "local", "owner-1")
            .await
            .unwrap()
            .unwrap()
    };
    for (id, token) in [
        (opened.copy_id.as_str(), other.token.as_str()),
        (other.copy_id.as_str(), opened.token.as_str()),
        (opened.copy_id.as_str(), ""),
        ("not-a-copy-id", opened.token.as_str()),
        (
            "00000000-0000-0000-0000-000000000000",
            opened.token.as_str(),
        ),
    ] {
        assert_eq!(
            authorize_copy(&store, id, token).await.unwrap(),
            None,
            "{id}"
        );
    }
    let long = "a".repeat(129);
    assert_eq!(
        authorize_copy(&store, &opened.copy_id, &long)
            .await
            .unwrap(),
        None
    );

    // Each ending, on a fresh library.
    for (what, change) in [
        (
            "expired",
            "UPDATE copy_grants SET expires_at = '2020-01-01T00:00:00+00:00'".to_string(),
        ),
        (
            "an unreadable expiry",
            "UPDATE copy_grants SET expires_at = 'soon'".to_string(),
        ),
        (
            "a file written again",
            "UPDATE edition_files SET written_at = '2030-01-01T00:00:00Z' \
             WHERE storage_key LIKE '%cover.jpg' AND destination = 'local'"
                .to_string(),
        ),
        (
            "a file added",
            "INSERT INTO edition_files (destination, storage_key, owner_kind, owner_id, role, \
             lossless, writer, written_at) SELECT 'local', 'Ann Author/Title/extra.cue', \
             owner_kind, owner_id, 'sidecar', 0, 'acquire', written_at FROM edition_files \
             WHERE storage_key LIKE '%Title.m4b'"
                .to_string(),
        ),
        (
            "the primary audio gone",
            format!("DELETE FROM edition_files WHERE storage_key = '{PRIMARY}'"),
        ),
        (
            "no longer acquired",
            "UPDATE edition_acquisitions SET status = 'not_acquired'".to_string(),
        ),
        (
            "no longer held by any account",
            "DELETE FROM holdings".to_string(),
        ),
        (
            "the branch's credential revoked",
            "UPDATE node_credentials SET revoked_at = '2026-01-01T00:00:00Z'".to_string(),
        ),
        (
            "the branch given to another person",
            "UPDATE nodes SET owner_user_id = NULL".to_string(),
        ),
        (
            "the person disabled",
            "UPDATE users SET status = 'disabled'".to_string(),
        ),
        (
            "the grant read as a card's, which no card holds",
            "UPDATE copy_grants SET holder_kind = 'card'".to_string(),
        ),
    ] {
        let (store, opened) = granted().await;
        assert!(live(&store, &opened).await, "{what}: live before");
        raw(&store, &change).await;
        assert!(!live(&store, &opened).await, "{what}");
    }
}

/// A library card is planned and granted the library's copy for its
/// person, another member's edition included, and the grant opens
/// downloads only while that card is signed in: signing the card out, its
/// expiry, a disabled person, an identity that no longer names the person
/// or a session that is not a card's all end it. Under every database
/// profile.
#[tokio::test]
async fn a_library_card_is_granted_a_copy_while_it_is_signed_in_under_every_profile() {
    /// A library where Morgan, who holds no book, has a live card;
    /// answers Morgan's user id and the card's token hash.
    async fn with_a_card(profile: Profile) -> (LibraryStore, i64, String) {
        let store = memory(profile).await.into_store();
        library_with_a_copy(&store).await;
        let morgan = store
            .create_user(UserRole::Member, Some("Morgan"), None)
            .await
            .unwrap()
            .id;
        let identity = store
            .ensure_local_portal_identity(morgan, Some("Morgan"))
            .await
            .unwrap();
        let card = crate::hash_token("morgans-card");
        store
            .insert_clerk_session(
                &card,
                identity.id,
                Utc::now() + Duration::hours(1),
                "Morgan's phone",
                bookclerk_node_proto::ClerkScope::Member,
            )
            .await
            .unwrap();
        (store, morgan, card)
    }
    /// The grant of [`ASIN`] to the card.
    async fn granted(store: &LibraryStore, card: &str) -> (CopyPlan, OpenedCopy) {
        let CopyPlanned::Planned(plan) = plan_copy(store, CopyHolder::Card(card), listing(ASIN))
            .await
            .unwrap()
        else {
            panic!("the card was not planned a copy");
        };
        let opened = open_copy(store, CopyHolder::Card(card), &plan, "local", "owner-1")
            .await
            .unwrap()
            .unwrap();
        (plan, opened)
    }

    for profile in Profile::ALL {
        let name = profile.name();
        let (store, morgan, card) = with_a_card(profile).await;
        let (plan, opened) = granted(&store, &card).await;
        assert_eq!(plan.person, morgan, "{name}");
        let row = copy_grants::Entity::find_by_id(opened.copy_id.clone())
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                row.holder_kind.as_str(),
                row.holder_id.as_str(),
                row.user_id
            ),
            ("card", card.as_str(), morgan),
            "{name}"
        );
        let download = authorize_copy(&store, &opened.copy_id, &opened.token)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{name}: the grant opens no download"));
        assert_eq!(download.destination, "local", "{name}");

        // A card nobody holds, and a node id where a card is expected.
        for holder in [
            CopyHolder::Card("0000"),
            CopyHolder::Card(BRANCH),
            CopyHolder::Node(card.as_str()),
        ] {
            assert_eq!(
                plan_copy(&store, holder, listing(ASIN)).await.unwrap(),
                CopyPlanned::Refused,
                "{name}: {holder:?}"
            );
        }
        // The same answer for an edition the library has no copy of.
        assert_eq!(
            plan_copy(&store, CopyHolder::Card(&card), listing("B0NOCOPY00"))
                .await
                .unwrap(),
            CopyPlanned::NotFound,
            "{name}"
        );

        // Turning downloads off for Morgan ends the grant and refuses a
        // new plan; turning them back on restores both.
        for allowed in [false, true] {
            crate::set_member_control_overrides(
                &store,
                morgan,
                crate::ControlOverrides {
                    download: Some(allowed),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            assert_eq!(
                authorize_copy(&store, &opened.copy_id, &opened.token)
                    .await
                    .unwrap()
                    .is_some(),
                allowed,
                "{name}: downloads {allowed}"
            );
            assert_eq!(
                matches!(
                    plan_copy(&store, CopyHolder::Card(&card), listing(ASIN))
                        .await
                        .unwrap(),
                    CopyPlanned::Planned(_)
                ),
                allowed,
                "{name}: downloads {allowed}"
            );
        }

        // Signing the card out ends the grant at once.
        assert!(store.delete_clerk_session(&card).await.unwrap());
        assert_eq!(
            authorize_copy(&store, &opened.copy_id, &opened.token)
                .await
                .unwrap(),
            None,
            "{name}: signed out"
        );
        assert_eq!(
            plan_copy(&store, CopyHolder::Card(&card), listing(ASIN))
                .await
                .unwrap(),
            CopyPlanned::Refused,
            "{name}: signed out"
        );

        // Each other ending, on a fresh library.
        for (what, change) in [
            (
                "the card expired",
                "UPDATE portal_sessions SET expires_at = '2020-01-01T00:00:00+00:00'",
            ),
            (
                "a browser session with that hash",
                "UPDATE portal_sessions SET kind = 'browser'",
            ),
            (
                "the person disabled",
                "UPDATE users SET status = 'disabled'",
            ),
            (
                "the identity names nobody",
                "UPDATE portal_identities SET user_id = NULL",
            ),
        ] {
            let (store, _, card) = with_a_card(profile).await;
            let (_, opened) = granted(&store, &card).await;
            raw(&store, change).await;
            assert_eq!(
                authorize_copy(&store, &opened.copy_id, &opened.token)
                    .await
                    .unwrap(),
                None,
                "{name}: {what}"
            );
        }

        // A card that now names another person does not carry the grant
        // over to them.
        let (store, _, card) = with_a_card(profile).await;
        let (_, opened) = granted(&store, &card).await;
        let other = store
            .create_user(UserRole::Member, Some("Sam"), None)
            .await
            .unwrap()
            .id;
        raw(
            &store,
            &format!("UPDATE portal_identities SET user_id = {other} WHERE user_id IS NOT NULL"),
        )
        .await;
        assert_eq!(
            authorize_copy(&store, &opened.copy_id, &opened.token)
                .await
                .unwrap(),
            None,
            "{name}: another person"
        );
    }
}

/// A destination that names files its own way holds the primary audio
/// under another key: its files are listed from the one row it recorded
/// as the primary audio, named below that file's folder. A destination
/// with two such rows and neither the acquisition's key is not offered.
#[tokio::test]
async fn a_destination_with_its_own_naming_is_planned_from_its_own_primary() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let riley = library_with_a_copy(&store).await;
    add_branch(&store, BRANCH, riley).await;
    let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
    let owner = store
        .file_owner_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    for (destination, key, role) in [
        ("b2", "Title (Ann Author)/Title.m4b", FileRole::Audio),
        ("b2", "Title (Ann Author)/Part 2.m4b", FileRole::Part),
        ("b2", "Title (Ann Author)/cover.jpg", FileRole::Cover),
        ("b2", "Other/stray.pdf", FileRole::Pdf),
        ("twice", "X/One.m4b", FileRole::Audio),
        ("twice", "X/Two.m4b", FileRole::Audio),
    ] {
        assert!(store
            .record_edition_file(destination, key, &owner, role)
            .await
            .unwrap());
    }
    let plan = planned(&store, BRANCH).await;
    assert_eq!(
        plan.destinations.keys().collect::<Vec<_>>(),
        ["b2", "local"]
    );
    let listed: Vec<(&str, &str, CopyRole)> = plan.destinations["b2"]
        .iter()
        .map(|file| (file.key.as_str(), file.file.name.as_str(), file.file.role))
        .collect();
    assert_eq!(
        listed,
        [
            ("Title (Ann Author)/Title.m4b", "Title.m4b", CopyRole::Audio),
            (
                "Title (Ann Author)/Part 2.m4b",
                "Part 2.m4b",
                CopyRole::Part
            ),
            ("Title (Ann Author)/cover.jpg", "cover.jpg", CopyRole::Cover),
        ]
    );
    // The parts are numbered in the order the library plays them.
    assert_eq!(
        plan.destinations["b2"]
            .iter()
            .map(|file| file.file.track)
            .collect::<Vec<_>>(),
        [Some(1), Some(2), None]
    );
    // The grant on that destination opens and is honoured.
    let opened = open_copy(&store, CopyHolder::Node(BRANCH), &plan, "b2", "owner-1")
        .await
        .unwrap()
        .unwrap();
    let download = authorize_copy(&store, &opened.copy_id, &opened.token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(download.destination, "b2");
    assert_eq!(download.files.len(), 3);
}

/// Only the primary audio's own library copy is offered: a destination
/// that holds just another copy (an MP3 the library keeps beside its M4B)
/// is not, and that copy's files are not listed beside the primary's.
#[tokio::test]
async fn only_the_primary_audios_own_copy_is_offered() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let riley = library_with_a_copy(&store).await;
    add_branch(&store, BRANCH, riley).await;
    let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
    let owner = store
        .file_owner_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    let m4b = bookclerk_config::OutputCopy::parse("m4b:original").unwrap();
    let mp3 = bookclerk_config::OutputCopy::parse("mp3:64k-mono").unwrap();
    for (destination, key, copy) in [
        ("local", PRIMARY, &m4b),
        ("local", "Ann Author/Title/Title.mp3", &mp3),
        ("phone", "Ann Author/Title/Title.mp3", &mp3),
    ] {
        assert!(store
            .record_edition_copy_file(destination, key, &owner, FileRole::Audio, Some(copy))
            .await
            .unwrap());
    }
    assert_eq!(
        store
            .edition_file_copy("phone", "Ann Author/Title/Title.mp3")
            .await
            .unwrap(),
        Some(mp3)
    );
    let plan = planned(&store, BRANCH).await;
    assert_eq!(plan.destinations.keys().collect::<Vec<_>>(), ["local"]);
    assert!(plan.destinations["local"]
        .iter()
        .all(|file| file.key != "Ann Author/Title/Title.mp3"));
    assert_eq!(plan.destinations["local"][0].key, PRIMARY);
}

/// A node's own stored copy is listed per destination from the main
/// output's key the caller names, while the edition is queued for an
/// acquire: the primary audio first and numbered, the probe it was
/// stored with, and the rest of the title's folder; a destination that
/// holds no primary audio, or only another copy (`output.copies`), lists
/// nothing. Under every database profile.
#[tokio::test]
async fn a_nodes_stored_copy_is_listed_from_the_main_outputs_key_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        library_with_a_copy(&store).await;
        let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
        let owner = store
            .file_owner_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        // An acquire under way marks the edition queued; the caller's key
        // still names the copy.
        store
            .set_acquire_status(ASIN, "riley-acct", AcquireStatus::Queued, None, None)
            .await
            .unwrap();

        let files = stored_copy_files(&store, owner.id(), "local", PRIMARY)
            .await
            .unwrap()
            .expect("the destination holds the primary audio");
        let listed: Vec<(&str, &str, FileRole, Option<u32>)> = files
            .iter()
            .map(|file| (file.key.as_str(), file.name.as_str(), file.role, file.track))
            .collect();
        assert_eq!(
            listed,
            [
                (PRIMARY, "Title.m4b", FileRole::Audio, Some(1)),
                (
                    "Ann Author/Title/Chapters/01.mp3",
                    "Chapters/01.mp3",
                    FileRole::Chapter,
                    None
                ),
                (
                    "Ann Author/Title/cover.jpg",
                    "cover.jpg",
                    FileRole::Cover,
                    None
                ),
            ],
            "{name}"
        );
        assert_eq!(
            (
                files[0].content_type.as_deref(),
                files[0].bitrate_kbps,
                files[0].lossless,
                files[0].source_store.as_deref(),
            ),
            (Some("audio/mp4"), Some(125), false, Some("audible")),
            "{name}"
        );
        assert_eq!(
            stored_copy_files(&store, owner.id(), "s3", PRIMARY)
                .await
                .unwrap(),
            None,
            "{name}: a cover alone is no copy"
        );
        assert_eq!(
            stored_copy_files(&store, owner.id(), "nowhere", PRIMARY)
                .await
                .unwrap(),
            None,
            "{name}"
        );

        // A destination that holds only another copy lists nothing when
        // the main output's key names the copy, though its own key would
        // list that other copy.
        let m4b = bookclerk_config::OutputCopy::parse("m4b:original").unwrap();
        let mp3 = bookclerk_config::OutputCopy::parse("mp3:64k-mono").unwrap();
        let other = "Ann Author/Title/Title.mp3";
        for (destination, key, copy) in [("local", PRIMARY, &m4b), ("phone", other, &mp3)] {
            store
                .record_edition_copy_file(destination, key, &owner, FileRole::Audio, Some(copy))
                .await
                .unwrap();
        }
        assert_eq!(
            stored_copy_files(&store, owner.id(), "phone", PRIMARY)
                .await
                .unwrap(),
            None,
            "{name}"
        );
        assert!(
            stored_copy_files(&store, owner.id(), "phone", other)
                .await
                .unwrap()
                .is_some(),
            "{name}"
        );
        // Named by its copy, that destination's own copy lists with the
        // files of no one copy in its folder, and another copy lists
        // nothing there.
        let phone = stored_copy_files_in(&store, owner.id(), "phone", &mp3)
            .await
            .unwrap()
            .expect("the destination holds the MP3 copy");
        assert_eq!(phone[0].key, other, "{name}");
        assert_eq!(phone[0].role, FileRole::Audio, "{name}");
        assert_eq!(phone[0].track, Some(1), "{name}");
        assert_eq!(
            stored_copy_files_in(&store, owner.id(), "phone", &m4b)
                .await
                .unwrap(),
            None,
            "{name}"
        );
        let local = stored_copy_files_in(&store, owner.id(), "local", &m4b)
            .await
            .unwrap()
            .expect("the primary destination holds the M4B copy");
        assert_eq!(local[0].key, PRIMARY, "{name}");
        assert_eq!(
            stored_copy_files_in(&store, owner.id(), "nowhere", &m4b)
                .await
                .unwrap(),
            None,
            "{name}"
        );
    }
}

/// A file the answer frame cannot carry (a name past the limit) is left
/// out, and an edition with more files than a frame lists is not offered
/// from that destination.
#[tokio::test]
async fn files_a_frame_cannot_carry_are_not_listed() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let riley = library_with_a_copy(&store).await;
    add_branch(&store, BRANCH, riley).await;
    let long = "x".repeat(bookclerk_node_proto::MAX_COPY_NAME_BYTES + 1);
    raw(
        &store,
        &format!(
            "INSERT INTO edition_files (destination, storage_key, owner_kind, owner_id, role, \
             lossless, writer, written_at) SELECT 'local', 'Ann Author/Title/{long}', \
             owner_kind, owner_id, 'sidecar', 0, 'acquire', written_at FROM edition_files \
             WHERE storage_key LIKE '%Title.m4b'"
        ),
    )
    .await;
    let plan = planned(&store, BRANCH).await;
    assert_eq!(plan.destinations["local"].len(), 3);

    for n in 0..bookclerk_node_proto::MAX_COPY_FILES {
        raw(
            &store,
            &format!(
                "INSERT INTO edition_files (destination, storage_key, owner_kind, owner_id, \
                 role, lossless, writer, written_at) SELECT 'local', \
                 'Ann Author/Title/Chapters/x{n:04}.mp3', owner_kind, owner_id, 'chapter', 0, \
                 'acquire', written_at FROM edition_files WHERE storage_key LIKE '%Title.m4b'"
            ),
        )
        .await;
    }
    assert_eq!(
        plan_copy(&store, CopyHolder::Node(BRANCH), listing(ASIN))
            .await
            .unwrap(),
        CopyPlanned::NotFound
    );
}

/// A person is planned the edition's audio alone, in play order, on every
/// destination that holds some; the plan's digest is the one a later
/// request must still match, so a file added to the edition ends it.
/// Under every database profile.
#[tokio::test]
async fn a_person_is_planned_an_editions_audio_to_play_under_every_profile() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        let riley = library_with_a_copy(&store).await;
        let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
        let edition = store
            .edition_of_holding(&record.holding_id)
            .await
            .unwrap()
            .expect("an edition");

        let plan = plan_playback(&store, riley, &edition)
            .await
            .unwrap()
            .expect("a plan");
        assert_eq!(plan.person, riley);
        assert_eq!(plan.edition_id, edition);
        // The chapter file, the cover and the PDF are not tracks.
        assert_eq!(
            plan.destinations.get("local"),
            Some(&vec![PlaybackTrack {
                key: PRIMARY.into(),
                content_type: Some("audio/mp4".into()),
                bitrate_kbps: Some(125),
                lossless: false,
            }]),
            "{profile:?}"
        );
        let digest = plan.digest("local").expect("a digest").to_string();
        assert_eq!(plan.digest("elsewhere"), None);

        let tracks = authorize_playback(&store, riley, &edition, "local", &digest)
            .await
            .unwrap()
            .expect("still allowed");
        assert_eq!(tracks.len(), 1);
        // Another destination, another digest and an unknown edition are
        // all refused.
        for (edition, destination, digest) in [
            (edition.as_str(), "elsewhere", digest.as_str()),
            (edition.as_str(), "local", "0000"),
            ("no-such-edition", "local", digest.as_str()),
        ] {
            assert!(
                authorize_playback(&store, riley, edition, destination, digest)
                    .await
                    .unwrap()
                    .is_none(),
                "{destination} {digest}"
            );
        }
        assert!(plan_playback(&store, riley, "no-such-edition")
            .await
            .unwrap()
            .is_none());

        // Turning downloads off for Riley stops taking copies, not
        // listening: a new plan and a session's later check both hold.
        for allowed in [false, true] {
            crate::set_member_control_overrides(
                &store,
                riley,
                crate::ControlOverrides {
                    download: Some(allowed),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            assert!(
                plan_playback(&store, riley, &edition)
                    .await
                    .unwrap()
                    .is_some(),
                "{profile:?}: downloads {allowed}"
            );
            assert!(
                authorize_playback(&store, riley, &edition, "local", &digest)
                    .await
                    .unwrap()
                    .is_some(),
                "{profile:?}: downloads {allowed}"
            );
        }

        // A second part joins the edition: it is a track after the
        // primary, and the earlier digest no longer matches.
        let owner = store
            .file_owner_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert!(store
            .record_edition_file(
                "local",
                "Ann Author/Title/Title - Part 2.m4b",
                &owner,
                FileRole::Part
            )
            .await
            .unwrap());
        let plan = plan_playback(&store, riley, &edition)
            .await
            .unwrap()
            .unwrap();
        let keys: Vec<&str> = plan.destinations["local"]
            .iter()
            .map(|track| track.key.as_str())
            .collect();
        assert_eq!(keys, [PRIMARY, "Ann Author/Title/Title - Part 2.m4b"]);
        assert!(
            authorize_playback(&store, riley, &edition, "local", &digest)
                .await
                .unwrap()
                .is_none()
        );
    }
}

/// A copy written once per language is offered in the language the asker
/// names, starting at that recording's own file, with each file's
/// streams; with none named, or none the copy holds, in the language it
/// plays. Another copy written once per language (in a folder of its
/// own) never stands in for it, and a language named in another form
/// (`spa`) asks for the same recording. A grant of one language's
/// recording keeps opening downloads of those files. Under every
/// database profile.
#[tokio::test]
async fn a_copy_written_per_language_is_offered_in_the_asked_language() {
    const EN: &str = "Ann Author/Title/Title (en).opus";
    const ES: &str = "Ann Author/Title/Title (es).opus";
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        hold(&store, riley, "riley-acct", &[ASIN.to_string()]).await;
        store
            .set_acquire_status(ASIN, "riley-acct", AcquireStatus::Acquired, Some(EN), None)
            .await
            .unwrap();
        let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
        let owner = store
            .file_owner_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        add_branch(&store, BRANCH, riley).await;
        let opus = bookclerk_config::OutputCopy::parse("opus:64k").unwrap();
        let writer = bookclerk_library::AcquireWriter::for_run();
        for (key, role, language) in [
            (EN, FileRole::Audio, Some("en")),
            (ES, FileRole::Part, Some("es")),
            ("Ann Author/Title/cover.jpg", FileRole::Cover, None),
        ] {
            let copy = (role != FileRole::Cover).then_some(&opus);
            store
                .record_run_edition_file("local", key, &owner, role, copy, language, None, &writer)
                .await
                .unwrap();
        }
        // A second destination whose Spanish store failed: only English.
        store
            .record_run_edition_file(
                "s3",
                EN,
                &owner,
                FileRole::Audio,
                Some(&opus),
                Some("en"),
                None,
                &writer,
            )
            .await
            .unwrap();
        // An extra copy, also once per language, sorting after the main one.
        let extra = bookclerk_config::OutputCopy::parse("opus:96k").unwrap();
        for (key, role, language) in [
            (
                "Ann Author/Title/opus 96k/Title (en).opus",
                FileRole::Audio,
                "en",
            ),
            (
                "Ann Author/Title/opus 96k/Title (es).opus",
                FileRole::Part,
                "es",
            ),
            (
                "Ann Author/Title/opus 96k/Title (de).opus",
                FileRole::Part,
                "de",
            ),
        ] {
            store
                .record_run_edition_file(
                    "local",
                    key,
                    &owner,
                    role,
                    Some(&extra),
                    Some(language),
                    None,
                    &writer,
                )
                .await
                .unwrap();
        }
        let stream = |language: &str| bookclerk_library::AudioStream {
            track_ref: 0,
            language: Some(language.into()),
            name: None,
            role: bookclerk_tags::StreamRole::Main,
            is_default: true,
            alt_group: None,
            codec: Some(bookclerk_tags::AudioCodec::Opus),
            format: bookclerk_tags::AudioFormat::default(),
            bitrate_kbps: Some(64),
            duration_ms: Some(3_600_000),
            expression_id: None,
        };
        for (key, language, kbps) in [(EN, "en", 64), (ES, "es", 48)] {
            assert!(store
                .set_edition_file_probe(
                    "local",
                    key,
                    &owner,
                    &crate::FileProbe {
                        content_type: "audio/ogg".into(),
                        bitrate_kbps: Some(kbps),
                        lossless: false,
                        source_store: Some("audible".into()),
                    },
                    &[stream(language)],
                )
                .await
                .unwrap());
        }
        let ask = |languages: &'static [String]| {
            let store = store.clone();
            async move {
                match plan_copy(
                    &store,
                    CopyHolder::Node(BRANCH),
                    CopyListing {
                        languages,
                        ..listing(ASIN)
                    },
                )
                .await
                .unwrap()
                {
                    CopyPlanned::Planned(plan) => plan,
                    other => panic!("not planned: {other:?}"),
                }
            }
        };
        let listed = |plan: &CopyPlan| -> Vec<(String, CopyRole)> {
            plan.destinations["local"]
                .iter()
                .map(|file| (file.key.clone(), file.file.role))
                .collect()
        };
        static SPANISH: std::sync::LazyLock<Vec<String>> =
            std::sync::LazyLock::new(|| vec!["de".into(), "es-MX".into()]);
        // German is only in the extra copy, which is never offered.
        static GERMAN: std::sync::LazyLock<Vec<String>> =
            std::sync::LazyLock::new(|| vec!["de".into()]);
        static GERMAN_THEN_SPANISH: std::sync::LazyLock<Vec<String>> =
            std::sync::LazyLock::new(|| vec!["de".into(), "es".into()]);
        static SPA: std::sync::LazyLock<Vec<String>> =
            std::sync::LazyLock::new(|| vec!["spa".into()]);

        let plain = ask(&[]).await;
        assert_eq!(plain.language, None, "{name}");
        assert_eq!(
            listed(&plain),
            [
                (EN.to_owned(), CopyRole::Audio),
                ("Ann Author/Title/cover.jpg".to_owned(), CopyRole::Cover)
            ],
            "{name}"
        );
        assert_eq!(listed(&ask(&GERMAN).await), listed(&plain), "{name}");

        let spanish = ask(&SPANISH).await;
        assert_eq!(spanish.language.as_deref(), Some("es"), "{name}");
        assert_eq!(
            listed(&spanish),
            [
                (ES.to_owned(), CopyRole::Audio),
                ("Ann Author/Title/cover.jpg".to_owned(), CopyRole::Cover)
            ],
            "{name}"
        );
        let streams = &spanish.destinations["local"][0]
            .file
            .probe
            .as_ref()
            .expect("probed")
            .streams;
        assert_eq!(
            streams
                .iter()
                .map(|s| (s.language.as_deref(), s.role.as_str(), s.codec.as_deref()))
                .collect::<Vec<_>>(),
            [(Some("es"), "main", Some("opus"))],
            "{name}"
        );

        assert_eq!(listed(&ask(&SPA).await), listed(&spanish), "{name}");
        assert_eq!(
            listed(&ask(&GERMAN_THEN_SPANISH).await),
            listed(&spanish),
            "{name}"
        );
        // Only the destination holding the Spanish recording offers it.
        assert!(plain.destinations.contains_key("s3"), "{name}");
        assert_eq!(
            spanish.destinations.keys().collect::<Vec<_>>(),
            ["local"],
            "{name}"
        );
        // The Spanish recording is described by its own audio.
        assert_eq!(spanish.copy.bitrate_kbps, Some(48), "{name}");

        // The Spanish grant downloads the Spanish files.
        let opened = open_copy(
            &store,
            CopyHolder::Node(BRANCH),
            &spanish,
            "local",
            "owner-1",
        )
        .await
        .unwrap()
        .expect("the plan lists that destination");
        let download = authorize_copy(&store, &opened.copy_id, &opened.token)
            .await
            .unwrap()
            .expect("a live grant");
        assert_eq!(download.files[0].key, ES, "{name}");

        // A listener chooses between the main copy's recordings, the one
        // that plays by default first; the second destination has none to
        // choose between.
        let plan = plan_playback(&store, riley, owner.id())
            .await
            .unwrap()
            .expect("a plan");
        let keys = |tracks: &[PlaybackTrack]| -> Vec<String> {
            tracks.iter().map(|track| track.key.clone()).collect()
        };
        let recordings: Vec<_> = plan
            .recordings_on("local")
            .iter()
            .map(|recording| (recording.language.as_str(), keys(&recording.tracks)))
            .collect();
        assert_eq!(
            recordings,
            [("en", vec![EN.to_owned()]), ("es", vec![ES.to_owned()])],
            "{name}"
        );
        assert!(plan.recordings_on("s3").is_empty(), "{name}");
        let playing = |destination: &str, language: Option<&str>| {
            plan.playing_in(destination, language)
                .map(|(tracks, digest)| (keys(tracks), digest.to_owned()))
        };
        let (english, plain_digest) = playing("local", None).expect("a default");
        assert_eq!(english, [EN], "{name}");
        assert_eq!(playing("local", Some("en")).unwrap().0, [EN], "{name}");
        let (spanish_keys, digest) = playing("local", Some("es")).expect("Spanish");
        assert_eq!(spanish_keys, [ES], "{name}");
        assert_ne!(digest, plain_digest, "{name}");
        assert_eq!(playing("local", Some("de")).unwrap().0, [EN], "{name}");
        assert_eq!(playing("s3", Some("es")).unwrap().0, [EN], "{name}");
        assert_eq!(playing("elsewhere", None), None, "{name}");
        // Each session's digest streams its own recording, there alone.
        for (destination, digest, expected) in [
            ("local", &digest, Some(ES)),
            ("local", &plain_digest, Some(EN)),
            ("s3", &digest, None),
        ] {
            let tracks = authorize_playback(&store, riley, owner.id(), destination, digest)
                .await
                .unwrap();
            assert_eq!(
                tracks.map(|tracks| keys(&tracks)),
                expected.map(|key| vec![key.to_owned()]),
                "{name} {destination}"
            );
        }
    }
}

/// An edition's parts play, and are listed for a copy, in the places their
/// writer recorded, whatever their names; without places, numbers in names
/// count as numbers. A key recorded again takes its new place. Under every
/// database profile.
#[tokio::test]
async fn parts_are_listed_in_their_recorded_places_under_every_profile() {
    use bookclerk_library::PlayingPosition;
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let riley = library_with_a_copy(&store).await;
        let record = store.held_title(ASIN, "riley-acct").await.unwrap().unwrap();
        let owner = store
            .file_owner_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        let place = |place: Option<usize>| place.map(|n| PlayingPosition::from_index(n).unwrap());
        // `(key, place)`; the primary is recorded first of all.
        let zebra = "Ann Author/Title/Zebra.m4b";
        let apple = "Ann Author/Title/Apple.m4b";
        let ten = "Ann Author/Title/Part 10.m4b";
        let two = "Ann Author/Title/Part 2.m4b";
        // A chapter file is no part, but its place counts among the copy's.
        let chapter = "Ann Author/Title/Chapters/01.mp3";
        for (records, order) in [
            (vec![(ten, None), (two, None)], vec![PRIMARY, two, ten]),
            (
                vec![
                    (PRIMARY, Some(0)),
                    (ten, Some(1)),
                    (two, Some(2)),
                    (chapter, Some(9)),
                ],
                vec![PRIMARY, ten, two],
            ),
            (
                vec![(zebra, Some(3)), (apple, Some(4))],
                vec![PRIMARY, ten, two, zebra, apple],
            ),
            // One file without a place leaves the names to decide.
            (vec![(ten, None)], vec![PRIMARY, apple, two, ten, zebra]),
        ] {
            let recorded = records.iter().all(|(_, at)| at.is_some());
            for (key, at) in records {
                let role = if key == chapter {
                    FileRole::Chapter
                } else {
                    FileRole::for_key(key, Some(PRIMARY))
                };
                assert!(store
                    .record_placed_edition_file("local", key, &owner, role, place(at))
                    .await
                    .unwrap());
            }
            let files = stored_copy_files(&store, owner.id(), "local", PRIMARY)
                .await
                .unwrap()
                .unwrap();
            let listed: Vec<&str> = files
                .iter()
                .filter(|file| file.track.is_some())
                .map(|file| file.key.as_str())
                .collect();
            assert_eq!(listed, order, "{name}");
            let tracks: Vec<u32> = files.iter().filter_map(|file| file.track).collect();
            assert_eq!(
                tracks,
                (1..).take(order.len()).collect::<Vec<u32>>(),
                "{name}"
            );
            let plan = plan_playback(&store, riley, owner.id())
                .await
                .unwrap()
                .unwrap();
            let played: Vec<&str> = plan.destinations["local"]
                .iter()
                .map(|track| track.key.as_str())
                .collect();
            assert_eq!(played, order, "{name}");
            // By name, the primary has no first place among the keys alone.
            if !recorded {
                continue;
            }
            let held = store.audio_keys_of("local", &owner).await.unwrap();
            let held: Vec<&str> = held
                .iter()
                .map(String::as_str)
                .filter(|key| order.contains(key))
                .collect();
            assert_eq!(held, order, "{name}");
        }
    }
}
