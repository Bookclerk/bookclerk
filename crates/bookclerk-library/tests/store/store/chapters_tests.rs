//! Chapter lists, claims and their resolution, under every database
//! profile.

use super::*;
use crate::entities::domain_events;
use crate::test_support::{sqlite::memory, Profile};
use crate::{AudioStream, FileOwner};

/// A list of `n` top-level chapters a minute apart, titled with `prefix`.
fn list(prefix: &str, n: u64) -> ChapterList {
    ChapterList::new(
        (0..n)
            .map(|i| ChapterInput {
                title: format!("{prefix} {}", i + 1),
                start_ms: i * 60_000,
                depth: 0,
            })
            .collect(),
        ChapterCheck::Strict,
    )
    .unwrap()
}

/// A claim from `source` stating `list`.
fn claim(source: ChapterSource, list: &ChapterList) -> ChapterClaimWrite {
    ChapterClaimWrite {
        source,
        list: list.clone(),
        runtime_ms: Some(3_600_000),
        language: ChapterLanguage::Edition,
    }
}

/// A store's literary chapters.
fn store_chapters() -> ChapterSource {
    ChapterSource::Listing {
        plugin: "plugin:audible".into(),
        kind: MarkerKind::Chapters,
    }
}

/// A library holding one title; answers its edition.
async fn edition(store: &LibraryStore, asin: &str) -> String {
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let book = crate::NewBook::minimal(asin, "acct", "us", format!("Title {asin}"));
    let record = store.upsert_book(&book).await.unwrap();
    store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .expect("a held title has an edition")
}

/// How many `edition_updated` events name chapters.
async fn chapter_events(store: &LibraryStore) -> usize {
    crate::test_support::uncapped(
        domain_events::Entity::find()
            .filter(domain_events::Column::EventType.eq("edition_updated"))
            .all(store.db()),
    )
    .await
    .unwrap()
    .into_iter()
    .filter(|row| row.dedup_key.contains(":chapters:"))
    .count()
}

/// A bare claim for the pure resolver.
fn bare(kind: ChapterSourceKind, id: &str, quality: ClaimQuality, revision: i64) -> ChapterClaim {
    ChapterClaim {
        source_kind: kind,
        source_id: id.into(),
        quality,
        digest: list(&format!("x{id}"), 1).digest(),
        chapter_count: Some(1),
        runtime_ms: None,
        input_digest: None,
        language: ChapterLanguage::Edition,
        revision,
        pinned_at: None,
        created_by_user_id: None,
        updated_at: String::new(),
    }
}

#[test]
fn a_strict_list_refuses_what_a_lenient_one_repairs() {
    let input = vec![
        ChapterInput {
            title: "  Opening\u{7}  ".into(),
            start_ms: 0,
            depth: 2,
        },
        ChapterInput {
            title: "\u{1}".into(),
            start_ms: 5,
            depth: 9,
        },
        ChapterInput {
            title: "é".repeat(400),
            start_ms: 5,
            depth: 1,
        },
    ];
    assert!(ChapterList::new(input.clone(), ChapterCheck::Strict).is_err());
    let lenient = ChapterList::new(input, ChapterCheck::Lenient).unwrap();
    let chapters = lenient.chapters();
    assert_eq!(chapters[0].title, "Opening");
    assert_eq!(chapters[0].depth, 0, "the first chapter is top level");
    assert_eq!(chapters[1].title, "Chapter 2");
    assert_eq!(chapters[1].depth, 1, "one level below the one above");
    assert_eq!(chapters[2].title.len(), 512, "cut on a character boundary");
}

#[test]
fn starts_out_of_order_and_too_many_chapters_are_refused_either_way() {
    let backwards = vec![
        ChapterInput {
            title: "B".into(),
            start_ms: 10,
            depth: 0,
        },
        ChapterInput {
            title: "A".into(),
            start_ms: 5,
            depth: 0,
        },
    ];
    for check in [ChapterCheck::Strict, ChapterCheck::Lenient] {
        assert!(ChapterList::new(backwards.clone(), check).is_err());
        let many = (0..=MAX_CHAPTERS as u64)
            .map(|i| ChapterInput {
                title: "x".into(),
                start_ms: i,
                depth: 0,
            })
            .collect();
        assert!(ChapterList::new(many, check).is_err());
        let late = vec![ChapterInput {
            title: "x".into(),
            start_ms: MAX_CHAPTER_START_MS + 1,
            depth: 0,
        }];
        assert!(ChapterList::new(late, check).is_err());
    }
}

#[test]
fn a_digest_names_the_exact_list() {
    let a = list("Chapter", 3);
    assert_eq!(a.digest(), list("Chapter", 3).digest());
    assert_ne!(a.digest(), list("Chapter", 4).digest());
    assert_ne!(a.digest(), list("Part", 3).digest());
    assert_eq!(ChapterDigest::parse(a.digest().as_str()), Some(a.digest()));
    assert_eq!(ChapterDigest::parse("ABC"), None);
    assert_eq!(ChapterDigest::parse(&"G".repeat(64)), None);
}

#[test]
fn spans_end_at_the_next_start_and_the_last_at_the_timeline_end() {
    let tree = ChapterList::new(
        vec![
            ChapterInput {
                title: "Part One".into(),
                start_ms: 0,
                depth: 0,
            },
            ChapterInput {
                title: "One".into(),
                start_ms: 0,
                depth: 1,
            },
            ChapterInput {
                title: "Two".into(),
                start_ms: 60_000,
                depth: 1,
            },
            ChapterInput {
                title: "Part Two".into(),
                start_ms: 120_000,
                depth: 0,
            },
        ],
        ChapterCheck::Strict,
    )
    .unwrap();
    let ends: Vec<(u64, u64, u32)> = tree
        .spans(Some(200_000))
        .iter()
        .map(|s| (s.start_ms, s.end_ms, s.depth))
        .collect();
    assert_eq!(
        ends,
        vec![
            (0, 0, 0),
            (0, 60_000, 1),
            (60_000, 120_000, 1),
            (120_000, 200_000, 0)
        ]
    );
    let last = tree.spans(None);
    assert_eq!(
        last[3].end_ms, 120_000,
        "no runtime: the last ends at its start"
    );
    let short = tree.spans(Some(10));
    assert_eq!(
        short[3].end_ms, 120_000,
        "a runtime before the start is ignored"
    );
    assert!(ChapterList::default().spans(Some(5)).is_empty());
}

#[test]
fn stored_spellings_round_trip() {
    for kind in ChapterSourceKind::ALL {
        assert_eq!(ChapterSourceKind::parse(kind.as_str()), Some(kind));
    }
    for quality in ClaimQuality::ALL {
        assert_eq!(ClaimQuality::parse(quality.as_str()), Some(quality));
    }
}

#[test]
fn the_resolver_follows_pins_edits_then_the_machine_ranking() {
    use ChapterSourceKind as K;
    use ClaimQuality as Q;
    let processed = bare(K::Processed, "", Q::None, 1);
    let provider = bare(K::Provider, "plugin:audnexus", Q::StrongAccurate, 2);
    let store_chapters = bare(K::Listing, "plugin:audible", Q::Chapters, 3);
    let tracks = bare(K::Listing, "plugin:libro", Q::Tracks, 4);
    let parts = bare(K::PartNames, "plugin:libro", Q::None, 5);
    let outside = bare(K::OutsideEdit, "abs", Q::None, 6);
    let person = bare(K::Person, "", Q::None, 7);

    let machine = [
        parts.clone(),
        tracks.clone(),
        store_chapters.clone(),
        provider.clone(),
        processed.clone(),
    ];
    assert_eq!(resolve_chapters(&machine), Some(&processed));
    assert_eq!(resolve_chapters(&machine[..4]), Some(&provider));
    assert_eq!(resolve_chapters(&machine[..3]), Some(&store_chapters));
    assert_eq!(resolve_chapters(&machine[..2]), Some(&tracks));
    assert_eq!(resolve_chapters(&machine[..1]), Some(&parts));

    let mut all = machine.to_vec();
    all.push(outside.clone());
    assert_eq!(resolve_chapters(&all), Some(&outside), "a human override");
    all.push(person.clone());
    assert_eq!(resolve_chapters(&all), Some(&person));

    let mut pinned = provider.clone();
    pinned.pinned_at = Some("2026-11-20T00:00:00Z".into());
    all.push(pinned.clone());
    assert_eq!(resolve_chapters(&all), Some(&pinned));

    // Order never matters.
    let mut reversed = all.clone();
    reversed.reverse();
    assert_eq!(resolve_chapters(&reversed), resolve_chapters(&all));
}

#[test]
fn unfinished_and_empty_machine_lists_never_win() {
    use ChapterSourceKind as K;
    use ClaimQuality as Q;
    let mut unfinished = bare(K::Processed, "", Q::None, 9);
    unfinished.chapter_count = None;
    let mut empty = bare(K::Provider, "plugin:a", Q::StrongAccurate, 8);
    empty.chapter_count = Some(0);
    let tracks = bare(K::Listing, "plugin:b", Q::Tracks, 1);
    let claims = [unfinished, empty, tracks.clone()];
    assert_eq!(resolve_chapters(&claims), Some(&tracks));

    let mut cleared = bare(K::Person, "", Q::None, 10);
    cleared.chapter_count = Some(0);
    let with_clear = [claims[2].clone(), cleared.clone()];
    assert_eq!(
        resolve_chapters(&with_clear),
        Some(&cleared),
        "a person may clear the chapters"
    );
}

/// The store writes, reads and resolves claims; a person's edit wins,
/// removing it falls back, a pin wins over the edit, and each change of
/// the played list publishes one event.
#[tokio::test]
async fn claims_resolve_and_announce_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0001").await;
        assert_eq!(
            store.edition_chapters(&edition).await.unwrap(),
            None,
            "{name}"
        );

        let marks = list("Track", 3);
        let outcome = store
            .record_chapter_claim(&edition, &claim(store_chapters(), &marks))
            .await
            .unwrap();
        assert_eq!(outcome, ChaptersOutcome::Changed, "{name}");
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(resolved.list, marks, "{name}");
        assert_eq!(resolved.source_kind, ChapterSourceKind::Listing, "{name}");
        assert_eq!(resolved.runtime_ms, Some(3_600_000), "{name}");
        assert_eq!(chapter_events(&store).await, 1, "{name}");

        // The same claim again changes nothing.
        let again = store
            .record_chapter_claim(&edition, &claim(store_chapters(), &marks))
            .await
            .unwrap();
        assert_eq!(again, ChaptersOutcome::Unchanged, "{name}");
        assert_eq!(chapter_events(&store).await, 1, "{name}");

        let aligned = list("Aligned", 3);
        store
            .record_chapter_claim(
                &edition,
                &claim(
                    ChapterSource::Processed {
                        input: Some(marks.digest()),
                    },
                    &aligned,
                ),
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .edition_chapters(&edition)
                .await
                .unwrap()
                .unwrap()
                .list,
            aligned,
            "{name}: Bookclerk's aligned chapters outrank the store's"
        );

        let edit = list("Edited", 2);
        store
            .record_chapter_claim(
                &edition,
                &claim(ChapterSource::Person { user_id: None }, &edit),
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .edition_chapters(&edition)
                .await
                .unwrap()
                .unwrap()
                .list,
            edit,
            "{name}"
        );

        store
            .pin_chapter_claim(
                &edition,
                Some((ChapterSourceKind::Listing, "plugin:audible")),
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .edition_chapters(&edition)
                .await
                .unwrap()
                .unwrap()
                .list,
            marks,
            "{name}: a pin wins over the edit"
        );
        assert!(store
            .pin_chapter_claim(&edition, Some((ChapterSourceKind::File, "x")), None)
            .await
            .is_err());

        store.pin_chapter_claim(&edition, None, None).await.unwrap();
        store.remove_chapter_edit(&edition).await.unwrap();
        assert_eq!(
            store
                .edition_chapters(&edition)
                .await
                .unwrap()
                .unwrap()
                .list,
            aligned,
            "{name}: without the edit and the pin, processing wins again"
        );

        let claims = store.chapter_claims(&edition).await.unwrap();
        assert_eq!(claims.len(), 2, "{name}");
        assert!(
            claims[0].revision > claims[1].revision,
            "{name}: newest first"
        );
        assert_eq!(chapter_events(&store).await, 6, "{name}");

        assert!(matches!(
            store
                .record_chapter_claim("missing", &claim(store_chapters(), &marks))
                .await,
            Err(LibraryError::NotFound(_))
        ));
    }
}

/// A list longer than one batch, with titles at the cell limit, is stored
/// over several batches and read back whole under every profile.
#[tokio::test]
async fn a_long_list_is_stored_and_read_in_pages_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0002").await;
        let long = ChapterList::new(
            (0..MAX_CHAPTERS as u64)
                .map(|i| ChapterInput {
                    title: format!("{i:04}{}", "x".repeat(MAX_CHAPTER_TITLE_BYTES - 4)),
                    start_ms: i * 1_000,
                    depth: u32::from(i % 2 == 1),
                })
                .collect(),
            ChapterCheck::Strict,
        )
        .unwrap();
        store
            .record_chapter_claim(&edition, &claim(store_chapters(), &long))
            .await
            .unwrap();
        let read = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(read.list, long, "{name}");

        let cleared = ChapterList::default();
        store
            .record_chapter_claim(
                &edition,
                &claim(ChapterSource::Person { user_id: None }, &cleared),
            )
            .await
            .unwrap();
        let read = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert!(
            read.list.is_empty(),
            "{name}: an Administrator cleared them"
        );
    }
}

#[test]
fn a_copy_is_named_by_its_destination_and_keys_in_any_order() {
    let keys = |k: &[&str]| k.iter().map(|k| (*k).to_string()).collect::<Vec<_>>();
    let id = copy_source_id("local", &keys(&["B/Part 2.mp3", "B/Part 1.mp3"]));
    assert_eq!(
        id,
        copy_source_id("local", &keys(&["B/Part 1.mp3", "B/Part 2.mp3"]))
    );
    assert_ne!(
        id,
        copy_source_id("s3", &keys(&["B/Part 1.mp3", "B/Part 2.mp3"]))
    );
    // The separator keeps a key's text from moving into its neighbour.
    assert_ne!(
        copy_source_id("local", &keys(&["ab", "c"])),
        copy_source_id("local", &keys(&["a", "bc"]))
    );
    assert_eq!(id.len(), "copy-".len() + 32);
    assert!(id.starts_with("copy-"));
}

#[tokio::test]
async fn a_copy_far_from_the_lists_timeline_plays_its_own_chapters_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0003").await;
        let owner = FileOwner::Edition(edition.clone());
        let key = "B/Book.m4b".to_string();
        assert!(store
            .record_edition_file("local", &key, &owner, crate::FileRole::Audio)
            .await
            .unwrap());
        let keys = vec![key.clone()];
        let copy = copy_source_id("local", &keys);

        // No chapters at all: nothing to play.
        assert_eq!(
            store
                .chapters_for_copy(&edition, "local", &keys)
                .await
                .unwrap(),
            None,
            "{name}"
        );

        // The store's list, measured on an hour; the file's own list on 50
        // minutes, which ranks below it.
        let marks = list("Store", 3);
        store
            .record_chapter_claim(&edition, &claim(store_chapters(), &marks))
            .await
            .unwrap();
        let own = list("Own", 2);
        store
            .record_chapter_claim(
                &edition,
                &ChapterClaimWrite {
                    source: ChapterSource::File { copy: copy.clone() },
                    list: own.clone(),
                    runtime_ms: Some(3_000_000),
                    language: ChapterLanguage::Edition,
                },
            )
            .await
            .unwrap();
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(
            resolved.list, marks,
            "{name}: a store's chapters outrank a file's"
        );

        // Not probed yet: the resolved list stands.
        let played = store
            .chapters_for_copy(&edition, "local", &keys)
            .await
            .unwrap();
        assert_eq!(played.map(|p| p.list), Some(marks.clone()), "{name}");

        // Probed within two seconds of the hour: still the resolved list.
        let stream = |ms| {
            [AudioStream {
                duration_ms: Some(ms),
                ..AudioStream::default()
            }]
        };
        let probe = crate::FileProbe {
            content_type: "audio/mp4".into(),
            bitrate_kbps: Some(64),
            lossless: false,
            source_store: None,
        };
        store
            .set_edition_file_probe("local", &key, &owner, &probe, &stream(3_601_500))
            .await
            .unwrap();
        let played = store
            .chapters_for_copy(&edition, "local", &keys)
            .await
            .unwrap();
        assert_eq!(played.map(|p| p.list), Some(marks.clone()), "{name}");

        // Fifty minutes long: the copy plays the chapters in its own file.
        store
            .set_edition_file_probe("local", &key, &owner, &probe, &stream(3_000_000))
            .await
            .unwrap();
        let played = store
            .chapters_for_copy(&edition, "local", &keys)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(played.list, own, "{name}");
        assert_eq!(played.source_kind, ChapterSourceKind::File, "{name}");
        assert_eq!(played.source_id, copy, "{name}");
        assert_eq!(played.runtime_ms, Some(3_000_000), "{name}");

        // Another copy with no chapters of its own keeps the resolved list.
        let other = vec!["B/Other.m4b".to_string()];
        assert!(store
            .record_edition_file("local", &other[0], &owner, crate::FileRole::Audio)
            .await
            .unwrap());
        store
            .set_edition_file_probe("local", &other[0], &owner, &probe, &stream(3_000_000))
            .await
            .unwrap();
        let played = store
            .chapters_for_copy(&edition, "local", &other)
            .await
            .unwrap();
        assert_eq!(played.map(|p| p.list), Some(marks.clone()), "{name}");

        // The chapters an acquire read from the store's delivery, measured
        // on the same fifty minutes, stand in for a copy with none of its
        // own; one measured on another timeline does not.
        let delivered = list("Delivered", 2);
        let delivery = format!("{DELIVERY_SOURCE_PREFIX}{}", "0".repeat(32));
        store
            .record_chapter_claim(
                &edition,
                &ChapterClaimWrite {
                    source: ChapterSource::File {
                        copy: delivery.clone(),
                    },
                    list: delivered.clone(),
                    runtime_ms: Some(3_000_900),
                    language: ChapterLanguage::Edition,
                },
            )
            .await
            .unwrap();
        let played = store
            .chapters_for_copy(&edition, "local", &other)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(played.list, delivered, "{name}");
        assert_eq!(played.source_id, delivery, "{name}");
        store
            .set_edition_file_probe("local", &other[0], &owner, &probe, &stream(2_000_000))
            .await
            .unwrap();
        let played = store
            .chapters_for_copy(&edition, "local", &other)
            .await
            .unwrap();
        assert_eq!(played.map(|p| p.list), Some(marks.clone()), "{name}");
        // A copy with a claim of its own keeps it.
        let played = store
            .chapters_for_copy(&edition, "local", &keys)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(played.list, own, "{name}");

        // Another language's delivered list, though measured on this
        // copy's timeline, never stands in for the edition's own; it is
        // that language's.
        let german = list("Kapitel", 2);
        let german_delivery = format!("{DELIVERY_SOURCE_PREFIX}{}", "1".repeat(32));
        store
            .record_chapter_claim(
                &edition,
                &ChapterClaimWrite {
                    source: ChapterSource::File {
                        copy: german_delivery,
                    },
                    list: german.clone(),
                    runtime_ms: Some(2_000_000),
                    language: ChapterLanguage::Other("de".into()),
                },
            )
            .await
            .unwrap();
        let played = store
            .chapters_for_copy(&edition, "local", &other)
            .await
            .unwrap();
        assert_eq!(played.map(|p| p.list), Some(marks.clone()), "{name}");
        let played = store
            .chapters_for_copy_in(
                &edition,
                "local",
                &other,
                &ChapterLanguage::Other("de".into()),
                Some("de"),
            )
            .await
            .unwrap();
        assert_eq!(played.map(|p| p.list), Some(german), "{name}");
    }
}

#[tokio::test]
async fn an_editions_asins_are_listed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0004").await;
        let asins = store.edition_asins(&edition).await.unwrap();
        assert_eq!(
            asins.first().map(|(asin, _)| asin.as_str()),
            Some("B0CHAP0004"),
            "{name}"
        );
        assert!(
            store.edition_asins("gone").await.unwrap().is_empty(),
            "{name}"
        );
    }
}

/// Each language resolves from its own claims alone: a German stream's
/// own chapters never replace the edition's, the edition's store list
/// never fills the German timeline, and dropping the German claim drops
/// its resolution.
#[tokio::test]
async fn each_language_resolves_its_own_chapters_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAPLANG").await;
        let german = ChapterLanguage::Other("de".into());

        let marks = list("Store", 3);
        store
            .record_chapter_claim(&edition, &claim(store_chapters(), &marks))
            .await
            .unwrap();
        assert_eq!(
            store.edition_chapters_in(&edition, &german).await.unwrap(),
            None,
            "{name}: the store list is the edition's language only"
        );

        let delivery = format!("{DELIVERY_SOURCE_PREFIX}{}", "1".repeat(32));
        let kapitel = list("Kapitel", 4);
        let outcome = store
            .record_chapter_claim(
                &edition,
                &ChapterClaimWrite {
                    source: ChapterSource::File {
                        copy: delivery.clone(),
                    },
                    list: kapitel.clone(),
                    runtime_ms: Some(3_900_000),
                    language: german.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(outcome, ChaptersOutcome::Changed, "{name}");
        let resolved = store
            .edition_chapters_in(&edition, &german)
            .await
            .unwrap()
            .expect("German chapters");
        assert_eq!(resolved.list, kapitel, "{name}");
        assert_eq!(resolved.runtime_ms, Some(3_900_000), "{name}");
        assert_eq!(
            store
                .edition_chapters(&edition)
                .await
                .unwrap()
                .unwrap()
                .list,
            marks,
            "{name}: the edition's own list stands"
        );
        let claims = store.chapter_claims(&edition).await.unwrap();
        assert!(
            claims
                .iter()
                .any(|c| c.language == german && c.source_id == delivery),
            "{name}"
        );

        // The same delivery's file-wide list in the edition's language is
        // a claim of its own beside the German one.
        let file_wide = list("File", 3);
        store
            .record_chapter_claim(
                &edition,
                &ChapterClaimWrite {
                    source: ChapterSource::File {
                        copy: delivery.clone(),
                    },
                    list: file_wide,
                    runtime_ms: Some(3_600_000),
                    language: ChapterLanguage::Edition,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .edition_chapters_in(&edition, &german)
                .await
                .unwrap()
                .unwrap()
                .list,
            kapitel,
            "{name}"
        );

        // With the German claim gone, its resolution goes too.
        store
            .execute_host_batch(batch::request(
                "test-drop-german",
                vec![batch::exec(
                    "DELETE FROM metadata_claims WHERE locale = 'de'",
                    vec![],
                )],
            ))
            .await
            .unwrap();
        store.resolve_edition_chapters(&edition).await.unwrap();
        assert_eq!(
            store.edition_chapters_in(&edition, &german).await.unwrap(),
            None,
            "{name}"
        );
        assert!(
            store.edition_chapters(&edition).await.unwrap().is_some(),
            "{name}"
        );
    }
}

/// A stream's language is the edition's own when it states none, when the
/// edition's is unknown, or when they match once normalized.
#[test]
fn a_streams_chapter_language_is_normalized_against_the_editions() {
    assert_eq!(
        ChapterLanguage::of_stream(Some("deu"), Some("English")),
        ChapterLanguage::Other("de".into())
    );
    assert_eq!(
        ChapterLanguage::of_stream(Some("eng"), Some("en")),
        ChapterLanguage::Edition
    );
    assert_eq!(
        ChapterLanguage::of_stream(None, Some("en")),
        ChapterLanguage::Edition
    );
    assert_eq!(
        ChapterLanguage::of_stream(Some("de"), None),
        ChapterLanguage::Edition
    );
    assert_eq!(ChapterLanguage::Edition.locale(), "");
    assert_eq!(
        ChapterLanguage::from_locale("de"),
        ChapterLanguage::Other("de".into())
    );
    assert_eq!(ChapterLanguage::from_locale(""), ChapterLanguage::Edition);
}

/// How many stored lists and how many chapters there are in all.
async fn stored_lists(store: &LibraryStore) -> (usize, usize) {
    use sea_orm::PaginatorTrait as _;
    let lists = chapter_lists::Entity::find()
        .count(store.db())
        .await
        .unwrap();
    let entries = chapter_list_entries::Entity::find()
        .count(store.db())
        .await
        .unwrap();
    (
        usize::try_from(lists).unwrap(),
        usize::try_from(entries).unwrap(),
    )
}

/// How many unnamed lists one prune step found and deleted.
async fn pruned(store: &LibraryStore, limit: u32) -> (u64, u64) {
    let step = store.prune_chapter_lists(limit).await.unwrap();
    (step.found, step.deleted)
}

/// A list stays while a claim's value, a claim's input or a resolved row
/// names it, and is deleted with its chapters once nothing does.
#[tokio::test]
async fn lists_nothing_names_are_deleted_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let kit = memory(profile).await;
        let store = kit.store();
        let edition = edition(store, "B0CHAP0010").await;
        let first = list("First", 3);
        let second = list("Second", 4);
        let aligned = list("Aligned", 5);
        for (source, list) in [
            (store_chapters(), &first),
            (
                ChapterSource::Processed {
                    input: Some(first.digest()),
                },
                &aligned,
            ),
            // Replaces the store's first list, which the processed claim
            // still names as its input.
            (store_chapters(), &second),
        ] {
            store
                .record_chapter_claim(&edition, &claim(source, list))
                .await
                .unwrap();
        }
        assert_eq!(pruned(store, 16).await, (0, 0), "{name}");
        assert_eq!(stored_lists(store).await, (3, 12), "{name}");

        // An edit that is removed again leaves its list behind, and
        // aligning to the second list drops the last name of the first.
        let edit = list("Edited", 2);
        store
            .record_chapter_claim(
                &edition,
                &claim(ChapterSource::Person { user_id: None }, &edit),
            )
            .await
            .unwrap();
        store.remove_chapter_edit(&edition).await.unwrap();
        store
            .record_chapter_claim(
                &edition,
                &claim(
                    ChapterSource::Processed {
                        input: Some(second.digest()),
                    },
                    &aligned,
                ),
            )
            .await
            .unwrap();
        assert_eq!(pruned(store, 1).await, (1, 1), "{name}");
        assert_eq!(pruned(store, 16).await, (1, 1), "{name}");
        assert_eq!(pruned(store, 16).await, (0, 0), "{name}");
        assert_eq!(stored_lists(store).await, (2, 9), "{name}");
        assert!(
            store.chapter_list(&first.digest()).await.unwrap().is_none(),
            "{name}"
        );
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(resolved.list, aligned, "{name}");

        // A list deleted earlier is stored whole again when it is claimed.
        store
            .record_chapter_claim(
                &edition,
                &claim(ChapterSource::Person { user_id: None }, &edit),
            )
            .await
            .unwrap();
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(resolved.list, edit, "{name}");

        // The batch checks again: a list named since it was picked stays,
        // and is not counted as deleted.
        let deleted = store
            .delete_unnamed_chapter_lists(&[edit.digest().to_string()])
            .await
            .unwrap();
        assert_eq!(deleted, 0, "{name}");
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(resolved.list, edit, "{name}");
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

/// Entries of a write that never finished stay for the write that
/// completes them.
#[tokio::test]
async fn an_unfinished_list_is_left_alone_and_completed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0011").await;
        let marks = list("Track", 3);
        chapter_list_entries::Entity::insert(chapter_list_entries::ActiveModel {
            digest: sea_orm::ActiveValue::Set(marks.digest().to_string()),
            position: sea_orm::ActiveValue::Set(0),
            start_ms: sea_orm::ActiveValue::Set(0),
            depth: sea_orm::ActiveValue::Set(0),
            title: sea_orm::ActiveValue::Set("Track 1".into()),
        })
        .exec_without_returning(store.db())
        .await
        .unwrap();
        assert_eq!(pruned(&store, 16).await, (0, 0), "{name}");
        // Nor does a prune that picked the list before another one deleted
        // it touch what a writer has stored of it since.
        store
            .delete_unnamed_chapter_lists(&[marks.digest().to_string()])
            .await
            .unwrap();
        assert_eq!(stored_lists(&store).await, (0, 1), "{name}");
        store
            .record_chapter_claim(&edition, &claim(store_chapters(), &marks))
            .await
            .unwrap();
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(resolved.list, marks, "{name}");
    }
}

/// A claim that starts naming a list as its input while a prune is between
/// deleting its chapters and its row does not keep an empty list, which a
/// later claim would take for a whole one.
#[tokio::test]
async fn an_input_named_during_a_prune_keeps_no_empty_list_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0014").await;
        let marks = list("Track", 3);
        let aligned = list("Aligned", 2);
        let processed = ChapterSource::Processed {
            input: Some(marks.digest()),
        };
        for (source, list) in [
            (store_chapters(), &marks),
            (processed, &aligned),
            (store_chapters(), &aligned),
        ] {
            store
                .record_chapter_claim(&edition, &claim(source, list))
                .await
                .unwrap();
        }
        // What the prune's last statement finds after such a claim.
        chapter_list_entries::Entity::delete_many()
            .filter(chapter_list_entries::Column::Digest.eq(marks.digest().as_str()))
            .exec(store.db())
            .await
            .unwrap();
        store
            .delete_unnamed_chapter_lists(&[marks.digest().to_string()])
            .await
            .unwrap();
        assert_eq!(stored_lists(&store).await, (1, 2), "{name}");
        store
            .record_chapter_claim(
                &edition,
                &claim(ChapterSource::Person { user_id: None }, &marks),
            )
            .await
            .unwrap();
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(resolved.list, marks, "{name}");
    }
}

/// A resolution whose winner's list is gone writes nothing, even when a new
/// claim has reached the revision it read.
#[tokio::test]
async fn a_late_resolution_does_not_name_a_deleted_list_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0015").await;
        let person = || ChapterSource::Person { user_id: None };
        let edit = list("Edited", 2);
        store
            .record_chapter_claim(&edition, &claim(person(), &edit))
            .await
            .unwrap();
        // Read now, written after the edit and its list are gone.
        let stale = store.chapter_claims(&edition).await.unwrap();
        store.remove_chapter_edit(&edition).await.unwrap();
        assert_eq!(pruned(&store, 16).await, (1, 1), "{name}");
        let marks = list("Track", 3);
        store
            .record_chapter_claim(&edition, &claim(store_chapters(), &marks))
            .await
            .unwrap();
        let now = store.chapter_claims(&edition).await.unwrap();
        assert_eq!(now[0].revision, stale[0].revision, "{name}: count restarts");
        let events = chapter_events(&store).await;
        let applied = store
            .write_resolution(&edition, "", &stale, None, stale[0].revision)
            .await
            .unwrap();
        assert_eq!(applied, None, "{name}");
        assert_eq!(chapter_events(&store).await, events, "{name}");
        let resolved = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(resolved.list, marks, "{name}");
    }
}

/// Claims that keep dropping and taking up the same two lists, as their
/// value and as their input, while a prune runs all the time: after every
/// write the edition's list reads back whole.
async fn claims_race_a_prune(store: &LibraryStore, rounds: usize) {
    let edition = edition(store, "B0CHAP0012").await;
    let lists = [list("One", 6), list("Two", 7)];
    let writing = std::sync::atomic::AtomicBool::new(true);
    let write = async {
        for round in 0..rounds {
            let list = &lists[round % 2];
            // The first claim leaves the other list unnamed, the second
            // names it again as its input.
            for input in [None, Some(lists[(round + 1) % 2].digest())] {
                let source = ChapterSource::Processed { input };
                store
                    .record_chapter_claim(&edition, &claim(source, list))
                    .await
                    .unwrap();
                let read = store.edition_chapters(&edition).await.unwrap().unwrap();
                assert_eq!(&read.list, list, "round {round}");
            }
        }
        let last = &lists[(rounds + 1) % 2];
        store
            .record_chapter_claim(
                &edition,
                &claim(ChapterSource::Processed { input: None }, last),
            )
            .await
            .unwrap();
        writing.store(false, std::sync::atomic::Ordering::Relaxed);
    };
    let prune = async {
        while writing.load(std::sync::atomic::Ordering::Relaxed) {
            store.prune_chapter_lists(16).await.unwrap();
            tokio::task::yield_now().await;
        }
    };
    tokio::join!(write, prune);
    store.prune_chapter_lists(16).await.unwrap();
    assert_eq!(stored_lists(store).await.0, 1, "only the played list stays");
}

#[tokio::test]
async fn a_claim_racing_a_prune_keeps_its_list_whole_under_every_profile() {
    for profile in Profile::ALL {
        let store = memory(profile).await.into_store();
        claims_race_a_prune(&store, 20).await;
    }
}

/// The same race on PostgreSQL, where the two batches really overlap and
/// only the `chapter_lists` row lock orders them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_claim_racing_a_prune_keeps_its_list_whole() {
    let store = crate::store::tests::postgres_test_store().await;
    claims_race_a_prune(&store, 200).await;
}

/// A resolved list whose rows are gone for good is reported, not read as an
/// edition without chapters.
#[tokio::test]
async fn a_resolved_list_that_is_missing_is_an_error_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let edition = edition(&store, "B0CHAP0013").await;
        let marks = list("Track", 3);
        store
            .record_chapter_claim(&edition, &claim(store_chapters(), &marks))
            .await
            .unwrap();
        chapter_list_entries::Entity::delete_many()
            .exec(store.db())
            .await
            .unwrap();
        let damaged = store.edition_chapters(&edition).await.unwrap_err();
        assert!(
            damaged.to_string().contains("is damaged"),
            "{name}: {damaged}"
        );
        chapter_lists::Entity::delete_many()
            .exec(store.db())
            .await
            .unwrap();
        let missing = store.edition_chapters(&edition).await.unwrap_err();
        assert!(
            missing.to_string().contains("is missing"),
            "{name}: {missing}"
        );
    }
}
