//! Replays the checked-in `media_decode` fuzz corpus in PR CI (no libFuzzer
//! required), so a file that once broke the media worker's decode path
//! stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The generated seeds come from `decode::tests::generate_fuzz_seeds`
//! (`UPDATE_FUZZ_SEEDS=1 cargo test -p bookclerk-codecs generate_fuzz_seeds`).
//! The `karbon_*` seeds are the crate's sample files for karbon-audio (WMA,
//! AC-3, E-AC-3, AMR, AMR in 3GP, AC-3 in Matroska).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use bookclerk_codecs::{decode_pcm_bytes, OutChannels};

#[path = "../../../fuzz/oracles/media_decode.rs"]
mod media_decode_oracle;

/// Regular files directly under `fuzz/corpus/media_decode/`, canonicalized
/// and confined to that directory.
fn corpus_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/media_decode")
        .canonicalize()
        .expect("canonicalize corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty media_decode corpus");
    files
}

#[test]
fn fuzz_corpus_media_decode_holds_invariants() {
    let mut accepted = 0;
    for path in corpus_files() {
        let data = std::fs::read(&path).expect("read");
        media_decode_oracle::check(&data);
        accepted += usize::from(decode_pcm_bytes(data, OutChannels::Mono, |_, _| Ok(())).is_ok());
    }
    // The whole AAC and MP3 files exercise the success invariants.
    assert!(accepted >= 4, "only {accepted} seeds decoded");
}

/// Every `karbon_*` seed decodes.
#[test]
fn fuzz_corpus_media_decode_karbon_seeds_decode() {
    let seeds: Vec<PathBuf> = corpus_files()
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("karbon_"))
        })
        .collect();
    assert!(seeds.len() >= 11, "only {} karbon seeds", seeds.len());
    for path in seeds {
        let data = std::fs::read(&path).expect("read");
        decode_pcm_bytes(data, OutChannels::Mono, |_, _| Ok(()))
            .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    }
}

#[path = "../../../fuzz/oracles/mp4_audio.rs"]
mod mp4_audio;

#[path = "../../../fuzz/oracles/chapter_write.rs"]
mod chapter_write_oracle;

/// The generated `chapter_write` seeds, by file name.
fn chapter_write_seeds() -> Vec<(&'static str, Vec<u8>)> {
    use bookclerk_mp4::fixture::ProgressiveFixture;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("seed.m4b");
    let one = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        ..ProgressiveFixture::with_generated_samples(10)
    };
    let two = one
        .clone()
        .with_more_audio((0..10u8).map(|i| vec![i; 12]).collect());
    let write = |fixture: &ProgressiveFixture| {
        fixture.write(&path).expect("write fixture");
        std::fs::read(&path).expect("read fixture")
    };
    // `bytes` with `with` written `at` bytes into the first `kind` box's body.
    let patched = |mut bytes: Vec<u8>, kind: &[u8; 4], at: usize, with: &[u8]| {
        let body = bytes
            .windows(4)
            .position(|window| window == kind)
            .expect("the box is there")
            + 4;
        bytes[body + at..body + at + with.len()].copy_from_slice(with);
        bytes
    };
    let own = write(
        &two.clone()
            .with_own_chapters(&[0], &[("Old", 1000)])
            .with_own_chapters(&[1], &[("Anfang", 300), ("Eins", 700)]),
    );
    let single = write(&one);
    std::fs::write(&path, &own).expect("write");
    let list = [("Opening".to_string(), 0), ("One".to_string(), 500)];
    bookclerk_codecs::write_audiobook_chapters(&path, &list).expect("write chapters");
    let two_mdat = std::fs::read(&path).expect("read");
    vec![
        ("one_stream.m4b", single.clone()),
        ("one_stream_chapters.m4b", write(&one.with_chapter_track())),
        (
            "shared_list.m4b",
            write(&two.with_own_chapters(&[0, 1], &[("Both", 1000)])),
        ),
        ("own_list.m4b", own.clone()),
        ("two_mdat.m4b", two_mdat),
        // The first track's list is said to be the second audio track.
        (
            "chap_names_audio.m4b",
            patched(own.clone(), b"chap", 0, &2u32.to_be_bytes()),
        ),
        (
            "chap_names_nothing.m4b",
            patched(own, b"chap", 0, &77u32.to_be_bytes()),
        ),
        ("highest_track_id.m4b", {
            // Version and flags, then two times, come before the id.
            patched(single.clone(), b"tkhd", 12, &u32::MAX.to_be_bytes())
        }),
        // The box ends right after its header and the rest is a stray box.
        ("mvhd_cut_short.m4b", cut_short(single.clone(), b"mvhd")),
        ("tkhd_cut_short.m4b", cut_short(single, b"tkhd")),
    ]
}

/// `bytes` with the first `kind` box ending after 12 bytes, and what was the
/// rest of it now a `free` box.
fn cut_short(mut bytes: Vec<u8>, kind: &[u8; 4]) -> Vec<u8> {
    let at = bytes
        .windows(4)
        .position(|window| window == kind)
        .expect("the box is there")
        - 4;
    let size = u32::from_be_bytes(*bytes[at..].first_chunk().expect("a size"));
    bytes[at..at + 4].copy_from_slice(&12u32.to_be_bytes());
    bytes[at + 12..at + 16].copy_from_slice(&(size - 12).to_be_bytes());
    bytes[at + 16..at + 20].copy_from_slice(b"free");
    bytes
}

#[test]
fn fuzz_corpus_chapter_write_holds_invariants() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/chapter_write");
    let seeds = chapter_write_seeds();
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(&dir).expect("corpus dir");
        for (name, bytes) in &seeds {
            std::fs::write(dir.join(name), bytes).expect("write seed");
        }
    }
    for (name, bytes) in &seeds {
        let stored =
            std::fs::read(dir.join(name)).expect("seed missing; run with UPDATE_FUZZ_SEEDS=1");
        assert!(
            stored == *bytes,
            "{name} is stale; run with UPDATE_FUZZ_SEEDS=1"
        );
    }
    let dir = dir.canonicalize().expect("canonicalize corpus");
    let (mut count, mut written) = (0, 0);
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let Ok(path) = entry.expect("entry").path().canonicalize() else {
            continue;
        };
        if path.starts_with(&dir) && path.is_file() {
            written += usize::from(chapter_write_oracle::check(
                &std::fs::read(&path).expect("read"),
            ));
            count += 1;
        }
    }
    assert!(count >= seeds.len(), "only {count} seeds");
    // All but the two with a box cut short.
    assert!(written >= 8, "only {written} seeds took a list");
}

#[path = "../../../fuzz/oracles/media_keep_codec.rs"]
mod media_keep_codec_oracle;

#[test]
fn fuzz_corpus_media_keep_codec_holds_invariants() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/media_keep_codec")
        .canonicalize()
        .expect("canonicalize corpus");
    let (mut count, mut kept) = (0, 0);
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let Ok(path) = entry.expect("entry").path().canonicalize() else {
            continue;
        };
        if path.starts_with(&dir) && path.is_file() {
            kept += usize::from(media_keep_codec_oracle::check(
                &std::fs::read(&path).expect("read"),
            ));
            count += 1;
        }
    }
    assert!(count >= 6, "only {count} seeds");
    // The Opus, FLAC and ALAC seeds exercise the success invariants.
    assert!(kept >= 4, "only {kept} seeds were kept");
}

#[path = "../../../fuzz/oracles/tag_fixup.rs"]
mod tag_fixup_oracle;

/// The generated `tag_fixup` seeds, by file name: the options byte (every
/// tag, a cover, chapters, replacing the file's own), then the file.
fn tag_fixup_seeds() -> Vec<(&'static str, Vec<u8>)> {
    use bookclerk_mp4::fixture::ProgressiveFixture;
    use bookclerk_tags::fixtures;

    let with = |options: u8, file: &[u8]| [&[options], file].concat();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("seed.m4b");
    let progressive = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        ..ProgressiveFixture::with_generated_samples(10)
    };
    let write = |fixture: &ProgressiveFixture| {
        fixture.write(&path).expect("write fixture");
        std::fs::read(&path).expect("read fixture")
    };
    let plain = write(&progressive);
    let chapters = write(&progressive.with_chapter_track());
    vec![
        ("accepted-m4b", with(0x07, &plain)),
        ("accepted-m4b-title-only", with(0x10, &plain)),
        ("accepted-m4b-keep-chapters", with(0x07, &chapters)),
        ("accepted-m4b-replace-chapters", with(0x0f, &chapters)),
        ("accepted-mp3", with(0x07, &fixtures::tagged_mp3())),
        (
            "accepted-mp3-replace-chapters",
            with(0x0f, &fixtures::tagged_mp3()),
        ),
        ("accepted-flac", with(0x0f, &fixtures::tagged_flac())),
        ("accepted-opus", with(0x0f, &fixtures::tagged_ogg_opus())),
        ("matroska", with(0x0f, &fixtures::two_language_matroska())),
        ("text", with(0x0f, b"not a book at all")),
    ]
}

#[test]
fn fuzz_corpus_tag_fixup_holds_invariants() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/tag_fixup");
    for (name, bytes) in tag_fixup_seeds() {
        let path = dir.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(&dir).expect("corpus dir");
            std::fs::write(&path, &bytes).expect("write seed");
        }
        let stored = std::fs::read(&path).expect("seed missing; run with UPDATE_FUZZ_SEEDS=1");
        assert!(
            stored == bytes,
            "{name} is stale; run with UPDATE_FUZZ_SEEDS=1"
        );
    }
    let mut tagged = 0;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let path = entry.expect("entry").path();
        let ok = tag_fixup_oracle::check(&std::fs::read(&path).expect("read"));
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // Seeds a writer takes say so in their name.
        assert_eq!(ok, name.starts_with("accepted"), "seed {name}");
        tagged += usize::from(ok);
    }
    assert!(tagged > 0, "no seed was tagged");
}
