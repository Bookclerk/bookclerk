//! Replays the checked-in `media_pcm_wire` and `media_job_reply` fuzz corpora in PR CI (no libFuzzer
//! required; `docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/media_pcm_wire.rs"]
mod media_pcm_wire_oracle;

#[path = "../../../fuzz/oracles/media_job_reply.rs"]
mod media_job_reply_oracle;

/// Regular files directly under `fuzz/corpus/media_pcm_wire/`.
fn pcm_wire_corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/media_pcm_wire")
}

/// The generated `media_pcm_wire` seeds: selector byte (`0 mod 3`
/// request, `1 mod 3` reply, `2 mod 3` stream after a piece-size byte),
/// then the bytes.
fn pcm_wire_seeds() -> Vec<(&'static str, Vec<u8>)> {
    use bookclerk_media::pcm_wire::{encode_reply, encode_request, PcmReply, PcmRequest};
    use bookclerk_media::PcmHeader;

    let body = |frame: Vec<u8>| frame[4..].to_vec();
    let with = |selector: u8, bytes: Vec<u8>| [vec![selector], bytes].concat();
    let header = PcmHeader {
        sample_rate: 44_100,
        channels: 2,
        start_ms: 2_000,
        duration_ms: Some(3_600_000),
    };
    let reply = |reply: PcmReply| encode_reply(&reply).expect("encode");
    let stream: Vec<u8> = [
        reply(PcmReply::Need {
            offset: 0,
            len: 262_144,
        }),
        reply(PcmReply::Format(header)),
        reply(PcmReply::Pcm(vec![1, -1, 2, -2])),
        reply(PcmReply::Need {
            offset: 262_144,
            len: 4096,
        }),
        reply(PcmReply::Pcm(vec![i16::MAX, i16::MIN])),
        reply(PcmReply::End),
    ]
    .concat();
    let half_frame: Vec<u8> = [
        reply(PcmReply::Format(header)),
        reply(PcmReply::Pcm(vec![1, 2, 3])),
    ]
    .concat();
    let failed: Vec<u8> = [
        reply(PcmReply::Format(PcmHeader {
            channels: 1,
            duration_ms: None,
            ..header
        })),
        reply(PcmReply::Failed {
            message: "decode error".into(),
        }),
        reply(PcmReply::End),
    ]
    .concat();
    vec![
        (
            "request_open",
            with(
                0,
                body(
                    encode_request(&PcmRequest::Open {
                        size: 1 << 30,
                        start_ms: 90_000,
                    })
                    .expect("encode"),
                ),
            ),
        ),
        (
            "request_data",
            with(
                3,
                body(
                    encode_request(&PcmRequest::Data {
                        offset: 7,
                        bytes: vec![0xaa; 16],
                    })
                    .expect("encode"),
                ),
            ),
        ),
        (
            "reply_need",
            with(1, body(reply(PcmReply::Need { offset: 9, len: 1 }))),
        ),
        (
            "reply_format",
            with(4, body(reply(PcmReply::Format(header)))),
        ),
        (
            "reply_pcm",
            with(7, body(reply(PcmReply::Pcm(vec![0, 1, 2, 3])))),
        ),
        (
            "reply_failed",
            with(
                10,
                body(reply(PcmReply::Failed {
                    message: "no audio track".into(),
                })),
            ),
        ),
        ("reply_end", with(13, body(reply(PcmReply::End)))),
        ("reply_unknown_tag", vec![1, 9]),
        ("reply_bad_format", vec![1, 1, 0, 0, 0, 0, 3]),
        ("stream_whole", [vec![2, 7], stream.clone()].concat()),
        ("stream_one_byte_pieces", [vec![5, 1], stream].concat()),
        ("stream_half_frame", [vec![8, 64], half_frame].concat()),
        ("stream_after_failure", [vec![11, 3], failed].concat()),
        (
            "stream_oversized_prefix",
            vec![2, 4, 0xff, 0xff, 0xff, 0xff, 0],
        ),
    ]
}

/// Regular files directly under `fuzz/corpus/media_job_reply/`.
fn job_reply_corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/media_job_reply")
}

/// The generated `media_job_reply` seeds: the job (first byte, modulo 5:
/// file, package, alignment, stream view, archive), then the reply.
fn job_reply_seeds() -> Vec<(&'static str, Vec<u8>)> {
    use bookclerk_archive::{ArchiveFormat, EntryPath, ExtractReport, WrittenEntry};
    use bookclerk_media::{MediaJobOutput, MediaJobReply};

    let ok = |job: u8, output: MediaJobOutput| {
        let reply = serde_json::to_vec(&MediaJobReply::Ok(output)).expect("encode");
        [vec![job], reply].concat()
    };
    let chapters = |titles: &[&str]| -> Vec<(String, u64)> {
        titles
            .iter()
            .zip([0, 60_000, 120_000])
            .map(|(t, at)| ((*t).into(), at))
            .collect()
    };
    let packaged = |titles: &[&str]| MediaJobOutput::FileWithChapters {
        chapters: chapters(titles),
        track: Some(1),
    };
    let aligned = |titles: &[&str]| MediaJobOutput::Chapters {
        chapters: chapters(titles),
    };
    let mut report = ExtractReport::new(ArchiveFormat::Zip);
    report.written.push(WrittenEntry {
        path: EntryPath::admit("cd1/one.mp3").expect("path"),
        bytes: 3,
    });
    report.total_bytes = 3;
    let report = Box::new(report);
    let failed = serde_json::to_vec(&MediaJobReply::Err {
        message: "not an audio\n\u{1b}[31m file".into(),
    })
    .expect("encode");
    vec![
        ("file", ok(0, MediaJobOutput::File)),
        ("package", ok(1, packaged(&["One", "Two"]))),
        ("package_too_many", ok(1, packaged(&["One", "Two", "Three"]))),
        ("align", ok(2, aligned(&["One", "Two"]))),
        ("align_other_titles", ok(2, aligned(&["One", "Evil"]))),
        (
            "stream_view",
            ok(
                3,
                MediaJobOutput::StreamView {
                    source_start: 40,
                    source_len: 4096,
                },
            ),
        ),
        (
            "extracted",
            ok(4, MediaJobOutput::Extracted { report: report.clone() }),
        ),
        ("another_job", ok(0, MediaJobOutput::Extracted { report })),
        ("failed", [vec![0], failed].concat()),
        ("not_json", b"\0worker: \x1b[1mcrash".to_vec()),
        (
            "path_outside",
            [
                vec![4],
                br#"{"status":"ok","result":"extracted","report":{"format":"zip","written":[{"path":"../key","bytes":3}],"refused":[],"totalBytes":3}}"#.to_vec(),
            ]
            .concat(),
        ),
    ]
}

/// Writes the seeds when `UPDATE_FUZZ_SEEDS` is set, checks they are
/// current, and runs `check` on every file under `dir`.
fn replay(dir: &Path, seeds: Vec<(&'static str, Vec<u8>)>, check: fn(&[u8])) {
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::create_dir_all(dir).expect("corpus dir");
        for (name, bytes) in &seeds {
            std::fs::write(dir.join(name), bytes).expect("write seed");
        }
    }
    for (name, bytes) in &seeds {
        let stored =
            std::fs::read(dir.join(name)).expect("seed missing; run with UPDATE_FUZZ_SEEDS=1");
        assert_eq!(
            &stored, bytes,
            "{name} is stale; run with UPDATE_FUZZ_SEEDS=1"
        );
    }
    let dir = dir.canonicalize().expect("canonicalize corpus");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let path = entry.expect("entry").path();
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if path.starts_with(&dir) && path.is_file() {
            check(&std::fs::read(&path).expect("read"));
            count += 1;
        }
    }
    assert!(count >= seeds.len());
}

#[test]
fn fuzz_corpus_media_pcm_wire_holds_invariants() {
    replay(
        &pcm_wire_corpus(),
        pcm_wire_seeds(),
        media_pcm_wire_oracle::check,
    );
}

#[test]
fn fuzz_corpus_media_job_reply_holds_invariants() {
    replay(
        &job_reply_corpus(),
        job_reply_seeds(),
        media_job_reply_oracle::check,
    );
}
