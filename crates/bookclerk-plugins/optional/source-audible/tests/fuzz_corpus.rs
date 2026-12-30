//! Replays the checked-in `audible_decrypt`, `audible_library_item`,
//! `audible_price`, `audible_sign_in` and `widevine_device` fuzz corpora in PR CI (no libFuzzer required), through the same oracles as the
//! fuzz targets.

// Test code: a broken invariant panics.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use bookclerk_plugin_source_audible::{check_wvd, OwnDevice, OWN_DEVICE_SETTING};

#[path = "../../../../../fuzz/oracles/audible_decrypt.rs"]
mod oracle;

#[path = "../../../../../fuzz/oracles/audible_library_item.rs"]
mod library_item;

#[path = "../../../../../fuzz/oracles/audible_price.rs"]
mod audible_price;

#[path = "../../../../../fuzz/oracles/audible_sign_in.rs"]
mod sign_in;

#[path = "../../../../../fuzz/oracles/widevine_device.rs"]
mod widevine_device;

#[test]
fn fuzz_corpus_audible_sign_in_holds_its_invariants() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus/audible_sign_in")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut seen = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let bytes = std::fs::read(entry.expect("entry").path()).expect("read");
        assert!(
            bytes.len() <= sign_in::MAX_INPUT_BYTES,
            "a seed the fuzz target skips"
        );
        seen.insert(sign_in::check(&bytes));
    }
    // The seeds reach every way a form and a page can be read.
    for outcome in [
        sign_in::Outcome::TypedHere,
        sign_in::Outcome::OnAmazon,
        sign_in::Outcome::Filled,
        sign_in::Outcome::EmailOnly,
        sign_in::Outcome::Refused,
        sign_in::Outcome::HandedOn,
    ] {
        assert!(seen.contains(&outcome), "no seed reached {outcome:?}");
    }
}

#[test]
fn fuzz_corpus_audible_library_item_holds_its_invariants() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus/audible_library_item")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut ids = 0usize;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let bytes = std::fs::read(entry.expect("entry").path()).expect("read");
        assert!(
            bytes.len() <= library_item::MAX_INPUT_BYTES,
            "a seed the fuzz target skips"
        );
        ids += library_item::check(&bytes);
    }
    assert!(ids > 0, "no seed carried an author's id");
}

#[test]
fn fuzz_corpus_audible_price_holds_its_invariants() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus/audible_price")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut priced = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let path = entry.expect("entry").path();
        let bytes = std::fs::read(&path).expect("read");
        if audible_price::check(&bytes) {
            priced.push(path.file_name().unwrap().to_str().unwrap().to_string());
        }
    }
    // The checks on accepted prices ran, on each shape a price has.
    for name in ["list_yen", "member_and_credit", "public_sale"] {
        assert!(priced.iter().any(|seed| seed == name), "no price in {name}");
    }
}

#[test]
fn fuzz_corpus_widevine_device_holds_its_invariants() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus/widevine_device")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut accepted = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let path = entry.expect("entry").path();
        let bytes = std::fs::read(&path).expect("read");
        if bytes.len() > widevine_device::MAX_INPUT_BYTES {
            continue;
        }
        widevine_device::check(&bytes);
        let own = std::str::from_utf8(&bytes).ok().and_then(|text| {
            OwnDevice::from_secrets(&serde_json::json!({ OWN_DEVICE_SETTING: text }))
        });
        if own.is_some_and(|own| own.check().is_ok()) || check_wvd(&bytes).is_ok() {
            accepted.push(path.file_name().unwrap().to_str().unwrap().to_string());
        }
    }
    // The checks on accepted files ran, on each valid form.
    for name in [
        "v2_android_l3",
        "v1_with_vmp_tail",
        "chrome_empty_client_id",
        "setting_one_line",
        "setting_wrapped",
    ] {
        assert!(accepted.iter().any(|seed| seed == name), "refused {name}");
    }
}

#[test]
fn fuzz_corpus_audible_decrypt_holds_its_invariants() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus/audible_decrypt")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let out_dir = tempfile::tempdir().expect("tempdir");
    let output = out_dir.path().join("out.m4b");
    let mut replayed = 0usize;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let Ok(path) = entry.expect("entry").path().canonicalize() else {
            continue;
        };
        if !path.starts_with(&dir) || !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).expect("read");
        if bytes.len() > oracle::MAX_INPUT_BYTES {
            continue;
        }
        oracle::check(&path, &output, &bytes);
        replayed += 1;
    }
    assert!(replayed > 0, "no corpus files under {}", dir.display());
}

/// The oracle reads `ftyp` brands after the header, whichever size form it
/// uses: the minor version of a 64-bit `ftyp` is not a brand.
#[test]
fn a_64_bit_ftyp_minor_version_is_not_read_as_a_brand() {
    let boxed = |kind: &[u8; 4], body: &[u8]| {
        let mut out = u32::try_from(8 + body.len())
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    };
    // ftyp: major "M4B ", minor version "dash", one brand "isom".
    let mut ftyp = 1u32.to_be_bytes().to_vec();
    ftyp.extend_from_slice(b"ftyp");
    ftyp.extend_from_slice(&28u64.to_be_bytes());
    ftyp.extend_from_slice(b"M4B dashisom");
    let sidx = boxed(b"sidx", &[0; 4]);
    assert!(!oracle::looks_fragmented(
        &[ftyp.clone(), sidx.clone()].concat()
    ));
    // A real `dash` brand beside a `sidx` still counts.
    ftyp.truncate(16);
    ftyp[8..16].copy_from_slice(&32u64.to_be_bytes());
    ftyp.extend_from_slice(b"M4B \0\0\0\0isomdash");
    assert!(oracle::looks_fragmented(&[ftyp, sidx].concat()));
}
