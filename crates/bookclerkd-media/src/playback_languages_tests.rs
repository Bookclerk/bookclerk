//! Tests for a copy's languages, the session's choice and position
//! mapping between languages.

use bookclerk_library::{ChapterSpan, FileRole};
use bookclerk_tags::StreamRole;

use super::*;

/// A stream with `track_ref`, `language`, `role` and `ms`.
fn stream(track_ref: u32, language: &str, role: StreamRole, ms: u64) -> AudioStream {
    AudioStream {
        track_ref,
        language: Some(language.into()),
        role,
        is_default: track_ref == 1,
        duration_ms: Some(ms),
        ..AudioStream::default()
    }
}

/// An MP4 file at `key` on `local` with `streams`.
fn file(key: &str, streams: Vec<AudioStream>) -> ProbedAudioFile {
    ProbedAudioFile {
        position: None,
        destination: "local".into(),
        storage_key: key.into(),
        role: FileRole::Audio,
        copy: None,
        copy_language: None,
        probe: Some(bookclerk_library::FileProbe {
            content_type: "audio/mp4".into(),
            bitrate_kbps: None,
            lossless: false,
            source_store: None,
        }),
        streams,
    }
}

/// An edition in `language`.
fn edition(language: Option<&str>) -> PlaybackEdition {
    PlaybackEdition {
        edition_id: "e".into(),
        work_id: None,
        title: "T".into(),
        runtime: None,
        language: language.map(str::to_owned),
    }
}

/// A two-language copy: English is the default and runs 100 s, Spanish
/// 120 s, and a commentary in German.
fn bilingual() -> CopyLanguages {
    let files = [file(
        "a.m4b",
        vec![
            stream(1, "en", StreamRole::Main, 100_000),
            stream(2, "es", StreamRole::Dub, 120_000),
            stream(3, "de", StreamRole::Commentary, 90_000),
        ],
    )];
    CopyLanguages::of(&files, "local", &["a.m4b".into()])
}

#[test]
fn only_a_file_with_several_readings_offers_a_choice() {
    let copy = bilingual();
    assert_eq!(copy.languages(), ["en", "es"], "a commentary is no reading");
    let one = [file("a.m4b", vec![stream(1, "en", StreamRole::Main, 1)])];
    let plain = CopyLanguages::of(&one, "local", &["a.m4b".into()]);
    assert!(plain.languages().is_empty());
    assert!(plain.stream_for(0, Some("en")).is_none(), "served whole");
    assert!(plain.view_for(0, Some("en")).is_none());
    let viewed = |language| copy.view_for(0, language).map(|s| s.track_ref);
    assert_eq!([viewed(None), viewed(Some("es"))], [Some(1), Some(2)]);
    assert_eq!(plain.choose(Some("en"), None, &[], None), None);
    let same = [file(
        "a.m4b",
        vec![
            stream(1, "en", StreamRole::Main, 1),
            stream(2, "en", StreamRole::Main, 1),
        ],
    )];
    assert!(CopyLanguages::of(&same, "local", &["a.m4b".into()])
        .languages()
        .is_empty());
    // A Matroska file has no single-stream view to serve yet: it plays
    // its default stream, with no choice offered.
    let mut matroska = file(
        "a.mka",
        vec![
            stream(1, "en", StreamRole::Main, 1),
            stream(2, "es", StreamRole::Dub, 1),
        ],
    );
    if let Some(probe) = matroska.probe.as_mut() {
        probe.content_type = "audio/x-matroska".into();
    }
    let whole = CopyLanguages::of(&[matroska], "local", &["a.mka".into()]);
    assert!(whole.stream_for(0, None).is_some());
    assert!(whole.view_for(0, None).is_none(), "no view of a Matroska");
    assert!(whole.languages().is_empty());
    // It plays its English default stream, so a Spanish edition plays the
    // English chapters with it.
    assert_eq!(
        whole.chapter_language(None, &edition(Some("es"))),
        ChapterLanguage::Other("en".into())
    );
    assert_eq!(
        whole.chapter_language(None, &edition(Some("en"))),
        ChapterLanguage::Edition
    );
    assert_eq!(
        plain.chapter_language(None, &edition(Some("es"))),
        ChapterLanguage::Edition,
        "one stream: no language in particular"
    );
}

#[test]
fn the_choice_goes_pick_then_progress_then_player_then_edition_then_default() {
    let copy = bilingual();
    let preferred = vec!["fr-FR".to_owned(), "es-MX".to_owned()];
    assert_eq!(
        copy.choose(Some("es"), Some("en"), &preferred, None)
            .as_deref(),
        Some("es")
    );
    assert_eq!(
        copy.choose(Some("fr"), Some("en"), &preferred, None)
            .as_deref(),
        Some("en")
    );
    assert_eq!(
        copy.choose(None, None, &preferred, Some("en")).as_deref(),
        Some("es")
    );
    assert_eq!(
        copy.choose(None, None, &[], Some("es")).as_deref(),
        Some("es")
    );
    assert_eq!(
        copy.choose(None, None, &["xx-garbage".into()], None)
            .as_deref(),
        Some("en")
    );
}

#[test]
fn each_language_has_its_stream_duration_and_timeline() {
    let copy = bilingual();
    assert_eq!(copy.stream_for(0, Some("es")).map(|s| s.track_ref), Some(2));
    assert_eq!(
        copy.stream_for(0, Some("de")).map(|s| s.track_ref),
        Some(1),
        "no reading in it"
    );
    assert_eq!(copy.stream_for(1, Some("es")), None, "no such track");
    assert_eq!(copy.duration_ms(Some("es")), Some(120_000));
    assert_eq!(copy.duration_ms(None), Some(100_000));
    assert_eq!(
        copy.chapter_language(Some("en"), &edition(Some("en"))),
        ChapterLanguage::Edition
    );
    assert_eq!(
        copy.chapter_language(Some("es"), &edition(Some("en"))),
        ChapterLanguage::Other("es".into())
    );
    // The edition's language unknown: the default stream's timeline is
    // the edition's.
    assert_eq!(
        copy.chapter_language(Some("en"), &edition(None)),
        ChapterLanguage::Edition
    );
    assert_eq!(
        copy.chapter_language(Some("es"), &edition(None)),
        ChapterLanguage::Other("es".into())
    );
    assert_eq!(
        copy.chapter_language(None, &edition(Some("en"))),
        ChapterLanguage::Edition
    );
}

/// Spans from `(start, end)` pairs.
fn spans(bounds: &[(u64, u64)]) -> Vec<ChapterSpan> {
    bounds
        .iter()
        .enumerate()
        .map(|(i, (start_ms, end_ms))| ChapterSpan {
            title: format!("{i}"),
            start_ms: *start_ms,
            end_ms: *end_ms,
            depth: 0,
        })
        .collect()
}

#[test]
fn a_position_maps_to_the_same_fraction_of_the_same_chapter() {
    let english = spans(&[(0, 1_000), (1_000, 3_000), (3_000, 4_000)]);
    let spanish = spans(&[(0, 2_000), (2_000, 6_000), (6_000, 7_000)]);
    let at = |ms| PlaybackMs::new(ms).expect("ms");
    assert_eq!(
        map_by_chapter(at(2_000), &english, &spanish),
        Some(at(4_000))
    );
    assert_eq!(map_by_chapter(at(0), &english, &spanish), Some(at(0)));
    assert_eq!(
        map_by_chapter(at(3_500), &english, &spanish),
        Some(at(6_500))
    );
    // Past the end of the last chapter: its end.
    assert_eq!(
        map_by_chapter(at(9_000), &english, &spanish),
        Some(at(7_000))
    );
    assert_eq!(
        map_by_chapter(at(10), &english, &spanish[..2]),
        None,
        "lists differ"
    );
    assert_eq!(map_by_chapter(at(10), &[], &[]), None);
}
