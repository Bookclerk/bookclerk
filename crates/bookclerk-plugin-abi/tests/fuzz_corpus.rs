//! Replays the checked-in `abi_decode`, `abi_roundtrip`, `download_sink_key`, `db_stream`, `scan_page`, `quality_offers`, `entity_listing`, `feed_reply`, `listening_history_reply`, `metadata_editions_reply`, `metadata_passages_reply`, `plain_fetch`, `fetch_format`, `fetch_resume`, `metadata_file_record`, `notifier_reply`, `notify_address_body`, `notify_raise`, `ai_run_reply`, `ai_run`, `event_read`, `socket_request`, `webhook_message`, `storage_reply`, `origin_request`, `sign_in_answer`, `provision_reply`, `observability_reply`, `observability_query_reply`, `observability_hot_rows`, `episode_page` and `personal_state_reply` fuzz corpora in PR CI
//! (no libFuzzer required), so an input that once crashed a decoder stays
//! fixed (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

/// Regular files directly under `fuzz/corpus/<target>/`, canonicalized and
/// confined to that directory.
// Test helper: a missing corpus is a failed test, not a handled error.
#[allow(clippy::expect_used)]
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus for {target}");
    files
}

/// Hand-written decoders `abi_decode` puts ahead of the generated table;
/// matches `HAND_WRITTEN` in `fuzz/fuzz_targets/abi_decode.rs`.
const ABI_DECODE_HAND_WRITTEN: u16 = 6;

/// Hand-written decoders `abi_decode` appends after the generated table;
/// matches `TRAILING` in `fuzz/fuzz_targets/abi_decode.rs`.
const ABI_DECODE_TRAILING: u16 = 5;

#[path = "../../../fuzz/oracles/abi_decode_selector.rs"]
mod abi_decode_selector;

/// An `abi_decode` or `abi_roundtrip` seed: the selector as `abi_decode_selector::split` reads
/// it, then the message.
// Test code: a selector no input can carry is the test failing.
#[allow(clippy::expect_used)]
fn abi_decode_seed(selector: u16, message: &[u8]) -> Vec<u8> {
    let extended = u16::from(abi_decode_selector::EXTENDED);
    let mut seed = match selector.checked_sub(extended) {
        Some(more) => vec![
            abi_decode_selector::EXTENDED,
            u8::try_from(more).expect("selector fits two bytes"),
        ],
        None => vec![u8::try_from(selector).expect("selector fits one byte")],
    };
    seed.extend_from_slice(message);
    seed
}

/// Every selector `abi_decode` uses survives the seed encoding, and an input
/// that ends inside its selector is refused.
#[test]
fn abi_decode_selectors_round_trip() {
    let decoders =
        ABI_DECODE_HAND_WRITTEN + bookclerk_plugin_abi::READ_ANY_COUNT + ABI_DECODE_TRAILING;
    for selector in 0..decoders {
        assert_eq!(
            abi_decode_selector::split(&abi_decode_seed(selector, b"message")),
            Some((selector, b"message".as_slice()))
        );
    }
    assert_eq!(abi_decode_selector::split(&[]), None);
    assert_eq!(
        abi_decode_selector::split(&[abi_decode_selector::EXTENDED]),
        None
    );
}

#[path = "../../../fuzz/oracles/commit_reply.rs"]
mod commit_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/abi_decode.rs`: the first byte or two select
/// the decoder, the rest is the message.
#[test]
fn fuzz_corpus_abi_decode_does_not_panic() {
    const HAND_WRITTEN: u16 = ABI_DECODE_HAND_WRITTEN;
    for path in corpus_files("abi_decode") {
        let data = std::fs::read(&path).expect("read");
        let Some((selector, bytes)) = abi_decode_selector::split(&data) else {
            continue;
        };
        let total = HAND_WRITTEN + bookclerk_plugin_abi::READ_ANY_COUNT;
        match selector % (total + ABI_DECODE_TRAILING) {
            0 => {
                let _ = bookclerk_plugin_abi::decode_execute_request_bytes(bytes);
            }
            1 => {
                let _ = bookclerk_plugin_abi::decode_execute_result_reply_bytes(bytes);
            }
            2 => {
                let _ = bookclerk_plugin_abi::decode_db_value_bytes(bytes);
            }
            3 => {
                let _ = bookclerk_plugin_abi::decode_db_capabilities_reply_bytes(bytes);
            }
            4 => {
                let _ = bookclerk_plugin_abi::decode_empty_reply_bytes(bytes);
            }
            5 => {
                if let Ok(err) = bookclerk_plugin_abi::decode_plugin_error_bytes(bytes) {
                    if let Some(details) = &err.details {
                        let text = serde_json::Value::Object(details.clone()).to_string();
                        assert_eq!(
                            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(
                                &text
                            )
                            .ok()
                            .as_ref(),
                            Some(details),
                            "{}: kept details must round-trip",
                            path.display()
                        );
                    }
                }
            }
            trailing if trailing == total => {
                if let Ok(handle) = bookclerk_plugin_abi::decode_unit_handle_reply_bytes(bytes) {
                    assert!(!handle.id.is_empty(), "{}: empty handle id", path.display());
                }
            }
            trailing if trailing == total + 1 => {
                let _ = bookclerk_plugin_abi::decode_staged_commit_reply_bytes(bytes);
            }
            trailing if trailing == total + 2 => {
                if let Ok(id) = bookclerk_plugin_abi::decode_subscription_reply_bytes(bytes) {
                    let again =
                        bookclerk_plugin_abi::encoded_subscription_reply_bytes(Ok(id.clone()))
                            .expect("re-encode");
                    assert_eq!(
                        bookclerk_plugin_abi::decode_subscription_reply_bytes(&again).ok(),
                        Some(id),
                        "{}: a subscription reply must round-trip",
                        path.display()
                    );
                }
            }
            trailing if trailing == total + 3 => {
                if let Ok(heard) = bookclerk_plugin_abi::decode_notifications_reply_bytes(bytes) {
                    let again =
                        bookclerk_plugin_abi::encoded_notifications_reply_bytes(Ok(heard.clone()))
                            .expect("re-encode");
                    assert_eq!(
                        bookclerk_plugin_abi::decode_notifications_reply_bytes(&again).ok(),
                        Some(heard.clone()),
                        "{}: a notifications reply must round-trip",
                        path.display()
                    );
                    check_admission(&heard, &path);
                }
            }
            trailing if trailing > total + 3 => commit_reply_oracle::check(bytes),
            generated => {
                let _ = bookclerk_plugin_abi::read_any_message(generated - HAND_WRITTEN, bytes);
            }
        }
    }
}

/// The `abi_decode` admission oracle: the host admits a notifications
/// answer exactly when every channel is one of the commit topics and none
/// repeats, and admitting changes nothing.
// Test helper: the fixed topic names always parse.
#[allow(clippy::expect_used)]
fn check_admission(heard: &bookclerk_plugin_abi::DbNotifications, path: &Path) {
    const SUBSCRIBED: [&str; 5] = ["jobs", "events", "deliveries", "control", "links"];
    let subscribed: Vec<_> = SUBSCRIBED
        .iter()
        .map(|name| bookclerk_plugin_abi::SubscriptionChannel::parse(name).expect("valid name"))
        .collect();
    let names: Vec<&str> = heard.channels.iter().map(|c| c.as_str()).collect();
    let mut seen = std::collections::HashSet::new();
    let expected = names
        .iter()
        .all(|name| SUBSCRIBED.contains(name) && seen.insert(*name));
    let admitted = heard.clone().admit(&subscribed);
    assert_eq!(
        admitted.is_ok(),
        expected,
        "{}: admission disagrees with the oracle for {names:?}",
        path.display()
    );
    if let Ok(admitted) = admitted {
        assert_eq!(
            &admitted,
            heard,
            "{}: admitting changes nothing",
            path.display()
        );
    }
}

/// Writes (with `UPDATE_FUZZ_SEEDS`) or checks the `abi_decode` seeds in
/// `seeds`: each file holds its two selector bytes, then the message.
// Test helper: an unreadable seed is a failed test, not a handled error.
#[allow(clippy::expect_used)]
fn check_abi_decode_seeds(seeds: &[(&str, u16, &Vec<u8>)]) {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/abi_decode");
    for (name, selector, bytes) in seeds {
        let path = corpus.join(name);
        let seed = abi_decode_seed(*selector, bytes);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// Seeds for the subscription replies `abi_decode` appends after the
/// unit-handle replies, and the decode invariants they pin.
#[test]
fn subscription_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        decode_notifications_reply_bytes, decode_subscription_reply_bytes,
        encoded_notifications_reply_bytes, encoded_subscription_reply_bytes, DbNotifications,
        DbSubscriptionId, PluginError, PluginErrorCode, SubscriptionChannel,
    };
    let id = DbSubscriptionId("7d1e2f-subscription".into());
    let subscribed = encoded_subscription_reply_bytes(Ok(id.clone())).expect("encode");
    let subscribe_empty =
        encoded_subscription_reply_bytes(Ok(DbSubscriptionId(String::new()))).expect("encode");
    let subscribe_err =
        encoded_subscription_reply_bytes(Err(PluginError::unsupported("no subscriptions")))
            .expect("encode");
    let heard = DbNotifications {
        channels: vec![
            SubscriptionChannel::parse("jobs").expect("valid"),
            SubscriptionChannel::parse("events").expect("valid"),
        ],
        resynced: false,
    };
    let heard_ok = encoded_notifications_reply_bytes(Ok(heard.clone())).expect("encode");
    let resynced = DbNotifications {
        channels: Vec::new(),
        resynced: true,
    };
    let resynced_ok = encoded_notifications_reply_bytes(Ok(resynced.clone())).expect("encode");
    let heard_err =
        encoded_notifications_reply_bytes(Err(PluginError::unavailable("listener lost")))
            .expect("encode");
    let channels = |names: &[&str]| DbNotifications {
        channels: names
            .iter()
            .map(|name| SubscriptionChannel::parse(name).expect("valid"))
            .collect(),
        resynced: false,
    };
    let repeated = channels(&["jobs", "jobs"]);
    let heard_repeat = encoded_notifications_reply_bytes(Ok(repeated.clone())).expect("encode");
    let stray = channels(&["stray"]);
    let heard_stray = encoded_notifications_reply_bytes(Ok(stray.clone())).expect("encode");

    assert_eq!(
        decode_subscription_reply_bytes(&subscribed).expect("ok"),
        id
    );
    assert!(
        decode_subscription_reply_bytes(&subscribe_empty).is_err(),
        "an empty subscription id is refused"
    );
    assert_eq!(
        decode_subscription_reply_bytes(&subscribe_err)
            .expect_err("err member")
            .code,
        PluginErrorCode::Unsupported
    );
    assert_eq!(
        decode_notifications_reply_bytes(&heard_ok).expect("ok"),
        heard
    );
    assert_eq!(
        decode_notifications_reply_bytes(&resynced_ok).expect("ok"),
        resynced
    );
    assert_eq!(
        decode_notifications_reply_bytes(&heard_err)
            .expect_err("err member")
            .code,
        PluginErrorCode::Unavailable
    );

    let total = ABI_DECODE_HAND_WRITTEN + bookclerk_plugin_abi::READ_ANY_COUNT;
    check_abi_decode_seeds(&[
        ("subscription_reply_ok.bin", total + 2, &subscribed),
        (
            "subscription_reply_empty_id.bin",
            total + 2,
            &subscribe_empty,
        ),
        ("subscription_reply_err.bin", total + 2, &subscribe_err),
        ("notifications_reply_ok.bin", total + 3, &heard_ok),
        ("notifications_reply_resynced.bin", total + 3, &resynced_ok),
        ("notifications_reply_err.bin", total + 3, &heard_err),
        ("notifications_reply_repeat.bin", total + 3, &heard_repeat),
        ("notifications_reply_stray.bin", total + 3, &heard_stray),
    ]);
    // Both decode (the codec checks only bounds and names); the host's
    // admission refuses them.
    for (bytes, heard) in [(&heard_repeat, repeated), (&heard_stray, stray)] {
        assert_eq!(decode_notifications_reply_bytes(bytes).expect("ok"), heard);
        check_admission(&heard, Path::new("seed"));
    }
}

/// Seeds for the unit-handle replies `abi_decode` appends after the
/// generated table, and the decode invariants they pin.
#[test]
fn unit_handle_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        decode_staged_commit_reply_bytes, decode_unit_handle_reply_bytes,
        encoded_staged_commit_reply_bytes, encoded_unit_handle_reply_bytes, DbUnitHandle,
        PluginError, PluginErrorCode, StagedUnitCommit,
    };
    let handle = DbUnitHandle {
        id: "3f0c5e1a-handle".into(),
        replaces_in_place: true,
    };
    let handle_ok = encoded_unit_handle_reply_bytes(Ok(handle.clone())).expect("encode");
    let handle_empty =
        encoded_unit_handle_reply_bytes(Ok(DbUnitHandle::default())).expect("encode");
    let handle_err = encoded_unit_handle_reply_bytes(Err(PluginError::unsupported("no read view")))
        .expect("encode");
    let commit = StagedUnitCommit {
        unit_ref: "library.db".into(),
    };
    let commit_ok = encoded_staged_commit_reply_bytes(Ok(commit.clone())).expect("encode");
    let commit_err =
        encoded_staged_commit_reply_bytes(Err(PluginError::unavailable("swap failed")))
            .expect("encode");

    assert_eq!(
        decode_unit_handle_reply_bytes(&handle_ok).expect("ok"),
        handle
    );
    assert!(
        decode_unit_handle_reply_bytes(&handle_empty).is_err(),
        "an empty handle id is refused"
    );
    assert_eq!(
        decode_unit_handle_reply_bytes(&handle_err)
            .expect_err("err member")
            .code,
        PluginErrorCode::Unsupported
    );
    assert_eq!(
        decode_staged_commit_reply_bytes(&commit_ok).expect("ok"),
        commit
    );
    assert_eq!(
        decode_staged_commit_reply_bytes(&commit_err)
            .expect_err("err member")
            .code,
        PluginErrorCode::Unavailable
    );

    let total = ABI_DECODE_HAND_WRITTEN + bookclerk_plugin_abi::READ_ANY_COUNT;
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/abi_decode");
    for (name, selector, bytes) in [
        ("unit_handle_reply_ok.bin", total, &handle_ok),
        ("unit_handle_reply_empty_id.bin", total, &handle_empty),
        ("unit_handle_reply_err.bin", total, &handle_err),
        ("staged_commit_reply_ok.bin", total + 1, &commit_ok),
        ("staged_commit_reply_err.bin", total + 1, &commit_err),
    ] {
        let path = corpus.join(name);
        let seed = abi_decode_seed(selector, bytes);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// An empty root struct decodes through every generated codec: the
/// selectors the fuzz target can reach are all live.
#[test]
fn read_any_message_covers_every_selector() {
    let empty_root: Vec<u8> = [0u8, 0, 0, 0, 1, 0, 0, 0]
        .iter()
        .chain([0u8; 8].iter())
        .copied()
        .collect();
    for selector in 0..bookclerk_plugin_abi::READ_ANY_COUNT {
        // Empty unions report "unset", which is an error, not a panic; only a
        // selector with no dispatch arm is a failure here.
        if let Err(err) = bookclerk_plugin_abi::read_any_message(selector, &empty_root) {
            assert!(
                !err.to_string().contains("unknown read_any selector"),
                "selector {selector} has no dispatch arm: {err}"
            );
        }
    }
    assert!(bookclerk_plugin_abi::read_any_message(
        bookclerk_plugin_abi::READ_ANY_COUNT,
        &empty_root
    )
    .is_err());
}

/// Mirrors `fuzz/fuzz_targets/abi_roundtrip.rs`: a value any generated codec
/// decodes must survive `write_*` then `read_*` unchanged.
#[test]
fn fuzz_corpus_abi_roundtrip_is_identity() {
    use bookclerk_plugin_abi::{roundtrip_any_message, RoundTripFailure, READ_ANY_COUNT};

    let mut decoded = 0;
    for path in corpus_files("abi_roundtrip") {
        let data = std::fs::read(&path).expect("read");
        let Some((selector, bytes)) = abi_decode_selector::split(&data) else {
            continue;
        };
        match roundtrip_any_message(selector % READ_ANY_COUNT, bytes) {
            Ok(()) => decoded += 1,
            Err(RoundTripFailure::Rejected(_)) => {}
            Err(RoundTripFailure::Codec(why)) => {
                panic!("{}: selector {selector}: {why}", path.display())
            }
        }
    }
    assert!(decoded > 0, "no abi_roundtrip seed decoded");
}

/// `read_any_message` selectors of the structured book records, whose seeds
/// live in `fuzz/corpus/{abi_decode,abi_roundtrip}/structured_*.bin`.
const SCAN_PAGE_SELECTOR: u16 = 42;
/// See [`SCAN_PAGE_SELECTOR`].
const CATALOG_HITS_SELECTOR: u16 = 57;
/// See [`SCAN_PAGE_SELECTOR`].
const METADATA_RECORDS_SELECTOR: u16 = 124;
/// See [`SCAN_PAGE_SELECTOR`].
const METADATA_CHAPTERS_SELECTOR: u16 = 127;
/// See [`SCAN_PAGE_SELECTOR`].
const COVER_FETCH_PARAMS_SELECTOR: u16 = 143;
/// See [`SCAN_PAGE_SELECTOR`].
const COVER_IMAGES_SELECTOR: u16 = 146;

/// A scan page with every structured book record and paging field filled.
fn structured_scan_page() -> bookclerk_plugin_abi::ScanPage {
    use bookclerk_plugin_abi::{
        Abridgement, Credit, CreditLevel, CreditRole, ExpressionKind, GenreLabel, GenreLabelPiece,
        Identifier, IdentifierScheme, MediaKind, ScanBook, ScanPage, SeriesEntry, WorkKind,
    };
    ScanPage {
        removed: vec!["B0GONE".into()],
        next_cursor: "page=2".into(),
        sync_token: "purchased_after=2026-01-01".into(),
        complete: false,
        store_pages: 1,
        refreshed_credentials: None,
        books: vec![ScanBook {
            account_id: "acct".into(),
            product_id: "B0EPISODE".into(),
            title: "Trailer".into(),
            marketplace: Some("us".into()),
            work_kind: WorkKind::Podcast,
            expression_kind: ExpressionKind::OriginalAudio,
            media_kind: MediaKind::Audio,
            identifiers: vec![Identifier {
                scheme: IdentifierScheme::Asin,
                value: "B0EPISODE".into(),
                marketplace: Some("us".into()),
            }],
            credits: vec![
                Credit {
                    name: "Host One".into(),
                    role: CreditRole::Host,
                    level: CreditLevel::RoleDefault,
                    store_contributor_id: None,
                },
                Credit {
                    name: "Guest Two".into(),
                    role: CreditRole::Cast,
                    level: CreditLevel::Edition,
                    store_contributor_id: None,
                },
            ],
            series_entries: vec![SeriesEntry {
                name: "Season 1".into(),
                position: Some("1".into()),
                store_series_id: Some("B0SEASON".into()),
            }],
            parent_product_id: Some("B0SHOW".into()),
            description: Some("<p>The show's first trailer.</p>".into()),
            cover_url: Some("https://covers.example/trailer.jpg".into()),
            entitlement: bookclerk_plugin_abi::ScanEntitlement::Membership,
            access: bookclerk_plugin_abi::HoldingAccess::Ended,
            genres: vec![
                GenreLabel {
                    path: vec![
                        GenreLabelPiece {
                            name: "Comedy & Humor".into(),
                            source_id: Some("18571910011".into()),
                        },
                        GenreLabelPiece {
                            name: "Performing Arts".into(),
                            source_id: None,
                        },
                    ],
                },
                GenreLabel {
                    path: vec![GenreLabelPiece {
                        name: "FIC009000".into(),
                        source_id: Some("FIC009000".into()),
                    }],
                },
            ],
            language: Some("en".into()),
            abridgement: Abridgement::Unabridged,
            published_at: Some("2026-01-01T00:00:00Z".into()),
            ..ScanBook::default()
        }],
    }
}

/// A catalog hit list with the structured records of a print edition.
fn structured_catalog_hits() -> bookclerk_plugin_abi::CatalogHits {
    use bookclerk_plugin_abi::{
        CatalogHit, CatalogHits, Credit, CreditRole, CreditSale, ExpressionKind, Identifier,
        IdentifierScheme, MediaKind, WorkKind,
    };
    CatalogHits {
        hits: vec![CatalogHit {
            product_id: "9780000000001".into(),
            title: "A Novel".into(),
            origin: "search".into(),
            work_kind: WorkKind::Book,
            expression_kind: ExpressionKind::Text,
            media_kind: MediaKind::Print,
            identifiers: vec![
                Identifier {
                    scheme: IdentifierScheme::Isbn,
                    value: "9780000000001".into(),
                    marketplace: None,
                },
                Identifier {
                    scheme: IdentifierScheme::OpenLibraryWork,
                    value: "OL1W".into(),
                    marketplace: None,
                },
            ],
            credits: vec![Credit {
                name: "Martin Luther King, Jr.".into(),
                role: CreditRole::Author,
                ..Credit::default()
            }],
            rank_hint: Some(21),
            price_cents: Some(499),
            currency: Some("USD".into()),
            regular_price_cents: Some(1_999),
            regular_price_label: Some("$19.99".into()),
            sale_ends_at: Some("2027-01-03T23:59:59Z".into()),
            credit_price: Some(1),
            credit_sale: Some(CreditSale::Accepted),
            member_price_cents: Some(349),
            member_price_label: Some("$3.49".into()),
            ..CatalogHit::default()
        }],
    }
}

/// Metadata provider records for an audiobook edition and its print edition.
fn structured_metadata_records() -> bookclerk_plugin_abi::MetadataRecords {
    use bookclerk_plugin_abi::{
        Abridgement, Credit, CreditLevel, CreditRole, ExpressionKind, GenreLabel, GenreLabelPiece,
        Identifier, IdentifierScheme, MediaKind, MetadataRecord, MetadataRecords, SeriesEntry,
    };
    MetadataRecords {
        records: vec![
            MetadataRecord {
                title: "Dune".into(),
                cover_url: Some("https://covers.openlibrary.org/b/id/1-L.jpg".into()),
                length_minutes: Some(1263),
                language: Some("en".into()),
                abridgement: Abridgement::Unabridged,
                identifiers: vec![Identifier {
                    scheme: IdentifierScheme::Asin,
                    value: "B002V1OF70".into(),
                    marketplace: Some("us".into()),
                }],
                credits: vec![
                    Credit {
                        name: "Frank Herbert".into(),
                        role: CreditRole::Author,
                        level: CreditLevel::RoleDefault,
                        store_contributor_id: None,
                    },
                    Credit {
                        name: "Scott Brick".into(),
                        role: CreditRole::Narrator,
                        level: CreditLevel::Expression,
                        store_contributor_id: None,
                    },
                ],
                series_entries: vec![SeriesEntry {
                    name: "Dune".into(),
                    position: Some("1".into()),
                    store_series_id: None,
                }],
                rating_overall: Some(4.5),
                rating_count: Some(1200),
                genres: vec![GenreLabel {
                    path: vec![GenreLabelPiece {
                        name: "Science fiction".into(),
                        source_id: None,
                    }],
                }],
                ..MetadataRecord::default()
            },
            MetadataRecord {
                title: "Dune".into(),
                expression_kind: ExpressionKind::Text,
                media_kind: MediaKind::Print,
                identifiers: vec![
                    Identifier {
                        scheme: IdentifierScheme::Isbn,
                        value: "9780441172719".into(),
                        marketplace: None,
                    },
                    Identifier {
                        scheme: IdentifierScheme::OpenLibraryWork,
                        value: "OL893415W".into(),
                        marketplace: None,
                    },
                ],
                ..MetadataRecord::default()
            },
        ],
    }
}

/// A nested chapter layout with brand intro and outro lengths.
fn structured_metadata_chapters() -> bookclerk_plugin_abi::MetadataChapters {
    use bookclerk_plugin_abi::{MetadataChapter, MetadataChapters};
    MetadataChapters {
        found: true,
        chapters: vec![
            MetadataChapter {
                title: "Book One".into(),
                start_ms: 0,
                length_ms: None,
                depth: 0,
            },
            MetadataChapter {
                title: "Chapter 1".into(),
                start_ms: 2_000,
                length_ms: Some(60_000),
                depth: 1,
            },
        ],
        brand_intro_ms: Some(2_000),
        brand_outro_ms: Some(5_000),
        runtime_ms: Some(75_780_000),
        accurate: true,
    }
}

/// A cover request for two URLs, the first conditional on a cached copy.
fn structured_cover_fetch_params() -> bookclerk_plugin_abi::MediaDownloadParams {
    bookclerk_plugin_abi::MediaDownloadParams {
        urls: vec![
            "https://covers.openlibrary.org/b/id/8231856-L.jpg".into(),
            "https://m.media-amazon.com/images/I/51x.jpg".into(),
        ],
        max_bytes: 10_485_760,
        conditions: vec![bookclerk_plugin_abi::DownloadCondition {
            if_none_match: Some("\"5f2b\"".into()),
            if_modified_since: Some("Wed, 21 Oct 2026 07:28:00 GMT".into()),
        }],
        media: bookclerk_plugin_abi::RemoteMedia::Image,
        range_start: 2_815_640,
        range_length: 97_336,
    }
}

/// One stored, one failed and one unchanged cover answer.
fn structured_cover_images() -> bookclerk_plugin_abi::DownloadResults {
    use bookclerk_plugin_abi::{DownloadResult, DownloadResults};
    DownloadResults {
        downloads: vec![
            DownloadResult {
                url: "https://covers.openlibrary.org/b/id/8231856-L.jpg".into(),
                stored: true,
                content_type: Some("image/jpeg".into()),
                etag: Some("\"5f2c\"".into()),
                cache_control: Some("public, max-age=86400".into()),
                date: Some("Thu, 05 Nov 2026 22:00:00 GMT".into()),
                ..DownloadResult::default()
            },
            DownloadResult {
                url: "https://m.media-amazon.com/images/I/51x.jpg".into(),
                error: Some("HTTP 404".into()),
                status: Some(404),
                ..DownloadResult::default()
            },
            DownloadResult {
                url: "https://www.gravatar.com/avatar/00?d=404&s=128".into(),
                not_modified: true,
                etag: Some("W/\"a1\"".into()),
                last_modified: Some("Wed, 21 Oct 2026 07:28:00 GMT".into()),
                expires: Some("Thu, 05 Nov 2026 22:05:00 GMT".into()),
                age: Some("12".into()),
                ..DownloadResult::default()
            },
        ],
    }
}

/// Unpacked single-segment message bytes for one root struct.
// Test helper: a failed encode is the test failing.
#[allow(clippy::expect_used)]
fn message_bytes<F>(build: F) -> Vec<u8>
where
    F: FnOnce(&mut capnp::message::Builder<capnp::message::HeapAllocator>),
{
    let mut message = capnp::message::Builder::new_default();
    build(&mut message);
    let mut bytes = Vec::new();
    capnp::serialize::write_message(&mut bytes, &message).expect("serialize");
    bytes
}

/// The committed structured seeds decode to the records above and survive
/// the round trip; `UPDATE_FUZZ_SEEDS=1` rewrites them.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn structured_book_record_seeds_are_current() {
    use bookclerk_plugin_abi::{
        plugin_capnp, write_catalog_hits, write_download_results, write_media_download_params,
        write_metadata_chapters, write_metadata_records, write_scan_page,
    };

    let scan = message_bytes(|m| {
        write_scan_page(
            m.init_root::<plugin_capnp::scan_page::Builder<'_>>(),
            &structured_scan_page(),
        )
        .expect("write scan page");
    });
    let hits = message_bytes(|m| {
        write_catalog_hits(
            m.init_root::<plugin_capnp::catalog_hits::Builder<'_>>(),
            &structured_catalog_hits(),
        )
        .expect("write catalog hits");
    });
    let records = message_bytes(|m| {
        write_metadata_records(
            m.init_root::<plugin_capnp::metadata_records::Builder<'_>>(),
            &structured_metadata_records(),
        )
        .expect("write metadata records");
    });
    let chapters = message_bytes(|m| {
        write_metadata_chapters(
            m.init_root::<plugin_capnp::metadata_chapters::Builder<'_>>(),
            &structured_metadata_chapters(),
        )
        .expect("write metadata chapters");
    });
    let cover_params = message_bytes(|m| {
        write_media_download_params(
            m.init_root::<plugin_capnp::media_download_params::Builder<'_>>(),
            &structured_cover_fetch_params(),
        )
        .expect("write cover params");
    });
    let download_results = message_bytes(|m| {
        write_download_results(
            m.init_root::<plugin_capnp::download_results::Builder<'_>>(),
            &structured_cover_images(),
        )
        .expect("write cover images");
    });
    let reader = |bytes: &[u8]| {
        capnp::serialize::read_message(
            &mut std::io::Cursor::new(bytes.to_vec()),
            capnp::message::ReaderOptions::new(),
        )
        .expect("read message")
    };
    let scan_message = reader(&scan);
    assert_eq!(
        bookclerk_plugin_abi::read_scan_page(
            scan_message
                .get_root::<plugin_capnp::scan_page::Reader<'_>>()
                .expect("scan root")
        )
        .expect("decode scan page"),
        structured_scan_page()
    );
    let hits_message = reader(&hits);
    assert_eq!(
        bookclerk_plugin_abi::read_catalog_hits(
            hits_message
                .get_root::<plugin_capnp::catalog_hits::Reader<'_>>()
                .expect("hits root")
        )
        .expect("decode catalog hits"),
        structured_catalog_hits()
    );
    let records_message = reader(&records);
    assert_eq!(
        bookclerk_plugin_abi::read_metadata_records(
            records_message
                .get_root::<plugin_capnp::metadata_records::Reader<'_>>()
                .expect("records root")
        )
        .expect("decode metadata records"),
        structured_metadata_records()
    );
    let chapters_message = reader(&chapters);
    assert_eq!(
        bookclerk_plugin_abi::read_metadata_chapters(
            chapters_message
                .get_root::<plugin_capnp::metadata_chapters::Reader<'_>>()
                .expect("chapters root")
        )
        .expect("decode metadata chapters"),
        structured_metadata_chapters()
    );
    let params_message = reader(&cover_params);
    assert_eq!(
        bookclerk_plugin_abi::read_media_download_params(
            params_message
                .get_root::<plugin_capnp::media_download_params::Reader<'_>>()
                .expect("cover params root")
        )
        .expect("decode cover params"),
        structured_cover_fetch_params()
    );
    let images_message = reader(&download_results);
    assert_eq!(
        bookclerk_plugin_abi::read_download_results(
            images_message
                .get_root::<plugin_capnp::download_results::Reader<'_>>()
                .expect("cover images root")
        )
        .expect("decode cover images"),
        structured_cover_images()
    );
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus");
    for (name, selector, bytes) in [
        ("structured_scan_page.bin", SCAN_PAGE_SELECTOR, &scan),
        ("structured_catalog_hits.bin", CATALOG_HITS_SELECTOR, &hits),
        (
            "structured_metadata_records.bin",
            METADATA_RECORDS_SELECTOR,
            &records,
        ),
        (
            "structured_metadata_chapters.bin",
            METADATA_CHAPTERS_SELECTOR,
            &chapters,
        ),
        (
            "structured_cover_fetch_params.bin",
            COVER_FETCH_PARAMS_SELECTOR,
            &cover_params,
        ),
        (
            "structured_cover_images.bin",
            COVER_IMAGES_SELECTOR,
            &download_results,
        ),
    ] {
        bookclerk_plugin_abi::roundtrip_any_message(selector, bytes)
            .unwrap_or_else(|_| panic!("{name} does not round-trip at selector {selector}"));
        // `abi_decode` puts its hand-written decoders ahead of the table.
        for (target, seed) in [
            (
                "abi_decode",
                abi_decode_seed(selector + ABI_DECODE_HAND_WRITTEN, bytes),
            ),
            ("abi_roundtrip", abi_decode_seed(selector, bytes)),
        ] {
            let path = corpus.join(target).join(name);
            if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
                std::fs::write(&path, &seed).expect("write seed");
            }
            assert_eq!(
                std::fs::read(&path).expect("read seed"),
                seed,
                "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
                path.display()
            );
        }
    }
}

/// `read_any_message` selectors of `ContentSource.refreshCredentials`, whose
/// seeds live in `fuzz/corpus/{abi_decode,abi_roundtrip}/refresh_credentials_*.bin`.
const REFRESH_CREDENTIALS_PARAMS_SELECTOR: u16 = 274;
/// See [`REFRESH_CREDENTIALS_PARAMS_SELECTOR`].
const REFRESH_CREDENTIALS_RESULT_SELECTOR: u16 = 275;
/// See [`REFRESH_CREDENTIALS_PARAMS_SELECTOR`].
const REFRESH_CREDENTIALS_REPLY_SELECTOR: u16 = 276;

/// The committed `refreshCredentials` seeds (the host's params, a guest's
/// result with refreshed credentials and an expiry, an empty result, and the
/// `refresh_kept_elsewhere` error reply) decode to the values below and
/// survive the round trip; `UPDATE_FUZZ_SEEDS=1` rewrites them.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn refresh_credentials_seeds_are_current() {
    use bookclerk_plugin_abi::{
        plugin_capnp, read_refresh_credentials_params, read_refresh_credentials_reply,
        read_refresh_credentials_result, write_refresh_credentials_params,
        write_refresh_credentials_reply, write_refresh_credentials_result, ExtensibleConfig,
        PluginError, RefreshCredentialsParams, RefreshCredentialsResult,
    };

    let params = RefreshCredentialsParams {
        account_id: "amzn1.account.SEED".into(),
        credentials: br#"{"bearer":{"refresh_token":"Atnr|seed"}}"#.to_vec(),
        source_config: ExtensibleConfig::json(&serde_json::json!({"bitrate": "high"})),
        refresh_within_ms: 15 * 60 * 1000,
    };
    let refreshed = RefreshCredentialsResult {
        refreshed_credentials: Some(br#"{"bearer":{"access_token":"Atna|seed"}}"#.to_vec()),
        valid_until_unix_ms: Some(1_795_000_000_000),
    };
    let unchanged = RefreshCredentialsResult::default();
    let kept_elsewhere: Result<RefreshCredentialsResult, PluginError> = Err(
        PluginError::refresh_kept_elsewhere("another install keeps this sign-in"),
    );

    let params_bytes = message_bytes(|m| {
        write_refresh_credentials_params(
            m.init_root::<plugin_capnp::refresh_credentials_params::Builder<'_>>(),
            &params,
        )
        .expect("write params");
    });
    let result_bytes = message_bytes(|m| {
        write_refresh_credentials_result(
            m.init_root::<plugin_capnp::refresh_credentials_result::Builder<'_>>(),
            &refreshed,
        )
        .expect("write result");
    });
    let ok_bytes = message_bytes(|m| {
        write_refresh_credentials_reply(
            m.init_root::<plugin_capnp::refresh_credentials_reply::Builder<'_>>(),
            &Ok(unchanged.clone()),
        )
        .expect("write ok reply");
    });
    let err_bytes = message_bytes(|m| {
        write_refresh_credentials_reply(
            m.init_root::<plugin_capnp::refresh_credentials_reply::Builder<'_>>(),
            &kept_elsewhere,
        )
        .expect("write err reply");
    });
    let reader = |bytes: &[u8]| {
        capnp::serialize::read_message(
            &mut std::io::Cursor::new(bytes.to_vec()),
            capnp::message::ReaderOptions::new(),
        )
        .expect("read message")
    };
    let message = reader(&params_bytes);
    assert_eq!(
        read_refresh_credentials_params(message.get_root().expect("params root"))
            .expect("decode params"),
        params
    );
    let message = reader(&result_bytes);
    assert_eq!(
        read_refresh_credentials_result(message.get_root().expect("result root"))
            .expect("decode result"),
        refreshed
    );
    let message = reader(&ok_bytes);
    assert_eq!(
        read_refresh_credentials_reply(message.get_root().expect("ok root"))
            .expect("decode ok reply"),
        Ok(unchanged)
    );
    let message = reader(&err_bytes);
    let err = read_refresh_credentials_reply(message.get_root().expect("err root"))
        .expect("decode err reply")
        .expect_err("err member");
    assert!(err.is_refresh_kept_elsewhere(), "{err:?}");

    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus");
    for (name, selector, bytes) in [
        (
            "refresh_credentials_params.bin",
            REFRESH_CREDENTIALS_PARAMS_SELECTOR,
            &params_bytes,
        ),
        (
            "refresh_credentials_result.bin",
            REFRESH_CREDENTIALS_RESULT_SELECTOR,
            &result_bytes,
        ),
        (
            "refresh_credentials_reply_ok.bin",
            REFRESH_CREDENTIALS_REPLY_SELECTOR,
            &ok_bytes,
        ),
        (
            "refresh_credentials_reply_kept_elsewhere.bin",
            REFRESH_CREDENTIALS_REPLY_SELECTOR,
            &err_bytes,
        ),
    ] {
        bookclerk_plugin_abi::roundtrip_any_message(selector, bytes)
            .unwrap_or_else(|_| panic!("{name} does not round-trip at selector {selector}"));
        for (target, seed) in [
            (
                "abi_decode",
                abi_decode_seed(selector + ABI_DECODE_HAND_WRITTEN, bytes),
            ),
            ("abi_roundtrip", abi_decode_seed(selector, bytes)),
        ] {
            let path = corpus.join(target).join(name);
            if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
                std::fs::write(&path, &seed).expect("write seed");
            }
            assert_eq!(
                std::fs::read(&path).expect("read seed"),
                seed,
                "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
                path.display()
            );
        }
    }
}

#[path = "../../../fuzz/oracles/download_sink_key.rs"]
mod download_sink_key_oracle;

/// Mirrors `fuzz/fuzz_targets/download_sink_key.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_download_sink_key_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("download_sink_key") {
        download_sink_key_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no download_sink_key seed");
}

/// Seeds for the hand-written decoders that carry a typed `limit_exceeded`
/// error: an `ExecuteResultReply` whose `err` has `details`, and a
/// `DbCapabilitiesReply`, an `EmptyReply` and a bare `PluginError` in both
/// shapes. Refresh with `UPDATE_FUZZ_SEEDS=1`.
#[test]
fn limit_error_envelope_seeds_are_current() {
    use bookclerk_plugin_abi::{
        decode_db_capabilities_reply_bytes, decode_execute_result_reply_bytes,
        encoded_db_capabilities_reply_bytes, encoded_execute_result_reply_bytes, DbCapabilities,
        LimitExceeded, PluginError, PluginErrorCode,
    };

    let limit = LimitExceeded::new("maxResultBytes", 262_144, 300_000);
    let reply_err =
        encoded_execute_result_reply_bytes(Err(PluginError::limit_exceeded(limit.clone())))
            .expect("encode reply err");
    let decoded = decode_execute_result_reply_bytes(&reply_err).expect_err("err member");
    assert_eq!(decoded.code, PluginErrorCode::LimitExceeded);
    assert_eq!(decoded.limit(), Some(limit.clone()));

    let caps_ok = encoded_db_capabilities_reply_bytes(Ok(DbCapabilities::advertised_sqlite()))
        .expect("encode caps ok");
    assert_eq!(
        decode_db_capabilities_reply_bytes(&caps_ok).expect("ok member"),
        DbCapabilities::advertised_sqlite()
    );
    let caps_err =
        encoded_db_capabilities_reply_bytes(Err(PluginError::limit_exceeded(limit.clone())))
            .expect("encode caps err");
    assert_eq!(
        decode_db_capabilities_reply_bytes(&caps_err)
            .expect_err("err member")
            .limit(),
        Some(limit.clone())
    );

    // The reply helpers every payload-free guest reply and guest error goes
    // through: an `EmptyReply` in both members, and a bare `PluginError`
    // whose `details` are kept (an object) or dropped (not one).
    let write_error = |mut b: bookclerk_plugin_abi::plugin_capnp::plugin_error::Builder<'_>,
                       err: &PluginError,
                       details: &str| {
        b.set_code(err.wire_str());
        b.set_message(&err.message);
        b.set_details(details);
    };
    let limit_err = PluginError::limit_exceeded(limit.clone());
    let limit_details = serde_json::Value::Object(limit.details()).to_string();
    let empty_ok = message_bytes(|m| {
        m.init_root::<bookclerk_plugin_abi::plugin_capnp::empty_reply::Builder<'_>>()
            .set_ok(());
    });
    let empty_err = message_bytes(|m| {
        let reply = m.init_root::<bookclerk_plugin_abi::plugin_capnp::empty_reply::Builder<'_>>();
        write_error(reply.init_err(), &limit_err, &limit_details);
    });
    let error_details = message_bytes(|m| {
        write_error(
            m.init_root::<bookclerk_plugin_abi::plugin_capnp::plugin_error::Builder<'_>>(),
            &limit_err,
            &limit_details,
        );
    });
    let error_bad_details = message_bytes(|m| {
        write_error(
            m.init_root::<bookclerk_plugin_abi::plugin_capnp::plugin_error::Builder<'_>>(),
            &PluginError::unavailable("guest restarting"),
            "[1, 2]",
        );
    });
    assert_eq!(
        bookclerk_plugin_abi::decode_empty_reply_bytes(&empty_err)
            .expect_err("err member")
            .limit(),
        Some(limit.clone())
    );
    assert!(bookclerk_plugin_abi::decode_empty_reply_bytes(&empty_ok).is_ok());
    // `commitTransaction` answers: a typed abort and an unknown outcome.
    let commit_reply = |err: &PluginError| {
        message_bytes(|m| {
            let reply =
                m.init_root::<bookclerk_plugin_abi::plugin_capnp::empty_reply::Builder<'_>>();
            write_error(reply.init_err(), err, "");
        })
    };
    let commit_aborted = commit_reply(&PluginError::transaction_aborted("serialization failure"));
    let commit_unknown = commit_reply(&PluginError::outcome_unknown("commit reply lost"));
    for (bytes, code) in [
        (&commit_aborted, PluginErrorCode::TransactionAborted),
        (&commit_unknown, PluginErrorCode::OutcomeUnknown),
    ] {
        let err = bookclerk_plugin_abi::decode_empty_reply_bytes(bytes).expect_err("err member");
        assert_eq!(err.code, code);
    }
    // The same answers as `commitTransaction` results, through the
    // commit-specific decoder: an absent result and an error without a
    // code are unknown outcomes, never aborts.
    type CommitResults<'a> = bookclerk_plugin_abi::plugin_capnp::adapter_database_session::commit_transaction_results::Builder<'a>;
    let commit_results = |err: Option<&PluginError>| {
        message_bytes(|m| {
            let mut results = m.init_root::<CommitResults<'_>>();
            let mut reply = results.reborrow().init_result();
            match err {
                Some(err) => write_error(reply.init_err(), err, ""),
                None => reply.set_ok(()),
            }
        })
    };
    let results_ok = commit_results(None);
    let results_aborted = commit_results(Some(&PluginError::transaction_aborted(
        "serialization failure",
    )));
    let results_no_code = commit_results(Some(&PluginError::from_wire("", "no code")));
    let results_absent = message_bytes(|m| {
        m.init_root::<CommitResults<'_>>();
    });
    // An `EmptyReply` union member this build does not know: the
    // discriminant is the first data word of the reply struct, after the
    // segment table, the root pointer and the results' `result` pointer.
    let results_foreign_code = commit_results(Some(&PluginError::from_wire(
        "ECONNRESET",
        "read ECONNRESET",
    )));
    // The same answer framed as two segments (the second empty), which the
    // decoder refuses before reading it.
    let mut results_two_segments = vec![1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        results_ok[..8],
        [0, 0, 0, 0, 4, 0, 0, 0],
        "one four-word segment"
    );
    results_two_segments.extend_from_slice(&results_ok[8..]);
    // One segment declared one word long with no payload after the header:
    // a framing failure, refused like the two-segment framing.
    let results_short_payload = vec![0u8, 0, 0, 0, 1, 0, 0, 0];
    let mut results_unknown_member = results_ok.clone();
    assert_eq!(results_unknown_member[24..26], [0, 0], "ok discriminant");
    results_unknown_member[24] = 7;
    assert!(bookclerk_plugin_abi::decode_commit_reply_bytes(&results_ok).is_ok());
    for (bytes, code) in [
        (&results_aborted, PluginErrorCode::TransactionAborted),
        (&results_no_code, PluginErrorCode::OutcomeUnknown),
        (&results_absent, PluginErrorCode::OutcomeUnknown),
        (&results_unknown_member, PluginErrorCode::OutcomeUnknown),
        (&results_foreign_code, PluginErrorCode::OutcomeUnknown),
        (&results_two_segments, PluginErrorCode::InvalidParams),
        (&results_short_payload, PluginErrorCode::InvalidParams),
    ] {
        let err = bookclerk_plugin_abi::decode_commit_reply_bytes(bytes).expect_err("not done");
        assert_eq!(err.code, code);
        commit_reply_oracle::check(bytes);
    }
    // `total + 4`: the last trailing arm of `abi_decode` (`> total + 3`).
    let commit_selector = ABI_DECODE_HAND_WRITTEN + bookclerk_plugin_abi::READ_ANY_COUNT + 4;
    assert_eq!(
        commit_selector
            % (ABI_DECODE_HAND_WRITTEN
                + bookclerk_plugin_abi::READ_ANY_COUNT
                + ABI_DECODE_TRAILING),
        commit_selector
    );
    assert_eq!(
        bookclerk_plugin_abi::decode_plugin_error_bytes(&error_details)
            .expect("plugin error")
            .limit(),
        Some(limit.clone())
    );
    assert_eq!(
        bookclerk_plugin_abi::decode_plugin_error_bytes(&error_bad_details)
            .expect("plugin error")
            .details,
        None
    );

    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/abi_decode");
    for (name, selector, bytes) in [
        ("limit_error_reply.bin", 1u16, &reply_err),
        ("caps_reply_ok.bin", 3u16, &caps_ok),
        ("caps_reply_limit_error.bin", 3u16, &caps_err),
        ("empty_reply_ok.bin", 4u16, &empty_ok),
        ("empty_reply_limit_error.bin", 4u16, &empty_err),
        (
            "commit_reply_transaction_aborted.bin",
            4u16,
            &commit_aborted,
        ),
        ("commit_reply_outcome_unknown.bin", 4u16, &commit_unknown),
        ("commit_results_ok.bin", commit_selector, &results_ok),
        (
            "commit_results_aborted.bin",
            commit_selector,
            &results_aborted,
        ),
        (
            "commit_results_no_code.bin",
            commit_selector,
            &results_no_code,
        ),
        (
            "commit_results_absent.bin",
            commit_selector,
            &results_absent,
        ),
        (
            "commit_results_unknown_member.bin",
            commit_selector,
            &results_unknown_member,
        ),
        (
            "commit_results_foreign_code.bin",
            commit_selector,
            &results_foreign_code,
        ),
        (
            "commit_results_two_segments.bin",
            commit_selector,
            &results_two_segments,
        ),
        (
            "commit_results_short_payload.bin",
            commit_selector,
            &results_short_payload,
        ),
        ("plugin_error_limit_details.bin", 5u16, &error_details),
        ("plugin_error_array_details.bin", 5u16, &error_bad_details),
    ] {
        let path = corpus.join(name);
        let seed = abi_decode_seed(selector, bytes);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// A standalone reply larger than the default first Cap'n segment still
/// decodes: the encoders resize to one segment instead of spilling into a
/// second one that no SDK decoder accepts.
#[test]
fn oversized_standalone_replies_stay_single_segment() {
    use bookclerk_plugin_abi::{
        decode_db_capabilities_reply_bytes, decode_execute_result_reply_bytes,
        encoded_db_capabilities_reply_bytes, encoded_execute_result_reply_bytes, PluginError,
        PluginErrorCode,
    };

    // 1024 words is the default first segment; this message alone is bigger.
    let message = "x".repeat(16 * 1024);
    for bytes in [
        encoded_db_capabilities_reply_bytes(Err(PluginError::unavailable(message.clone())))
            .expect("encode caps err"),
        encoded_execute_result_reply_bytes(Err(PluginError::unavailable(message.clone())))
            .expect("encode reply err"),
    ] {
        assert_eq!(
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            0,
            "segment count minus one"
        );
    }
    let caps = encoded_db_capabilities_reply_bytes(Err(PluginError::unavailable(message.clone())))
        .expect("encode caps err");
    let decoded = decode_db_capabilities_reply_bytes(&caps).expect_err("err member");
    assert_eq!(decoded.code, PluginErrorCode::Unavailable);
    assert_eq!(decoded.message, message);
    let reply = encoded_execute_result_reply_bytes(Err(PluginError::unavailable(message.clone())))
        .expect("encode reply err");
    let decoded = decode_execute_result_reply_bytes(&reply).expect_err("err member");
    assert_eq!(decoded.message, message);
}

#[path = "../../../fuzz/oracles/db_stream.rs"]
mod db_stream_oracle;

#[test]
fn fuzz_corpus_db_stream_holds_invariants() {
    for path in corpus_files("db_stream") {
        let data = std::fs::read(&path).expect("read");
        db_stream_oracle::check(&data);
    }
}

/// The raw byte ceiling lies past the fuzz input cap, so it is checked here
/// for every budget the oracle knows.
#[test]
fn db_stream_raw_ceiling_is_enforced_for_every_budget() {
    for selector in 0..db_stream_oracle::BUDGETS {
        db_stream_oracle::check_raw_ceiling(selector);
    }
}

/// Builds the `db_stream` seeds from the encoder and keeps them current.
///
/// Each seed is a budget byte, a chunk-size byte and a stream: a reply that
/// fits, an adapter error, a reply over the tiny row cap, a stream cut
/// before its final frame, and bytes after the final frame.
#[test]
fn db_stream_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_execute_stream, encode_execute_stream_error, DbColumn, DbRow, DbTiming, DbType,
        DbValue, ExecuteReply, PluginError, StatementResult,
    };

    let reply = |rows: usize| ExecuteReply {
        operation_id: "op-stream".into(),
        statements: vec![
            StatementResult::from_rows(
                vec![
                    DbColumn {
                        name: "id".into(),
                        db_type: DbType::Int64,
                    },
                    DbColumn {
                        name: "title".into(),
                        db_type: DbType::Text,
                    },
                ],
                (0..rows)
                    .map(|i| DbRow {
                        values: vec![
                            DbValue::Int64(i64::try_from(i).expect("small index")),
                            DbValue::Text(format!("Title {i:03}")),
                        ],
                    })
                    .collect(),
            )
            .expect("well-formed rows"),
            StatementResult {
                rows: Vec::new(),
                columns: Vec::new(),
                rows_affected: 2,
            },
        ],
        timing: DbTiming {
            attempt_elapsed_us: 11,
            db_execution_us: 7,
            db_timing_source: "sqlite_txn".into(),
        },
    };
    let fits = encode_execute_stream(&reply(3)).expect("encode reply");
    let error = encode_execute_stream_error(&PluginError::unavailable("database is locked"))
        .expect("encode error");
    let too_many_rows = encode_execute_stream(&reply(9)).expect("encode reply");
    let truncated = fits[..fits.len() / 2].to_vec();
    let mut trailing = fits.clone();
    trailing.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);

    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/db_stream");
    for (name, budget, chunk, bytes) in [
        ("reply_fits.bin", 1u8, 255u8, &fits),
        ("reply_fits_tiny_chunks.bin", 1, 2, &fits),
        ("adapter_error.bin", 1, 16, &error),
        ("rows_over_tiny_cap.bin", 0, 64, &too_many_rows),
        ("inline_caps.bin", 2, 32, &fits),
        ("truncated.bin", 1, 8, &truncated),
        ("bytes_after_end.bin", 1, 8, &trailing),
    ] {
        let path = corpus.join(name);
        let mut seed = vec![budget, chunk];
        seed.extend_from_slice(bytes);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/scan_page.rs"]
mod scan_page_oracle;

/// Mirrors `fuzz/fuzz_targets/scan_page.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_scan_page_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("scan_page") {
        scan_page_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no scan_page seed");
}

/// Seeds for `scan_page`: an accepted first page, a last delta page, a page
/// handing back refreshed credentials, and one page breaking each pass rule. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn scan_page_seeds_are_current() {
    use bookclerk_plugin_abi::{encode_scan_page_bytes, ScanBook, ScanPage};

    let book = |account: &str, product: &str| ScanBook {
        account_id: account.into(),
        product_id: product.into(),
        title: "Title".into(),
        work_kind: bookclerk_plugin_abi::WorkKind::Book,
        expression_kind: bookclerk_plugin_abi::ExpressionKind::Narration,
        media_kind: bookclerk_plugin_abi::MediaKind::Audio,
        ..ScanBook::default()
    };
    let seeds: Vec<(&str, &str, &str, ScanPage)> = vec![
        (
            "first_page.bin",
            "",
            "acct",
            ScanPage {
                books: vec![book("acct", "B01"), book("", "B02")],
                next_cursor: "page=2".into(),
                store_pages: 1,
                ..ScanPage::default()
            },
        ),
        (
            "last_delta_page.bin",
            "page=2",
            "acct",
            structured_scan_page(),
        ),
        (
            "repeated_cursor.bin",
            "page=2",
            "acct",
            ScanPage {
                next_cursor: "page=2".into(),
                ..ScanPage::default()
            },
        ),
        (
            "foreign_account.bin",
            "",
            "acct",
            ScanPage {
                books: vec![book("other", "B01")],
                ..ScanPage::default()
            },
        ),
        (
            "empty_ids.bin",
            "",
            "acct",
            ScanPage {
                books: vec![book("acct", " ")],
                removed: vec![String::new()],
                ..ScanPage::default()
            },
        ),
        (
            "refreshed_credentials.bin",
            "",
            "acct",
            ScanPage {
                books: vec![book("acct", "B01")],
                refreshed_credentials: Some(br#"{"authfile_b64":"e30="}"#.to_vec()),
                ..ScanPage::default()
            },
        ),
        (
            "undeclared_carrier.bin",
            "",
            "acct",
            ScanPage {
                books: vec![ScanBook {
                    media_kind: bookclerk_plugin_abi::MediaKind::Print,
                    ..book("acct", "B01")
                }],
                ..ScanPage::default()
            },
        ),
        (
            "refreshed_not_object.bin",
            "",
            "acct",
            ScanPage {
                refreshed_credentials: Some(b"[\"token\"]".to_vec()),
                ..ScanPage::default()
            },
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/scan_page");
    for (name, sent, account, page) in seeds {
        let mut seed = vec![u8::try_from(sent.len()).expect("short cursor")];
        seed.extend_from_slice(sent.as_bytes());
        seed.push(u8::try_from(account.len()).expect("short account"));
        seed.extend_from_slice(account.as_bytes());
        seed.extend(encode_scan_page_bytes(&page).expect("encode"));
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/entity_listing.rs"]
mod entity_listing_oracle;

/// Mirrors `fuzz/fuzz_targets/entity_listing.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_entity_listing_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("entity_listing") {
        entity_listing_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no entity_listing seed");
}

/// Seeds for `entity_listing`: an accepted series page and last page, and
/// one reply breaking each rule. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn entity_listing_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_entity_listing_bytes, CatalogHit, Credit, CreditLevel, CreditRole, EntityListing,
        EntityProfile, SeriesEntry,
    };

    let hit = |n: u32| CatalogHit {
        product_id: format!("B{n:09}"),
        title: format!("Book {n}"),
        credits: vec![Credit {
            name: "Ann Author".into(),
            role: CreditRole::Author,
            level: CreditLevel::RoleDefault,
            store_contributor_id: Some("A000000001".into()),
        }],
        series_entries: vec![SeriesEntry {
            name: "Saga".into(),
            position: Some(n.to_string()),
            store_series_id: Some("S000000001".into()),
        }],
        ..CatalogHit::default()
    };
    let profile = EntityProfile {
        name: Some("Saga".into()),
        description: Some("A long saga.".into()),
        image_url: Some("https://img.example/saga.jpg".into()),
        url: Some("https://store.example/series/saga".into()),
    };
    let first = EntityListing {
        found: true,
        profile: profile.clone(),
        hits: vec![hit(1), hit(2)],
        next_page: Some(2),
        total: Some(4),
    };
    let seeds: Vec<(&str, u8, u8, EntityListing)> = vec![
        ("series_first_page.bin", 1, 2, first.clone()),
        (
            "series_last_page.bin",
            2,
            2,
            EntityListing {
                hits: vec![hit(3), hit(4)],
                next_page: None,
                ..first.clone()
            },
        ),
        ("not_found.bin", 1, 20, EntityListing::default()),
        ("too_many_books.bin", 1, 1, first.clone()),
        (
            "books_when_not_found.bin",
            1,
            20,
            EntityListing {
                found: false,
                ..first.clone()
            },
        ),
        ("next_page_behind.bin", 2, 20, first.clone()),
        (
            "plain_http_image.bin",
            1,
            20,
            EntityListing {
                profile: EntityProfile {
                    image_url: Some("http://img.example/saga.jpg".into()),
                    ..profile.clone()
                },
                ..first.clone()
            },
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/entity_listing");
    for (name, page, limit, listing) in seeds {
        let mut seed = vec![page, limit];
        seed.extend(encode_entity_listing_bytes(&listing).expect("encode"));
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/quality_offers.rs"]
mod quality_offers_oracle;

/// Mirrors `fuzz/fuzz_targets/quality_offers.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_quality_offers_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("quality_offers") {
        quality_offers_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no quality_offers seed");
}

/// Seeds for `quality_offers`: accepted replies (an xHE-AAC offer next to a
/// title the store could not answer, a lossless offer with refreshed
/// credentials) and one reply breaking each rule. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn quality_offers_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_quality_offers_bytes, OfferedAacProfile, OfferedCodec, QualityOffer,
        QualityOffersResult, TitleQualityOffer,
    };

    let found = |offer: QualityOffer| TitleQualityOffer { found: true, offer };
    let xhe = QualityOffer {
        codec: OfferedCodec::Aac,
        aac_profile: OfferedAacProfile::Xhe,
        bitrate_kbps: Some(137),
        sample_rate_hz: Some(44_100),
        channels: Some(2),
    };
    let seeds: Vec<(&str, u8, QualityOffersResult)> = vec![
        (
            "xhe_and_unknown.bin",
            2,
            QualityOffersResult {
                offers: vec![found(xhe.clone()), TitleQualityOffer::default()],
                refreshed_credentials: None,
            },
        ),
        (
            "flac_refreshed.bin",
            1,
            QualityOffersResult {
                offers: vec![found(QualityOffer {
                    codec: OfferedCodec::Flac,
                    aac_profile: OfferedAacProfile::Unknown,
                    bitrate_kbps: Some(1_411),
                    sample_rate_hz: Some(96_000),
                    channels: Some(2),
                })],
                refreshed_credentials: Some(br#"{"authfile_b64":"e30="}"#.to_vec()),
            },
        ),
        (
            "too_many_answers.bin",
            1,
            QualityOffersResult {
                offers: vec![found(xhe.clone()), found(xhe.clone())],
                refreshed_credentials: None,
            },
        ),
        (
            "impossible_channels.bin",
            1,
            QualityOffersResult {
                offers: vec![found(QualityOffer {
                    channels: Some(33),
                    ..xhe.clone()
                })],
                refreshed_credentials: None,
            },
        ),
        (
            "profile_on_mp3.bin",
            1,
            QualityOffersResult {
                offers: vec![found(QualityOffer {
                    codec: OfferedCodec::Mp3,
                    ..xhe.clone()
                })],
                refreshed_credentials: None,
            },
        ),
        (
            "refreshed_not_object.bin",
            0,
            QualityOffersResult {
                offers: Vec::new(),
                refreshed_credentials: Some(b"[\"token\"]".to_vec()),
            },
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/quality_offers");
    for (name, sent, result) in seeds {
        let mut seed = vec![sent];
        seed.extend(encode_quality_offers_bytes(&result).expect("encode"));
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/event_read.rs"]
mod event_read_oracle;

/// Mirrors `fuzz/fuzz_targets/event_read.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_event_read_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("event_read") {
        event_read_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no event_read seed");
}

/// A `2`-prefixed Cap'n Proto `EventReadRequest` seed with `types` entries.
// Test helper: an encoding failure is the test failing.
#[allow(clippy::expect_used)]
fn capnp_request(after: &str, types: u32) -> Vec<u8> {
    use bookclerk_plugin_abi::plugin_capnp::event_read_request;
    let mut message = capnp::message::Builder::new_default();
    let mut root = message.init_root::<event_read_request::Builder<'_>>();
    root.set_after(after);
    root.set_limit(10);
    let mut list = root.init_types(types);
    for i in 0..types {
        list.set(i, "book_acquired");
    }
    let mut seed = vec![2u8];
    seed.extend(capnp::serialize::write_message_to_words(&message));
    seed
}

/// A `3`-prefixed Cap'n Proto `EventReadPage` seed with `events` entries.
// Test helper: an encoding failure is the test failing.
#[allow(clippy::expect_used)]
fn capnp_page(cursor: &str, events: u32) -> Vec<u8> {
    use bookclerk_plugin_abi::plugin_capnp::event_read_page;
    let mut message = capnp::message::Builder::new_default();
    let mut root = message.init_root::<event_read_page::Builder<'_>>();
    root.set_cursor(cursor);
    root.set_more(true);
    {
        let mut list = root.reborrow().init_events(events);
        for i in 0..events {
            let mut event = list.reborrow().get(i);
            event.set_event_id(format!("evt-{i}").as_str());
            event.set_event_type("book_acquired");
            event.set_schema_version(1);
            event.set_payload(b"{}");
        }
    }
    let mut ids = root.init_expired_event_ids(1);
    ids.set(0, "evt-0");
    let mut seed = vec![3u8];
    seed.extend(capnp::serialize::write_message_to_words(&message));
    seed
}

/// Seeds for `event_read`: accepted request bodies, cursors and Cap'n Proto
/// messages, and one input breaking each rule. Byte 0 is `0` for a JSON
/// body, `1` for a bare cursor, `2` for a Cap'n Proto request and `3` for a
/// Cap'n Proto page. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn event_read_seeds_are_current() {
    use bookclerk_plugin_abi::EventCursor;

    let cursor = EventCursor::new("2026-11-11T10:00:00.123+00:00", "evt-1")
        .expect("cursor")
        .encode();
    let body = |json: String| {
        let mut seed = vec![0u8];
        seed.extend(json.into_bytes());
        seed
    };
    let bare = |text: &str| {
        let mut seed = vec![1u8];
        seed.extend_from_slice(text.as_bytes());
        seed
    };
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("empty_body.bin", body("{}".into())),
        (
            "after_cursor.bin",
            body(format!(
                r#"{{"after":"{cursor}","types":["book_acquired"],"limit":10}}"#
            )),
        ),
        ("since.bin", body(r#"{"sinceUnixMs":1762855200000}"#.into())),
        (
            "after_and_since.bin",
            body(format!(r#"{{"after":"{cursor}","sinceUnixMs":1}}"#)),
        ),
        (
            "unconsented_type.bin",
            body(r#"{"types":["secret_event"]}"#.into()),
        ),
        ("limit_over_page.bin", body(r#"{"limit":100000}"#.into())),
        ("unknown_field.bin", body(r#"{"cursor":"x"}"#.into())),
        ("array_body.bin", body("[]".into())),
        ("cursor.bin", bare(&cursor)),
        ("cursor_uppercase.bin", bare(&cursor.to_uppercase())),
        ("cursor_not_time.bin", bare("v1.6e6f77.6576742d31")),
        ("capnp_request.bin", capnp_request(&cursor, 1)),
        (
            "capnp_request_many_types.bin",
            capnp_request("", bookclerk_plugin_abi::MAX_LIST_PAGE + 1),
        ),
        ("capnp_page.bin", capnp_page(&cursor, 2)),
        (
            "capnp_page_long_cursor.bin",
            capnp_page(
                &"0".repeat(bookclerk_plugin_abi::MAX_EVENT_CURSOR_BYTES as usize + 1),
                0,
            ),
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/event_read");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, seed) in seeds {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/fetch_format.rs"]
mod fetch_format_oracle;

/// Mirrors `fuzz/fuzz_targets/fetch_format.rs` with the shared oracle.
#[test]
fn fuzz_corpus_fetch_format_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("fetch_format") {
        fetch_format_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no fetch_format seed");
}

#[path = "../../../fuzz/oracles/fetch_resume.rs"]
mod fetch_resume_oracle;

/// Mirrors `fuzz/fuzz_targets/fetch_resume.rs` with the shared oracle.
#[test]
fn fuzz_corpus_fetch_resume_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("fetch_resume") {
        fetch_resume_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no fetch_resume seed");
}

#[path = "../../../fuzz/oracles/plain_fetch.rs"]
mod plain_fetch_oracle;

/// Mirrors `fuzz/fuzz_targets/plain_fetch.rs` with the shared oracle.
#[test]
fn fuzz_corpus_plain_fetch_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("plain_fetch") {
        plain_fetch_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no plain_fetch seed");
}

/// Seeds for `plain_fetch`: accepted part and whole replies, and one reply
/// breaking each rule. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn plain_fetch_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_plain_fetch_bytes, ChapterMarker, FetchedFileRole, FetchedStream, MediaKind,
        PlainFetch,
    };

    let file = |key: &str, role: FetchedFileRole| FetchedStream {
        key: key.into(),
        role,
        ..FetchedStream::default()
    };
    let audio = |files: Vec<FetchedStream>| PlainFetch {
        media_kind: MediaKind::Audio,
        files,
        ..PlainFetch::default()
    };
    let seeds: Vec<(&str, PlainFetch)> = vec![
        (
            "parts.bin",
            PlainFetch {
                chapters: vec![ChapterMarker {
                    title: "One".into(),
                    start_ms: 0,
                }],
                pdf_url: Some("https://cdn.example/book.pdf".into()),
                refreshed_credentials: Some(br#"{"token":"t"}"#.to_vec()),
                ..audio(vec![
                    FetchedStream {
                        title: Some("Part 1".into()),
                        duration_ms: Some(60_000),
                        content_type: Some("audio/mpeg".into()),
                        size: Some(1_048_576),
                        start_offset: 4096,
                        validator: Some("\"v1\"".into()),
                        ..file("part-1", FetchedFileRole::Part)
                    },
                    file("2-mp3", FetchedFileRole::Part),
                    file("cover-jpg", FetchedFileRole::Cover),
                ])
            },
        ),
        (
            "whole.bin",
            audio(vec![file("book-m4b", FetchedFileRole::Whole)]),
        ),
        (
            "archive.bin",
            audio(vec![
                file("part-1", FetchedFileRole::Part),
                FetchedStream {
                    content_type: Some("application/zip".into()),
                    ..file("parts-zip", FetchedFileRole::Archive)
                },
            ]),
        ),
        (
            "archive_and_whole.bin",
            audio(vec![
                file("parts-zip", FetchedFileRole::Archive),
                file("book-m4b", FetchedFileRole::Whole),
            ]),
        ),
        (
            "parts_and_whole.bin",
            audio(vec![
                file("1-mp3", FetchedFileRole::Part),
                file("book-m4b", FetchedFileRole::Whole),
            ]),
        ),
        (
            "no_role.bin",
            audio(vec![file("book-m4b", FetchedFileRole::Unspecified)]),
        ),
        (
            "no_content.bin",
            audio(vec![file("cover-jpg", FetchedFileRole::Cover)]),
        ),
        (
            "undeclared_carrier.bin",
            PlainFetch {
                media_kind: MediaKind::Ebook,
                ..audio(vec![file("book-epub", FetchedFileRole::Whole)])
            },
        ),
        (
            "companions.bin",
            audio(vec![
                file("book-m4b", FetchedFileRole::Whole),
                file("book-metadata-json", FetchedFileRole::CatalogRecord),
                file("book-clips-json", FetchedFileRole::Annotations),
            ]),
        ),
        (
            "second_catalog_record.bin",
            audio(vec![
                file("book-m4b", FetchedFileRole::Whole),
                file("a-json", FetchedFileRole::CatalogRecord),
                file("b-json", FetchedFileRole::CatalogRecord),
            ]),
        ),
        (
            "companion_pdf.bin",
            audio(vec![
                file("book-m4b", FetchedFileRole::Whole),
                file("companion-pdf", FetchedFileRole::CompanionPdf),
            ]),
        ),
        (
            "second_companion_pdf.bin",
            audio(vec![
                file("book-m4b", FetchedFileRole::Whole),
                file("maps-pdf", FetchedFileRole::CompanionPdf),
                file("notes-pdf", FetchedFileRole::CompanionPdf),
            ]),
        ),
        (
            "bad_key.bin",
            audio(vec![
                file("book-m4b", FetchedFileRole::Whole),
                file("../etc/passwd", FetchedFileRole::Annotations),
            ]),
        ),
        (
            "device_key.bin",
            audio(vec![
                file("book-m4b", FetchedFileRole::Whole),
                file("con", FetchedFileRole::Cover),
            ]),
        ),
        (
            "duplicate_key.bin",
            audio(vec![
                file("part-1", FetchedFileRole::Part),
                file("part-1", FetchedFileRole::Part),
            ]),
        ),
        // The reply to a fetch that asked for the store's records only.
        (
            "records_only.bin",
            PlainFetch {
                files: vec![
                    file("catalog-record", FetchedFileRole::CatalogRecord),
                    file("annotations", FetchedFileRole::Annotations),
                ],
                ..PlainFetch::default()
            },
        ),
        ("no_records.bin", PlainFetch::default()),
        (
            "records_and_audio.bin",
            PlainFetch {
                files: vec![
                    file("annotations", FetchedFileRole::Annotations),
                    file("book-m4b", FetchedFileRole::Whole),
                ],
                ..PlainFetch::default()
            },
        ),
        // A copy with the store's brand intro and outro cut.
        (
            "trimmed_brand.bin",
            PlainFetch {
                lead_in_cut_ms: 4_025,
                tail_cut_ms: 5_000,
                ..audio(vec![file("book-m4b", FetchedFileRole::Whole)])
            },
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/plain_fetch");
    for (name, fetch) in seeds {
        let seed = encode_plain_fetch_bytes(fetch).expect("encode");
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(&dir).expect("corpus dir");
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/metadata_file_record.rs"]
mod metadata_file_record_oracle;

/// Mirrors `fuzz/fuzz_targets/metadata_file_record.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_metadata_file_record_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("metadata_file_record") {
        metadata_file_record_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no metadata_file_record seed");
}

/// Seeds for `metadata_file_record`: a full record inside the dialect, an
/// empty one, one that states a field the dialect does not carry, and one
/// breaking each record rule. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn metadata_file_record_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_metadata_file_record_bytes, Abridgement, Credit, CreditRole, ExpressionKind,
        Identifier, IdentifierScheme, MetadataChapter, MetadataField, MetadataFileRecord,
        SeriesEntry,
    };

    let full = MetadataFileRecord {
        present: vec![
            MetadataField::Title,
            MetadataField::Subtitle,
            MetadataField::Description,
            MetadataField::Publisher,
            MetadataField::PublishedAt,
            MetadataField::Language,
            MetadataField::Genres,
            MetadataField::Tags,
            MetadataField::Abridgement,
            MetadataField::Identifiers,
            MetadataField::Credits,
            MetadataField::Series,
            MetadataField::Chapters,
        ],
        title: Some("The Final Empire".into()),
        subtitle: Some("Mistborn, Book 1".into()),
        description: Some("A world of ash.\n\nA heist.".into()),
        publisher: Some("Macmillan Audio".into()),
        published_at: Some("2009-02-28".into()),
        language: Some("English".into()),
        genres: vec!["Fantasy".into(), "Epic".into()],
        tags: vec!["heist".into()],
        abridgement: Abridgement::Unabridged,
        identifiers: vec![
            Identifier {
                scheme: IdentifierScheme::Asin,
                value: "B002UZMLXM".into(),
                marketplace: Some("us".into()),
            },
            Identifier {
                scheme: IdentifierScheme::Isbn,
                value: "9781427205391".into(),
                marketplace: None,
            },
        ],
        credits: vec![
            Credit {
                name: "Brandon Sanderson".into(),
                role: CreditRole::Author,
                ..Credit::default()
            },
            Credit {
                name: "Michael Kramer".into(),
                role: CreditRole::Narrator,
                ..Credit::default()
            },
        ],
        credit_roles: vec![CreditRole::Author, CreditRole::Narrator],
        series_entries: vec![SeriesEntry {
            name: "Mistborn".into(),
            position: Some("1".into()),
            store_series_id: None,
        }],
        chapters: vec![
            MetadataChapter {
                title: "Prologue".into(),
                start_ms: 0,
                depth: 0,
                ..MetadataChapter::default()
            },
            MetadataChapter {
                title: "Part One".into(),
                start_ms: 61_000,
                depth: 0,
                ..MetadataChapter::default()
            },
            MetadataChapter {
                title: "Chapter 1".into(),
                start_ms: 61_000,
                length_ms: Some(1_200_000),
                depth: 1,
            },
        ],
        ..MetadataFileRecord::default()
    };
    let seeds: Vec<(&str, MetadataFileRecord)> = vec![
        ("full.bin", full.clone()),
        ("empty.bin", MetadataFileRecord::default()),
        (
            "stated_empty.bin",
            MetadataFileRecord {
                present: vec![MetadataField::Genres, MetadataField::Credits],
                credit_roles: vec![CreditRole::Narrator],
                ..MetadataFileRecord::default()
            },
        ),
        (
            "outside_dialect.bin",
            MetadataFileRecord {
                present: vec![MetadataField::ExpressionKind, MetadataField::Duration],
                expression_kind: ExpressionKind::Dramatisation,
                duration_ms: Some(3_600_000),
                ..MetadataFileRecord::default()
            },
        ),
        (
            "value_not_present.bin",
            MetadataFileRecord {
                present: Vec::new(),
                ..full.clone()
            },
        ),
        (
            "role_not_stated.bin",
            MetadataFileRecord {
                credit_roles: vec![CreditRole::Author],
                ..full.clone()
            },
        ),
        (
            "bad_date.bin",
            MetadataFileRecord {
                published_at: Some("2023-02-29".into()),
                ..full.clone()
            },
        ),
        (
            "multiline_title.bin",
            MetadataFileRecord {
                title: Some("The\nFinal Empire".into()),
                ..full.clone()
            },
        ),
        (
            "chapters_out_of_order.bin",
            MetadataFileRecord {
                chapters: vec![
                    MetadataChapter {
                        title: "Late".into(),
                        start_ms: 10,
                        ..MetadataChapter::default()
                    },
                    MetadataChapter {
                        title: "Early".into(),
                        start_ms: 5,
                        ..MetadataChapter::default()
                    },
                ],
                ..full.clone()
            },
        ),
        (
            "duplicate_field.bin",
            MetadataFileRecord {
                present: vec![MetadataField::Title, MetadataField::Title],
                title: Some("Twice".into()),
                ..MetadataFileRecord::default()
            },
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/metadata_file_record");
    for (name, record) in seeds {
        let seed = encode_metadata_file_record_bytes(&record).expect("encode");
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(&dir).expect("corpus dir");
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/socket_request.rs"]
mod socket_request_oracle;

/// Mirrors `fuzz/fuzz_targets/socket_request.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_socket_request_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("socket_request") {
        socket_request_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no socket_request seed");
}

/// A `1`-prefixed Cap'n Proto `SocketConnectRequest` seed.
// Test helper: an encoding failure is the test failing.
#[allow(clippy::expect_used)]
fn capnp_socket_connect(request: &bookclerk_plugin_abi::SocketConnectRequest) -> Vec<u8> {
    let mut message = capnp::message::Builder::new_default();
    bookclerk_plugin_abi::write_socket_connect_request(message.init_root(), request)
        .expect("encode connect request");
    let mut seed = vec![1u8];
    seed.extend(capnp::serialize::write_message_to_words(&message));
    seed
}

/// A `2`-prefixed Cap'n Proto `SocketMessage` seed.
// Test helper: an encoding failure is the test failing.
#[allow(clippy::expect_used)]
fn capnp_socket_message(event: &bookclerk_plugin_abi::SocketMessage) -> Vec<u8> {
    let mut message = capnp::message::Builder::new_default();
    bookclerk_plugin_abi::write_socket_message(message.init_root(), event)
        .expect("encode socket message");
    let mut seed = vec![2u8];
    seed.extend(capnp::serialize::write_message_to_words(&message));
    seed
}

/// A `3`-prefixed Cap'n Proto `SocketHeartbeat` seed.
// Test helper: an encoding failure is the test failing.
#[allow(clippy::expect_used)]
fn capnp_socket_heartbeat(heartbeat: &bookclerk_plugin_abi::SocketHeartbeat) -> Vec<u8> {
    let mut message = capnp::message::Builder::new_default();
    bookclerk_plugin_abi::write_socket_heartbeat(message.init_root(), heartbeat)
        .expect("encode heartbeat");
    let mut seed = vec![3u8];
    seed.extend(capnp::serialize::write_message_to_words(&message));
    seed
}

/// Seeds for `socket_request`: accepted and refused URLs, connect requests,
/// deliveries and heartbeats. Byte 0 is `0` for a URL, `1` for a Cap'n Proto
/// `SocketConnectRequest`, `2` for a `SocketMessage` and `3` for a
/// `SocketHeartbeat`.
/// Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn socket_request_seeds_are_current() {
    use bookclerk_plugin_abi::{
        SocketAutoResponse, SocketConnectRequest, SocketFrame, SocketFrameMatch, SocketHeader,
        SocketHeartbeat, SocketMessage,
    };

    let beat = SocketHeartbeat {
        frame: SocketFrame::Text("{\"type\":\"ping\",\"seq\":42}".into()),
        interval_ms: 30_000,
        acks: vec![SocketFrameMatch::Json("{\"type\":\"pong\"}".into())],
        requests: vec![
            SocketFrameMatch::Json("{\"type\":\"ping\"}".into()),
            SocketFrameMatch::Exact(SocketFrame::Binary(vec![9])),
        ],
    };
    let mut beat_fast = beat.clone();
    beat_fast.interval_ms = 999;
    let mut beat_bad_json = beat.clone();
    beat_bad_json.acks = vec![SocketFrameMatch::Json("[]".into())];
    let url = |text: &str| {
        let mut seed = vec![0u8];
        seed.extend_from_slice(text.as_bytes());
        seed
    };
    let abs = SocketConnectRequest {
        url: "wss://abs.example.com/socket.io/?EIO=4&transport=websocket".into(),
        protocols: vec!["chat".into()],
        headers: vec![SocketHeader {
            name: "Authorization".into(),
            value: "Bearer token".into(),
        }],
        auto_responses: vec![SocketAutoResponse {
            request: SocketFrame::Text("2".into()),
            response: SocketFrame::Text("3".into()),
        }],
        attachment: b"{\"user\":\"u1\"}".to_vec(),
        trust_anchors: Vec::new(),
        server_name: String::new(),
    };
    let mut smuggled = abs.clone();
    smuggled.headers[0].name = "Sec-WebSocket-Key".into();
    let mut crlf = abs.clone();
    crlf.headers[0].value = "x\r\nX-Evil: 1".into();
    let mut heavy = abs.clone();
    heavy.attachment = vec![0; bookclerk_plugin_abi::MAX_SOCKET_ATTACHMENT_BYTES as usize + 1];
    let mut aliased = abs.clone();
    aliased.url = "ws://0x7f.1:13378/socket.io".into();
    let delivery = SocketMessage {
        socket: "s-1".into(),
        frame: SocketFrame::Text("42[\"item_updated\",{}]".into()),
        attachment: b"{}".to_vec(),
    };
    let mut bad_id = delivery.clone();
    bad_id.socket = "../s".into();
    let tunnel = SocketConnectRequest {
        url: "tls://connect.ngrok-agent.com:443".into(),
        protocols: vec!["h2".into(), "x-tunnel/1".into()],
        attachment: b"session".to_vec(),
        ..SocketConnectRequest::default()
    };
    let mut tunnel_headers = tunnel.clone();
    tunnel_headers.headers = abs.headers.clone();
    let mut tunnel_heartbeat = tunnel.clone();
    tunnel_heartbeat.auto_responses = abs.auto_responses.clone();
    let mut tunnel_alpn = tunnel.clone();
    tunnel_alpn.protocols = vec!["has space".into()];
    let mut anchored = tunnel.clone();
    anchored.trust_anchors = vec![vec![0x30, 0x03, 0x02, 0x01, 0x00]];
    let mut bad_anchor = tunnel.clone();
    bad_anchor.trust_anchors = vec![vec![0x30, 0x81, 0x05, 0, 0, 0, 0, 0]];
    let mut ws_anchor = abs.clone();
    ws_anchor.trust_anchors = anchored.trust_anchors.clone();
    let mut named = tunnel.clone();
    named.server_name = "h2.cftunnel.com".into();
    let mut named_ip = tunnel.clone();
    named_ip.server_name = "10.0.0.1".into();
    let mut ws_named = abs.clone();
    ws_named.server_name = named.server_name.clone();
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("url_wss.bin", url("wss://abs.example.com/socket.io/?EIO=4")),
        ("url_ws_port.bin", url("ws://10.0.0.5:13378/socket.io")),
        ("url_v6.bin", url("ws://[::1]:8080/")),
        ("url_credentials.bin", url("wss://user:pass@example.com")),
        ("url_backslash.bin", url("wss://exa\\mple.com/")),
        ("url_short_ipv4.bin", url("ws://127.1/")),
        ("url_https.bin", url("https://example.com")),
        ("url_tls.bin", url("tls://Connect.Example.com:443")),
        ("url_tls_v6.bin", url("tls://[::1]:7844")),
        ("url_tls_no_port.bin", url("tls://connect.example.com")),
        ("url_tls_path.bin", url("tls://connect.example.com:443/x")),
        ("connect_tls.bin", capnp_socket_connect(&tunnel)),
        (
            "connect_tls_headers.bin",
            capnp_socket_connect(&tunnel_headers),
        ),
        (
            "connect_tls_heartbeat.bin",
            capnp_socket_connect(&tunnel_heartbeat),
        ),
        (
            "connect_tls_bad_alpn.bin",
            capnp_socket_connect(&tunnel_alpn),
        ),
        ("connect_tls_anchor.bin", capnp_socket_connect(&anchored)),
        (
            "connect_tls_bad_anchor.bin",
            capnp_socket_connect(&bad_anchor),
        ),
        ("connect_ws_anchor.bin", capnp_socket_connect(&ws_anchor)),
        ("connect_tls_server_name.bin", capnp_socket_connect(&named)),
        (
            "connect_tls_server_name_ip.bin",
            capnp_socket_connect(&named_ip),
        ),
        (
            "connect_ws_server_name.bin",
            capnp_socket_connect(&ws_named),
        ),
        ("connect_abs.bin", capnp_socket_connect(&abs)),
        (
            "connect_smuggled_header.bin",
            capnp_socket_connect(&smuggled),
        ),
        ("connect_crlf_value.bin", capnp_socket_connect(&crlf)),
        ("connect_heavy_attachment.bin", capnp_socket_connect(&heavy)),
        ("connect_aliased_ipv4.bin", capnp_socket_connect(&aliased)),
        ("message.bin", capnp_socket_message(&delivery)),
        ("message_bad_id.bin", capnp_socket_message(&bad_id)),
        ("heartbeat.bin", capnp_socket_heartbeat(&beat)),
        ("heartbeat_too_fast.bin", capnp_socket_heartbeat(&beat_fast)),
        (
            "heartbeat_bad_json.bin",
            capnp_socket_heartbeat(&beat_bad_json),
        ),
        (
            "heartbeat_stop.bin",
            capnp_socket_heartbeat(&SocketHeartbeat::default()),
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/socket_request");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, seed) in seeds {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/storage_reply.rs"]
mod storage_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/storage_reply.rs` with the shared oracle.
// Test code: a failed read is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_storage_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("storage_reply") {
        storage_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no storage_reply seed");
}

/// A `deleteMany` reply (selector `1`) whose first outcome carries an error
/// with a struct where its `code` text belongs, built by hand because no
/// encoder writes one. The second outcome succeeds.
// Test code: a failed build is the test failing.
#[allow(clippy::expect_used)]
fn delete_many_struct_code_seed() -> Vec<u8> {
    use bookclerk_plugin_abi::plugin_capnp::{delete_many_result, move_many_request, plugin_error};

    // `MoveManyRequest` keeps a struct at pointer 0, where `PluginError`
    // keeps `code`: copied in as a `PluginError`, its code is unreadable.
    let mut fake = capnp::message::Builder::new_default();
    fake.init_root::<move_many_request::Builder<'_>>()
        .init_target()
        .init_pairs(0);
    let fake_error = fake
        .get_root_as_reader::<plugin_error::Reader<'_>>()
        .expect("struct root");
    let mut msg = capnp::message::Builder::new_default();
    let mut results = msg
        .init_root::<delete_many_result::Builder<'_>>()
        .init_results(2);
    let mut first = results.reborrow().get(0);
    first.set_key("a/1.m4b");
    first.set_error(fake_error).expect("copy error");
    results.reborrow().get(1).set_key("a/2.m4b");
    let mut out = vec![1];
    out.extend(capnp::serialize::write_message_to_words(&msg));
    out
}

/// The hand-built seed's failure survives decoding: a round trip cannot
/// catch a failure read as success, because the wrong reading round-trips.
// Test code: a failed decode is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn an_unreadable_error_code_never_decodes_as_success() {
    use bookclerk_plugin_abi::{decode_storage_reply_bytes, StorageReply, StorageReplyKind};

    let seed = delete_many_struct_code_seed();
    let reply =
        decode_storage_reply_bytes(StorageReplyKind::DeleteMany, &seed[1..]).expect("decodes");
    let StorageReply::DeleteMany(results) = reply else {
        panic!("a deleteMany reply");
    };
    assert_eq!(
        results[0]
            .error
            .as_ref()
            .map(bookclerk_plugin_abi::PluginError::wire_str),
        Some("unknown")
    );
    assert!(results[1].error.is_none());
}

/// Seeds for `storage_reply`: replies each validator accepts and one
/// breaking each rule. Byte 0 is `0` for a `moveMany` page, `1` for
/// `deleteMany`, `2` for `headMany`, `3` for `changes`, `4` for a hinted
/// `list` page, `5` for `translateKeys` and `6` for a `put` result. Refresh
/// with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn storage_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_storage_reply_bytes, ChangesPage, KeyOutcome, ListPage, MoveManyPage, ObjectChange,
        ObjectChangeKind, ObjectInfo, ObjectMetadata, PluginError, PutResult, StorageReply,
    };

    let seed = |selector: u8, reply: StorageReply| {
        let mut out = vec![selector];
        out.extend(encode_storage_reply_bytes(&reply).expect("encode seed"));
        out
    };
    let page = |keys: &[&str], next: Option<&str>| MoveManyPage {
        results: keys.iter().map(|k| KeyOutcome::ok(*k)).collect(),
        next_cursor: next.map(str::to_string),
        atomic: false,
        objects_moved: u64::try_from(keys.len()).expect("small"),
    };
    let changes = |cursor: &str, more: bool, keys: &[&str]| ChangesPage {
        changes: keys
            .iter()
            .map(|k| ObjectChange {
                key: (*k).to_string(),
                kind: ObjectChangeKind::Upserted,
                info: Some(ObjectInfo {
                    key: (*k).to_string(),
                    size: 3,
                    etag: Some("e1".into()),
                    modified_at_ms: Some(1_762_855_200_000),
                    version_id: None,
                    signature: Some("sig".into()),
                }),
            })
            .collect(),
        cursor: cursor.to_string(),
        more,
        complete: true,
        live_watch: false,
        feed_off: false,
    };
    let meta = |key: &str| ObjectMetadata {
        key: key.to_string(),
        size: 3,
        etag: Some("e1".into()),
        version_id: Some("v1".into()),
        ..ObjectMetadata::default()
    };
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        (
            "move_pairs.bin",
            seed(
                0,
                StorageReply::MoveMany(page(&["a/1.m4b", "a/2.m4b"], None)),
            ),
        ),
        (
            "move_prefix_page.bin",
            seed(0, StorageReply::MoveMany(page(&["a/1.m4b"], Some("c2")))),
        ),
        (
            "move_prefix_stuck_cursor.bin",
            seed(0, StorageReply::MoveMany(page(&["a/1.m4b"], Some("c1")))),
        ),
        (
            "move_outside_prefix.bin",
            seed(0, StorageReply::MoveMany(page(&["b/1.m4b"], None))),
        ),
        (
            "delete_many.bin",
            seed(
                1,
                StorageReply::DeleteMany(vec![
                    KeyOutcome::ok("a/1.m4b"),
                    KeyOutcome::failed("a/2.m4b", PluginError::conflict("busy")),
                ]),
            ),
        ),
        (
            "delete_many_reordered.bin",
            seed(
                1,
                StorageReply::DeleteMany(vec![
                    KeyOutcome::ok("a/2.m4b"),
                    KeyOutcome::ok("a/1.m4b"),
                ]),
            ),
        ),
        (
            "delete_many_struct_code.bin",
            delete_many_struct_code_seed(),
        ),
        (
            "head_many.bin",
            seed(2, StorageReply::HeadMany(vec![Some(meta("a/1.m4b")), None])),
        ),
        (
            "head_many_wrong_key.bin",
            seed(2, StorageReply::HeadMany(vec![None, Some(meta("a/9.m4b"))])),
        ),
        (
            "changes.bin",
            seed(3, StorageReply::Changes(changes("c2", true, &["a/1.m4b"]))),
        ),
        (
            "changes_stuck_cursor.bin",
            seed(3, StorageReply::Changes(changes("c1", true, &[]))),
        ),
        (
            "changes_empty_cursor.bin",
            seed(3, StorageReply::Changes(changes("", false, &[]))),
        ),
        (
            "changes_live_watch.bin",
            seed(
                3,
                StorageReply::Changes(ChangesPage {
                    live_watch: true,
                    ..changes("w1.id.3", false, &["a/2.m4b"])
                }),
            ),
        ),
        (
            "changes_feed_off.bin",
            seed(
                3,
                StorageReply::Changes(ChangesPage {
                    complete: false,
                    feed_off: true,
                    ..changes("none", false, &[])
                }),
            ),
        ),
        (
            "list_hinted.bin",
            seed(
                4,
                StorageReply::List(ListPage {
                    objects: vec![ObjectInfo {
                        key: "a/1.m4b".into(),
                        size: 3,
                        etag: Some("e1".into()),
                        modified_at_ms: Some(1),
                        version_id: Some("v1".into()),
                        signature: Some("sig".into()),
                    }],
                    next_cursor: None,
                    signatures_included: true,
                    modified_since_applied: true,
                }),
            ),
        ),
        (
            "translate_keys.bin",
            seed(
                5,
                StorageReply::TranslateKeys(vec!["a/1.m4b".into(), "a_/2_.m4b".into()]),
            ),
        ),
        (
            "translate_keys_escape.bin",
            seed(
                5,
                StorageReply::TranslateKeys(vec!["a/1.m4b".into(), "a\\..\\x".into()]),
            ),
        ),
        (
            "translate_keys_short.bin",
            seed(5, StorageReply::TranslateKeys(vec!["a/1.m4b".into()])),
        ),
        (
            "put_condition_checked_first.bin",
            seed(
                6,
                StorageReply::Put(PutResult {
                    key: "a/1.m4b".into(),
                    bytes_written: 9,
                    etag: Some("e1".into()),
                    sha256: Some(vec![7; 32]),
                    modified_at_ms: Some(1_700_000_000_000),
                    version_id: Some("v1".into()),
                    signature: Some("e1:9".into()),
                    condition_checked_first: true,
                }),
            ),
        ),
        (
            "put_enforced.bin",
            seed(
                6,
                StorageReply::Put(PutResult {
                    key: "a/1.m4b".into(),
                    bytes_written: 9,
                    etag: Some("e1".into()),
                    ..PutResult::default()
                }),
            ),
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/storage_reply");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, seed) in seeds {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/notify_address_body.rs"]
mod notify_address_body_oracle;

/// Mirrors `fuzz/fuzz_targets/notify_address_body.rs` with the shared
/// oracle; the seeds must include both accepted and refused bodies.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_notify_address_body_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("notify_address_body") {
        if notify_address_body_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    assert!(accepted > 0, "no notify_address_body seed was accepted");
    assert!(refused > 0, "every notify_address_body seed was accepted");
}

#[path = "../../../fuzz/oracles/notifier_reply.rs"]
mod notifier_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/notifier_reply.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_notifier_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("notifier_reply") {
        notifier_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no notifier_reply seed");
}

/// Writes `seed` to `fuzz/corpus/<target>/<name>` under `UPDATE_FUZZ_SEEDS=1`
/// and otherwise asserts the checked-in file matches it.
// Test code: failed I/O is the test failing.
#[allow(clippy::expect_used)]
fn assert_notify_seed(target: &str, name: &str, seed: &[u8]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target);
    let path = dir.join(name);
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
        std::fs::write(&path, seed).expect("write seed");
    }
    assert_eq!(
        std::fs::read(&path).expect("read seed"),
        seed,
        "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
        path.display()
    );
}

/// Deliverability seeds for `notifier_reply` (selector 2): a report with a
/// kept and a refused report link, multi-line and over-long text, skipped
/// advice and too many sources; a report over the check cap; and an
/// unsupported answer. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn notifier_reply_deliverability_seeds_are_current() {
    use bookclerk_plugin_abi::notifications::encode_notify_deliverability_reply_bytes;
    use bookclerk_plugin_abi::{
        NotifyCheckOutcome, NotifyDeliverabilityAdvice, NotifyDeliverabilityCheck,
        NotifyDeliverabilityReport, PluginError, PluginErrorCode,
    };

    let check = |service: &str, url: Option<&str>| NotifyDeliverabilityCheck {
        service: service.into(),
        outcome: NotifyCheckOutcome::Warning,
        summary: format!("line one\nline two {}", "y".repeat(1_100)),
        report_url: url.map(str::to_owned),
    };
    let report = NotifyDeliverabilityReport {
        checks: vec![
            check(
                "mail-tester.com",
                Some("https://www.mail-tester.com/acct-1"),
            ),
            check("Spoof", Some("https://user@evil.example/")),
            check("Plain", Some("http://example.com/")),
        ],
        advice: vec![NotifyDeliverabilityAdvice {
            outcome: NotifyCheckOutcome::Skipped,
            title: "Publish a DMARC record\u{202e}".into(),
            detail: "Add a TXT record at _dmarc.example.com.".into(),
            sources: (0..10).map(|n| format!("check {n}")).collect(),
        }],
    };
    let too_many = NotifyDeliverabilityReport {
        checks: (0..9).map(|n| check(&format!("c{n}"), None)).collect(),
        advice: Vec::new(),
    };
    let replies: Vec<(&str, Result<NotifyDeliverabilityReport, PluginError>)> = vec![
        ("deliverability_report.bin", Ok(report)),
        ("deliverability_too_many.bin", Ok(too_many)),
        (
            "deliverability_unsupported.bin",
            Err(PluginError::new(PluginErrorCode::Unsupported, "no check")),
        ),
    ];
    for (name, reply) in replies {
        let mut seed = vec![2];
        seed.extend(encode_notify_deliverability_reply_bytes(&reply).expect("encode"));
        assert_notify_seed("notifier_reply", name, &seed);
    }
}

/// Seeds for `notifier_reply`: sent replies with and without a usable
/// provider id, one per state, recipients that are fine, repeated, badly
/// keyed or too many, a rate limit with and past the hour cap, an unavailable
/// service, a permanent failure with a multi-line message, and address
/// documents that fit, repeat a key, use a bad key or a non-string value.
/// Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn notifier_reply_seeds_are_current() {
    use bookclerk_plugin_abi::notifications::encode_notify_send_reply_bytes;
    use bookclerk_plugin_abi::{
        NotifyRecipientResult, NotifySendState, NotifySent, PluginError, PluginErrorCode,
    };

    let recipient = |key: &str, state, code: Option<&str>| NotifyRecipientResult {
        recipient: key.into(),
        label: "a***@example.com".into(),
        state,
        code: code.map(str::to_owned),
    };
    let limited = |ms: u64| {
        let mut details = serde_json::Map::new();
        details.insert("retryAfterMs".into(), serde_json::Value::from(ms));
        PluginError {
            details: Some(details),
            ..PluginError::new(PluginErrorCode::RateLimited, "slow down")
        }
    };
    let replies: Vec<(&str, Result<NotifySent, PluginError>)> = vec![
        (
            "delivered.bin",
            Ok(NotifySent {
                provider_id: Some("msg-1234".into()),
                state: NotifySendState::Delivered,
                message_id: Some("<n1@example.com>".into()),
                ..NotifySent::default()
            }),
        ),
        ("delivered_no_id.bin", Ok(NotifySent::default())),
        (
            "delivered_place.bin",
            Ok(NotifySent {
                provider_id: Some("1234".into()),
                place: Some("discord:channel:5678".into()),
                ..NotifySent::default()
            }),
        ),
        (
            "delivered_bad_place.bin",
            Ok(NotifySent {
                place: Some("discord:channel:\u{202e}5678".into()),
                ..NotifySent::default()
            }),
        ),
        (
            "ambiguous.bin",
            Ok(NotifySent {
                state: NotifySendState::Ambiguous,
                message_id: Some("<n1@example.com>".into()),
                ..NotifySent::default()
            }),
        ),
        (
            "whole_rejected.bin",
            Ok(NotifySent {
                state: NotifySendState::Rejected,
                ..NotifySent::default()
            }),
        ),
        (
            "recipients.bin",
            Ok(NotifySent {
                recipients: vec![
                    recipient("k1", NotifySendState::Accepted, None),
                    recipient("k2", NotifySendState::Rejected, Some("550 5.1.1")),
                    recipient("k3", NotifySendState::Deferred, Some("450")),
                    recipient("k1", NotifySendState::Rejected, None),
                    recipient("k 4", NotifySendState::Accepted, None),
                    recipient("k5", NotifySendState::Rejected, Some("ada@example.com")),
                ],
                ..NotifySent::default()
            }),
        ),
        (
            "recipients_none_usable.bin",
            Ok(NotifySent {
                recipients: vec![recipient("", NotifySendState::Accepted, None)],
                ..NotifySent::default()
            }),
        ),
        (
            "recipients_too_many.bin",
            Ok(NotifySent {
                recipients: (0..51)
                    .map(|n| recipient(&format!("k{n}"), NotifySendState::Accepted, None))
                    .collect(),
                ..NotifySent::default()
            }),
        ),
        (
            "delivered_bad_id.bin",
            Ok(NotifySent {
                provider_id: Some("line\nbreak".into()),
                ..NotifySent::default()
            }),
        ),
        ("rate_limited.bin", Err(limited(5_000))),
        ("rate_limited_past_cap.bin", Err(limited(86_400_000))),
        (
            "unavailable.bin",
            Err(PluginError::new(
                PluginErrorCode::Unavailable,
                "502 from relay",
            )),
        ),
        (
            "failed_multiline.bin",
            Err(PluginError::new(
                PluginErrorCode::InvalidParams,
                format!("bad webhook\r\n{}", "x".repeat(600)),
            )),
        ),
    ];
    for (name, reply) in replies {
        let mut seed = vec![0];
        seed.extend(encode_notify_send_reply_bytes(&reply).expect("encode"));
        assert_notify_seed("notifier_reply", name, &seed);
    }
    for (name, text) in [
        (
            "address_ok.bin",
            r#"{"email":"ada@example.com","name":"Ada"}"#,
        ),
        (
            "address_extra_key.bin",
            r#"{"email":"ada@example.com","phone":"1"}"#,
        ),
        ("address_repeated.bin", r#"{"email":"a@x","email":"b@x"}"#),
        ("address_bad_key.bin", r#"{"Email":"ada@example.com"}"#),
        ("address_number.bin", r#"{"email":7}"#),
        ("address_blank_email.bin", r#"{"email":"  "}"#),
        ("address_array.bin", r#"["email"]"#),
    ] {
        let mut seed = vec![1];
        seed.extend_from_slice(text.as_bytes());
        assert_notify_seed("notifier_reply", name, &seed);
    }
}

#[path = "../../../fuzz/oracles/notify_raise.rs"]
mod notify_raise_oracle;

/// Mirrors `fuzz/fuzz_targets/notify_raise.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_notify_raise_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("notify_raise") {
        notify_raise_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no notify_raise seed");
}

/// Seeds for `notify_raise`: a full raise and one breaking each rule, as
/// JSON bodies and as Cap'n Proto messages. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn notify_raise_seeds_are_current() {
    use bookclerk_plugin_abi::notifications::encode_notify_raise_params_bytes;
    use bookclerk_plugin_abi::{NotificationAlertAction, NotificationField, NotifyRaiseParams};

    let full = NotifyRaiseParams {
        notification_type: "sync_failed".into(),
        fields: vec![NotificationField {
            name: "Account".into(),
            value: "ada@example.com".into(),
        }],
        patron_id: Some("p_42".into()),
        link_path: Some("/books/42".into()),
        group_key: Some("sync".into()),
        alert_action: NotificationAlertAction::Trigger,
        alert_key: Some("sync:acct".into()),
    };
    let raises = [
        ("full", full.clone()),
        (
            "qualified_type",
            NotifyRaiseParams {
                notification_type: "other:sync_failed".into(),
                ..full.clone()
            },
        ),
        (
            "protocol_relative_link",
            NotifyRaiseParams {
                link_path: Some("//evil.example/x".into()),
                ..full.clone()
            },
        ),
        (
            "alert_without_key",
            NotifyRaiseParams {
                alert_key: None,
                ..full.clone()
            },
        ),
        (
            "key_without_alert",
            NotifyRaiseParams {
                alert_action: NotificationAlertAction::None,
                ..full.clone()
            },
        ),
        (
            "blank_field_name",
            NotifyRaiseParams {
                fields: vec![NotificationField {
                    name: " ".into(),
                    value: "v".into(),
                }],
                ..full.clone()
            },
        ),
        (
            "patron_with_space",
            NotifyRaiseParams {
                patron_id: Some("p 42".into()),
                ..full.clone()
            },
        ),
        // The patron-scope parse: a canonical user id, and ones that name
        // a user another way or not at all.
        (
            "patron_user_id",
            NotifyRaiseParams {
                patron_id: Some("42".into()),
                ..full.clone()
            },
        ),
        (
            "patron_signed",
            NotifyRaiseParams {
                patron_id: Some("+42".into()),
                ..full.clone()
            },
        ),
        (
            "patron_leading_zero",
            NotifyRaiseParams {
                patron_id: Some("042".into()),
                ..full.clone()
            },
        ),
        (
            "patron_past_i64",
            NotifyRaiseParams {
                patron_id: Some("9223372036854775808".into()),
                ..full.clone()
            },
        ),
    ];
    for (name, raise) in raises {
        let mut json = vec![0];
        json.extend(serde_json::to_vec(&raise).expect("json"));
        assert_notify_seed("notify_raise", &format!("{name}.json.bin"), &json);
        let mut capnp = vec![1];
        capnp.extend(encode_notify_raise_params_bytes(&raise).expect("encode"));
        assert_notify_seed("notify_raise", &format!("{name}.capnp.bin"), &capnp);
    }
}

#[path = "../../../fuzz/oracles/notify_report.rs"]
mod notify_report_oracle;

/// Mirrors `fuzz/fuzz_targets/notify_report.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_notify_report_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("notify_report") {
        notify_report_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no notify_report seed");
}

/// Seeds for `notify_report`: full reports, and ones breaking each rule, as
/// JSON bodies and as Cap'n Proto messages. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn notify_report_seeds_are_current() {
    use bookclerk_plugin_abi::notifications::encode_notify_report_params_bytes;
    use bookclerk_plugin_abi::{NotifyDeliveryReport, NotifyReportKind, NotifyReportParams};

    let full = NotifyDeliveryReport {
        event_id: "evt_01".into(),
        kind: NotifyReportKind::Bounced,
        message: "<n1@example.com>".into(),
        recipient: Some("k1".into()),
        code: Some("550 5.1.1".into()),
        occurred_at_ms: 1_700_000_000_000,
    };
    let one = |report: NotifyDeliveryReport| NotifyReportParams {
        reports: vec![report],
    };
    let calls = [
        ("full", one(full.clone())),
        (
            "all_kinds",
            NotifyReportParams {
                reports: [
                    NotifyReportKind::Delivered,
                    NotifyReportKind::Delayed,
                    NotifyReportKind::Bounced,
                    NotifyReportKind::Complaint,
                ]
                .into_iter()
                .map(|kind| NotifyDeliveryReport {
                    kind,
                    recipient: None,
                    code: None,
                    ..full.clone()
                })
                .collect(),
            },
        ),
        ("empty", NotifyReportParams::default()),
        (
            "too_many",
            NotifyReportParams {
                reports: vec![NotifyDeliveryReport::default(); 101],
            },
        ),
        (
            "event_id_two_lines",
            one(NotifyDeliveryReport {
                event_id: "a\nb".into(),
                ..full.clone()
            }),
        ),
        (
            "message_blank",
            one(NotifyDeliveryReport {
                message: String::new(),
                ..full.clone()
            }),
        ),
        (
            "recipient_with_space",
            one(NotifyDeliveryReport {
                recipient: Some("k 1".into()),
                ..full.clone()
            }),
        ),
        (
            "code_with_address",
            one(NotifyDeliveryReport {
                code: Some("ada@example.com".into()),
                ..full.clone()
            }),
        ),
    ];
    for (name, call) in calls {
        let mut json = vec![0];
        json.extend(serde_json::to_vec(&call).expect("json"));
        assert_notify_seed("notify_report", &format!("{name}.json.bin"), &json);
        let mut capnp = vec![1];
        capnp.extend(encode_notify_report_params_bytes(&call).expect("encode"));
        assert_notify_seed("notify_report", &format!("{name}.capnp.bin"), &capnp);
    }
}

#[path = "../../../fuzz/oracles/webhook_message.rs"]
mod webhook_message_oracle;

/// Mirrors `fuzz/fuzz_targets/webhook_message.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_webhook_message_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("webhook_message") {
        webhook_message_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no webhook_message seed");
}

/// Seeds for `webhook_message`: byte 0 is `0` for a Cap'n Proto
/// `WebhookPullRequest`, `1` for a `WebhookAckRequest`, `2` for a
/// `WebhookDelivery`, `3` for a `WebhookResponse` and `4` for a
/// `WebhookRequest`. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn webhook_message_seeds_are_current() {
    use bookclerk_plugin_abi::{
        WebhookAckRequest, WebhookDelivery, WebhookHeader, WebhookPullRequest, WebhookRequest,
        WebhookResponse,
    };

    fn seed<F>(tag: u8, write: F) -> Vec<u8>
    where
        F: FnOnce(&mut capnp::message::Builder<capnp::message::HeapAllocator>),
    {
        let mut message = capnp::message::Builder::new_default();
        write(&mut message);
        let mut out = vec![tag];
        out.extend(capnp::serialize::write_message_to_words(&message));
        out
    }
    let pull = |request: WebhookPullRequest| {
        seed(0, |m| {
            bookclerk_plugin_abi::write_webhook_pull_request(m.init_root(), &request)
                .expect("encode pull");
        })
    };
    let ack = |request: WebhookAckRequest| {
        seed(1, |m| {
            bookclerk_plugin_abi::write_webhook_ack_request(m.init_root(), &request)
                .expect("encode ack");
        })
    };
    let delivery = |value: WebhookDelivery| {
        seed(2, |m| {
            bookclerk_plugin_abi::write_webhook_delivery(m.init_root(), &value)
                .expect("encode delivery");
        })
    };
    let response = |status: u16, content_type: Option<&str>, body: &[u8]| {
        let value = WebhookResponse {
            status,
            content_type: content_type.map(str::to_string),
            body: body.to_vec(),
        };
        seed(3, |m| {
            bookclerk_plugin_abi::write_webhook_response(m.init_root(), &value)
                .expect("encode response");
        })
    };
    let request = |name: &str| {
        let value = WebhookRequest {
            name: name.into(),
            received_at_unix_ms: 1_700_000_000_000,
            deadline_unix_ms: 1_700_000_002_500,
            headers: vec![WebhookHeader {
                name: "content-type".into(),
                value: "application/json".into(),
            }],
            body: b"{\"type\":1}".to_vec(),
        };
        seed(4, |m| {
            bookclerk_plugin_abi::write_webhook_request(m.init_root(), &value)
                .expect("encode request");
        })
    };
    let good_pull = WebhookPullRequest {
        name: "events".into(),
        batch_size: 10,
        visibility_timeout_ms: 30_000,
    };
    let good_ack = WebhookAckRequest {
        name: "events".into(),
        acks: vec!["l1".into()],
        retries: vec!["l2".into()],
    };
    let good_delivery = WebhookDelivery {
        lease_id: "l1".into(),
        received_at_unix_ms: 1_700_000_000_000,
        attempt: 1,
        headers: vec![WebhookHeader {
            name: "content-type".into(),
            value: "application/json".into(),
        }],
        body: b"{}".to_vec(),
    };
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("pull.bin", pull(good_pull.clone())),
        (
            "pull_zero_batch.bin",
            pull(WebhookPullRequest {
                batch_size: 0,
                ..good_pull.clone()
            }),
        ),
        (
            "pull_long_visibility.bin",
            pull(WebhookPullRequest {
                visibility_timeout_ms: bookclerk_plugin_abi::MAX_WEBHOOK_VISIBILITY_MS + 1,
                ..good_pull.clone()
            }),
        ),
        (
            "pull_bad_name.bin",
            pull(WebhookPullRequest {
                name: "Events".into(),
                ..good_pull
            }),
        ),
        ("ack.bin", ack(good_ack.clone())),
        (
            "ack_overlap.bin",
            ack(WebhookAckRequest {
                retries: vec!["l1".into()],
                ..good_ack.clone()
            }),
        ),
        (
            "ack_bad_lease.bin",
            ack(WebhookAckRequest {
                acks: vec!["../l".into()],
                ..good_ack
            }),
        ),
        (
            "response_json.bin",
            response(200, Some("application/json"), b"{\"type\":1}"),
        ),
        (
            "response_charset.bin",
            response(400, Some("Text/Plain; charset=UTF-8"), b"no"),
        ),
        (
            "response_html.bin",
            response(200, Some("text/html"), b"<script>"),
        ),
        ("response_redirect.bin", response(302, None, b"")),
        (
            "response_body_on_204.bin",
            response(204, Some("text/plain"), b"x"),
        ),
        ("response_untyped_body.bin", response(200, None, b"x")),
        ("request.bin", request("events")),
        ("request_bad_name.bin", request("../events")),
        ("delivery.bin", delivery(good_delivery.clone())),
        (
            "delivery_control_value.bin",
            delivery(WebhookDelivery {
                headers: vec![WebhookHeader {
                    name: "x-event".into(),
                    value: "a\u{1}b".into(),
                }],
                ..good_delivery
            }),
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/webhook_message");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }

    for (name, seed) in seeds {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/origin_request.rs"]
mod origin_request_oracle;

/// Mirrors `fuzz/fuzz_targets/origin_request.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_origin_request_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("origin_request") {
        origin_request_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no origin_request seed");
}

/// Seeds for `origin_request`: framed bodies, request and response heads
/// and ingress origins, accepted and refused. Byte 0 is `0` for a framed
/// `POST /origin/fetch` body, `1` for request JSON, `2` for response JSON
/// and `3` for an origin. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn origin_request_seeds_are_current() {
    use bookclerk_plugin_abi::origin::encode_origin_frame;
    use bookclerk_plugin_abi::{OriginHeader, OriginRequest};

    let tagged = |tag: u8, bytes: &[u8]| {
        let mut seed = vec![tag];
        seed.extend_from_slice(bytes);
        seed
    };
    let header = |name: &str, value: &str| OriginHeader {
        name: name.into(),
        value: value.into(),
    };
    let request = OriginRequest {
        method: "POST".into(),
        target: "/api/library/works?page=2".into(),
        headers: vec![
            header("content-type", "application/json"),
            header("cookie", "session=abc"),
            header("Host", "evil.example"),
            header("x-forwarded-for", "198.51.100.1"),
        ],
        client_address: Some("203.0.113.9".into()),
    };
    let framed = |request: &OriginRequest, body: &[u8]| {
        let mut out = encode_origin_frame(request).expect("frame");
        out.extend_from_slice(body);
        tagged(0, &out)
    };
    let json = |request: &OriginRequest| tagged(1, &serde_json::to_vec(request).expect("json"));
    let mut hop = request.clone();
    hop.headers.push(header("Transfer-Encoding", "chunked"));
    let mut absolute = request.clone();
    absolute.target = "https://evil.example/".into();
    let mut scheme_relative = request.clone();
    scheme_relative.target = "//evil.example/".into();
    let mut crlf = request.clone();
    crlf.headers[1].value = "a\r\nset-cookie: x=1".into();
    let mut v6 = request.clone();
    v6.client_address = Some("2001:db8::1".into());
    let mut bad_client = request.clone();
    bad_client.client_address = Some("203.0.113.9:443".into());
    let whole = framed(&request, b"{\"a\":1}");
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("frame_post_with_body.bin", whole.clone()),
        ("frame_partial_head.bin", whole[..12].to_vec()),
        ("frame_oversized_length.bin", tagged(0, &[0xff, 0xff, 0xff, 0xff, b'{'])),
        ("frame_hop_by_hop.bin", framed(&hop, b"")),
        ("request_json.bin", json(&request)),
        ("request_absolute_target.bin", json(&absolute)),
        ("request_scheme_relative.bin", json(&scheme_relative)),
        ("request_crlf_value.bin", json(&crlf)),
        ("request_v6_client.bin", json(&v6)),
        ("request_client_with_port.bin", json(&bad_client)),
        ("request_not_json.bin", tagged(1, b"GET / HTTP/1.1")),
        (
            "response_ok.bin",
            tagged(
                2,
                br#"{"status":200,"headers":[{"name":"set-cookie","value":"a=1"},{"name":"set-cookie","value":"b=2"}]}"#,
            ),
        ),
        ("response_bad_status.bin", tagged(2, br#"{"status":42,"headers":[]}"#)),
        (
            "response_upgrade.bin",
            tagged(2, br#"{"status":101,"headers":[{"name":"upgrade","value":"websocket"}]}"#),
        ),
        ("origin_ok.bin", tagged(3, b"https://lib.example.net")),
        ("origin_punycode.bin", tagged(3, b"https://xn--bcher-kva.example")),
        ("origin_port.bin", tagged(3, b"https://lib.example.net:8443")),
        ("origin_ipv4.bin", tagged(3, b"https://10.0.0.1")),
        ("origin_hex_top.bin", tagged(3, b"https://a.0x7f")),
        ("origin_uppercase.bin", tagged(3, b"https://Lib.Example.net")),
        ("origin_userinfo.bin", tagged(3, b"https://user@lib.example.net")),
        ("origin_http.bin", tagged(3, b"http://lib.example.net")),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/origin_request");
    std::fs::create_dir_all(&dir).expect("corpus dir");
    for (name, seed) in seeds {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/sign_in_answer.rs"]
mod sign_in_answer_oracle;

/// Mirrors `fuzz/fuzz_targets/sign_in_answer.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_sign_in_answer_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("sign_in_answer") {
        sign_in_answer_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no sign_in_answer seed");
}

/// Seeds for `sign_in_answer`: targets and URLs under the sign-in path and
/// ones that try to leave it, guest answers that pass and ones that set a
/// cookie, repeat a field or redirect away, and browser header lines with
/// credentials and forwarding fields. Byte 0 is `0` for a target, `1` for
/// a URL, `2` for an answer's JSON, `3` for header lines and `4` for a
/// submitted form. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn sign_in_answer_seeds_are_current() {
    use bookclerk_plugin_abi::{
        OriginHeader, SignInField, SignInFieldKind, SignInFieldOption, SignInForm, SignInResponse,
    };
    use sign_in_answer_oracle::PATH;

    let tagged = |tag: u8, bytes: &[u8]| {
        let mut seed = vec![tag];
        seed.extend_from_slice(bytes);
        seed
    };
    let text = |tag: u8, value: String| tagged(tag, value.as_bytes());
    let answer_with = |status: u16, headers: &[(&str, &str)], body: &[u8], finished: bool| {
        let response = SignInResponse {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| OriginHeader {
                    name: (*name).into(),
                    value: (*value).into(),
                })
                .collect(),
            body: body.to_vec(),
            finished,
            form: vec![],
        };
        tagged(2, &serde_json::to_vec(&response).expect("json"))
    };
    let answer =
        |status, headers: &[(&str, &str)], body: &[u8]| answer_with(status, headers, body, false);
    let form_with = |action: &str, field_name: &str| {
        let field = |name: &str, kind| SignInField {
            name: name.into(),
            label: "Label".into(),
            kind,
            value: None,
            options: vec![],
        };
        let response = SignInResponse {
            status: 200,
            form: vec![SignInForm {
                action: action.into(),
                note: None,
                error: Some("Your password is incorrect".into()),
                fields: vec![
                    SignInField {
                        value: Some("us".into()),
                        options: vec![SignInFieldOption {
                            value: "us".into(),
                            label: "US".into(),
                        }],
                        ..field("marketplace", SignInFieldKind::Choice)
                    },
                    field(field_name, SignInFieldKind::Username),
                    field("password", SignInFieldKind::Password),
                ],
                submit_label: "Sign in".into(),
                other_label: Some("Another way".into()),
            }],
            ..SignInResponse::default()
        };
        tagged(2, &serde_json::to_vec(&response).expect("json"))
    };
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        (
            "submitted_form.bin",
            tagged(4, b"marketplace=us&username.email=a%40example.com&password.password=p%26w+x"),
        ),
        (
            "submitted_other.bin",
            tagged(4, b"marketplace=us&username.email=a&password.password=b&other=1"),
        ),
        (
            "submitted_plain.bin",
            tagged(4, b"email=a&password=b&username=%zz"),
        ),
        ("form_ok.bin", form_with(&format!("{PATH}/__start"), "email")),
        ("form_away.bin", form_with("/api/auth/login", "email")),
        ("form_markup_name.bin", form_with(PATH, "a\"><script>")),
        ("form_other_name.bin", form_with(PATH, "other")),
        ("target_page.bin", text(0, PATH.into())),
        ("target_subpage.bin", text(0, format!("{PATH}/ap/signin?openid=1"))),
        ("target_query_dots.bin", text(0, format!("{PATH}?next=/../x"))),
        ("target_dot_dot.bin", text(0, format!("{PATH}/../../library/acquire"))),
        ("target_encoded_dot.bin", text(0, format!("{PATH}/%2e%2e/x"))),
        ("target_backslash.bin", text(0, format!("{PATH}/..\\..\\status"))),
        ("target_sibling.bin", text(0, format!("{PATH}x/y"))),
        ("target_other.bin", text(0, "/api/status".into())),
        ("url_landing.bin", text(1, PATH.into())),
        ("url_https.bin", text(1, "https://www.amazon.com/ap/signin?x=1".into())),
        ("url_http.bin", text(1, "http://www.amazon.com/".into())),
        ("url_userinfo.bin", text(1, "https://user@evil.example/".into())),
        ("url_javascript.bin", text(1, "javascript:alert(1)".into())),
        ("url_scheme_relative.bin", text(1, "//evil.example/".into())),
        (
            "answer_ok.bin",
            answer(200, &[("Content-Type", "text/html"), ("X-Frame", "1")], b"<p>hi</p>"),
        ),
        (
            "answer_finished.bin",
            answer_with(200, &[("Content-Type", "text/html")], b"<p>done</p>", true),
        ),
        (
            "answer_redirect.bin",
            answer(302, &[("Location", &format!("{PATH}/ap/mfa"))], b""),
        ),
        (
            "answer_set_cookie.bin",
            answer(200, &[("set-cookie", "session=x; Path=/")], b""),
        ),
        (
            "answer_redirect_away.bin",
            answer(302, &[("location", "/api/library/acquire")], b""),
        ),
        (
            "answer_repeat.bin",
            answer(200, &[("content-type", "a/b"), ("Content-Type", "c/d")], b""),
        ),
        ("answer_bad_status.bin", answer(101, &[], b"")),
        (
            "answer_crlf.bin",
            answer(200, &[("content-type", "text/html\r\nset-cookie: x=1")], b""),
        ),
        (
            "headers_mixed.bin",
            tagged(
                3,
                b"Accept:text/html\nCookie:session=abc\nAuthorization:Bearer t\nHost:evil\nX-Forwarded-For:1.2.3.4\nOrigin:null\nContent-Type:application/x-www-form-urlencoded\nbad name:x\nUser-Agent:Firefox",
            ),
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/sign_in_answer");
    std::fs::create_dir_all(&dir).expect("corpus dir");
    for (name, seed) in seeds {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/ai_run_reply.rs"]
mod ai_run_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/ai_run_reply.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_ai_run_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("ai_run_reply") {
        ai_run_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no ai_run_reply seed");
}

/// Seeds for `ai_run_reply`: a reply that fits its run and ones with a
/// missing vector, a number that is not finite, another vector length,
/// another revision, a model name, and fallbacks that repeat or point past
/// the input; then a listing that passes and ones breaking each listing
/// rule. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn ai_run_reply_seeds_are_current() {
    use bookclerk_plugin_abi::ai::{
        encode_ai_models_reply_bytes, encode_ai_run_reply_bytes, pack_embedding_vectors,
    };
    use bookclerk_plugin_abi::{
        AiModel, AiModelList, AiOutput, AiRunOk, AiTask, AiTextEmbeddingsOutput, PluginError,
        PluginErrorCode,
    };

    let reply = |vectors: &[Vec<f32>], dimensions: u32| AiRunOk {
        output: AiOutput {
            text_embeddings: AiTextEmbeddingsOutput {
                dimensions,
                vectors: pack_embedding_vectors(vectors),
                revision: ai_run_reply_oracle::REVISION.into(),
                fallbacks: Vec::new(),
            },
            speech_to_text: Default::default(),
        },
        model: None,
    };
    let two = vec![vec![0.25_f32, -0.5, 1.0], vec![0.0, 0.125, -1.0]];
    let good = reply(&two, 3);
    let with = |change: &dyn Fn(&mut AiRunOk)| {
        let mut changed = good.clone();
        change(&mut changed);
        changed
    };
    // Each case: name, texts sent, vector length listed, reply.
    let runs: Vec<(&str, u8, u16, Result<AiRunOk, PluginError>)> = vec![
        ("run_ok.bin", 2, 3, Ok(good.clone())),
        ("run_missing_vector.bin", 3, 3, Ok(good.clone())),
        ("run_no_texts.bin", 0, 3, Ok(reply(&[], 3))),
        ("run_other_length.bin", 2, 4, Ok(good.clone())),
        (
            "run_nan.bin",
            2,
            3,
            Ok(reply(&[vec![0.0, f32::NAN, 0.0], vec![0.0; 3]], 3)),
        ),
        (
            "run_infinite.bin",
            1,
            2,
            Ok(reply(&[vec![f32::INFINITY, 0.0]], 2)),
        ),
        (
            "run_other_revision.bin",
            2,
            3,
            Ok(with(&|r| {
                r.output.text_embeddings.revision = "sha256:other".into();
            })),
        ),
        (
            "run_names_model.bin",
            2,
            3,
            Ok(with(&|r| r.model = Some("@other/model".into()))),
        ),
        (
            "run_fallbacks.bin",
            2,
            3,
            Ok(with(&|r| r.output.text_embeddings.fallbacks = vec![0, 1])),
        ),
        (
            "run_fallback_repeats.bin",
            2,
            3,
            Ok(with(&|r| r.output.text_embeddings.fallbacks = vec![1, 1])),
        ),
        (
            "run_fallback_past_input.bin",
            2,
            3,
            Ok(with(&|r| r.output.text_embeddings.fallbacks = vec![2])),
        ),
        (
            "run_ragged_bytes.bin",
            2,
            3,
            Ok(with(&|r| r.output.text_embeddings.vectors.push(0))),
        ),
        (
            "run_error.bin",
            2,
            3,
            Err(PluginError::new(
                PluginErrorCode::Unavailable,
                "model not loaded",
            )),
        ),
    ];
    for (name, texts, listed, reply) in runs {
        let mut seed = vec![0, texts];
        seed.extend(listed.to_le_bytes());
        seed.extend(encode_ai_run_reply_bytes(&reply).expect("encode"));
        assert_notify_seed("ai_run_reply", name, &seed);
    }

    let model = AiModel {
        model_id: "bekko-a8m".into(),
        task: AiTask::TextEmbeddings,
        revision: "sha256:0123abcd".into(),
        dimensions: Some(384),
        max_tokens: Some(512),
        languages: vec!["en".into(), "de".into(), "pt-BR".into()],
        max_audio_ms: None,
        word_times: false,
    };
    let listing = |change: &dyn Fn(&mut AiModel)| {
        let mut changed = model.clone();
        change(&mut changed);
        AiModelList {
            models: vec![changed],
        }
    };
    let listings: Vec<(&str, AiModelList)> = vec![
        ("models_ok.bin", listing(&|_| {})),
        ("models_empty.bin", AiModelList { models: Vec::new() }),
        (
            "models_twice.bin",
            AiModelList {
                models: vec![model.clone(), model.clone()],
            },
        ),
        (
            "models_bad_id.bin",
            listing(&|m| m.model_id = "Bekko/a8m".into()),
        ),
        (
            "models_revision_space.bin",
            listing(&|m| m.revision = "rev 1".into()),
        ),
        ("models_no_length.bin", listing(&|m| m.dimensions = None)),
        (
            "models_long_vectors.bin",
            listing(&|m| m.dimensions = Some(4_097)),
        ),
        ("models_no_tokens.bin", listing(&|m| m.max_tokens = Some(0))),
        (
            "models_language_twice.bin",
            listing(&|m| m.languages = vec!["en".into(), "EN".into()]),
        ),
        (
            "models_bad_language.bin",
            listing(&|m| m.languages = vec!["english language".into()]),
        ),
    ];
    for (name, list) in listings {
        let mut seed = vec![1];
        seed.extend(encode_ai_models_reply_bytes(&Ok(list)).expect("encode"));
        assert_notify_seed("ai_run_reply", name, &seed);
    }

    let speech_model = AiModel {
        model_id: "parakeet-v3".into(),
        task: AiTask::SpeechToText,
        revision: "sha256:0123abcd".into(),
        dimensions: None,
        max_tokens: None,
        languages: vec!["en".into(), "de".into()],
        max_audio_ms: Some(30_000),
        word_times: true,
    };
    let speech_listing = |change: &dyn Fn(&mut AiModel)| {
        let mut changed = speech_model.clone();
        change(&mut changed);
        AiModelList {
            models: vec![changed],
        }
    };
    let speech_listings: Vec<(&str, AiModelList)> = vec![
        ("models_speech_ok.bin", speech_listing(&|_| {})),
        (
            "models_speech_no_audio_limit.bin",
            speech_listing(&|m| m.max_audio_ms = None),
        ),
        (
            "models_speech_long_audio.bin",
            speech_listing(&|m| m.max_audio_ms = Some(60_001)),
        ),
    ];
    for (name, list) in speech_listings {
        let mut seed = vec![1];
        seed.extend(encode_ai_models_reply_bytes(&Ok(list)).expect("encode"));
        assert_notify_seed("ai_run_reply", name, &seed);
    }
}

/// Seeds for the speech-to-text case of `ai_run_reply`: a reply that
/// passes, silence, and ones breaking each rule on the text, the words and
/// the facts beside them. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn ai_speech_reply_seeds_are_current() {
    use bookclerk_plugin_abi::ai::encode_ai_run_reply_bytes;
    use bookclerk_plugin_abi::{
        AiOutput, AiRunOk, AiSpeechToTextOutput, AiSpeechWord, AiTextEmbeddingsOutput,
    };

    let word = |text: &str, start_ms: u32, end_ms: u32| AiSpeechWord {
        text: text.into(),
        start_ms,
        end_ms,
    };
    let good = AiRunOk {
        output: AiOutput {
            text_embeddings: AiTextEmbeddingsOutput::default(),
            speech_to_text: AiSpeechToTextOutput {
                text: "It was a bright cold day.".into(),
                words: vec![
                    word("It", 80, 240),
                    word("was", 240, 400),
                    word("a", 400, 480),
                    word("bright", 480, 880),
                    word("cold", 880, 1_200),
                    word("day.", 1_200, 1_600),
                ],
                language: Some("en".into()),
                revision: ai_run_reply_oracle::REVISION.into(),
                confidence: Some(93),
            },
        },
        model: None,
    };
    let with = |change: &dyn Fn(&mut AiSpeechToTextOutput)| {
        let mut changed = good.clone();
        change(&mut changed.output.speech_to_text);
        changed
    };
    // Each case: name, whether the model listed word times, audio length in
    // milliseconds, reply.
    let runs: Vec<(&str, bool, u16, AiRunOk)> = vec![
        ("speech_ok.bin", true, 2_000, good.clone()),
        (
            "speech_silence.bin",
            true,
            2_000,
            with(&|o| {
                o.text.clear();
                o.words.clear();
                o.language = None;
                o.confidence = None;
            }),
        ),
        (
            "speech_no_word_times.bin",
            false,
            2_000,
            with(&|o| o.words.clear()),
        ),
        ("speech_words_not_listed.bin", false, 2_000, good.clone()),
        ("speech_word_past_audio.bin", true, 1_500, good.clone()),
        (
            "speech_word_goes_back.bin",
            true,
            2_000,
            with(&|o| o.words.swap(1, 2)),
        ),
        (
            "speech_word_ends_first.bin",
            true,
            2_000,
            with(&|o| o.words[0] = word("It", 240, 80)),
        ),
        (
            "speech_empty_word.bin",
            true,
            2_000,
            with(&|o| o.words[2].text.clear()),
        ),
        (
            "speech_words_without_text.bin",
            true,
            2_000,
            with(&|o| o.text.clear()),
        ),
        (
            "speech_line_break.bin",
            true,
            2_000,
            with(&|o| o.text = "It was\na bright cold day.".into()),
        ),
        (
            "speech_other_revision.bin",
            true,
            2_000,
            with(&|o| o.revision = "sha256:other".into()),
        ),
        (
            "speech_bad_language.bin",
            true,
            2_000,
            with(&|o| o.language = Some("english language".into())),
        ),
        (
            "speech_too_sure.bin",
            true,
            2_000,
            with(&|o| o.confidence = Some(101)),
        ),
        ("speech_with_vectors.bin", true, 2_000, {
            let mut both = good.clone();
            both.output.text_embeddings.dimensions = 2;
            both
        }),
        ("speech_names_model.bin", true, 2_000, {
            let mut named = good.clone();
            named.model = Some("@other/model".into());
            named
        }),
    ];
    for (name, word_times, audio_ms, reply) in runs {
        let mut seed = vec![2, u8::from(word_times)];
        seed.extend(audio_ms.to_le_bytes());
        seed.extend(encode_ai_run_reply_bytes(&Ok(reply)).expect("encode"));
        assert_notify_seed("ai_run_reply", name, &seed);
    }
}

#[path = "../../../fuzz/oracles/ai_run.rs"]
mod ai_run_oracle;

/// Mirrors `fuzz/fuzz_targets/ai_run.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_ai_run_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("ai_run") {
        ai_run_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no ai_run seed");
}

/// Seeds for `ai_run`: a run by model name, one by task alias, and ones
/// breaking each rule, as JSON bodies and as Cap'n Proto messages. Refresh
/// with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn ai_run_seeds_are_current() {
    use bookclerk_plugin_abi::ai::encode_ai_run_params_bytes;
    use bookclerk_plugin_abi::{
        AiEmbedText, AiInput, AiRunParams, AiSpeechToTextInput, AiTextEmbeddingsInput, AiTextRole,
    };

    let run = |model: &str, texts: Vec<AiEmbedText>| AiRunParams {
        model: model.into(),
        input: AiInput {
            text_embeddings: AiTextEmbeddingsInput { texts },
            speech_to_text: Default::default(),
        },
    };
    let text = |text: &str, role| AiEmbedText {
        text: text.into(),
        role,
    };
    let pair = || {
        vec![
            text("A detective in Victorian London", AiTextRole::Document),
            text("cosy mysteries", AiTextRole::Query),
        ]
    };
    let runs = [
        ("named", run("@embedder/bekko-a8m", pair())),
        ("alias", run("@library/text-embeddings", pair())),
        ("unknown_alias", run("@library/transcription", pair())),
        ("bare_name", run("bekko-a8m", pair())),
        ("bad_plugin", run("@Embedder/bekko-a8m", pair())),
        ("nested_model", run("@embedder/a/b", pair())),
        ("no_texts", run("@embedder/bekko-a8m", Vec::new())),
        (
            "empty_text",
            run("@embedder/bekko-a8m", vec![text("", AiTextRole::Document)]),
        ),
        (
            "too_many_texts",
            run(
                "@embedder/bekko-a8m",
                (0..65).map(|_| text("t", AiTextRole::Document)).collect(),
            ),
        ),
    ];
    for (name, params) in runs {
        let mut json = vec![0];
        json.extend(serde_json::to_vec(&params).expect("json"));
        assert_notify_seed("ai_run", &format!("{name}.json.bin"), &json);
        let mut capnp = vec![1];
        capnp.extend(encode_ai_run_params_bytes(&params).expect("encode"));
        assert_notify_seed("ai_run", &format!("{name}.capnp.bin"), &capnp);
    }

    // Speech to text: a tenth of a second of audio, then each broken rule.
    let speech = |model: &str, change: &dyn Fn(&mut AiSpeechToTextInput)| {
        let mut input = AiSpeechToTextInput {
            audio: vec![0; 3_200],
            language: Some("en".into()),
            hints: vec!["Winston Smith".into(), "Oceania".into()],
        };
        change(&mut input);
        AiRunParams {
            model: model.into(),
            input: AiInput {
                text_embeddings: AiTextEmbeddingsInput::default(),
                speech_to_text: input,
            },
        }
    };
    let both = {
        let mut run = speech("@transcriber/parakeet-v3", &|_| {});
        run.input.text_embeddings.texts = pair();
        run
    };
    let speech_runs = [
        ("speech_named", speech("@transcriber/parakeet-v3", &|_| {})),
        ("speech_alias", speech("@library/speech-to-text", &|_| {})),
        (
            "speech_other_alias",
            speech("@library/text-embeddings", &|_| {}),
        ),
        (
            "speech_bare",
            speech("@transcriber/parakeet-v3", &|i| {
                i.language = None;
                i.hints.clear();
            }),
        ),
        (
            "speech_no_audio",
            speech("@transcriber/parakeet-v3", &|i| i.audio.clear()),
        ),
        (
            "speech_half_sample",
            speech("@transcriber/parakeet-v3", &|i| i.audio.push(0)),
        ),
        (
            "speech_bad_language",
            speech("@transcriber/parakeet-v3", &|i| {
                i.language = Some("en_US".into());
            }),
        ),
        (
            "speech_empty_hint",
            speech("@transcriber/parakeet-v3", &|i| i.hints.push(String::new())),
        ),
        (
            "speech_hint_line_break",
            speech("@transcriber/parakeet-v3", &|i| {
                i.hints.push("Winston\nSmith".into());
            }),
        ),
        (
            "speech_long_hint",
            speech("@transcriber/parakeet-v3", &|i| {
                i.hints.push("a".repeat(129));
            }),
        ),
        (
            "speech_too_many_hints",
            speech("@transcriber/parakeet-v3", &|i| {
                i.hints = (0..65).map(|n| format!("name {n}")).collect();
            }),
        ),
        ("speech_and_texts", both),
    ];
    for (name, params) in speech_runs {
        let mut json = vec![0];
        json.extend(serde_json::to_vec(&params).expect("json"));
        assert_notify_seed("ai_run", &format!("{name}.json.bin"), &json);
        let mut capnp = vec![1];
        capnp.extend(encode_ai_run_params_bytes(&params).expect("encode"));
        assert_notify_seed("ai_run", &format!("{name}.capnp.bin"), &capnp);
    }
}

#[path = "../../../fuzz/oracles/provision_reply.rs"]
mod provision_reply_oracle;

#[test]
fn fuzz_corpus_provision_reply_holds_the_oracle() {
    for path in corpus_files("provision_reply") {
        let data = std::fs::read(&path).expect("read");
        provision_reply_oracle::check(&data);
    }
}

/// The host's verdict on one wire-form `provision_reply` seed: `Some(true)`
/// accepted, `Some(false)` refused by the checker, `None` a plugin error.
// Test helper: a missing or unreadable seed is a failed test.
#[allow(clippy::expect_used)]
fn provision_seed_verdict(name: &str) -> Option<bool> {
    use bookclerk_plugin_abi::provision::{
        check_provisioned, decode_provision_reply_bytes, ProvisionOutputs,
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/provision_reply")
        .join(name);
    let data = std::fs::read(&path).expect("read seed");
    let (&selector, rest) = data.split_first().expect("non-empty seed");
    let outputs = ProvisionOutputs {
        settings: ["account_id", "bucket", "jurisdiction"]
            .into_iter()
            .map(String::from)
            .collect(),
        secrets: ["access_key_id", "secret_access_key"]
            .into_iter()
            .map(String::from)
            .collect(),
    };
    let grant = (selector & 2 != 0).then_some("grant-token-xyz");
    let provisioned = decode_provision_reply_bytes(rest).expect("decodes").ok()?;
    Some(check_provisioned(&provisioned, &outputs, grant).is_ok())
}

#[test]
fn provision_reply_seeds_mean_what_they_say() {
    assert_eq!(provision_seed_verdict("wire_ok"), Some(true));
    assert_eq!(provision_seed_verdict("wire_ok_with_grant"), Some(true));
    assert_eq!(provision_seed_verdict("wire_refused"), None);
    assert_eq!(provision_seed_verdict("wire_grant_in_summary"), Some(false));
    assert_eq!(
        provision_seed_verdict("wire_undeclared_setting"),
        Some(false)
    );
}

#[path = "../../../fuzz/oracles/delete_if_match.rs"]
mod delete_if_match_oracle;

#[path = "fuzz_corpus/delete_if_match.rs"]
mod delete_if_match;

#[path = "../../../fuzz/oracles/observability_reply.rs"]
mod observability_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/observability_reply.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_observability_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("observability_reply") {
        observability_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no observability_reply seed");
}

/// Seeds for `observability_reply`: each outcome arm, a partial success
/// over the batch, an over-long multi-line message, a wait past the cap,
/// and retried and refused plugin errors. Each seed is the record count
/// (four bytes, little endian) then the reply. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn observability_reply_seeds_are_current() {
    use bookclerk_plugin_abi::observability::encode_observability_reply_bytes;
    use bookclerk_plugin_abi::{
        ObservabilityOutcome, ObservabilityPartial, ObservabilityRetry, PluginError,
        PluginErrorCode,
    };

    let long = format!("line one\nline two {}", "é".repeat(700));
    let replies: Vec<(&str, u32, Result<ObservabilityOutcome, PluginError>)> = vec![
        ("ok.bin", 3, Ok(ObservabilityOutcome::Ok)),
        (
            "partial_over_batch.bin",
            4,
            Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
                rejected_records: 99,
                message: Some("too old\r\n".into()),
            })),
        ),
        (
            "retry_long_wait.bin",
            1,
            Ok(ObservabilityOutcome::Retry(ObservabilityRetry {
                retry_after_ms: Some(u32::MAX),
                message: Some("HTTP 429".into()),
            })),
        ),
        (
            "retry_no_wait.bin",
            1,
            Ok(ObservabilityOutcome::Retry(ObservabilityRetry {
                retry_after_ms: None,
                message: None,
            })),
        ),
        ("failed_long.bin", 2, Ok(ObservabilityOutcome::Failed(long))),
        (
            "error_rate_limited.bin",
            1,
            Err(PluginError::new(PluginErrorCode::RateLimited, "busy")),
        ),
        (
            "error_forbidden.bin",
            1,
            Err(PluginError::new(
                PluginErrorCode::Forbidden,
                "signal not granted",
            )),
        ),
    ];
    for (name, records, reply) in replies {
        let mut seed = records.to_le_bytes().to_vec();
        seed.extend(encode_observability_reply_bytes(&reply).expect("encode"));
        assert_notify_seed("observability_reply", name, &seed);
    }
}

#[path = "../../../fuzz/oracles/observability_hot_rows.rs"]
mod observability_hot_rows_oracle;

/// Mirrors `fuzz/fuzz_targets/observability_hot_rows.rs` with the shared
/// oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_observability_hot_rows_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("observability_hot_rows") {
        observability_hot_rows_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no observability_hot_rows seed");
}

#[path = "../../../fuzz/oracles/observability_query_reply.rs"]
mod observability_query_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/observability_query_reply.rs` with the shared
/// oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_observability_query_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("observability_query_reply") {
        observability_query_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no observability_query_reply seed");
}

/// Seeds for `observability_query_reply`: plain rows, rows past `maxRows`,
/// a stored log line with terminal escapes, a ragged row, nested values,
/// a column name with a control character, and a store error. Each seed is
/// `maxRows` (four bytes, little endian) then the reply. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn observability_query_reply_seeds_are_current() {
    use bookclerk_plugin_abi::observability::encode_observability_query_reply_bytes;
    use bookclerk_plugin_abi::{ObservabilityRows, PluginError};

    let rows = |columns: &[&str], body: &str, truncated: bool| {
        Ok(ObservabilityRows {
            columns: columns.iter().map(|c| (*c).to_string()).collect(),
            rows: body.as_bytes().to_vec(),
            truncated,
            omitted_keys: Vec::new(),
        })
    };
    let omitting = |keys: &[&str]| {
        Ok(ObservabilityRows {
            columns: vec!["n".into()],
            rows: b"[[1]]".to_vec(),
            truncated: false,
            omitted_keys: keys.iter().map(|k| (*k).to_string()).collect(),
        })
    };
    let replies: Vec<(&str, u32, Result<ObservabilityRows, PluginError>)> = vec![
        (
            "omitted_keys.bin",
            10,
            omitting(&["after:00000000000000aa-7", "v1/logs/a.parquet"]),
        ),
        ("omitted_key_unusable.bin", 10, omitting(&["a \"b"])),
        (
            "rows.bin",
            100,
            rows(
                &["time", "level", "body"],
                r#"[[1,"INFO","started"],[2,"WARN",null]]"#,
                false,
            ),
        ),
        (
            "past_max_rows.bin",
            2,
            rows(&["n"], "[[1],[2],[3],[4]]", false),
        ),
        (
            "escapes.bin",
            10,
            rows(&["body"], r#"[["\u001b[2J\r\nfake: line"]]"#, true),
        ),
        ("ragged.bin", 10, rows(&["a", "b"], "[[1,2],[3]]", false)),
        ("nested.bin", 10, rows(&["a"], r#"[[{"x":[1]}]]"#, false)),
        ("control_column.bin", 10, rows(&["a\u{1b}"], "[]", false)),
        (
            "error.bin",
            10,
            Err(PluginError::invalid_params("only SELECT is allowed")),
        ),
    ];
    for (name, max_rows, reply) in replies {
        let mut seed = max_rows.to_le_bytes().to_vec();
        seed.extend(encode_observability_query_reply_bytes(&reply).expect("encode"));
        assert_notify_seed("observability_query_reply", name, &seed);
    }
}

#[path = "../../../fuzz/oracles/feed_reply.rs"]
mod feed_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/feed_reply.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_feed_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("feed_reply") {
        feed_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no feed_reply seed");
}

/// Seeds for `feed_reply`: an accepted list, first and last page, and one
/// reply breaking each rule. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn feed_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_feed_list_bytes, encode_feed_page_bytes, CatalogHit, FeedAttribution,
        FeedDescriptor, FeedEntry, FeedKind, FeedList, FeedPage, Identifier, IdentifierScheme,
        MediaKind,
    };

    let feed = |id: &str| FeedDescriptor {
        feed_id: id.into(),
        title: "Hardcover Fiction".into(),
        subtitle: Some("Weekly sales".into()),
        kind: FeedKind::Bestseller,
        regions: vec!["us".into()],
        languages: vec!["en".into()],
        refresh_every_hours: Some(168),
        attribution: FeedAttribution {
            label: "Data from Example Lists".into(),
            url: Some("https://lists.example/hardcover-fiction".into()),
        },
        media_kinds: vec![MediaKind::Print, MediaKind::Ebook],
    };
    let entry = |rank: u32| FeedEntry {
        rank,
        previous_rank: Some(rank + 1),
        weeks_on_list: Some(3),
        hit: CatalogHit {
            product_id: format!("97800000000{rank:02}"),
            title: format!("Book {rank}"),
            media_kind: MediaKind::Print,
            identifiers: vec![Identifier {
                scheme: IdentifierScheme::Isbn,
                value: format!("97800000000{rank:02}"),
                marketplace: None,
            }],
            ..CatalogHit::default()
        },
    };
    let first = FeedPage {
        list_date: Some("2026-12-06".into()),
        entries: vec![entry(1), entry(2)],
        next_cursor: Some("p2".into()),
    };
    let list = FeedList {
        feeds: vec![feed("hardcover-fiction"), feed("audio-fiction")],
    };
    let lists: Vec<(&str, FeedList)> = vec![
        ("list_two_feeds.bin", list.clone()),
        (
            "list_duplicate_id.bin",
            FeedList {
                feeds: vec![feed("a"), feed("a")],
            },
        ),
        (
            "list_plain_http_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("http://lists.example".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_hostless_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https:///lists".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_port_only_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://:443/lists".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_userinfo_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://user@lists.example".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_port_over_range_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://lists.example:99999/".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_port_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://lists.example:8443/fiction".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_bad_ip_literal_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://[::::]/".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_ipv4_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://192.0.2.1/lists".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_bad_ipv4_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://999.999.999.999/".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_hex_label_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://lists.0x1F/".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
        (
            "list_ip_literal_attribution.bin",
            FeedList {
                feeds: vec![FeedDescriptor {
                    attribution: FeedAttribution {
                        label: "Lists".into(),
                        url: Some("https://[2001:db8::1]:8443/lists".into()),
                    },
                    ..feed("a")
                }],
            },
        ),
    ];
    let pages: Vec<(&str, u8, &str, FeedPage)> = vec![
        ("page_first.bin", 2, "", first.clone()),
        (
            "page_last.bin",
            2,
            "p2",
            FeedPage {
                entries: vec![entry(3), entry(4)],
                next_cursor: None,
                ..first.clone()
            },
        ),
        ("page_too_many.bin", 1, "", first.clone()),
        (
            "page_rank_down.bin",
            0,
            "",
            FeedPage {
                entries: vec![entry(2), entry(1)],
                ..first.clone()
            },
        ),
        (
            "page_bad_date.bin",
            0,
            "",
            FeedPage {
                list_date: Some("2026-13-40".into()),
                ..first.clone()
            },
        ),
        (
            "page_not_a_leap_day.bin",
            0,
            "",
            FeedPage {
                list_date: Some("2026-02-29".into()),
                ..first.clone()
            },
        ),
        (
            "page_leap_day.bin",
            0,
            "",
            FeedPage {
                list_date: Some("2024-02-29".into()),
                ..first.clone()
            },
        ),
        ("page_cursor_repeats.bin", 0, "p2", first.clone()),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/feed_reply");
    let mut seeds: Vec<(&str, Vec<u8>)> = Vec::new();
    for (name, list) in lists {
        let mut seed = vec![0];
        seed.extend(encode_feed_list_bytes(&list).expect("encode list"));
        seeds.push((name, seed));
    }
    for (name, limit, cursor, page) in pages {
        let mut seed = vec![1, limit, u8::try_from(cursor.len()).expect("short cursor")];
        seed.extend(cursor.as_bytes());
        seed.extend(encode_feed_page_bytes(&page).expect("encode page"));
        seeds.push((name, seed));
    }
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, seed) in seeds {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/listening_history_reply.rs"]
mod listening_history_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/listening_history_reply.rs` with the shared
/// oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_listening_history_reply_holds_invariants() {
    for path in corpus_files("listening_history_reply") {
        listening_history_reply_oracle::check(&std::fs::read(&path).expect("read"));
    }
}

/// Seeds for `listening_history_reply`: an ordinary page, the empty last
/// one, one session for each rule that leaves it out, a length no
/// `Duration` holds, an id repeated after a session too short to count, and
/// a page over the limit. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn listening_history_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_listening_sessions_bytes, read_listening_history, ListeningSession,
        ListeningSessionsResult,
    };

    let session = |id: &str| ListeningSession {
        session_id: id.into(),
        external_user_id: "ada".into(),
        asin: Some("B00TEST001".into()),
        isbn: None,
        started_at_unix_ms: 1_798_000_000_000,
        ended_at_unix_ms: 1_798_003_600_000,
        listened_seconds: 1800.25,
    };
    let page = |items: Vec<ListeningSession>, more: bool| ListeningSessionsResult {
        items,
        cursor: "1:0:1798003600000:1".into(),
        more,
    };
    let mut odd = vec![session("a"), session(""), session("c"), session("d")];
    odd[2].ended_at_unix_ms = 1;
    odd[3].listened_seconds = f64::INFINITY;
    let mut longer = session("longer");
    longer.listened_seconds = 9_999_999.0;
    let mut nobody = session("nobody");
    nobody.external_user_id = String::new();
    let mut nul = session("a\0b");
    nul.asin = None;
    odd.extend([longer, nobody, nul]);
    let mut lost = page(vec![session("a")], false);
    lost.cursor = "1\0".into();
    let mut overflowing = session("d");
    overflowing.listened_seconds = 3.0e304;
    let mut moment = session("again");
    moment.listened_seconds = 0.0005;
    let mut two = session("again");
    two.listened_seconds = 0.002;
    // The longest length that rounds to nothing, then the shortest that counts.
    let mut under = session("again");
    under.listened_seconds = f64::from_bits(0.000_999_999_5_f64.to_bits() - 1);
    let mut one = session("again");
    one.listened_seconds = 0.000_999_999_5;
    let seeds = [
        (
            "page.bin",
            page(vec![session("a"), session("b")], true),
            Some(2),
        ),
        ("last.bin", page(Vec::new(), false), Some(0)),
        ("unusable.bin", page(odd, false), Some(2)),
        ("nul_cursor.bin", lost, None),
        (
            "regression_overflowing_seconds.bin",
            page(vec![overflowing, session("a")], false),
            Some(2),
        ),
        (
            "same_id_after_a_moment.bin",
            page(vec![moment, two, under, one, session("a")], false),
            Some(3),
        ),
        (
            "too_many.bin",
            page((0..257).map(|n| session(&n.to_string())).collect(), true),
            None,
        ),
    ];
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/listening_history_reply");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, reply, kept) in seeds {
        assert_eq!(
            read_listening_history(reply.clone())
                .ok()
                .map(|page| page.sessions.len()),
            kept,
            "{name}"
        );
        let seed = encode_listening_sessions_bytes(&reply).expect("encode");
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/metadata_editions_reply.rs"]
mod metadata_editions_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/metadata_editions_reply.rs` with the shared
/// oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_metadata_editions_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("metadata_editions_reply") {
        metadata_editions_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no metadata_editions_reply seed");
}

/// Seeds for `metadata_editions_reply`: an accepted reply for each request
/// shape and one reply breaking each rule. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn metadata_editions_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_metadata_editions_bytes, validate_metadata_editions, Identifier, IdentifierScheme,
        MediaKind, MetadataEditionGroup, MetadataEditions, MetadataRecord,
    };
    use metadata_editions_reply_oracle::{request, ASKED};

    let id = |scheme, value: &str| Identifier {
        scheme,
        value: value.into(),
        marketplace: None,
    };
    let isbn = |value: &str| id(IdentifierScheme::Isbn, value);
    let edition = |kind, value: &str| MetadataRecord {
        title: "Project Hail Mary".into(),
        media_kind: kind,
        identifiers: vec![isbn(value)],
        ..MetadataRecord::default()
    };
    let group = |asked: &str| MetadataEditionGroup {
        identifier: isbn(asked),
        work_identifiers: vec![id(IdentifierScheme::OpenLibraryWork, "OL21745884W")],
        editions: vec![edition(MediaKind::Audio, "9781713630296")],
        other_identifiers: vec![isbn("9780593395561"), isbn("9781603935470")],
    };
    let with = |edit: &dyn Fn(&mut MetadataEditionGroup)| {
        let mut g = group(ASKED[0]);
        edit(&mut g);
        MetadataEditions { groups: vec![g] }
    };
    // (name, asked count, audio only, reply, accepted)
    let cases: Vec<(&str, u8, u8, MetadataEditions, bool)> = vec![
        (
            "two_groups.bin",
            2,
            1,
            MetadataEditions {
                groups: vec![group(ASKED[0]), group(ASKED[1])],
            },
            true,
        ),
        ("empty.bin", 4, 1, MetadataEditions::default(), true),
        (
            "any_carrier.bin",
            1,
            0,
            with(&|g| g.editions.push(edition(MediaKind::Print, "9780593135204"))),
            true,
        ),
        (
            "unplaced_work.bin",
            1,
            1,
            with(&|g| {
                g.work_identifiers.clear();
                g.editions.clear();
            }),
            true,
        ),
        (
            "stray_identifier.bin",
            4,
            1,
            MetadataEditions {
                groups: vec![group("9780000000002")],
            },
            false,
        ),
        (
            "repeated_identifier.bin",
            2,
            1,
            MetadataEditions {
                groups: vec![group(ASKED[1]), group(ASKED[1])],
            },
            false,
        ),
        (
            "too_many_groups.bin",
            0,
            1,
            MetadataEditions {
                groups: vec![group(ASKED[0])],
            },
            false,
        ),
        (
            "unwanted_carrier.bin",
            1,
            1,
            with(&|g| g.editions[0].media_kind = MediaKind::Ebook),
            false,
        ),
        (
            "unspecified_carrier.bin",
            1,
            0,
            with(&|g| g.editions[0].media_kind = MediaKind::Unspecified),
            false,
        ),
        (
            "edition_without_identifier.bin",
            1,
            1,
            with(&|g| g.editions[0].identifiers.clear()),
            false,
        ),
        (
            "blank_work_identifier.bin",
            1,
            1,
            with(&|g| g.work_identifiers[0].value = "  ".into()),
            false,
        ),
        (
            "long_other_identifier.bin",
            1,
            1,
            with(&|g| g.other_identifiers[1].value = "9".repeat(194)),
            false,
        ),
        (
            "control_in_marketplace.bin",
            1,
            1,
            with(&|g| g.editions[0].identifiers[0].marketplace = Some("u\ns".into())),
            false,
        ),
    ];
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/metadata_editions_reply");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, count, audio_only, reply, accepted) in cases {
        assert_eq!(
            validate_metadata_editions(&reply, &request(count, audio_only)).is_ok(),
            accepted,
            "{name}"
        );
        let mut seed = vec![count, audio_only];
        seed.extend(encode_metadata_editions_bytes(&reply).expect("encode reply"));
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/metadata_passages_reply.rs"]
mod metadata_passages_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/metadata_passages_reply.rs` with the shared
/// oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_metadata_passages_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("metadata_passages_reply") {
        metadata_passages_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no metadata_passages_reply seed");
}

/// Seeds for `metadata_passages_reply`: accepted replies for each request
/// shape and one reply breaking each rule. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn metadata_passages_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_metadata_passages_bytes, validate_metadata_passages, MetadataPassage,
        MetadataPassages, PassageKind, MAX_PASSAGES,
    };
    use metadata_passages_reply_oracle::request;

    let plot = |language: &str| MetadataPassage {
        kind: PassageKind::Plot,
        language: language.into(),
        text: "Ryland Grace wakes alone on a spaceship.\n\nHe cannot remember why.".into(),
        source_url: "https://en.wikipedia.org/w/index.php?title=Project_Hail_Mary&oldid=1".into(),
        revision: "1".into(),
        licence: "CC-BY-SA-4.0".into(),
        title: "Project Hail Mary".into(),
    };
    let with = |edit: &dyn Fn(&mut MetadataPassage)| {
        let mut passage = plot("en");
        edit(&mut passage);
        MetadataPassages {
            passages: vec![passage],
        }
    };
    // (name, asked languages, reply, accepted)
    let cases: Vec<(&str, u8, MetadataPassages, bool)> = vec![
        ("one_plot.bin", 1, with(&|_| ()), true),
        (
            "two_languages.bin",
            2,
            MetadataPassages {
                passages: vec![plot("en"), plot("de")],
            },
            true,
        ),
        ("empty.bin", 3, MetadataPassages::default(), true),
        (
            "any_language.bin",
            0,
            with(&|p| p.language = "ja".into()),
            true,
        ),
        (
            "unasked_language.bin",
            1,
            with(&|p| p.language = "fr".into()),
            false,
        ),
        (
            "bad_language_tag.bin",
            0,
            with(&|p| p.language = "e".into()),
            false,
        ),
        (
            "unspecified_kind.bin",
            1,
            with(&|p| p.kind = PassageKind::Unspecified),
            false,
        ),
        ("blank_text.bin", 1, with(&|p| p.text = " \n".into()), false),
        (
            "control_in_text.bin",
            1,
            with(&|p| p.text = "a\u{0}b".into()),
            false,
        ),
        (
            "http_source.bin",
            1,
            with(&|p| p.source_url = "http://en.wikipedia.org/wiki/X".into()),
            false,
        ),
        (
            "empty_revision.bin",
            1,
            with(&|p| p.revision = String::new()),
            false,
        ),
        (
            "spaced_licence.bin",
            1,
            with(&|p| p.licence = "CC BY-SA".into()),
            false,
        ),
        (
            "control_in_title.bin",
            1,
            with(&|p| p.title = "a\tb".into()),
            false,
        ),
        (
            "too_many.bin",
            1,
            MetadataPassages {
                passages: vec![plot("en"); MAX_PASSAGES + 1],
            },
            false,
        ),
    ];
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/metadata_passages_reply");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, count, reply, accepted) in cases {
        assert_eq!(
            validate_metadata_passages(&reply, &request(count)).is_ok(),
            accepted,
            "{name}"
        );
        let mut seed = vec![count];
        seed.extend(encode_metadata_passages_bytes(&reply).expect("encode reply"));
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[path = "../../../fuzz/oracles/metadata_person_reply.rs"]
mod metadata_person_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/metadata_person_reply.rs` with the shared
/// oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_metadata_person_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("metadata_person_reply") {
        metadata_person_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no metadata_person_reply seed");
}

/// Seeds for `metadata_person_reply`: accepted replies for each request
/// shape and one reply breaking each rule. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O or encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn metadata_person_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_metadata_person_bytes, validate_metadata_person, MetadataPerson, PersonBiography,
        PersonPicture, MAX_PERSON_ENTRIES,
    };
    use metadata_person_reply_oracle::request;

    let words = |language: &str| PersonBiography {
        language: language.into(),
        text: "Jane Doe writes.\n\nShe lives by the sea.".into(),
        source_name: "Wikipedia".into(),
        source_url: Some("https://en.wikipedia.org/w/index.php?title=Jane_Doe&oldid=1".into()),
        revision: Some("1".into()),
        licence: Some("CC-BY-SA-4.0".into()),
    };
    let photo = || PersonPicture {
        image_url: "https://upload.wikimedia.org/a.jpg".into(),
        source_name: "Wikimedia Commons".into(),
        source_url: Some("https://commons.wikimedia.org/wiki/File:A.jpg".into()),
        credit: Some("A. Photographer".into()),
        licence: Some("CC BY-SA 4.0".into()),
    };
    let biography = |edit: &dyn Fn(&mut PersonBiography)| {
        let mut entry = words("en");
        edit(&mut entry);
        MetadataPerson {
            biographies: vec![entry],
            pictures: Vec::new(),
        }
    };
    let picture = |edit: &dyn Fn(&mut PersonPicture)| {
        let mut entry = photo();
        edit(&mut entry);
        MetadataPerson {
            biographies: Vec::new(),
            pictures: vec![entry],
        }
    };
    // (name, asked languages, reply, accepted)
    let cases: Vec<(&str, u8, MetadataPerson, bool)> = vec![
        (
            "both.bin",
            2,
            MetadataPerson {
                biographies: vec![words("en"), words("de")],
                pictures: vec![photo()],
            },
            true,
        ),
        ("empty.bin", 3, MetadataPerson::default(), true),
        (
            "bare.bin",
            0,
            MetadataPerson {
                biographies: vec![PersonBiography {
                    language: "ja".into(),
                    text: "Words.".into(),
                    source_name: "Audnexus".into(),
                    ..PersonBiography::default()
                }],
                pictures: vec![PersonPicture {
                    image_url: "https://images.example/a.jpg".into(),
                    source_name: "Audnexus".into(),
                    ..PersonPicture::default()
                }],
            },
            true,
        ),
        (
            "unasked_language.bin",
            1,
            biography(&|b| b.language = "fr".into()),
            false,
        ),
        (
            "blank_text.bin",
            1,
            biography(&|b| b.text = " \n".into()),
            false,
        ),
        (
            "control_in_text.bin",
            1,
            biography(&|b| b.text = "a\u{0}b".into()),
            false,
        ),
        (
            "blank_source_name.bin",
            1,
            biography(&|b| b.source_name = " ".into()),
            false,
        ),
        (
            "http_source.bin",
            1,
            biography(&|b| b.source_url = Some("http://en.wikipedia.org/wiki/X".into())),
            false,
        ),
        (
            "blank_revision.bin",
            1,
            biography(&|b| b.revision = Some(" ".into())),
            false,
        ),
        (
            "spaced_licence.bin",
            1,
            biography(&|b| b.licence = Some("CC BY-SA".into())),
            false,
        ),
        (
            "http_image.bin",
            1,
            picture(&|p| p.image_url = "http://a.example/a.jpg".into()),
            false,
        ),
        (
            "user_in_image.bin",
            1,
            picture(&|p| p.image_url = "https://me@a.example/a.jpg".into()),
            false,
        ),
        (
            "control_in_credit.bin",
            1,
            picture(&|p| p.credit = Some("a\tb".into())),
            false,
        ),
        (
            "too_many_pictures.bin",
            1,
            MetadataPerson {
                biographies: Vec::new(),
                pictures: vec![photo(); MAX_PERSON_ENTRIES + 1],
            },
            false,
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/metadata_person_reply");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
    }
    for (name, count, reply, accepted) in cases {
        assert_eq!(
            validate_metadata_person(&reply, &request(count)).is_ok(),
            accepted,
            "{name}"
        );
        let mut seed = vec![count];
        seed.extend(encode_metadata_person_bytes(&reply).expect("encode reply"));
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &seed).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            seed,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// Seeds for execute-many requests (`DbStatement.parameterSets`) through the
/// `ExecuteRequest` decoder `abi_decode` selects with `0`: the decoded
/// request keeps every set in order.
#[test]
// Test helper: a request that does not encode is a failed test.
#[allow(clippy::expect_used)]
fn execute_many_request_seeds_are_current() {
    use bookclerk_plugin_abi::{
        decode_execute_request_bytes, encoded_execute_request_bytes, DbPlanStatementKind,
        DbResultSelection, DbType, DbValue, ExecuteRequest, TypedDbStatement,
    };
    let request = |selection: DbResultSelection, max_rows: u32, sql: &str| ExecuteRequest {
        operation_id: "op-many".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Execute,
            max_rows,
            result_selection: selection,
            parameter_sets: vec![
                vec![DbValue::Int64(1), DbValue::Text("a".into())],
                vec![DbValue::Int64(2), DbValue::Null(DbType::Text)],
                vec![DbValue::Int64(3), DbValue::Text("c".into())],
            ],
        }],
        deadline_unix_ms: 0,
    };
    let insert = request(
        DbResultSelection::AffectedRows,
        0,
        "INSERT INTO t (a, b) VALUES (?, ?) ON CONFLICT DO NOTHING",
    );
    let returning = request(
        DbResultSelection::Rows,
        10,
        "INSERT INTO t (a, b) VALUES (?, ?) RETURNING a",
    );
    let insert_bytes = encoded_execute_request_bytes(&insert).expect("encode");
    let returning_bytes = encoded_execute_request_bytes(&returning).expect("encode");
    for (bytes, want) in [(&insert_bytes, &insert), (&returning_bytes, &returning)] {
        let back = decode_execute_request_bytes(bytes).expect("decode");
        assert_eq!(
            back.statements[0].parameter_sets,
            want.statements[0].parameter_sets
        );
    }
    check_abi_decode_seeds(&[
        ("execute_many_request.bin", 0, &insert_bytes),
        ("execute_many_request_returning.bin", 0, &returning_bytes),
    ]);
}

#[path = "../../../fuzz/oracles/execute_many_admission.rs"]
mod execute_many_admission_oracle;

/// Replays the `execute_many_admission` corpus through its shared oracle.
#[test]
fn fuzz_corpus_execute_many_admission_holds_invariants() {
    for path in corpus_files("execute_many_admission") {
        let data = std::fs::read(&path).expect("read");
        execute_many_admission_oracle::check(&data);
    }
    // The gate admits a well-formed statement, so the oracle's "never
    // admits what the rules refuse" is not vacuous.
    use bookclerk_plugin_abi::{
        validate_guest_execute_request_for_policy, DbPlanStatementKind, DbResultSelection, DbValue,
        ExecuteRequest, GuestSqlPolicy, TypedDbStatement,
    };
    let request = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: "INSERT INTO notes (id, body) VALUES (?, ?)".into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::AffectedRows,
            parameter_sets: vec![
                vec![DbValue::Int64(1), DbValue::Text("a".into())],
                vec![DbValue::Int64(2), DbValue::Text("b".into())],
            ],
        }],
        deadline_unix_ms: 0,
    };
    validate_guest_execute_request_for_policy(&request, &GuestSqlPolicy::allow_tables(["notes"]))
        .expect("the guest gate admits a well-formed execute-many insert");
}

#[path = "../../../fuzz/oracles/episode_page.rs"]
mod episode_page_oracle;

/// Mirrors `fuzz/fuzz_targets/episode_page.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_episode_page_holds_invariants() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("episode_page") {
        if episode_page_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no episode_page seed was accepted");
    assert!(refused > 0, "every episode_page seed was accepted");
}

/// Seeds for `episode_page`: a first page, a later one, an unchanged show
/// and one that moved, then a page for each rule it can break. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn episode_page_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_episode_page_bytes, Episode, EpisodeKind, EpisodePage, ExpressionKind, MediaKind,
        ScanBook, WorkKind,
    };
    let record = |id: &str, parent: Option<&str>| ScanBook {
        product_id: id.into(),
        title: "Night Desk".into(),
        work_kind: WorkKind::Podcast,
        expression_kind: ExpressionKind::OriginalAudio,
        media_kind: MediaKind::Audio,
        parent_product_id: parent.map(str::to_owned),
        ..ScanBook::default()
    };
    let episode = |id: &str| Episode {
        record: record(id, Some("show")),
        kind: EpisodeKind::Bonus,
        season: 2,
        number: 7,
        duration_ms: 1_800_000,
        url: Some("https://nightdesk.example.org/7".into()),
    };
    let first = || EpisodePage {
        show: record("show", None),
        episodes: vec![episode("e2"), episode("e1")],
        token: "etag".into(),
        next_check_ms: 3_600_000,
        website: Some("http://nightdesk.example.org".into()),
        ..EpisodePage::default()
    };
    let later = || EpisodePage {
        episodes: vec![episode("e0")],
        ..EpisodePage::default()
    };
    let unchanged = || EpisodePage {
        unchanged: true,
        ended: true,
        token: "etag".into(),
        ..EpisodePage::default()
    };
    let with = |mut page: EpisodePage, change: &dyn Fn(&mut EpisodePage)| {
        change(&mut page);
        page
    };
    // Name, then the show id, token and cursor asked with, then the page.
    let seeds: Vec<(&str, [&str; 3], EpisodePage)> = vec![
        ("ok_first.bin", ["", "", ""], first()),
        ("ok_known.bin", ["show", "etag", ""], first()),
        ("ok_later.bin", ["show", "", "200"], later()),
        ("ok_unchanged.bin", ["show", "etag", ""], unchanged()),
        (
            "ok_moved.bin",
            ["show", "", ""],
            with(first(), &|page| {
                page.moved_to = Some("https://new.example.org:8443/feed?id=1".into());
                page.next_cursor = "200".into();
            }),
        ),
        (
            "refused_unasked_unchanged.bin",
            ["show", "", ""],
            unchanged(),
        ),
        ("refused_no_show.bin", ["show", "", ""], later()),
        ("refused_show_again.bin", ["show", "", "200"], first()),
        ("refused_other_show.bin", ["another", "", ""], first()),
        (
            "refused_cursor.bin",
            ["show", "", "200"],
            with(later(), &|page| page.next_cursor = "200".into()),
        ),
        (
            "refused_duplicate.bin",
            ["", "", ""],
            with(first(), &|page| page.episodes.push(episode("e1"))),
        ),
        (
            "refused_show_id_reused.bin",
            ["", "", ""],
            with(first(), &|page| page.episodes.push(episode("show"))),
        ),
        (
            "refused_parent.bin",
            ["", "", ""],
            with(first(), &|page| {
                page.episodes[0].record.parent_product_id = None;
            }),
        ),
        (
            "refused_account.bin",
            ["", "", ""],
            with(first(), &|page| {
                page.episodes[0].record.account_id = "me".into();
            }),
        ),
        (
            "refused_book.bin",
            ["", "", ""],
            with(first(), &|page| page.show.work_kind = WorkKind::Book),
        ),
        (
            "refused_long.bin",
            ["", "", ""],
            with(first(), &|page| page.episodes[1].duration_ms = u64::MAX),
        ),
        (
            "refused_user_in_address.bin",
            ["", "", ""],
            with(first(), &|page| {
                page.moved_to = Some("https://me:secret@feeds.example.org/show".into());
            }),
        ),
        (
            "refused_number_host.bin",
            ["", "", ""],
            with(first(), &|page| {
                page.episodes[0].url = Some("http://192.0.2.1/episode".into());
            }),
        ),
        (
            "refused_control.bin",
            ["", "", ""],
            with(first(), &|page| {
                page.episodes[0].record.product_id = "e\u{7}".into();
            }),
        ),
    ];
    for (name, asked, page) in seeds {
        let mut seed = Vec::new();
        for field in asked {
            seed.push(u8::try_from(field.len()).expect("a short field"));
            seed.extend_from_slice(field.as_bytes());
        }
        seed.extend(encode_episode_page_bytes(&page).expect("a seed encodes"));
        assert_eq!(
            episode_page_oracle::check(&seed),
            name.starts_with("ok_"),
            "{name}"
        );
        assert_notify_seed("episode_page", name, &seed);
    }
}

#[path = "../../../fuzz/oracles/personal_state_reply.rs"]
mod personal_state_reply_oracle;

/// Mirrors `fuzz/fuzz_targets/personal_state_reply.rs` with the shared
/// oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_personal_state_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("personal_state_reply") {
        personal_state_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no personal_state_reply seed");
}

/// Seeds for the wanted-title pages of `personal_state_reply`: a full page
/// with a next cursor, a last page, a repeated reference, a title with a
/// control character, a cover that is not `https`, one that names no host,
/// one with an unclosed host and a cursor that repeats the one asked. Refresh with `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn wanted_titles_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_wanted_titles_bytes, validate_wanted_titles, Identifier, IdentifierScheme,
        WantedTitle, WantedTitles,
    };
    let id = |scheme: IdentifierScheme, value: &str| Identifier {
        scheme,
        value: value.into(),
        marketplace: None,
    };
    let title = |store_ref: &str| WantedTitle {
        store_ref: store_ref.into(),
        title: "Worth the Wait".into(),
        authors: vec!["Jess Marlow".into(), "Alex Reed".into()],
        identifiers: vec![
            id(IdentifierScheme::HardcoverBook, "428191"),
            id(IdentifierScheme::Asin, "B0EXAMPLE1"),
        ],
        other_identifiers: vec![id(IdentifierScheme::Isbn, "9780306406157")],
        cover_url: Some("https://covers.example.com/1.jpg".into()),
    };
    let page = |titles: Vec<WantedTitle>, next: &str| WantedTitles {
        titles,
        next_cursor: next.into(),
        refreshed_credentials: None,
    };
    let stray = WantedTitle {
        title: "bell\u{7}".into(),
        ..title("1")
    };
    let plain_http = WantedTitle {
        cover_url: Some("http://covers.example.com/1.jpg".into()),
        ..title("1")
    };
    let no_host = WantedTitle {
        cover_url: Some("https://?covers.example.com/1.jpg".into()),
        ..title("1")
    };
    let bad_host = WantedTitle {
        cover_url: Some("https://[::1/1.jpg".into()),
        ..title("1")
    };
    let pages: Vec<(&str, &str, WantedTitles, bool)> = vec![
        (
            "wanted_page.bin",
            "70",
            page(vec![title("1"), title("2")], "72"),
            true,
        ),
        ("wanted_last.bin", "", page(Vec::new(), ""), true),
        (
            "wanted_duplicate.bin",
            "",
            page(vec![title("1"), title("1")], ""),
            false,
        ),
        ("wanted_control.bin", "", page(vec![stray], ""), false),
        (
            "wanted_cover_http.bin",
            "",
            page(vec![plain_http], ""),
            false,
        ),
        (
            "wanted_cover_no_host.bin",
            "",
            page(vec![no_host], ""),
            false,
        ),
        (
            "wanted_cover_bad_host.bin",
            "",
            page(vec![bad_host], ""),
            false,
        ),
        (
            "wanted_cursor_repeats.bin",
            "70",
            page(Vec::new(), "70"),
            false,
        ),
    ];
    for (name, cursor, reply, accepted) in pages {
        assert_eq!(
            validate_wanted_titles(&reply, cursor).is_ok(),
            accepted,
            "{name}"
        );
        let mut seed = vec![2, u8::try_from(cursor.len()).expect("short cursor")];
        seed.extend(cursor.as_bytes());
        seed.extend(encode_wanted_titles_bytes(&reply).expect("encode"));
        assert_notify_seed("personal_state_reply", name, &seed);
    }
}

/// Seeds for `personal_state_reply`: a full read, a delta page with a sync
/// token, an unasked id, a repeated id, a rating over five stars, a review
/// with a stray control character, a reading tracker's entries (rating
/// steps, status, dates and store reference), a finish day that is no
/// date, rating steps over the top, a cursor that repeats the one asked, a
/// write with each status, an outcome for a change never sent, and refreshed
/// credentials. Each seed is the frame the oracle reads (selector, asked
/// count, cursor for reads) then the reply. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed encoding is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn personal_state_reply_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_read_personal_state_bytes, encode_write_personal_state_bytes,
        validate_read_personal_state, validate_write_personal_state, FinishedState,
        PersonalStateEntry, PersonalWriteOutcome, PersonalWriteStatus, ReadPersonalStateResult,
        ReadingStatus, WritePersonalStateResult,
    };

    let entry = |id: &str| PersonalStateEntry {
        product_id: id.into(),
        position_ms: Some(1_234_000),
        position_changed_at_unix_ms: Some(1_765_000_000_000),
        runtime_ms: Some(36_000_000),
        finished: FinishedState::Unfinished,
        rating_overall: Some(4),
        rating_performance: Some(5),
        rating_story: Some(3),
        review_title: Some("Worth the wait".into()),
        review_text: Some("Great narration.\nSlow middle.".into()),
        ..PersonalStateEntry::default()
    };
    let read =
        |entries: Vec<PersonalStateEntry>, next: &str, token: &str| ReadPersonalStateResult {
            entries,
            next_cursor: next.into(),
            sync_token: token.into(),
            refreshed_credentials: None,
        };
    let mut over_rated = entry("p0");
    over_rated.rating_story = Some(6);
    let mut stray = entry("p1");
    stray.review_title = Some("bell\u{7}".into());
    let finished = PersonalStateEntry {
        finished: FinishedState::Finished,
        ..PersonalStateEntry::default()
    };
    let tracked = |id: &str| PersonalStateEntry {
        product_id: id.into(),
        rating_steps: Some(7),
        ratings_changed_at_unix_ms: Some(1_765_000_000_000),
        reading_status: ReadingStatus::Read,
        reading_status_changed_at_unix_ms: Some(1_765_000_000_000),
        started_on: Some("2026-02-01".into()),
        finished_on: Some("2026-02-28".into()),
        reading_dates_changed_at_unix_ms: Some(1_765_000_000_000),
        store_ref: Some("428191".into()),
        ..PersonalStateEntry::default()
    };
    let mut bad_day = tracked("p0");
    bad_day.finished_on = Some("2026-02-30".into());
    let mut over_steps = tracked("p0");
    over_steps.rating_steps = Some(101);
    let reads: Vec<(&str, u8, &str, ReadPersonalStateResult, bool)> = vec![
        (
            "read_ok.bin",
            2,
            "",
            read(vec![entry("p0"), entry("p1")], "", "tok-1"),
            true,
        ),
        (
            "read_delta_page.bin",
            0,
            "page-1",
            read(
                vec![PersonalStateEntry {
                    product_id: "B0ANY".into(),
                    ..finished.clone()
                }],
                "page-2",
                "",
            ),
            true,
        ),
        (
            "read_unasked.bin",
            1,
            "",
            read(vec![entry("p7")], "", ""),
            false,
        ),
        (
            "read_duplicate.bin",
            2,
            "",
            read(vec![entry("p0"), entry("p0")], "", ""),
            false,
        ),
        (
            "read_rating_over_five.bin",
            1,
            "",
            read(vec![over_rated], "", ""),
            false,
        ),
        (
            "read_review_control.bin",
            2,
            "",
            read(vec![stray], "", ""),
            false,
        ),
        (
            "read_tracker.bin",
            2,
            "",
            read(vec![tracked("p0"), tracked("p1")], "", ""),
            true,
        ),
        (
            "read_bad_day.bin",
            1,
            "",
            read(vec![bad_day], "", ""),
            false,
        ),
        (
            "read_steps_over_top.bin",
            1,
            "",
            read(vec![over_steps], "", ""),
            false,
        ),
        (
            "read_cursor_repeats.bin",
            0,
            "page-1",
            read(Vec::new(), "page-1", ""),
            false,
        ),
    ];
    for (name, count, cursor, reply, accepted) in reads {
        let asked: Vec<String> = (0..count).map(|i| format!("p{i}")).collect();
        assert_eq!(
            validate_read_personal_state(&reply, &asked, cursor).is_ok(),
            accepted,
            "{name}"
        );
        let mut seed = vec![0, count, u8::try_from(cursor.len()).expect("short cursor")];
        seed.extend(cursor.as_bytes());
        seed.extend(encode_read_personal_state_bytes(&reply).expect("encode"));
        assert_notify_seed("personal_state_reply", name, &seed);
    }

    let outcome =
        |id: &str, status: PersonalWriteStatus, code: Option<&str>| PersonalWriteOutcome {
            product_id: id.into(),
            status,
            code: code.map(Into::into),
            message: code.map(|c| format!("store said {c}")),
        };
    let writes: Vec<(&str, u8, WritePersonalStateResult, bool)> = vec![
        (
            "write_mixed.bin",
            3,
            WritePersonalStateResult {
                outcomes: vec![
                    outcome("p0", PersonalWriteStatus::Applied, None),
                    outcome("p1", PersonalWriteStatus::Refused, Some("review_rejected")),
                    outcome("p2", PersonalWriteStatus::Failed, Some("throttled")),
                ],
                refreshed_credentials: Some(b"{\"access_token\":\"new\"}".to_vec()),
                ..WritePersonalStateResult::default()
            },
            true,
        ),
        (
            "write_stopped.bin",
            3,
            WritePersonalStateResult {
                outcomes: vec![outcome("p0", PersonalWriteStatus::Applied, None)],
                stop_code: Some("rate_limited".into()),
                stop_message: Some("the store asked to slow down".into()),
                stop_retry_after_ms: Some(30_000),
                ..WritePersonalStateResult::default()
            },
            true,
        ),
        (
            "write_stop_without_code.bin",
            1,
            WritePersonalStateResult {
                stop_retry_after_ms: Some(30_000),
                ..WritePersonalStateResult::default()
            },
            false,
        ),
        (
            "write_unsent.bin",
            1,
            WritePersonalStateResult {
                outcomes: vec![outcome("p9", PersonalWriteStatus::Applied, None)],
                ..WritePersonalStateResult::default()
            },
            false,
        ),
        (
            "write_none_sent.bin",
            0,
            WritePersonalStateResult {
                outcomes: vec![outcome("p0", PersonalWriteStatus::Applied, None)],
                ..WritePersonalStateResult::default()
            },
            false,
        ),
    ];
    for (name, count, reply, accepted) in writes {
        let sent: Vec<String> = (0..count).map(|i| format!("p{i}")).collect();
        assert_eq!(
            validate_write_personal_state(&reply, &sent).is_ok(),
            accepted,
            "{name}"
        );
        let mut seed = vec![1, count];
        seed.extend(encode_write_personal_state_bytes(&reply).expect("encode"));
        assert_notify_seed("personal_state_reply", name, &seed);
    }
}
