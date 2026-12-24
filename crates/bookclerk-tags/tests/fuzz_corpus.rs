//! Replays the checked-in `tags_read`, `tags_matroska` and `tags_wire` fuzz
//! corpora in PR CI
//! (no libFuzzer required), so a file that once broke the tag reader, or a
//! frame that once broke the worker protocol, stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use bookclerk_tags::fixtures::{
    matroska_audio, mp4_box, multitrack_m4b, multitrack_m4b_with_chapters, ogg_page, tagged_flac,
    tagged_m4b, tagged_m4b_with_audio_config, tagged_mp3, tagged_ogg_opus, two_language_matroska,
    two_language_ogg_opus, vorbis_comments, FixtureTrack, MkaChapter, MkaFile, MkaTrack,
};
use bookclerk_tags::wire::{encode_reply, encode_request, Reply, Request};
use bookclerk_tags::{read_all, ByteSpan};

#[path = "../../../fuzz/oracles/tags_read.rs"]
mod tags_read_oracle;

#[path = "../../../fuzz/oracles/tags_wire.rs"]
mod tags_wire_oracle;

#[path = "../../../fuzz/oracles/tags_matroska.rs"]
mod tags_matroska_oracle;

/// `fuzz/corpus/<target>`.
fn corpus_dir(target: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
}

/// Regular files directly under `fuzz/corpus/<target>/`, canonicalized and
/// confined to that directory.
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = corpus_dir(target)
        .canonicalize()
        .expect("canonicalize corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus for {target}");
    files
}

/// Writes (with `UPDATE_FUZZ_SEEDS`) or checks one generated seed.
fn seed(target: &str, name: &str, bytes: &[u8]) {
    let path = corpus_dir(target).join(name);
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::write(&path, bytes).expect("write seed");
    }
    assert_eq!(
        std::fs::read(&path).expect("read seed"),
        bytes,
        "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
        path.display()
    );
}

/// A plain AAC track of the multitrack fixtures.
fn track(id: u32, enabled: bool, language: [u8; 3]) -> FixtureTrack {
    FixtureTrack {
        id,
        enabled,
        alt_group: 1,
        language,
        extended_language: None,
        name: None,
        dash_role: None,
        duration_ms: 60_000,
        btrt_bits: Some(64_000),
    }
}

/// The generated `tags_read` seeds: each container whole, cut short, and
/// with a structure that lies about its size.
fn read_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let m4b = tagged_m4b();
    let mp3 = tagged_mp3();
    let flac = tagged_flac();
    let opus = tagged_ogg_opus();
    let mut huge_box = m4b.clone();
    // The moov box (after ftyp and mdat) claims to run past the file.
    let moov_at = huge_box.windows(4).position(|w| w == b"moov").unwrap() - 4;
    huge_box[moov_at..moov_at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut huge_id3 = mp3.clone();
    huge_id3[6..10].copy_from_slice(&[0x7F, 0x7F, 0x7F, 0x7F]);
    let mut cbr = Vec::new();
    for _ in 0..40 {
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        cbr.extend(frame);
    }
    // An Opus stream cropped 480,000 samples in, and one whose last page
    // carries a whole page of the stream inside its body.
    let opus_headers = || {
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 2]);
        head.extend(312u16.to_le_bytes());
        head.extend([0u8; 7]);
        let mut tags = b"OpusTags".to_vec();
        tags.extend(vorbis_comments(&["TITLE=Cropped"]));
        let mut file = ogg_page(0x02, 0, 9, &[&head]);
        file.extend(ogg_page(0, 0, 9, &[&tags]));
        file
    };
    let mut cropped = opus_headers();
    cropped.extend(ogg_page(0, 480_960, 9, &[&[0xF8]]));
    cropped.extend(ogg_page(0x04, 960_312, 9, &[&[0xF8]]));
    let mut page_in_page = opus_headers();
    let mut body = vec![0xF8];
    body.extend(ogg_page(0, 12_345, 9, &[b"x"]));
    page_in_page.extend(ogg_page(0x04, 480_312, 9, &[&body]));
    let multitrack = multitrack_m4b(&[
        FixtureTrack {
            name: Some("English"),
            ..track(1, true, *b"eng")
        },
        FixtureTrack {
            extended_language: Some("es-419"),
            dash_role: Some("dub"),
            ..track(2, false, *b"spa")
        },
        FixtureTrack {
            dash_role: Some("commentary"),
            ..track(3, false, *b"und")
        },
    ]);
    vec![
        ("tagged.m4b", m4b.clone()),
        // Three audio tracks: languages, a dub and a commentary.
        ("multitrack.m4b", multitrack),
        // Two languages, each with a chapter track of its own.
        (
            "chapters_per_track.m4b",
            multitrack_m4b_with_chapters(
                &[track(1, true, *b"eng"), track(2, false, *b"deu")],
                &[
                    (1, &[("Opening", 0), ("One", 30_000)]),
                    (2, &[("Anfang", 0), ("Eins", 32_500), ("Zwei", 50_000)]),
                ],
            ),
        ),
        // Two Opus streams multiplexed, one per language.
        ("two_languages.opus", two_language_ogg_opus()),
        // Two Matroska audio tracks, chapters per language, tags and cover.
        ("two_languages.mka", two_language_matroska()),
        // HE-AAC v2 signalled explicitly (24 kHz core, 48 kHz out, mono
        // core), and xHE-AAC through the escaped object type.
        (
            "he_aac_v2.m4b",
            tagged_m4b_with_audio_config(&[0xEB, 0x09, 0x88]),
        ),
        (
            "xhe_aac.m4b",
            tagged_m4b_with_audio_config(&[0xF9, 0x46, 0x40]),
        ),
        // HE-AAC behind the 0x2b7 sync extension of an LC config.
        (
            "he_aac_sync.m4b",
            tagged_m4b_with_audio_config(&[0x13, 0x08, 0x56, 0xE5, 0x98]),
        ),
        ("cropped.opus", cropped),
        ("page_in_page.opus", page_in_page),
        ("tagged.mp3", mp3.clone()),
        ("tagged.flac", flac.clone()),
        ("cbr.mp3", cbr),
        ("cut.m4b", m4b[..m4b.len() - 100].to_vec()),
        ("cut.mp3", mp3[..mp3.len() / 3].to_vec()),
        ("cut.flac", flac[..flac.len() / 2].to_vec()),
        ("tagged.opus", opus.clone()),
        ("cut.opus", opus[..opus.len() / 2].to_vec()),
        ("huge_moov.m4b", huge_box),
        ("huge_id3.mp3", huge_id3),
        ("ftyp_only.m4b", mp4_box(b"ftyp", b"M4B \0\0\0\0")),
        (
            "not_audio.txt",
            b"just some text, not a media file".to_vec(),
        ),
    ]
}

/// The position just past an element's id and 8-byte size in a
/// [`matroska_audio`] file, for the first element with `id`.
fn mka_size_at(file: &[u8], id: &[u8]) -> usize {
    file.windows(id.len()).position(|w| w == id).unwrap() + id.len()
}

/// The generated `tags_matroska` seeds: whole files of each shape the
/// reader handles, cut short, and with sizes that lie.
fn matroska_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let two = two_language_matroska();
    let mut commentary = MkaTrack::opus(3, "ger");
    commentary.commentary = true;
    commentary.default = Some(false);
    let front = matroska_audio(&MkaFile {
        doc_type: "matroska",
        title: Some("Front Matter"),
        duration_ms: 90_000.0,
        tracks: vec![MkaTrack::opus(1, "eng"), commentary],
        chapters: vec![
            MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("One", "eng"), ("Eins", "ger")],
            },
            MkaChapter {
                start_ms: 45_000,
                tracks: vec![3000],
                titles: vec![("Zwei", "ger")],
            },
        ],
        tags: vec![("TITLE", "Up Front"), ("ARTIST", "Somebody")],
        cover: Some(("cover.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec())),
        tail_metadata: false,
        split_tags: false,
        extra_tags: 0,
    });
    let webm = matroska_audio(&MkaFile {
        doc_type: "webm",
        title: Some("A WebM Book"),
        duration_ms: 1_000.0,
        tracks: vec![MkaTrack::opus(1, "eng")],
        chapters: Vec::new(),
        tags: Vec::new(),
        cover: None,
        tail_metadata: false,
        split_tags: false,
        extra_tags: 0,
    });
    let silent = matroska_audio(&MkaFile {
        doc_type: "webm",
        title: Some("A Trailer"),
        duration_ms: 1_000.0,
        tracks: Vec::new(),
        chapters: Vec::new(),
        tags: Vec::new(),
        cover: None,
        tail_metadata: false,
        split_tags: false,
        extra_tags: 0,
    });
    // Tracks claiming to run past the file, and a segment of unknown size.
    let mut huge_tracks = two.clone();
    let at = mka_size_at(&huge_tracks, &[0x16, 0x54, 0xAE, 0x6B]);
    huge_tracks[at..at + 8].copy_from_slice(&[0x01, 0, 0, 0, 0x7F, 0xFF, 0xFF, 0xFF]);
    let mut unknown_segment = two.clone();
    let at = mka_size_at(&unknown_segment, &[0x18, 0x53, 0x80, 0x67]);
    unknown_segment[at..at + 8].copy_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    vec![
        ("two_languages.mka", two.clone()),
        ("front_metadata.mka", front),
        ("one_track.webm", webm),
        ("no_audio.webm", silent),
        ("cut.mka", two[..two.len() / 2].to_vec()),
        ("cut_header.mka", two[..20].to_vec()),
        ("huge_tracks.mka", huge_tracks),
        ("unknown_size_segment.mka", unknown_segment),
    ]
}

/// The generated `tags_wire` seeds: selector byte (even: request, odd:
/// reply), then a frame body.
fn wire_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let request = |request: Request| {
        let frame = encode_request(&request).unwrap();
        [&[0u8][..], &frame[4..]].concat()
    };
    let reply = |reply: Reply| {
        let frame = encode_reply(&reply).unwrap();
        [&[1u8][..], &frame[4..]].concat()
    };
    let record = read_all(&tagged_flac()).unwrap();
    let mut too_many = vec![1u8, 0];
    too_many.extend_from_slice(&1u64.to_be_bytes());
    too_many.extend_from_slice(&65u16.to_be_bytes());
    vec![
        ("open.bin", request(Request::Open { id: 1, size: 4096 })),
        (
            "data.bin",
            request(Request::Data {
                id: 1,
                offset: 0,
                bytes: b"fLaC".to_vec(),
            }),
        ),
        ("close.bin", request(Request::Close { id: 1 })),
        (
            "need.bin",
            reply(Reply::Need {
                id: 1,
                spans: vec![
                    ByteSpan { offset: 0, len: 10 },
                    ByteSpan {
                        offset: 100,
                        len: 65_536,
                    },
                ],
            }),
        ),
        (
            "done.bin",
            reply(Reply::Done {
                id: 1,
                record: Box::new(record),
            }),
        ),
        (
            "done_aac.bin",
            reply(Reply::Done {
                id: 1,
                record: Box::new(read_all(&tagged_m4b()).unwrap()),
            }),
        ),
        (
            "done_streams.bin",
            reply(Reply::Done {
                id: 1,
                record: Box::new(read_all(&two_language_ogg_opus()).unwrap()),
            }),
        ),
        (
            "done_stream_chapters.bin",
            reply(Reply::Done {
                id: 1,
                record: Box::new(
                    read_all(&multitrack_m4b_with_chapters(
                        &[track(1, true, *b"eng"), track(2, false, *b"deu")],
                        &[(1, &[("One", 0)]), (2, &[("Eins", 0), ("Zwei", 9_000)])],
                    ))
                    .unwrap(),
                ),
            }),
        ),
        (
            "failed.bin",
            reply(Reply::Failed {
                id: 1,
                message: "malformed MP4".into(),
            }),
        ),
        ("need_too_many.bin", too_many),
        ("unknown_tag.bin", vec![1, 9, 0, 0, 0, 0, 0, 0, 0, 1]),
        (
            "done_not_json.bin",
            vec![1, 1, 0, 0, 0, 0, 0, 0, 0, 1, b'{'],
        ),
    ]
}

#[test]
fn generated_seeds_are_current() {
    for (name, bytes) in read_seeds() {
        seed("tags_read", name, &bytes);
    }
    for (name, bytes) in wire_seeds() {
        seed("tags_wire", name, &bytes);
    }
    for (name, bytes) in matroska_seeds() {
        seed("tags_matroska", name, &bytes);
    }
}

#[test]
fn fuzz_corpus_tags_matroska_holds_invariants() {
    let mut accepted = 0;
    for path in corpus_files("tags_matroska") {
        let file = tags_matroska_oracle::file_for(&std::fs::read(&path).expect("read"));
        tags_read_oracle::check(&file);
        tags_matroska_oracle::check(&file);
        accepted += usize::from(read_all(&file).is_ok());
    }
    // The whole files, and the segment of unknown size, read.
    assert!(accepted >= 5, "only {accepted} seeds read");
}

#[test]
fn fuzz_corpus_tags_read_holds_invariants() {
    let mut accepted = 0;
    for path in corpus_files("tags_read") {
        let data = std::fs::read(&path).expect("read");
        tags_read_oracle::check(&data);
        accepted += usize::from(read_all(&data).is_ok());
    }
    // The whole files in the corpus exercise the success invariants.
    assert!(accepted >= 4, "only {accepted} seeds read");
}

#[test]
fn fuzz_corpus_tags_wire_holds_invariants() {
    for path in corpus_files("tags_wire") {
        tags_wire_oracle::check(&std::fs::read(&path).expect("read"));
    }
}
