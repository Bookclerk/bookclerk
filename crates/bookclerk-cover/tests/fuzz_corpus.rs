//! Replays the checked-in `cover_process`, `cover_wire`, `cover_token` and
//! `cache_headers` fuzz corpora in PR CI (no libFuzzer required), so an input
//! that once broke the cover pipeline, the worker frames, the token and
//! Gravatar checks or the `If-None-Match` reader stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(
    clippy::missing_panics_doc,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use std::io::Cursor;
use std::path::{Path, PathBuf};

use bookclerk_cover::wire::{encode_reply, encode_request, Reply, Request};
use bookclerk_cover::{CoverSize, CoverSizes};
use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

#[path = "../../../fuzz/oracles/cover_process.rs"]
mod cover_process_oracle;

#[path = "../../../fuzz/oracles/cover_wire.rs"]
mod cover_wire_oracle;

#[path = "../../../fuzz/oracles/cover_token.rs"]
mod cover_token_oracle;

#[path = "../../../fuzz/oracles/cache_headers.rs"]
mod cache_headers_oracle;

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

/// `image` encoded as `format`.
fn encoded(image: &image::DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).expect("encode seed");
    out.into_inner()
}

/// A 5 × 9 solid image.
fn tall() -> image::DynamicImage {
    image::DynamicImage::ImageRgb8(RgbImage::from_pixel(5, 9, Rgb([1, 2, 3])))
}

/// The generated `cover_process` seeds, by file name.
fn process_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let wide = image::DynamicImage::ImageRgb8(RgbImage::from_fn(400, 90, |x, y| {
        Rgb([(x % 256) as u8, (y * 2) as u8, 128])
    }));
    let alpha = image::DynamicImage::ImageRgba8(RgbaImage::from_fn(3, 2, |x, _| {
        Rgba([200, 10, 10, (x * 100) as u8])
    }));
    // Rounding its height once for 128 px, or by way of 360 px, differs.
    let rounding = image::DynamicImage::ImageRgb8(RgbImage::from_pixel(361, 182, Rgb([1, 2, 3])));
    let png = encoded(&wide, ImageFormat::Png);
    let mut big_header = encoded(&tall(), ImageFormat::Png);
    // IHDR width and height (bytes 16..24) claim 6000 × 6000.
    big_header[16..24].copy_from_slice(&[0, 0, 0x17, 0x70, 0, 0, 0x17, 0x70]);
    vec![
        ("wide.png", png.clone()),
        ("alpha.png", encoded(&alpha, ImageFormat::Png)),
        ("rounding.png", encoded(&rounding, ImageFormat::Png)),
        ("tall.jpg", encoded(&tall(), ImageFormat::Jpeg)),
        ("wide.jpg", encoded(&wide, ImageFormat::Jpeg)),
        ("alpha.webp", encoded(&alpha, ImageFormat::WebP)),
        ("truncated.png", png[..png.len() / 2].to_vec()),
        ("oversized_header.png", big_header),
        (
            "svg.txt",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"/>".to_vec(),
        ),
        ("gif.bin", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec()),
        ("riff_junk.bin", b"RIFF\x04\x00\x00\x00WEBPVP8 ".to_vec()),
        ("jpeg_signature_only.bin", vec![0xFF, 0xD8, 0xFF]),
    ]
}

/// The generated `cover_wire` seeds: selector byte (even: request, odd:
/// reply), then the frame body.
fn wire_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let set = bookclerk_cover::process(
        &encoded(&tall(), ImageFormat::Png),
        CoverSizes::only(CoverSize::Full).with(CoverSize::Thumb),
    )
    .expect("set");
    let body = |frame: Vec<u8>| frame[4..].to_vec();
    let with = |selector: u8, body: Vec<u8>| [vec![selector], body].concat();
    let request = body(
        encode_request(&Request {
            id: 7,
            sizes: CoverSizes::all(),
            cover: b"\xFF\xD8\xFFcover".to_vec(),
        })
        .expect("request"),
    );
    let ok = body(encode_reply(&Reply::Ok { id: 7, set }).expect("ok"));
    let err = body(
        encode_reply(&Reply::Err {
            id: 8,
            message: "not a JPEG, PNG or WebP image".into(),
        })
        .expect("err"),
    );
    let mut trailing = ok.clone();
    trailing.push(0);
    let mut unknown_tag = err.clone();
    unknown_tag[8] = 9;
    vec![
        ("request.bin", with(0, request.clone())),
        ("request_short.bin", with(0, request[..5].to_vec())),
        ("reply_ok.bin", with(1, ok.clone())),
        ("reply_err.bin", with(1, err)),
        ("reply_trailing.bin", with(1, trailing)),
        ("reply_truncated.bin", with(1, ok[..ok.len() - 3].to_vec())),
        ("reply_unknown_tag.bin", with(1, unknown_tag)),
    ]
}

/// The generated `cover_token` seeds: tokens under the oracle's key, and
/// URL inputs (first byte picks the byte to flip, the rest is the URL).
fn token_seeds() -> Vec<(&'static str, Vec<u8>)> {
    use base64::Engine as _;
    let key = bookclerk_cover::token::TokenKey::from_bytes(cover_token_oracle::key_bytes());
    let url = "https://m.media-amazon.com/images/I/51abc.jpg";
    let token = bookclerk_cover::token::sign(&key, url).expect("token");
    let (encoded, tag) = token.split_once('.').expect("dot");
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let http = engine.encode("http://img.example/a.jpg");
    vec![
        ("valid.txt", token.clone().into_bytes()),
        (
            "short_tag.txt",
            format!("{encoded}.{}", &tag[..8]).into_bytes(),
        ),
        ("long_tag.txt", format!("{token}AA").into_bytes()),
        ("no_dot.txt", encoded.as_bytes().to_vec()),
        ("swapped_url.txt", format!("{http}.{tag}").into_bytes()),
        ("padded.txt", format!("{encoded}=.{tag}").into_bytes()),
        ("url_https.bin", [b"".as_slice(), url.as_bytes()].concat()),
        ("url_http.bin", b"http://img.example/a.jpg".to_vec()),
        (
            "url_userinfo.bin",
            b"https://u:p@img.example:8443/a?b#c".to_vec(),
        ),
        // Gravatar hashes from the avatar route's path.
        (
            "gravatar_valid.txt",
            "0123456789abcdef".repeat(4).into_bytes(),
        ),
        (
            "gravatar_upper.txt",
            "0123456789ABCDEF".repeat(4).into_bytes(),
        ),
        (
            "gravatar_short.txt",
            "0123456789abcdef".repeat(4).as_bytes()[1..].to_vec(),
        ),
        (
            "gravatar_query.txt",
            format!("{}?s=1&d=x", &"0123456789abcdef".repeat(4)[..56]).into_bytes(),
        ),
    ]
}

/// The generated `cache_headers` seeds: built lists (mode byte 0) that hit
/// and miss the current tag, raw headers (mode byte 1), including one
/// that names the tag of an empty body, which the raw mode also checks,
/// built `Cache-Control` lists (mode byte 2) and raw upstream headers
/// (mode byte 3).
fn cache_header_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let built = |elements: &[&[u8]]| {
        let mut out = vec![0u8];
        out.extend_from_slice(b"seed");
        for element in elements {
            out.push(0xff);
            out.extend_from_slice(element);
        }
        out
    };
    let raw = |header: &[u8]| {
        let mut out = vec![1u8];
        out.extend_from_slice(header);
        out
    };
    let upstream = |fields: &[&[u8]]| {
        let mut out = vec![3u8];
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                out.push(0xff);
            }
            out.extend_from_slice(field);
        }
        out
    };
    let empty_tag = bookclerk_cover::http_cache::EntityTag::of(b"").header_value();
    vec![
        ("built_current.bin", built(&[&[2]])),
        ("built_weak_list.bin", built(&[b"\0old", &[3], b"\0older"])),
        ("built_miss.bin", built(&[b"\0nope", b"\x01W/\"bad"])),
        ("raw_star.bin", raw(b" * ")),
        (
            "raw_list_empty_tag.bin",
            raw(format!("\"old\", W/{empty_tag}").as_bytes()),
        ),
        ("raw_junk_after_tag.bin", raw(b"\"abc\"x, ,")),
        ("raw_unterminated.bin", raw(b"W/\"abc")),
        // max-age=16*0x0100 s, s-maxage, an extension, Age 5 min.
        (
            "fresh_built_s_maxage.bin",
            vec![2, 2, 1, 0, 0x81, 0, 0x10, 5, 9, 9, 5],
        ),
        // NO-CACHE beside a long, spaced max-age.
        (
            "fresh_built_no_cache.bin",
            vec![2, 0xc5, 0, 0, 0x80, 0xff, 0xff],
        ),
        // private, NO-STORE.
        ("fresh_built_no_store.bin", vec![2, 4, 0, 0, 0x46, 0, 0]),
        (
            "fresh_raw_all.bin",
            upstream(&[
                b"public, max-age=600, ext=\"a,b\"",
                b"Wed, 02 Sep 2026 00:00:00 GMT",
                b"Tue, 01 Sep 2026 00:00:00 GMT",
                b"30",
                b" W/\"v1\" ",
                b"Mon, 31 Aug 2026 00:00:00 GMT",
            ]),
        ),
        (
            "fresh_raw_bad.bin",
            upstream(&[
                b"no-store=\"x",
                b"0",
                b"yesterday",
                b"-1",
                b"\"a\", \"b\"",
                b"x",
            ]),
        ),
        (
            "fresh_raw_obsolete_dates.bin",
            upstream(&[
                b"",
                b"Wednesday, 02-Sep-26 00:00:00 GMT",
                b"Tue Sep  1 00:00:00 2026",
            ]),
        ),
    ]
}

#[test]
fn generated_seeds_are_current() {
    for (name, bytes) in cache_header_seeds() {
        seed("cache_headers", name, &bytes);
    }
    for (name, bytes) in process_seeds() {
        seed("cover_process", name, &bytes);
    }
    for (name, bytes) in wire_seeds() {
        seed("cover_wire", name, &bytes);
    }
    for (name, bytes) in token_seeds() {
        seed("cover_token", name, &bytes);
    }
}

#[test]
fn fuzz_corpus_cover_process_holds_invariants() {
    let mut accepted = 0;
    for path in corpus_files("cover_process") {
        let data = std::fs::read(&path).expect("read");
        cover_process_oracle::check(&data);
        accepted += usize::from(bookclerk_cover::process(&data, CoverSizes::NONE).is_ok());
    }
    // The valid images in the corpus exercise the success invariants.
    assert!(accepted >= 4, "only {accepted} seeds decoded");
}

#[test]
fn fuzz_corpus_cover_wire_holds_invariants() {
    for path in corpus_files("cover_wire") {
        cover_wire_oracle::check(&std::fs::read(&path).expect("read"));
    }
}

#[test]
fn fuzz_corpus_cover_token_holds_invariants() {
    let key = bookclerk_cover::token::TokenKey::from_bytes(cover_token_oracle::key_bytes());
    let mut opened = 0;
    for path in corpus_files("cover_token") {
        let data = std::fs::read(&path).expect("read");
        cover_token_oracle::check(&data);
        opened += usize::from(
            std::str::from_utf8(&data)
                .ok()
                .and_then(|token| bookclerk_cover::token::open(&key, token))
                .is_some(),
        );
    }
    // Only the one valid token in the corpus opens.
    assert_eq!(opened, 1);
}

#[test]
fn fuzz_corpus_cache_headers_holds_invariants() {
    let empty = bookclerk_cover::http_cache::EntityTag::of(b"");
    let mut matched = 0;
    for path in corpus_files("cache_headers") {
        let data = std::fs::read(&path).expect("read");
        cache_headers_oracle::check(&data);
        if let Some((1, header)) = data.split_first().map(|(m, h)| (*m, h)) {
            matched += usize::from(bookclerk_cover::http_cache::if_none_match(header, &empty));
        }
    }
    // `*` and the list naming the empty body's tag match it.
    assert_eq!(matched, 2);
}
