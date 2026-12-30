use super::*;
use crate::entities::{
    credits, holdings, resolution_conflicts, resolution_overrides, series_entries,
};
use crate::{InProcessSqliteAtomic, LibraryStore};
use sea_orm::PaginatorTrait;
use std::sync::Arc;

/// A store over a fresh in-memory library, with the test accounts.
async fn store() -> LibraryStore {
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    );
    seed_accounts(&store).await;
    store
}

/// The accounts the tests' holdings name, on every test plugin: a
/// holding is only written for an account the library has.
async fn seed_accounts(store: &LibraryStore) {
    for plugin in ["audible", "libro", "chirp"] {
        for id in ["a1", "a2", "c1", "l1"] {
            store
                .upsert_account(plugin, id, "us", None, true, plugin)
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn a_reached_work_gains_the_listings_work_id() {
    let store = self::store().await;
    let first = resolve::Listing::from_draft(&dune("openlibrary", "9780593288368")).unwrap();
    let (work, _) = store.catalog_work_for_listing(&first).await.unwrap();
    let mut draft = dune("openlibrary", "9780593288368");
    draft.identifiers.push((
        resolve::IdentifierScheme::OpenLibraryWork,
        "OL893415W".into(),
        None,
    ));
    let again = resolve::Listing::from_draft(&draft).unwrap();
    let (reached, _) = store.catalog_work_for_listing(&again).await.unwrap();
    assert_eq!(reached, work);
    let rows = work_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert!(
        rows.iter()
            .any(|r| r.value == "OL893415W" && r.work_id == work),
        "{rows:?}"
    );
}

/// A Dune audiobook draft sold by `plugin` as `product`.
fn dune(plugin: &str, product: &str) -> resolve::ListingDraft {
    resolve::ListingDraft {
        reported_by: bookclerk_resolve::Reporter::Library,
        plugin_key: plugin.into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        abridgement: Some(resolve::Abridgement::Unabridged),
        title: "Dune".into(),
        subtitle: None,
        published_at: None,
        duration_minutes: Some(1260),
        categories: None,
        identifiers: vec![(
            resolve::IdentifierScheme::Isbn,
            "9780593288368".into(),
            None,
        )],
        credits: vec![
            ("Frank Herbert".into(), resolve::CreditRole::Author, None),
            ("Scott Brick".into(), resolve::CreditRole::Narrator, None),
        ],
        series: vec![("Dune".into(), Some("1".into()))],
        parent_product_id: None,
        store_ids: Vec::new(),
    }
}

/// The holding of account `id`.
fn account(id: &str) -> resolve::HoldingDraft {
    resolve::HoldingDraft {
        holder: resolve::Holder::Account(id.into()),
        entitlement: resolve::Entitlement::Purchase,
        access: Some(resolve::HoldingAccess::Available),
        purchased_at: None,
    }
}

/// A wish is owned only when the resolver puts it in a work the library
/// holds: the sequel of an owned book is its own work.
#[tokio::test]
async fn a_title_query_is_owned_through_its_work_not_its_words() {
    let store = self::store().await;
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let mut dune = crate::NewBook::minimal("B002V1OF70", "acct", "us", "Dune");
    dune.authors = Some("Frank Herbert".into());
    dune.asin = Some("B002V1OF70".into());
    dune.isbn = Some("9780593288368".into());
    dune.series = Some("Dune".into());
    dune.series_index = Some("1".into());
    store.upsert_book(&dune).await.unwrap();
    let herbert = Some("Frank Herbert");

    // The same ASIN, or the same title and author (a wish's ISBN alone
    // is a weak identifier, which never joins an edition whose
    // expression the query knows nothing about): owned.
    for query in [
        TitleQuery {
            title: "Dune",
            asin: Some("B002V1OF70"),
            ..TitleQuery::default()
        },
        TitleQuery {
            title: "Dune",
            authors: herbert,
            isbn: Some("978-0-593-28836-8"),
            ..TitleQuery::default()
        },
        TitleQuery {
            title: "Dune",
            authors: herbert,
            ..TitleQuery::default()
        },
    ] {
        assert!(
            store.owned_work_for(&query).await.unwrap().is_some(),
            "{query:?}"
        );
    }
    // The sequel, by title or by its own ISBN, is another work.
    for query in [
        TitleQuery {
            title: "Dune Messiah",
            authors: herbert,
            isbn: Some("9781427202376"),
            ..TitleQuery::default()
        },
        TitleQuery {
            title: "Children of Dune",
            authors: herbert,
            ..TitleQuery::default()
        },
    ] {
        assert!(
            store.owned_work_for(&query).await.unwrap().is_none(),
            "{query:?}"
        );
    }
    // A work nobody holds is not owned even when it exists.
    assert!(store
        .owned_work_for(&TitleQuery {
            title: "Project Hail Mary",
            authors: Some("Andy Weir"),
            ..TitleQuery::default()
        })
        .await
        .unwrap()
        .is_none());
    // A query that is not a valid listing (a title over the listing
    // limit, or a blank one) matches no work instead of failing.
    let long_title = "Dune ".repeat(1000);
    for title in [long_title.as_str(), "  "] {
        assert!(store
            .owned_work_for(&TitleQuery {
                title,
                authors: herbert,
                ..TitleQuery::default()
            })
            .await
            .unwrap()
            .is_none());
    }
    // `work_for` names the work whether or not it is held, and nothing
    // for a title the library has never seen.
    let dune_work = store
        .work_for(&TitleQuery {
            title: "Dune",
            authors: herbert,
            ..TitleQuery::default()
        })
        .await
        .unwrap()
        .expect("an existing work");
    assert!(store
        .work_for(&TitleQuery {
            title: "Project Hail Mary",
            authors: Some("Andy Weir"),
            ..TitleQuery::default()
        })
        .await
        .unwrap()
        .is_none());

    // Two wishes for that work from two stores' identifiers are one
    // queue entry, and the entry carries the work.
    for (title, asin, isbn) in [
        ("Dune", Some("B002V1OF70"), None),
        ("Dune", None, Some("9781427201447")),
    ] {
        let wish = store
            .create_title_request(&crate::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: title.into(),
                authors: Some("Frank Herbert".into()),
                asin: asin.map(str::to_string),
                isbn: isbn.map(str::to_string),
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        assert_eq!(wish.work_id, dune_work);
    }
    let queue = store.list_global_request_queue().await.unwrap();
    assert_eq!(queue.len(), 1, "{queue:?}");
    assert_eq!(queue[0].work_id, dune_work);
    assert!(
        !queue[0].work_key.starts_with("work:"),
        "clients match on the bibliographic key: {}",
        queue[0].work_key
    );
    // Each identifier names an edition whose recording is not known
    // yet, so the two stay two wishes until intake places them; they
    // still make one entry for the work.
    assert_eq!(queue[0].wish_count, 2);
}

#[tokio::test]
async fn a_wish_for_a_new_book_makes_one_catalog_work_and_edition() {
    let store = self::store().await;
    let query = TitleQuery {
        title: "Project Hail Mary",
        authors: Some("Andy Weir"),
        asin: Some("B08GB58KD5"),
        isbn: None,
        series: Some("Standalone"),
        series_index: Some("1"),
    };
    let (work_id, edition) = store.work_for_wish(&query).await.unwrap();
    let edition = edition.expect("the ASIN made a catalog edition");
    // The same wish again, and a wish naming only the ASIN under a
    // different title, reach the same rows.
    assert_eq!(
        store.work_for_wish(&query).await.unwrap(),
        (work_id.clone(), Some(edition.clone()))
    );
    let by_asin = store
        .work_for_wish(&TitleQuery {
            title: "Hail Mary",
            asin: Some("b08gb58kd5"),
            ..TitleQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(by_asin.0, work_id);
    assert_eq!(
        works::Entity::find().all(store.db()).await.unwrap().len(),
        1
    );
    assert_eq!(
        editions::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .len(),
        1
    );
    // The catalog work carries the wish's title, authors and series, and
    // the library holds nothing of it.
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_eq!(work.title, "Project Hail Mary");
    assert_eq!(work.credits, vec![String::from("Andy Weir")]);
    assert_eq!(work.series, vec![String::from("Standalone")]);
    assert!(holdings::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .is_empty());
    assert!(store.owned_work_for(&query).await.unwrap().is_none());
    // A later scan of the book finds the catalog work by its title and
    // author, so the wish and the library title share it.
    let mut draft = dune("audible", "B08GB58KD5");
    draft.title = String::from("Project Hail Mary");
    draft.credits = vec![(String::from("Andy Weir"), resolve::CreditRole::Author, None)];
    draft.series.clear();
    draft.identifiers.clear();
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let plan = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert!(plan.new_work.is_none(), "{plan:?}");
    assert_eq!(
        store.work_for(&query).await.unwrap().as_deref(),
        Some(work_id.as_str())
    );
}

/// A wish read back takes its title and authors from its work and its
/// identifiers from the edition it named, since it copies none of them.
#[tokio::test]
async fn a_wish_reads_its_title_and_identifiers_through_its_work() {
    let store = self::store().await;
    assert!(!store
        .has_title_requests(crate::RequestStatus::Open)
        .await
        .unwrap());
    let wish = |title: &str, asin: Option<&str>, isbn: Option<&str>| crate::NewTitleRequest {
        uuid: None,
        identity_id: None,
        title: title.into(),
        authors: Some("Ursula K. Le Guin".into()),
        asin: asin.map(str::to_string),
        isbn: isbn.map(str::to_string),
        notes: None,
        status: crate::RequestStatus::Open,
        resolved_edition_id: None,
        cover_url: None,
    };
    let by_isbn = store
        .create_title_request(&wish("The Dispossessed", None, Some("9780061054884")))
        .await
        .unwrap();
    assert_eq!(by_isbn.title, "The Dispossessed");
    assert_eq!(by_isbn.authors.as_deref(), Some("Ursula K. Le Guin"));
    assert_eq!(by_isbn.isbn.as_deref(), Some("9780061054884"));
    assert!(by_isbn.asin.is_none());
    assert!(by_isbn.edition_id.is_some());
    assert_eq!(by_isbn.work_key, "isbn:9780061054884");
    let by_asin = store
        .create_title_request(&wish("The Left Hand of Darkness", Some("B000FC1ICM"), None))
        .await
        .unwrap();
    assert_eq!(by_asin.asin.as_deref(), Some("B000FC1ICM"));
    // A title alone still names a work, with no edition to read from.
    let bare = store
        .create_title_request(&wish("The Lathe of Heaven", None, None))
        .await
        .unwrap();
    assert!(bare.asin.is_none() && bare.isbn.is_none());
    assert_eq!(bare.title, "The Lathe of Heaven");
    let listed = store.list_title_requests(None).await.unwrap();
    assert_eq!(listed.len(), 3, "{listed:?}");
    assert!(store
        .has_title_requests(crate::RequestStatus::Open)
        .await
        .unwrap());
    assert!(!store
        .has_title_requests(crate::RequestStatus::Cancelled)
        .await
        .unwrap());
}

#[tokio::test]
async fn a_wish_needs_a_title() {
    let store = self::store().await;
    let err = store
        .work_for_wish(&TitleQuery {
            title: "  ",
            ..TitleQuery::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Invalid(_)), "{err:?}");
}

#[tokio::test]
async fn a_taken_derived_edition_id_falls_back_to_a_random_one() {
    use crate::entities::store_listings;
    let store = self::store().await;
    let mut draft = dune("audible", "B001");
    draft.identifiers.clear();
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let first = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert_eq!(
        first.listing.edition_id,
        edition_id_for_listing(&listing.key)
    );
    // The listing leaves the library while its edition stays, so the
    // next resolve mints an edition whose derived id is taken.
    holdings::Entity::delete_many()
        .filter(holdings::Column::ListingId.eq(first.listing.id.clone()))
        .exec(store.db())
        .await
        .unwrap();
    store_listings::Entity::delete_by_id(first.listing.id.clone())
        .exec(store.db())
        .await
        .unwrap();
    let again = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    let minted = again.new_edition.expect("a new edition");
    assert_ne!(minted.id, first.listing.edition_id);
    assert_eq!(Uuid::parse_str(&minted.id).unwrap().get_version_num(), 4);
}

#[tokio::test]
async fn a_probe_is_stored_on_the_owners_file_row_only() {
    use crate::{FileOwner, FileProbe, FileRole};
    let store = self::store().await;
    let owner = FileOwner::Edition("an-edition".into());
    assert!(store
        .record_edition_file("local", "A/T.m4b", &owner, FileRole::Audio)
        .await
        .unwrap());
    assert_eq!(
        store.edition_file_probe("local", "A/T.m4b").await.unwrap(),
        None
    );
    let probe = FileProbe {
        content_type: "audio/mp4".into(),
        bitrate_kbps: Some(125),
        lossless: false,
        source_store: Some("audible".into()),
    };
    // Another edition's probe of the same key describes nothing.
    let other = FileOwner::Edition("another-edition".into());
    assert!(!store
        .set_edition_file_probe("local", "A/T.m4b", &other, &probe, &[])
        .await
        .unwrap());
    assert!(!store
        .set_edition_file_probe("local", "A/Missing.m4b", &owner, &probe, &[])
        .await
        .unwrap());
    assert_eq!(
        store.edition_file_probe("local", "A/T.m4b").await.unwrap(),
        None
    );
    assert!(store
        .set_edition_file_probe("local", "A/T.m4b", &owner, &probe, &[])
        .await
        .unwrap());
    assert_eq!(
        store.edition_file_probe("local", "A/T.m4b").await.unwrap(),
        Some(probe.clone())
    );
    // A later probe replaces the earlier one.
    let lossless = FileProbe {
        content_type: "audio/flac".into(),
        bitrate_kbps: None,
        lossless: true,
        source_store: None,
    };
    assert!(store
        .set_edition_file_probe("local", "A/T.m4b", &owner, &lossless, &[])
        .await
        .unwrap());
    assert_eq!(
        store.edition_file_probe("local", "A/T.m4b").await.unwrap(),
        Some(lossless)
    );
    // A malformed probe is refused before any write.
    for bad in [
        FileProbe {
            content_type: String::new(),
            ..probe.clone()
        },
        FileProbe {
            content_type: "audio/mp4\n".into(),
            ..probe.clone()
        },
        FileProbe {
            bitrate_kbps: Some(0),
            ..probe.clone()
        },
        FileProbe {
            bitrate_kbps: Some(FileProbe::MAX_BITRATE_KBPS + 1),
            ..probe.clone()
        },
        FileProbe {
            source_store: Some("Audible Store".into()),
            ..probe.clone()
        },
    ] {
        assert!(store
            .set_edition_file_probe("local", "A/T.m4b", &owner, &bad, &[])
            .await
            .is_err());
    }
}

#[tokio::test]
async fn an_editions_audio_files_read_back_with_their_streams() {
    use crate::{AudioStream, FileOwner, FileProbe, FileRole};
    use bookclerk_tags::{AacProfile, AudioCodec, AudioFormat};
    let store = self::store().await;
    let owner = FileOwner::Edition("an-edition".into());
    let copy = bookclerk_config::OutputCopy {
        format: bookclerk_config::CopyFormat::M4b,
        quality: bookclerk_config::CopyQuality::ORIGINAL,
    };
    for (key, role) in [
        ("A/T.m4b", FileRole::Audio),
        ("A/T.pdf", FileRole::Pdf),
        ("A/T - 02.m4b", FileRole::Part),
    ] {
        assert!(store
            .record_edition_copy_file("local", key, &owner, role, Some(&copy))
            .await
            .unwrap());
    }
    let probe = FileProbe {
        content_type: "audio/mp4".into(),
        bitrate_kbps: Some(125),
        lossless: false,
        source_store: Some("audible".into()),
    };
    let stream = AudioStream {
        track_ref: 1,
        language: Some("en".into()),
        name: Some("English".into()),
        is_default: true,
        alt_group: Some(1),
        codec: Some(AudioCodec::Aac),
        format: AudioFormat {
            channels: Some(2),
            sample_rate_hz: Some(44_100),
            aac_profile: Some(AacProfile::Lc),
        },
        bitrate_kbps: Some(125),
        duration_ms: Some(3_600_000),
        ..AudioStream::default()
    };
    let spanish = AudioStream {
        track_ref: 2,
        language: Some("es".into()),
        name: None,
        role: bookclerk_tags::StreamRole::Dub,
        is_default: false,
        ..stream.clone()
    };
    let streams = [stream.clone(), spanish.clone()];
    // Out-of-range values, a repeated id and two defaults are refused
    // before any write.
    for bad in [
        vec![AudioStream {
            duration_ms: Some(0),
            ..stream.clone()
        }],
        vec![AudioStream {
            codec: Some(AudioCodec::Mp3),
            ..stream.clone()
        }],
        vec![AudioStream {
            format: AudioFormat {
                channels: Some(0),
                ..stream.format
            },
            ..stream.clone()
        }],
        vec![AudioStream {
            language: Some("EN".into()),
            ..stream.clone()
        }],
        vec![AudioStream {
            name: Some("a\0b".into()),
            ..stream.clone()
        }],
        vec![AudioStream {
            alt_group: Some(0),
            ..stream.clone()
        }],
        vec![
            stream.clone(),
            AudioStream {
                track_ref: 1,
                ..spanish.clone()
            },
        ],
        vec![
            stream.clone(),
            AudioStream {
                is_default: true,
                ..spanish.clone()
            },
        ],
    ] {
        assert!(store
            .set_edition_file_probe("local", "A/T.m4b", &owner, &probe, &bad)
            .await
            .is_err());
    }
    // A first probe with one stream, then a second with both: the second
    // replaces the first's streams.
    assert!(store
        .set_edition_file_probe(
            "local",
            "A/T.m4b",
            &owner,
            &probe,
            std::slice::from_ref(&spanish)
        )
        .await
        .unwrap());
    assert!(store
        .set_edition_file_probe("local", "A/T.m4b", &owner, &probe, &streams)
        .await
        .unwrap());
    // Another edition's probe of the key writes no streams either.
    assert!(!store
        .set_edition_file_probe(
            "local",
            "A/T.m4b",
            &FileOwner::Edition("another".into()),
            &probe,
            &[AudioStream::default()],
        )
        .await
        .unwrap());

    let files = store.edition_audio_files("an-edition").await.unwrap();
    assert_eq!(
        files
            .iter()
            .map(|file| (file.storage_key.as_str(), file.role))
            .collect::<Vec<_>>(),
        [
            ("A/T - 02.m4b", FileRole::Part),
            ("A/T.m4b", FileRole::Audio)
        ]
    );
    assert_eq!(files[0].probe, None);
    assert!(files[0].streams.is_empty());
    assert_eq!(files[1].probe, Some(probe));
    assert_eq!(files[1].streams, streams);
    assert_eq!(files[1].default_stream(), Some(&stream));
    assert_eq!(files[1].duration_ms(), Some(3_600_000));
    assert_eq!(files[1].stream_in(Some("es")), Some(&spanish));
    assert_eq!(files[1].copy, Some(copy.clone()));

    // A new write of the key clears what the old file's probe said.
    assert!(store
        .record_edition_copy_file("local", "A/T.m4b", &owner, FileRole::Audio, Some(&copy))
        .await
        .unwrap());
    let files = store.edition_audio_files("an-edition").await.unwrap();
    assert_eq!(files[1].probe, None);
    assert!(
        files[1].streams.is_empty(),
        "the old probe's streams retire with it"
    );
    assert!(store
        .edition_audio_files("another")
        .await
        .unwrap()
        .is_empty());
}

/// Checks the held-name rules on the default test store.
#[tokio::test]
async fn only_a_live_editions_file_holds_a_name() {
    only_a_live_editions_file_holds_a_name_in(self::store().await).await;
}

/// Checks the held-name rules on an in-memory SQLite store under each database
/// test profile, so the rewritten query passes every profile's limits.
#[tokio::test]
async fn only_a_live_editions_file_holds_a_name_under_every_profile() {
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        seed_accounts(&store).await;
        only_a_live_editions_file_holds_a_name_in(store).await;
    }
}

/// The name-holding scenarios on one store: a live edition's file, its
/// sidecars and part files hold a name; a removed edition's, a longer
/// name, a deeper folder and wildcard characters do not.
///
/// # Arguments
///
/// * `store` - A library store with the test accounts and no files.
async fn only_a_live_editions_file_holds_a_name_in(store: LibraryStore) {
    use crate::{FileOwner, FileRole};
    let dune = resolve::Listing::from_draft(&dune("audible", "B001")).unwrap();
    let linked = store.record_listing(&dune, &account("a1")).await.unwrap();
    let held = FileOwner::Edition(linked.listing.edition_id.clone());
    let mine = FileOwner::Edition("another-edition".into());
    let record = |key: &'static str, owner: FileOwner| {
        let store = store.clone();
        async move {
            assert!(store
                .record_edition_file("local", key, &owner, FileRole::Audio)
                .await
                .unwrap());
        }
    };
    record("A/Live.m4b", held.clone()).await;
    record("A/Gone.m4b", FileOwner::Edition("removed-edition".into())).await;
    assert!(store
        .name_held_by_another_owner("A/Live", None, &mine)
        .await
        .unwrap());
    assert!(!store
        .name_held_by_another_owner("A/Live", None, &held)
        .await
        .unwrap());
    // A sidecar and a part file hold the name too; a longer name, a file
    // in a folder below, and a `%` or `_` in the asked name do not match
    // other characters.
    record("A/Cue.cue", held.clone()).await;
    record("A/Parts — Part 1.m4b", held.clone()).await;
    record("A/Deep.d/x.m4b", held.clone()).await;
    record("A/50_50.m4b", held.clone()).await;
    for name in ["A/Cue", "A/Parts", "A/50_50"] {
        assert!(
            store
                .name_held_by_another_owner(name, None, &mine)
                .await
                .unwrap(),
            "{name}"
        );
    }
    for stale in ["A/Gone", "A/Liv", "A/Deep", "A/50%50", "A/50%", "A/5_"] {
        assert!(
            !store
                .name_held_by_another_owner(stale, None, &mine)
                .await
                .unwrap(),
            "{stale}"
        );
    }
    // A name that carries the asked call number holds every spelling a
    // case-blind volume keeps as one file, and no other name.
    record("7kmd2x0q/Live À.m4b", held.clone()).await;
    for (name, number, taken) in [
        ("7kmd2x0q/live à", Some("7kmd2x0q"), true),
        ("7KMD2X0Q/LIVE A\u{300}", Some("7kmd2x0q"), true),
        ("7kmd2x0q/liv", Some("7kmd2x0q"), false),
        ("7kmd2x0q/live à", None, false),
    ] {
        assert_eq!(
            store
                .name_held_by_another_owner(name, number, &mine)
                .await
                .unwrap(),
            taken,
            "{name}"
        );
    }
    // An acquire's record refuses a live edition's key and takes over
    // a stale holder's.
    assert!(!store
        .record_edition_file("local", "A/Live.m4b", &mine, FileRole::Audio)
        .await
        .unwrap());
    assert_eq!(
        store
            .edition_file("local", "A/Live.m4b")
            .await
            .unwrap()
            .unwrap()
            .owner,
        held
    );
    for stale in ["A/Gone.m4b", "A/Branch.m4b"] {
        assert!(
            store
                .record_edition_file("local", stale, &mine, FileRole::Audio)
                .await
                .unwrap(),
            "{stale}"
        );
    }
}

#[tokio::test]
async fn two_accounts_and_two_stores_share_one_edition() {
    let store = store().await;
    let audible = resolve::Listing::from_draft(&dune("audible", "B001")).unwrap();
    let libro = resolve::Listing::from_draft(&dune("libro", "L1")).unwrap();

    let first = store
        .record_listing(&audible, &account("a1"))
        .await
        .unwrap();
    assert_eq!(first.link, resolve::LinkReason::New);
    let second = store
        .record_listing(&audible, &account("a2"))
        .await
        .unwrap();
    assert_eq!(second.link, resolve::LinkReason::Listing);
    let third = store.record_listing(&libro, &account("a1")).await.unwrap();
    assert_eq!(third.link, resolve::LinkReason::WeakIdentifier);
    assert_eq!(third.listing.edition_id, first.listing.edition_id);

    let again = store.record_listing(&libro, &account("a1")).await.unwrap();
    assert!(again.is_noop(), "{again:?}");
    // The edition's id comes from the listing that first named it, so
    // another library resolving the same listing first agrees on it.
    assert_eq!(
        first.listing.edition_id,
        edition_id_for_listing(&audible.key)
    );
    let elsewhere = self::store().await;
    let theirs = elsewhere
        .record_listing(&audible, &account("someone-else"))
        .await
        .unwrap();
    assert_eq!(theirs.listing.edition_id, first.listing.edition_id);

    let db = store.db();
    assert_eq!(holdings::Entity::find().count(db).await.unwrap(), 3);
    assert_eq!(works::Entity::find().count(db).await.unwrap(), 1);
    // Author at work, narrator at expression; written once each.
    assert_eq!(credits::Entity::find().count(db).await.unwrap(), 2);
    assert_eq!(series_entries::Entity::find().count(db).await.unwrap(), 1);
    let works = store.list_works().await.unwrap();
    assert_eq!(works[0].title, "Dune");
    assert_eq!(works[0].credits, ["Frank Herbert"]);
    assert_eq!(works[0].narrators, ["Scott Brick"]);
}

#[tokio::test]
async fn strong_identifier_clash_is_recorded_not_merged() {
    let store = store().await;
    let mut a = dune("audible", "B001");
    a.identifiers = vec![(resolve::IdentifierScheme::Asin, "B001".into(), None)];
    let mut b = dune("audible", "B002");
    b.identifiers = vec![(resolve::IdentifierScheme::Asin, "B002".into(), None)];
    let mut both = dune("libro", "L1");
    both.identifiers = vec![
        (resolve::IdentifierScheme::Asin, "B001".into(), None),
        (
            resolve::IdentifierScheme::OpenLibraryEdition,
            "OL1M".into(),
            None,
        ),
    ];
    let mut ol = dune("audible", "B003");
    ol.identifiers = vec![(
        resolve::IdentifierScheme::OpenLibraryEdition,
        "OL1M".into(),
        None,
    )];
    ol.media_kind = Some(resolve::MediaKind::Ebook);

    let a = store
        .record_listing(&resolve::Listing::from_draft(&a).unwrap(), &account("a1"))
        .await
        .unwrap();
    let ol = store
        .record_listing(&resolve::Listing::from_draft(&ol).unwrap(), &account("a1"))
        .await
        .unwrap();
    store
        .record_listing(&resolve::Listing::from_draft(&b).unwrap(), &account("a1"))
        .await
        .unwrap();
    let joined = store
        .record_listing(
            &resolve::Listing::from_draft(&both).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    assert_ne!(a.listing.edition_id, ol.listing.edition_id);
    assert!(!joined.conflicts.is_empty());
    assert_eq!(
        resolution_conflicts::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn works_take_their_titles_metadata_where_they_have_none() {
    let store = store().await;
    store
        .upsert_account("audible", "a1", "us", None, true, "audible")
        .await
        .unwrap();
    let mut book = NewBook::minimal("B00X", "a1", "US", "Dune");
    book.authors = Some("Frank Herbert".into());
    book.categories = Some("Science Fiction".into());
    let record = store.upsert_book(&book).await.unwrap();
    let work_id = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_eq!(work.categories.as_deref(), Some("Science Fiction"));
    assert!(work.description.is_none());

    store
        .enrich_edition(
            &record.edition_id,
            &crate::EditionEnrichment {
                description: Some("Spice.".into()),
                cover_url: Some("https://covers.example/dune.jpg".into()),
                source: "audible".into(),
                confidence: 0.9,
                ..crate::EditionEnrichment::default()
            },
        )
        .await
        .unwrap();
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_eq!(work.description.as_deref(), Some("Spice."));
    assert_eq!(
        work.cover_url.as_deref(),
        Some("https://covers.example/dune.jpg")
    );

    // A work that already has a value keeps it.
    store
        .enrich_edition(
            &record.edition_id,
            &crate::EditionEnrichment {
                description: Some("Other.".into()),
                source: "audible".into(),
                confidence: 0.9,
                ..crate::EditionEnrichment::default()
            },
        )
        .await
        .unwrap();
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_eq!(work.description.as_deref(), Some("Spice."));
}

#[tokio::test]
async fn listing_links_and_credit_batches_run_under_every_profile() {
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut draft = dune("audible", "B001");
        draft.credits = (0..resolve::listing::MAX_CREDITS)
            .map(|i| (format!("Cast Member {i}"), resolve::CreditRole::Cast, None))
            .collect();
        let listing = resolve::Listing::from_draft(&draft).unwrap();
        store
            .record_listing(&listing, &account("a1"))
            .await
            .unwrap();
        let written = credits::Entity::find().count(store.db()).await.unwrap();
        assert_eq!(
            written,
            u64::try_from(resolve::listing::MAX_CREDITS).unwrap(),
            "{profile:?}"
        );
    }
}

#[tokio::test]
async fn a_credit_write_that_stopped_part_way_is_finished_next_scan() {
    let store = store().await;
    let mut draft = dune("audible", "B001");
    draft.credits = (0..resolve::listing::MAX_CREDITS)
        .map(|i| (format!("Cast Member {i}"), resolve::CreditRole::Cast, None))
        .collect();
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let holder = resolve::Holder::Account("a1".into());
    let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    assert_eq!(
        store
            .run_link_listing(link_params(&listing, &plan, &snapshot))
            .await
            .unwrap(),
        atomic_status::OK
    );
    let work_id = plan.new_work.as_ref().map(|w| w.id.clone()).unwrap();
    let batches = credit_batches(&plan, &listing, &work_id, false);
    assert!(batches.len() > 1);
    // The first-billed credit is in the last batch.
    assert!(batches
        .last()
        .unwrap()
        .credits
        .iter()
        .any(|c| c.position == 0));
    // Only the first batch commits before the writer stops.
    store
        .run_write_credits(batches.into_iter().next().unwrap())
        .await
        .unwrap();
    let partial = credits::Entity::find().count(store.db()).await.unwrap();
    assert!(partial < u64::try_from(resolve::listing::MAX_CREDITS).unwrap());

    let again = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert!(!again.credits.is_empty());
    assert_eq!(
        credits::Entity::find().count(store.db()).await.unwrap(),
        u64::try_from(resolve::listing::MAX_CREDITS).unwrap()
    );
    assert!(store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap()
        .is_noop());
}

/// A podcast is by the host its store credits on the show; a book is not.
#[tokio::test]
async fn a_podcasts_host_is_among_its_credits() {
    let store = store().await;
    for (kind, product, names) in [
        (resolve::WorkKind::Podcast, "S1", &["Ann Host"][..]),
        (resolve::WorkKind::Book, "B1", &["Bo Writer"]),
    ] {
        let draft = resolve::ListingDraft {
            product_id: product.into(),
            title: product.into(),
            work_kind: Some(kind),
            identifiers: Vec::new(),
            series: Vec::new(),
            credits: vec![
                (
                    "Ann Host".into(),
                    resolve::CreditRole::Host,
                    Some(resolve::Level::Work),
                ),
                ("Bo Writer".into(), resolve::CreditRole::Author, None),
            ]
            .into_iter()
            .filter(|(name, _, _): &(String, _, _)| {
                kind == resolve::WorkKind::Book || name == "Ann Host"
            })
            .collect(),
            ..dune("audible", product)
        };
        let listing = resolve::Listing::from_draft(&draft).unwrap();
        let plan = store
            .record_listing(&listing, &account("a1"))
            .await
            .unwrap();
        let work = plan.new_work.unwrap().id;
        let work = store.get_work(&work).await.unwrap().unwrap();
        assert_eq!(work.credits, names, "{kind:?}");
    }
}

#[tokio::test]
async fn an_episode_stored_before_its_show_gains_it() {
    let store = store().await;
    let show = resolve::ListingDraft {
        product_id: "S1".into(),
        title: "Show".into(),
        work_kind: Some(resolve::WorkKind::Podcast),
        expression_kind: Some(resolve::ExpressionKind::OriginalAudio),
        media_kind: Some(resolve::MediaKind::Audio),
        identifiers: Vec::new(),
        series: Vec::new(),
        ..dune("audible", "S1")
    };
    let episode = resolve::ListingDraft {
        product_id: "E1".into(),
        title: "Trailer".into(),
        work_kind: Some(resolve::WorkKind::Podcast),
        parent_product_id: Some("S1".into()),
        ..show.clone()
    };
    let episode = resolve::Listing::from_draft(&episode).unwrap();
    let first = store
        .record_listing(&episode, &account("a1"))
        .await
        .unwrap();
    let episode_work = first.new_work.unwrap().id;
    let show_plan = store
        .record_listing(
            &resolve::Listing::from_draft(&show).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let linked = store
        .record_listing(&episode, &account("a1"))
        .await
        .unwrap();
    assert!(linked.work_parent.is_some());
    let work = works::Entity::find_by_id(episode_work)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(work.parent_work_id, Some(show_plan.new_work.unwrap().id));
}

/// Playing an episode, here or in a player a sync reads, starts its show,
/// as the page index's filters have it; the show takes neither the
/// episode's place nor its finish.
#[tokio::test]
async fn playing_an_episode_starts_its_show_and_nothing_more() {
    use crate::store::{NewListeningProgress, WorkListening};
    let store = store().await;
    let show = resolve::ListingDraft {
        product_id: "S1".into(),
        title: "Show".into(),
        work_kind: Some(resolve::WorkKind::Podcast),
        expression_kind: Some(resolve::ExpressionKind::OriginalAudio),
        media_kind: Some(resolve::MediaKind::Audio),
        identifiers: Vec::new(),
        series: Vec::new(),
        ..dune("audible", "S1")
    };
    let episode = resolve::ListingDraft {
        product_id: "E1".into(),
        title: "Trailer".into(),
        parent_product_id: Some("S1".into()),
        ..show.clone()
    };
    let mut stored = Vec::new();
    for draft in [&show, &episode] {
        let listing = resolve::Listing::from_draft(draft).unwrap();
        let plan = store
            .record_listing(&listing, &account("a1"))
            .await
            .unwrap();
        stored.push(plan.new_work.unwrap().id);
    }
    let [show, episode] = <[String; 2]>::try_from(stored).unwrap();
    let user = async |name| {
        store
            .create_user(crate::models::UserRole::Member, Some(name), None)
            .await
            .unwrap()
            .id
    };
    let started = WorkListening {
        is_started: true,
        ..WorkListening::default()
    };
    let shown = std::slice::from_ref(&show);

    let ana = user("Ana").await;
    assert!(store.work_listening(ana, shown).await.unwrap().is_empty());
    let edition = store
        .library_work_detail(&show)
        .await
        .unwrap()
        .unwrap()
        .editions
        .into_iter()
        .find(|edition| edition.work_id == episode)
        .unwrap()
        .id;
    store
        .set_edition_progress(
            ana,
            &edition,
            Some(&episode),
            &bookclerk_library::EditionProgressEdit {
                position: bookclerk_library::PlaybackMs::new(60_000),
                duration: None,
                finished: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        store.work_listening(ana, shown).await.unwrap()[&show],
        started
    );

    let ben = user("Ben").await;
    let identity = store
        .ensure_local_portal_identity(ben, Some("Ben"))
        .await
        .unwrap();
    store
        .upsert_listening_progress(&NewListeningProgress {
            identity_id: Some(identity.id),
            provider: "audiobookshelf".into(),
            external_user_id: "ben".into(),
            work_id: episode,
            edition_id: None,
            external_item_id: "item-1".into(),
            progress: Some(1.0),
            current_time_seconds: Some(600.0),
            duration_seconds: Some(600.0),
            is_finished: true,
            last_listened_at: Some(chrono::Utc::now()),
        })
        .await
        .unwrap();
    assert_eq!(
        store.work_listening(ben, shown).await.unwrap()[&show],
        started
    );
}

/// The page form of [`an_episode_stored_before_its_show_gains_it`]: the
/// show first stored on a page is the episode's parent on the same page,
/// though the page's read-ahead saw no show.
#[tokio::test]
async fn an_episode_gains_a_show_stored_earlier_on_its_page() {
    let store = store().await;
    let show = resolve::ListingDraft {
        product_id: "S1".into(),
        title: "Show".into(),
        work_kind: Some(resolve::WorkKind::Podcast),
        expression_kind: Some(resolve::ExpressionKind::OriginalAudio),
        media_kind: Some(resolve::MediaKind::Audio),
        identifiers: Vec::new(),
        series: Vec::new(),
        ..dune("audible", "S1")
    };
    let episode = resolve::ListingDraft {
        product_id: "E1".into(),
        title: "Trailer".into(),
        work_kind: Some(resolve::WorkKind::Podcast),
        parent_product_id: Some("S1".into()),
        ..show.clone()
    };
    let episode = resolve::Listing::from_draft(&episode).unwrap();
    let episode_work = store
        .record_listing(&episode, &account("a1"))
        .await
        .unwrap()
        .new_work
        .unwrap()
        .id;
    let show = resolve::Listing::from_draft(&show).unwrap();
    let items = vec![
        (show, account("a1"), WorkEnrichment::default()),
        (episode, account("a1"), WorkEnrichment::default()),
    ];
    store.record_listing_page(&items).await;
    let show_work = works::Entity::find()
        .filter(works::Column::Title.eq("Show"))
        .one(store.db())
        .await
        .unwrap()
        .unwrap()
        .id;
    let work = works::Entity::find_by_id(episode_work)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(work.parent_work_id, Some(show_work));
}

#[tokio::test]
async fn books_reach_their_work_both_ways() {
    let store = store().await;
    store
        .upsert_account("audible", "a1", "us", None, true, "audible")
        .await
        .unwrap();
    let mut book = NewBook::minimal("B00X", "a1", "US", "Dune");
    book.authors = Some("Frank Herbert".into());
    let record = store.upsert_book(&book).await.unwrap();
    let work_id = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    assert!(store
        .held_works(std::slice::from_ref(&work_id))
        .await
        .unwrap()
        .contains(&work_id));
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
    store
        .add_work_identifier(&work_id, resolve::IdentifierScheme::OpenLibraryWork, "OL1W")
        .await
        .unwrap();
    let work = store.get_work(&work_id).await.unwrap().unwrap();
    assert_eq!(work.description.as_deref(), Some("Spice."));
    assert_eq!(work.kind, "book");
    assert!(store.work_of_holding("missing").await.unwrap().is_none());
}

#[tokio::test]
async fn the_guest_backend_path_writes_the_same_rows() {
    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .unwrap();
    let store = LibraryStore::from_connection(db.clone())
        .with_atomic_txn(Arc::new(InProcessSqliteAtomic::on(db)));
    seed_accounts(&store).await;
    let listing = resolve::Listing::from_draft(&dune("audible", "B001")).unwrap();
    let plan = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert_eq!(plan.link, resolve::LinkReason::New);
    assert!(store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap()
        .is_noop());
}

#[tokio::test]
async fn a_relink_planned_from_a_stale_listing_answers_retry() {
    let store = store().await;
    let first = store
        .record_listing(
            &resolve::Listing::from_draft(&dune("audible", "B001")).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let mut ebook = dune("audible", "B002");
    ebook.media_kind = Some(resolve::MediaKind::Ebook);
    ebook.identifiers.clear();
    let other = store
        .record_listing(
            &resolve::Listing::from_draft(&ebook).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let listing = resolve::Listing::from_draft(&dune("audible", "B001")).unwrap();
    let snapshot = store
        .listing_snapshot(&listing, &resolve::Holder::Account("a1".into()))
        .await
        .unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    let mut params = link_params(&listing, &plan, &snapshot);
    assert_eq!(
        params.stored_edition_id.as_deref(),
        Some(first.listing.edition_id.as_str())
    );
    params.edition_id.clone_from(&other.listing.edition_id);

    // Another writer moved the listing since the snapshot was read.
    let mut stale = params.clone();
    stale.stored_edition_id = Some("edition-read-before-the-race".into());
    assert_eq!(
        store.run_link_listing(stale).await.unwrap(),
        atomic_status::RETRY
    );
    let row = store_listings::Entity::find_by_id(first.listing.id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.edition_id, first.listing.edition_id);

    assert_eq!(
        store.run_link_listing(params).await.unwrap(),
        atomic_status::OK
    );
    let row = store_listings::Entity::find_by_id(first.listing.id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.edition_id, other.listing.edition_id);
}

#[tokio::test]
async fn a_weak_join_answers_retry_when_another_writer_gave_the_edition_another_asin() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    let store = store().await;
    // An ISBN-only edition.
    let isbn_only = store
        .record_listing(
            &resolve::Listing::from_draft(&dune("libro", "L1")).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let edition = isbn_only.listing.edition_id.clone();
    // A listing with the ISBN and an ASIN plans to join it weakly.
    let mut with_asin = dune("audible", "B000000001");
    with_asin
        .identifiers
        .push((resolve::IdentifierScheme::Asin, "B000000001".into(), None));
    let listing = resolve::Listing::from_draft(&with_asin).unwrap();
    let holder = resolve::Holder::Account("a1".into());
    let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    assert_eq!(plan.link, resolve::LinkReason::WeakIdentifier);
    assert_eq!(plan.listing.edition_id, edition);

    // Meanwhile another writer attaches a different ASIN to it.
    let other =
        resolve::IdentifierKey::new(resolve::IdentifierScheme::Asin, "B000000002", None, "us")
            .unwrap();
    edition_identifiers::ActiveModel {
        vouched: Set(1),
        edition_id: Set(edition.clone()),
        scheme: Set(other.scheme.as_str().into()),
        value: Set(other.value.clone()),
        marketplace: Set(other.marketplace.clone()),
        strength: Set(other.strength().as_str().into()),
        strong_key: Set(other.strong_key()),
        created_at: Set(now_str()),
    }
    .insert(store.db())
    .await
    .unwrap();

    assert_eq!(
        store
            .run_link_listing(link_params(&listing, &plan, &snapshot))
            .await
            .unwrap(),
        atomic_status::RETRY
    );
    let asins_on_edition = edition_identifiers::Entity::find()
        .filter(edition_identifiers::Column::EditionId.eq(edition.as_str()))
        .filter(edition_identifiers::Column::Scheme.eq("asin"))
        .count(store.db())
        .await
        .unwrap();
    assert_eq!(asins_on_edition, 1);

    // Resolving again keeps the two ASINs apart.
    let again = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert_ne!(again.listing.edition_id, edition);
}

#[tokio::test]
async fn a_weak_join_answers_retry_when_another_edition_claimed_its_asin() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    let store = store().await;
    let isbn_only = store
        .record_listing(
            &resolve::Listing::from_draft(&dune("libro", "L1")).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let mut elsewhere = dune("audible", "B000000009");
    elsewhere.identifiers.clear();
    elsewhere.abridgement = Some(resolve::Abridgement::Abridged);
    let elsewhere = store
        .record_listing(
            &resolve::Listing::from_draft(&elsewhere).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    assert_ne!(elsewhere.listing.edition_id, isbn_only.listing.edition_id);

    let mut with_asin = dune("audible", "B000000001");
    with_asin
        .identifiers
        .push((resolve::IdentifierScheme::Asin, "B000000001".into(), None));
    let listing = resolve::Listing::from_draft(&with_asin).unwrap();
    let holder = resolve::Holder::Account("a1".into());
    let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    assert_eq!(plan.listing.edition_id, isbn_only.listing.edition_id);

    // Meanwhile the ASIN is claimed by the other edition.
    let asin = listing
        .edition_identifiers()
        .find(|k| k.scheme == resolve::IdentifierScheme::Asin)
        .unwrap()
        .clone();
    edition_identifiers::ActiveModel {
        vouched: Set(1),
        edition_id: Set(elsewhere.listing.edition_id.clone()),
        scheme: Set(asin.scheme.as_str().into()),
        value: Set(asin.value.clone()),
        marketplace: Set(asin.marketplace.clone()),
        strength: Set(asin.strength().as_str().into()),
        strong_key: Set(asin.strong_key()),
        created_at: Set(now_str()),
    }
    .insert(store.db())
    .await
    .unwrap();

    assert_eq!(
        store
            .run_link_listing(link_params(&listing, &plan, &snapshot))
            .await
            .unwrap(),
        atomic_status::RETRY
    );
    let again = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert_eq!(again.link, resolve::LinkReason::StrongIdentifier);
    assert_eq!(again.listing.edition_id, elsewhere.listing.edition_id);
}

#[tokio::test]
async fn identifiers_stay_off_an_edition_when_another_writer_stored_the_listing() {
    let store = store().await;
    let isbn_only = store
        .record_listing(
            &resolve::Listing::from_draft(&dune("libro", "L1")).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();

    let mut with_asin = dune("audible", "B000000001");
    with_asin
        .identifiers
        .push((resolve::IdentifierScheme::Asin, "B000000001".into(), None));
    let listing = resolve::Listing::from_draft(&with_asin).unwrap();
    let holder = resolve::Holder::Account("a1".into());
    let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    assert_eq!(plan.listing.edition_id, isbn_only.listing.edition_id);

    // Meanwhile another scan stores the same product, described
    // differently, on an edition of its own.
    let mut other = dune("audible", "B000000001");
    other.identifiers.clear();
    other.abridgement = Some(resolve::Abridgement::Abridged);
    let other = store
        .record_listing(
            &resolve::Listing::from_draft(&other).unwrap(),
            &account("a2"),
        )
        .await
        .unwrap();
    assert_ne!(other.listing.edition_id, isbn_only.listing.edition_id);

    assert_eq!(
        store
            .run_link_listing(link_params(&listing, &plan, &snapshot))
            .await
            .unwrap(),
        atomic_status::RETRY
    );
    let asins = edition_identifiers::Entity::find()
        .filter(edition_identifiers::Column::Scheme.eq("asin"))
        .all(store.db())
        .await
        .unwrap();
    assert!(asins.is_empty(), "{asins:?}");
}

#[tokio::test]
async fn a_new_work_answers_retry_when_another_writer_stored_the_same_book() {
    let store = store().await;
    let mut draft = dune("audible", "B000000001");
    draft.identifiers = vec![(resolve::IdentifierScheme::Asin, "B000000001".into(), None)];
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let holder = resolve::Holder::Account("a1".into());
    let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    assert!(plan.new_work.is_some());

    // Meanwhile another store's listing of the same book is stored.
    let mut other = dune("libro", "L1");
    other.identifiers.clear();
    let other = store
        .record_listing(
            &resolve::Listing::from_draft(&other).unwrap(),
            &account("a2"),
        )
        .await
        .unwrap();
    let other_work = other.new_work.unwrap().id;

    assert_eq!(
        store
            .run_link_listing(link_params(&listing, &plan, &snapshot))
            .await
            .unwrap(),
        atomic_status::RETRY
    );
    assert_eq!(
        works::Entity::find().all(store.db()).await.unwrap().len(),
        1
    );
    let again = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert_eq!(again.work_reason, Some(resolve::WorkReason::Matcher));
    assert_eq!(
        works::Entity::find().all(store.db()).await.unwrap().len(),
        1
    );
    let rows = works::Entity::find().all(store.db()).await.unwrap();
    assert_eq!(rows[0].id, other_work);
}

#[tokio::test]
async fn a_stale_plan_does_not_fill_an_edition_its_listing_left() {
    let store = store().await;
    let first = store
        .record_listing(
            &resolve::Listing::from_draft(&dune("audible", "B001")).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let mut fuller = dune("audible", "B001");
    fuller.subtitle = Some("Book One".into());
    let listing = resolve::Listing::from_draft(&fuller).unwrap();
    let snapshot = store
        .listing_snapshot(&listing, &resolve::Holder::Account("a1".into()))
        .await
        .unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    assert!(plan.edition_update.is_some());
    // The plan believes the listing sold another edition, as it would
    // after a concurrent relink; its fill must not land.
    let mut stale = link_params(&listing, &plan, &snapshot);
    stale.stored_edition_id = Some("edition-read-before-the-race".into());
    store.run_link_listing(stale).await.unwrap();
    let edition = editions::Entity::find_by_id(first.listing.edition_id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(edition.subtitle, None);
}

#[tokio::test]
async fn a_new_work_answers_retry_when_another_work_claimed_its_work_identifier() {
    let store = store().await;
    let mut other = dune("audible", "B000000002");
    other.title = "Dune Messiah".into();
    other.identifiers = vec![(resolve::IdentifierScheme::Asin, "B000000002".into(), None)];
    let other = store
        .record_listing(
            &resolve::Listing::from_draft(&other).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let other_work = other.new_work.unwrap().id;

    let mut draft = dune("audible", "B000000001");
    draft.identifiers = vec![
        (resolve::IdentifierScheme::Asin, "B000000001".into(), None),
        (
            resolve::IdentifierScheme::OpenLibraryWork,
            "OL1W".into(),
            None,
        ),
    ];
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let holder = resolve::Holder::Account("a1".into());
    let snapshot = store.listing_snapshot(&listing, &holder).await.unwrap();
    let plan = resolve::resolve(&listing, &account("a1"), &snapshot, &mut UuidIds::default());
    assert!(plan.new_work.is_some());
    assert_eq!(plan.work_identifiers.len(), 1);

    // Meanwhile another writer gives the other work the same work ID.
    store
        .add_work_identifier(
            &other_work,
            resolve::IdentifierScheme::OpenLibraryWork,
            "OL1W",
        )
        .await
        .unwrap();

    assert_eq!(
        store
            .run_link_listing(link_params(&listing, &plan, &snapshot))
            .await
            .unwrap(),
        atomic_status::RETRY
    );
    assert_eq!(
        works::Entity::find().all(store.db()).await.unwrap().len(),
        1
    );
    let again = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert!(again.new_work.is_none());
    let rows = work_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].work_id, other_work);
    assert_eq!(
        works::Entity::find().all(store.db()).await.unwrap().len(),
        1
    );
}

#[test]
fn lookups_leave_room_under_the_bind_cap() {
    // Every reader probes its statements and follows the backend.
    assert_eq!(wide_lookup_chunk(100), 92);
    assert_eq!(
        wide_lookup_chunk(bookclerk_plugin_abi::HOST_MIN_BINDS),
        WIDE_LOOKUP_CHUNK
    );
    assert_eq!(wide_lookup_chunk(32), 24);
    assert_eq!(wide_lookup_chunk(1), 1);
    assert_eq!(
        wide_lookup_chunk(bookclerk_plugin_abi::SQLITE_MAX_BINDS),
        WIDE_LOOKUP_CHUNK
    );
    assert_eq!(wide_lookup_chunk(u32::MAX), WIDE_LOOKUP_CHUNK);
}

#[tokio::test]
async fn a_work_with_more_expressions_than_one_lookup_binds_still_resolves() {
    let store = store()
        .await
        .with_max_binds(bookclerk_plugin_abi::HOST_MIN_BINDS);
    let chunk = store.wide_lookup_chunk();
    let draft_of = |i: usize| {
        let mut draft = dune("libro", &format!("L{i}"));
        draft.identifiers.clear();
        draft.credits = vec![
            ("Frank Herbert".into(), resolve::CreditRole::Author, None),
            (format!("Narrator {i}"), resolve::CreditRole::Narrator, None),
        ];
        resolve::Listing::from_draft(&draft).unwrap()
    };
    let first = store
        .record_listing(&draft_of(0), &account("a1"))
        .await
        .unwrap();
    let work = first.new_work.map(|w| w.id).unwrap();
    // More expressions than one lookup binds, stored directly: recording
    // each as a listing would take minutes.
    let filler: Vec<expressions::ActiveModel> = (0..=chunk)
        .map(|i| expressions::ActiveModel {
            id: sea_orm::ActiveValue::Set(format!("filler-{i:04}")),
            work_id: sea_orm::ActiveValue::Set(work.clone()),
            kind: sea_orm::ActiveValue::Set("narration".into()),
            language: sea_orm::ActiveValue::Set(Some("en".into())),
            abridgement: sea_orm::ActiveValue::Set("unabridged".into()),
            credit_key: sea_orm::ActiveValue::Set(format!("filler {i:04}")),
            created_at: sea_orm::ActiveValue::Set(now_str()),
            updated_at: sea_orm::ActiveValue::Set(now_str()),
        })
        .collect();
    for part in filler.chunks(100) {
        expressions::Entity::insert_many(part.to_vec())
            .exec(store.db())
            .await
            .unwrap();
    }
    for i in 1..=2 {
        let plan = store
            .record_listing(&draft_of(i), &account("a1"))
            .await
            .unwrap();
        assert!(plan.new_expression.is_some());
        assert!(plan.new_work.is_none(), "joins the one work");
    }
    let expressions = expressions::Entity::find().all(store.db()).await.unwrap();
    assert!(expressions.len() > chunk);
    assert_eq!(
        works::Entity::find().all(store.db()).await.unwrap().len(),
        1
    );
    let again = resolve::Listing::from_draft(&{
        let mut draft = dune("libro", "L0");
        draft.identifiers.clear();
        draft.credits = vec![
            ("Frank Herbert".into(), resolve::CreditRole::Author, None),
            ("Narrator 0".into(), resolve::CreditRole::Narrator, None),
        ];
        draft
    })
    .unwrap();
    assert!(store
        .record_listing(&again, &account("a1"))
        .await
        .unwrap()
        .is_noop());
}

#[tokio::test]
async fn a_work_stored_without_an_author_gains_its_match_key() {
    let store = store().await;
    let mut anonymous = dune("audible", "B001");
    anonymous.identifiers.clear();
    anonymous.credits.clear();
    let first = store
        .record_listing(
            &resolve::Listing::from_draft(&anonymous).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let work = first.new_work.unwrap().id;

    let mut named = dune("audible", "B001");
    named.identifiers.clear();
    let named = store
        .record_listing(
            &resolve::Listing::from_draft(&named).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    assert!(named.work_match_key.is_some());
    let stored = works::Entity::find_by_id(work.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.match_key, "dune\u{1f}frank herbert");

    let mut other = dune("libro", "L1");
    other.identifiers.clear();
    let other = store
        .record_listing(
            &resolve::Listing::from_draft(&other).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    assert_eq!(other.work_reason, Some(resolve::WorkReason::Matcher));
    assert!(other.new_work.is_none());
}

#[tokio::test]
async fn a_rescan_fills_what_the_expression_did_not_know() {
    let store = store().await;
    let mut bare = dune("libro", "L1");
    bare.credits.truncate(1);
    bare.language = None;
    bare.abridgement = None;
    let first = store
        .record_listing(
            &resolve::Listing::from_draft(&bare).unwrap(),
            &account("l1"),
        )
        .await
        .unwrap();
    let expression = first.new_expression.unwrap().id;

    let full = resolve::Listing::from_draft(&dune("libro", "L1")).unwrap();
    let filled = store.record_listing(&full, &account("l1")).await.unwrap();
    assert!(filled.expression_update.is_some());
    let stored = expressions::Entity::find_by_id(expression)
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.language.as_deref(), Some("en"));
    assert_eq!(stored.abridgement, "unabridged");
    assert_eq!(stored.credit_key, "narrator:scott brick");

    // Another store's listing with the same ISBN now joins the edition.
    let other = store
        .record_listing(
            &resolve::Listing::from_draft(&dune("chirp", "C1")).unwrap(),
            &account("c1"),
        )
        .await
        .unwrap();
    assert_eq!(other.link, resolve::LinkReason::WeakIdentifier);
    assert_eq!(other.listing.edition_id, first.listing.edition_id);
}

#[tokio::test]
async fn a_rescan_refreshes_changed_store_metadata() {
    let store = store().await;
    let listing = resolve::Listing::from_draft(&dune("audible", "B001")).unwrap();
    let first = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    let mut renamed = dune("audible", "B001");
    renamed.title = "Dune (Unabridged)".into();
    renamed.categories = Some("Science Fiction".into());
    let renamed = resolve::Listing::from_draft(&renamed).unwrap();
    store
        .record_listing(&renamed, &account("a1"))
        .await
        .unwrap();
    let row = store_listings::Entity::find_by_id(first.listing.id.clone())
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.title, "Dune (Unabridged)");
    assert_eq!(row.categories.as_deref(), Some("Science Fiction"));

    // An unchanged rescan only writes once `observed_at` is a day old.
    let now = Utc::now();
    assert!(!listing_needs_refresh(&row, &renamed, now));
    assert!(listing_needs_refresh(
        &row,
        &renamed,
        now + chrono::TimeDelta::hours(25)
    ));
    let unreadable = store_listings::Model {
        observed_at: "not a time".into(),
        ..row
    };
    assert!(listing_needs_refresh(&unreadable, &renamed, now));
}

#[tokio::test]
async fn a_pin_to_a_removed_edition_does_not_block_the_listing() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    let store = store().await;
    let listing = resolve::Listing::from_draft(&dune("audible", "B001")).unwrap();
    let first = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    resolution_overrides::ActiveModel {
        subject_kind: Set("listing".into()),
        subject_id: Set(first.listing.id.clone()),
        action: Set("pin_edition".into()),
        target_id: Set(Some("edition-that-was-removed".into())),
        created_by_user_id: Set(None),
        created_at: Set(now_str()),
        revision: Set(String::new()),
    }
    .insert(store.db())
    .await
    .unwrap();
    let again = store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    assert_eq!(again.listing.edition_id, first.listing.edition_id);
}

#[tokio::test]
async fn a_rescan_updates_the_holding() {
    let store = store().await;
    let listing = resolve::Listing::from_draft(&dune("audible", "B001")).unwrap();
    store
        .record_listing(&listing, &account("a1"))
        .await
        .unwrap();
    let dated = resolve::HoldingDraft {
        purchased_at: Some("2024-01-01T00:00:00+00:00".into()),
        ..account("a1")
    };
    let plan = store.record_listing(&listing, &dated).await.unwrap();
    assert!(plan.holding_changed);
    let row = holdings::Entity::find()
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.purchased_at.as_deref(), dated.purchased_at.as_deref());
}

#[tokio::test]
async fn work_identifiers_keep_their_first_work() {
    let store = store().await;
    let plan = store
        .record_listing(
            &resolve::Listing::from_draft(&dune("audible", "B001")).unwrap(),
            &account("a1"),
        )
        .await
        .unwrap();
    let work = plan.new_work.unwrap().id;
    for (target, raw) in [
        (work.as_str(), "OL1W"),
        ("another-work", "OL1W"),
        (work.as_str(), "OL1W"),
    ] {
        store
            .add_work_identifier(target, resolve::IdentifierScheme::OpenLibraryWork, raw)
            .await
            .unwrap();
    }
    // An edition-level scheme is not a work identifier.
    store
        .add_work_identifier(&work, resolve::IdentifierScheme::Asin, "B001")
        .await
        .unwrap();
    let rows = work_identifiers::Entity::find()
        .all(store.db())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].work_id, work);
}

#[test]
fn a_works_series_are_written_in_one_batch() {
    let mut draft = dune("audible", "B001");
    draft.credits = (0..20)
        .map(|i| (format!("Cast Member {i}"), resolve::CreditRole::Cast, None))
        .collect();
    draft.series = (0..resolve::listing::MAX_SERIES)
        .map(|i| (format!("Series {i}"), Some(i.to_string())))
        .collect();
    // Every series and cast member has a store id, so the merges and
    // attaches around the series batch are bounded too.
    draft.store_ids = (0..resolve::listing::MAX_SERIES)
        .map(|i| resolve::DraftStoreId {
            kind: Some(resolve::StoreEntityKind::Series),
            name: format!("Series {i}"),
            value: format!("SER{i}"),
        })
        .chain((0..20).map(|i| resolve::DraftStoreId {
            kind: Some(resolve::StoreEntityKind::Contributor),
            name: format!("Cast Member {i}"),
            value: format!("CAST{i}"),
        }))
        .collect();
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let plan = resolve::resolve(
        &listing,
        &account("a1"),
        &resolve::Snapshot::default(),
        &mut UuidIds::default(),
    );
    let batches = credit_batches(&plan, &listing, "w1", true);
    let merges: usize = batches
        .iter()
        .flat_map(|b| {
            b.contributors
                .iter()
                .map(|c| c.merge_id.is_some())
                .chain(b.series.iter().map(|s| s.merge_id.is_some()))
        })
        .filter(|m| *m)
        .count();
    assert_eq!(merges, 20 + resolve::listing::MAX_SERIES);
    let attaches: usize = batches
        .iter()
        .flat_map(|b| {
            b.contributors
                .iter()
                .map(|c| c.attach)
                .chain(b.series.iter().map(|s| s.attach))
        })
        .filter(|a| *a)
        .count();
    assert_eq!(attaches, 20 + resolve::listing::MAX_SERIES);
    let with_series: Vec<_> = batches
        .iter()
        .filter(|b| !b.series_entries.is_empty())
        .collect();
    assert_eq!(with_series.len(), 1);
    assert_eq!(
        with_series[0].series_entries.len(),
        resolve::listing::MAX_SERIES
    );
    assert!(batches
        .iter()
        .all(|b| b.statement_count() <= CREDIT_BATCH_STATEMENTS));
}

#[test]
fn large_credit_lists_split_into_bounded_batches() {
    let mut draft = dune("audible", "B001");
    draft.credits = (0..resolve::listing::MAX_CREDITS)
        .map(|i| (format!("Cast Member {i}"), resolve::CreditRole::Cast, None))
        .collect();
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let plan = resolve::resolve(
        &listing,
        &account("a1"),
        &resolve::Snapshot::default(),
        &mut UuidIds::default(),
    );
    let batches = credit_batches(&plan, &listing, "w1", true);
    assert!(batches.len() > 1);
    assert!(batches
        .iter()
        .all(|b| b.statement_count() <= CREDIT_ROW_STATEMENTS));
    let credits: usize = batches.iter().map(|b| b.credits.len()).sum();
    assert_eq!(credits, resolve::listing::MAX_CREDITS);

    // The announcing event rides in the last batch, never one of its
    // own, and every batch stays inside the cap.
    let count = batches.len();
    let announced = announce_credits(batches, &listing, &plan);
    assert_eq!(announced.len(), count);
    assert_eq!(announced.last().map(|b| b.events.len()), Some(1));
    assert!(announced
        .iter()
        .all(|b| b.statement_count() <= CREDIT_BATCH_STATEMENTS));
}

/// Credits with long names split by request bytes, not only by
/// statements (44 credits fit one batch's statement cap, but not its
/// bytes): every batch's `writeCredits`
/// request stays inside the byte budget, and every credit is planned.
#[test]
fn long_credit_names_split_by_request_bytes() {
    let mut draft = dune("audible", "B001");
    draft.credits = (0..44)
        .map(|i| {
            let name = format!("{i:02} {}", "N".repeat(1024));
            (name, resolve::CreditRole::Cast, None)
        })
        .collect();
    let listing = resolve::Listing::from_draft(&draft).unwrap();
    let plan = resolve::resolve(
        &listing,
        &account("a1"),
        &resolve::Snapshot::default(),
        &mut UuidIds::default(),
    );
    let batches = announce_credits(credit_batches(&plan, &listing, "w1", true), &listing, &plan);
    assert!(batches.len() > 1, "long names need several batches");
    assert!(batches.iter().all(credit_batch_fits));
    let credits: usize = batches.iter().map(|b| b.credits.len()).sum();
    assert_eq!(credits, plan.credits.len());
    assert!(credits >= 44);
}

#[test]
fn flat_rows_become_listings() {
    let mut book = NewBook::minimal("B00X", "a1", "", "Dune &amp; More");
    book.isbn = Some("9780593288368".into());
    book.narrators = Some("Scott Brick, Simon Vance".into());
    book.content_kind = "episode".into();
    let listing = listing_from_book(&book).unwrap();
    assert_eq!(listing.title, "Dune & More");
    assert_eq!(listing.key.marketplace, "us");
    assert_eq!(listing.work_kind, resolve::WorkKind::Podcast);
    assert_eq!(listing.identifiers.len(), 2);
    assert_eq!(listing.credits.len(), 2);
    assert_eq!(holding_from_book(&book).holder.stored(), "account:a1");
}

/// A small library with shared editions, a pin, an isolated work, a
/// work identifier and a podcast episode under its show.
async fn seeded(store: &LibraryStore) -> Vec<resolve::Listing> {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    let mut drafts = vec![dune("audible", "B001"), dune("libro", "L001")];
    let mut children = dune("audible", "B002");
    children.title = "Children of Dune".into();
    children.identifiers = vec![
        (
            resolve::IdentifierScheme::Isbn,
            "9780593098240".into(),
            None,
        ),
        (
            resolve::IdentifierScheme::OpenLibraryWork,
            "OL2W".into(),
            None,
        ),
    ];
    drafts.push(children);
    let mut show = dune("audible", "SHOW1");
    show.title = "Spice Talk".into();
    show.work_kind = Some(resolve::WorkKind::Podcast);
    show.identifiers.clear();
    show.series.clear();
    let mut episode = show.clone();
    episode.product_id = "EP1".into();
    episode.title = "Spice Talk 1".into();
    episode.work_kind = Some(resolve::WorkKind::Podcast);
    episode.parent_product_id = Some("SHOW1".into());
    drafts.push(show);
    drafts.push(episode);
    let listings: Vec<resolve::Listing> = drafts
        .iter()
        .map(|d| resolve::Listing::from_draft(d).unwrap())
        .collect();
    let mut plans = Vec::new();
    for listing in &listings {
        plans.push(store.record_listing(listing, &account("a1")).await.unwrap());
    }
    resolution_overrides::ActiveModel {
        subject_kind: Set("listing".into()),
        subject_id: Set(plans[1].listing.id.clone()),
        action: Set("pin_edition".into()),
        target_id: Set(Some(plans[1].listing.edition_id.clone())),
        created_by_user_id: Set(None),
        created_at: Set(now_str()),
        revision: Set(String::new()),
    }
    .insert(store.db())
    .await
    .unwrap();
    let children_work = store
        .works_of_editions(BTreeSet::from([plans[2].listing.edition_id.clone()]))
        .await
        .unwrap()
        .remove(&plans[2].listing.edition_id)
        .unwrap();
    resolution_overrides::ActiveModel {
        subject_kind: Set("work".into()),
        subject_id: Set(children_work),
        action: Set("isolate".into()),
        target_id: Set(None),
        created_by_user_id: Set(None),
        created_at: Set(now_str()),
        revision: Set(String::new()),
    }
    .insert(store.db())
    .await
    .unwrap();
    listings
}

#[tokio::test]
async fn pooled_snapshots_match_per_listing_snapshots_under_every_profile() {
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut listings = seeded(&store).await;
        // A listing the library has never seen, sharing Dune's ISBN.
        listings.push(resolve::Listing::from_draft(&dune("chirp", "C001")).unwrap());
        let mut stranger = dune("audible", "B999");
        stranger.title = "Something Else".into();
        stranger.identifiers.clear();
        listings.push(resolve::Listing::from_draft(&stranger).unwrap());

        let refs: Vec<&resolve::Listing> = listings.iter().collect();
        let holder = resolve::Holder::Account("a1".into());
        let pool = ListingPool::load(&store, &refs, &holder).await.unwrap();
        // Holders are compared by position so no account id reaches a
        // failure message.
        for (nth, holder) in [holder.clone(), resolve::Holder::Account("a2".into())]
            .into_iter()
            .enumerate()
        {
            for listing in &listings {
                let direct = store
                    .listing_snapshot_and_row(listing, &holder)
                    .await
                    .unwrap();
                let pooled = store
                    .listing_snapshot_from(
                        SnapshotReader {
                            store: &store,
                            pool: Some(&pool),
                        },
                        listing,
                        &holder,
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    pooled, direct,
                    "{profile:?}: {} for holder {nth}",
                    listing.key.product_id
                );
            }
        }
    }
}

/// Row counts of the library model's tables, for comparing two stores.
async fn model_counts(store: &LibraryStore) -> Vec<u64> {
    use crate::entities::store_listings;
    vec![
        works::Entity::find().count(store.db()).await.unwrap(),
        expressions::Entity::find().count(store.db()).await.unwrap(),
        editions::Entity::find().count(store.db()).await.unwrap(),
        store_listings::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        holdings::Entity::find().count(store.db()).await.unwrap(),
        credits::Entity::find().count(store.db()).await.unwrap(),
        series_entries::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        edition_identifiers::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        work_identifiers::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
    ]
}

#[tokio::test]
async fn a_page_writes_what_listing_by_listing_writes_under_every_profile() {
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let by_listing = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let by_page = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        seed_accounts(&by_listing).await;
        seed_accounts(&by_page).await;
        let mut listings = seeded(&by_listing).await;
        seeded(&by_page).await;
        listings.push(resolve::Listing::from_draft(&dune("chirp", "C001")).unwrap());
        let mut renamed = dune("audible", "B001");
        renamed.title = "Dune (Movie Tie-In)".into();
        listings.push(resolve::Listing::from_draft(&renamed).unwrap());
        let dated = resolve::HoldingDraft {
            purchased_at: Some("2024-01-01T00:00:00+00:00".into()),
            ..account("a1")
        };
        let fill = WorkEnrichment {
            description: Some("Spice.".into()),
            ..WorkEnrichment::default()
        };

        let items: Vec<(resolve::Listing, resolve::HoldingDraft, WorkEnrichment)> = listings
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let holding = if i == 1 { dated.clone() } else { account("a1") };
                (l.clone(), holding, fill.clone())
            })
            .collect();
        for (listing, holding, fill) in &items {
            let plan = by_listing.record_listing(listing, holding).await.unwrap();
            by_listing
                .fill_work_from_book(&plan.listing.edition_id, fill, resolve::Reporter::Library)
                .await
                .unwrap();
        }
        by_page.record_listing_page(&items).await;

        assert_eq!(
            model_counts(&by_page).await,
            model_counts(&by_listing).await,
            "{profile:?}"
        );
        let described = |store: &LibraryStore| {
            let db = store.db().clone();
            async move {
                works::Entity::find()
                    .filter(works::Column::Description.is_not_null())
                    .count(&db)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(described(&by_page).await, described(&by_listing).await);
        let purchased = holdings::Entity::find()
            .filter(holdings::Column::PurchasedAt.is_not_null())
            .count(by_page.db())
            .await
            .unwrap();
        assert_eq!(purchased, 1, "{profile:?}: the changed holding is written");

        // A second pass over the same page changes nothing.
        let before = model_counts(&by_page).await;
        by_page.record_listing_page(&items).await;
        assert_eq!(model_counts(&by_page).await, before, "{profile:?}");
    }
}

#[tokio::test]
async fn a_title_listed_twice_in_a_page_ends_as_its_last_listing_under_every_profile() {
    use crate::entities::store_listings;
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let listings = seeded(&store).await;
        let original = listings
            .iter()
            .find(|l| l.key.product_id == "B001")
            .unwrap()
            .clone();
        let mut renamed = dune("audible", "B001");
        renamed.title = "Dune (Movie Tie-In)".into();
        let renamed = resolve::Listing::from_draft(&renamed).unwrap();
        // The renamed listing writes first; the original then settles
        // against a pool read before that write, which must not count.
        let items = vec![
            (renamed, account("a1"), WorkEnrichment::default()),
            (original, account("a1"), WorkEnrichment::default()),
        ];
        store.record_listing_page(&items).await;
        let row = store_listings::Entity::find()
            .filter(store_listings::Column::ProductId.eq("B001"))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.title, items[1].0.title, "{profile:?}");
    }
}
/// Lookups are sized on the request the store's reads send (the proxy's
/// longer operation id and the stamped hash), so a lookup that fits only
/// a shorter request is narrowed rather than refused at the proxy.
#[tokio::test]
async fn lookups_are_sized_on_the_request_a_read_sends() {
    use crate::entities::store_listings;
    use std::sync::Mutex;
    let store = store().await;
    let ids: Vec<String> = (0..4).map(|_| uuid::Uuid::new_v4().to_string()).collect();
    for id in &ids {
        let listing = resolve::Listing::from_draft(&dune("audible", id)).unwrap();
        store
            .record_listing(&listing, &account("a1"))
            .await
            .unwrap();
    }
    let query = |part: &[String]| {
        store_listings::Entity::find()
            .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
    };
    let stmt = crate::store_support::sea_exec(&query(&ids)).unwrap();
    let short = crate::store_support::batch::request("live.admit", vec![stmt.clone()]);
    let short_bytes = bookclerk_plugin_abi::encoded_execute_request_bytes(&short)
        .unwrap()
        .len();
    let mut caps = store.db_capabilities().clone();
    caps.max_request_bytes = u32::try_from(short_bytes).unwrap();
    let store = store.with_db_capabilities(caps);
    // Fits the short request exactly, but not the one a read sends.
    assert!(store.admits_statement(&stmt));
    assert!(!store.admits_read(&stmt));
    let admits =
        |part: &[String]| store.admits_read(&crate::store_support::sea_exec(&query(part)).unwrap());
    assert!(admits(&ids[..1]), "one id fits the read");
    // Every call starting at the same id is a probe until the last,
    // which is the statement sent.
    let calls = Mutex::new(Vec::<(String, usize)>::new());
    let rows = find_chunked::<store_listings::Entity, _>(&store, &ids, |part| {
        calls.lock().unwrap().push((part[0].clone(), part.len()));
        query(part)
    })
    .await
    .unwrap();
    let mut sent = std::collections::BTreeMap::new();
    for (first, len) in calls.into_inner().unwrap() {
        let at = ids.iter().position(|id| *id == first).unwrap();
        sent.insert(at, len);
    }
    assert!(sent.len() > 1, "the lookup is narrowed: {sent:?}");
    let mut next = 0;
    for (at, len) in sent {
        assert_eq!(at, next, "chunks cover the ids in order");
        assert!(admits(&ids[at..at + len]), "{len} ids at {at}");
        next = at + len;
    }
    assert_eq!(next, ids.len());
    let mut found: Vec<String> = rows.into_iter().map(|row| row.product_id).collect();
    found.sort();
    let mut want = ids.clone();
    want.sort();
    assert_eq!(found, want, "every seeded row is read once");
}

/// A chunk whose reply is refused as over a result limit is read again
/// in halves until each read fits, and every key is still read once.
#[tokio::test]
async fn a_chunk_refused_for_its_reply_size_is_read_in_halves() {
    use std::sync::Mutex;
    let keys: Vec<u32> = (0..10).collect();
    let sizes = Mutex::new(Vec::new());
    let rows = read_in_chunks(
        &keys,
        8,
        |_| true,
        |part: &[u32]| {
            sizes.lock().unwrap().push(part.len());
            let part = part.to_vec();
            async move {
                if part.len() > 3 {
                    let limit = bookclerk_plugin_abi::LimitExceeded::new(
                        "maxResultRows",
                        3,
                        u64::try_from(part.len()).unwrap(),
                    );
                    Err(sea_orm::DbErr::Custom(limit.to_message()))
                } else {
                    Ok(part)
                }
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(rows, keys);
    assert_eq!(sizes.into_inner().unwrap(), vec![8, 4, 2, 2, 2, 2, 2]);

    // A single key still over the limit, or any other failure, is returned.
    let err = read_in_chunks(
        &keys[..1],
        8,
        |_| true,
        |_: &[u32]| async {
            Err::<Vec<u32>, _>(sea_orm::DbErr::Custom(
                bookclerk_plugin_abi::LimitExceeded::new("maxResultBytes", 1, 2).to_message(),
            ))
        },
    )
    .await;
    assert!(err.is_err());
}

/// A chunked lookup of long ids sends only statements the backend
/// admits, narrowing a chunk that would pass `maxPayloadBytes`, and
/// every id is still read.
#[tokio::test]
async fn a_chunked_lookup_of_uuids_fits_the_payload_cap_under_every_profile() {
    use crate::entities::store_listings;
    use crate::test_support::Profile;
    use std::sync::Mutex;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let ids: Vec<String> = (0..200).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        let query = |part: &[String]| {
            store_listings::Entity::find()
                .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
        };
        let admits = |part: &[String]| {
            store.admits_read(&crate::store_support::sea_exec(&query(part)).unwrap())
        };
        // Every call starting at the same id is a probe until the last,
        // which is the statement sent.
        let calls = Mutex::new(Vec::<(String, usize)>::new());
        let rows = find_chunked::<store_listings::Entity, _>(&store, &ids, |part| {
            calls.lock().unwrap().push((part[0].clone(), part.len()));
            query(part)
        })
        .await
        .unwrap();
        assert!(rows.is_empty(), "{profile:?}");
        let mut sent = std::collections::BTreeMap::new();
        for (first, len) in calls.into_inner().unwrap() {
            let at = ids.iter().position(|id| *id == first).unwrap();
            sent.insert(at, len);
        }
        let mut next = 0;
        for (at, len) in sent {
            assert_eq!(at, next, "{profile:?}: chunks cover the ids in order");
            assert!(admits(&ids[at..at + len]), "{profile:?}: {len} ids at {at}");
            next = at + len;
        }
        assert_eq!(next, ids.len(), "{profile:?}");
    }
}

/// A page of long product ids (UUIDs, as some storefronts use) fits the
/// payload cap of every profile, so a lookup sized from the bind cap
/// alone is never refused.
#[tokio::test]
async fn a_page_of_uuid_product_ids_records_under_every_profile() {
    use crate::entities::store_listings;
    use crate::test_support::Profile;
    use sea_orm::PaginatorTrait;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let items: Vec<_> = (0..120)
            .map(|n| {
                let mut draft = dune("libro", &uuid::Uuid::new_v4().to_string());
                draft.title = format!("Title {n}");
                draft.identifiers.clear();
                (
                    resolve::Listing::from_draft(&draft).unwrap(),
                    account("a1"),
                    WorkEnrichment::default(),
                )
            })
            .collect();
        store.record_listing_page(&items).await;
        let stored = store_listings::Entity::find()
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(stored, 120, "{profile:?}");
        // A second pass reads every listing back through the pool.
        store.record_listing_page(&items).await;
        let stored = store_listings::Entity::find()
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(stored, 120, "{profile:?}");
    }
}

/// A listing whose 44 credits carry 1 KiB names is recorded whole
/// under every profile: its credit batches are sized on
/// request bytes, so none is refused for its size.
#[tokio::test]
async fn long_credit_names_record_under_every_profile() {
    use crate::entities::credits;
    use crate::test_support::Profile;
    use sea_orm::PaginatorTrait;
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut draft = dune("audible", "B001");
        draft.credits = (0..44)
            .map(|i| {
                let name = format!("{i:02} {}", "N".repeat(1024));
                (name, resolve::CreditRole::Cast, None)
            })
            .collect();
        let listing = resolve::Listing::from_draft(&draft).unwrap();
        store
            .record_listing(&listing, &account("a1"))
            .await
            .unwrap();
        let cast = credits::Entity::find()
            .filter(credits::Column::Role.eq(resolve::CreditRole::Cast.as_str()))
            .count(store.db())
            .await
            .unwrap();
        assert!(cast >= 44, "{profile:?}: {cast} cast credits");
    }
}

/// A page of `count` scanned titles the library does not hold yet, each
/// with its own author, series, categories and synopsis.
fn new_scanned_titles(count: usize) -> Vec<crate::ScannedTitle> {
    (0..count)
        .map(|n| {
            let mut book = crate::NewBook::minimal(
                format!("B0NEW{n:05}"),
                "acct",
                "us",
                format!("New Title {n}"),
            );
            book.authors = Some(format!("Author {n}"));
            book.narrators = Some(format!("Narrator {n}"));
            book.series = Some(format!("Series {n}"));
            book.categories = Some(String::from("Fantasy"));
            crate::ScannedTitle {
                description: Some(format!("Synopsis {n}")),
                cover_url: Some(format!("https://covers.example/{n}.jpg")),
                ..crate::ScannedTitle::from(book)
            }
        })
        .collect()
}

/// A scan page of new titles is read ahead and written in shared batches:
/// what it asks of the database does not grow title by title.
#[tokio::test]
async fn a_scan_page_of_new_titles_shares_its_reads_and_writes_under_every_profile() {
    use crate::test_support::Profile;
    for profile in Profile::ALL {
        let mut costs = Vec::new();
        for count in [20usize, 60] {
            let library = crate::test_support::sqlite::memory(profile).await;
            let store = library.store();
            store
                .upsert_account("audible", "acct", "us", None, true, "audible")
                .await
                .unwrap();
            let titles = new_scanned_titles(count);
            let reads = library.read_tally();
            let writes = library.batch_sizes().len();
            assert_eq!(
                store.upsert_scanned_titles(&titles).await.unwrap(),
                count,
                "{profile:?}"
            );
            let reads = library.read_tally().since(&reads).statements;
            let writes = library.batch_sizes().len() - writes;
            costs.push((usize::try_from(reads).unwrap(), writes));

            let db = store.db();
            assert_eq!(
                holdings::Entity::find().count(db).await.unwrap(),
                count as u64
            );
            let described = works::Entity::find()
                .filter(works::Column::Description.is_not_null())
                .filter(works::Column::Categories.is_not_null())
                .count(db)
                .await
                .unwrap();
            assert_eq!(described, count as u64, "{profile:?}: work text filled");
        }
        // One title at a time cost 431 reads and 183 batches for sixty.
        let ((few, _), (reads, writes)) = (costs[0], costs[1]);
        assert_eq!(few, reads, "{profile:?}: reads do not grow with the page");
        assert!(writes <= 20, "{profile:?}: 60 titles cost {writes} batches");
    }
}
