//! Replays the seed corpora of the fuzz targets this crate owns
//! (`docs/adr/untrusted-input-fuzzing.md`).

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/sign_in_visit.rs"]
mod sign_in_visit_oracle;

/// The seed corpus of `sign_in_visit`.
fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/sign_in_visit")
}

/// Mirrors `fuzz/fuzz_targets/sign_in_visit.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_sign_in_visit_holds_invariants() {
    let mut checked = 0;
    for path in std::fs::read_dir(corpus()).expect("sign_in_visit corpus") {
        sign_in_visit_oracle::check(&std::fs::read(path.expect("entry").path()).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no sign_in_visit seed");
}

/// Seeds for `sign_in_visit`: visits, page parts and forms, with and without
/// the page cookie, from the sandbox and from another site. Refresh with
/// `UPDATE_FUZZ_SEEDS=1`.
// Test code: failed I/O is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn sign_in_visit_seeds_are_current() {
    use sign_in_visit_oracle::{COOKIE, KEPT_FOR, PROOF};

    let carried = format!("cookie:theme=dark; {COOKIE}={PROOF}");
    let wrong = format!("cookie:{COOKIE}={PROOF}0; x{COOKIE}={PROOF}");
    let ask = |method: &str, fields: &[&str]| {
        let mut lines = vec![method, KEPT_FOR];
        lines.extend_from_slice(fields);
        lines.join("\n").into_bytes()
    };
    let visit = "sec-fetch-mode:navigate";
    let form = "content-type:application/x-www-form-urlencoded";
    let mut unreadable = ask("GET", &["accept:text/html"]);
    unreadable.extend_from_slice(b"\ncookie:\xff");
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("visit_bare", ask("GET", &[])),
        ("visit_carried", ask("GET", &[visit, &carried])),
        ("visit_wrong_cookie", ask("GET", &[visit, &wrong])),
        (
            "visit_second_cookie_field",
            ask("GET", &["cookie:a=b", &carried]),
        ),
        ("visit_unreadable_cookie", unreadable),
        (
            "visit_plain_http",
            ask("GET", &["accept:text/html,*/*;q=0.8"]),
        ),
        ("visit_head", ask("HEAD", &[visit, "origin:null"])),
        (
            "visit_framed",
            ask("GET", &["sec-fetch-mode:no-cors", "sec-fetch-dest:embed"]),
        ),
        (
            "part_script",
            ask("GET", &["sec-fetch-mode:no-cors", "sec-fetch-dest:script"]),
        ),
        (
            "part_fetch",
            ask(
                "POST",
                &["sec-fetch-mode:cors", "sec-fetch-dest:empty", "origin:null"],
            ),
        ),
        (
            "part_plain_http",
            ask("GET", &["accept:image/avif,image/webp"]),
        ),
        ("form_sandboxed", ask("POST", &[visit, form, "origin:null"])),
        (
            "form_carried",
            ask("POST", &[visit, form, "origin:null", &carried]),
        ),
        (
            "form_other_site",
            ask("POST", &[visit, form, "origin:https://evil.example"]),
        ),
        ("form_no_origin", ask("POST", &[visit, form])),
    ];
    let dir = corpus();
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

/// Random requests put together from the words the rules read, so most
/// inputs reach a decision that raw bytes would seldom reach.
#[test]
fn random_sign_in_visits_hold_invariants() {
    use proptest::prelude::*;
    use sign_in_visit_oracle::{COOKIE, KEPT_FOR, PROOF};

    let method = prop::sample::select(vec!["GET", "HEAD", "POST", "PUT", "get", ""]);
    let target = prop::sample::select(vec![KEPT_FOR, "/api/portal/sign-in/x", ""]);
    let name = prop::sample::select(vec![
        "cookie",
        "Cookie",
        "accept",
        "origin",
        "sec-fetch-mode",
        "Sec-Fetch-Dest",
        "x",
    ]);
    let value = prop::sample::select(vec![
        format!("{COOKIE}={PROOF}"),
        format!("a=b ;\t{COOKIE}={PROOF} "),
        format!("{COOKIE}={PROOF}="),
        format!("{COOKIE} ={PROOF}"),
        format!("{COOKIE}="),
        "null".into(),
        "https://evil.example".into(),
        "navigate".into(),
        "cors".into(),
        "no-cors".into(),
        "iframe".into(),
        "script".into(),
        "TEXT/HTML".into(),
        "image/*".into(),
        "\u{e9}".into(),
        String::new(),
    ]);
    let fields = prop::collection::vec((name, value), 0..6);
    proptest!(ProptestConfig::with_cases(4096), |(m in method, t in target, f in fields)| {
        let mut lines = vec![m.to_string(), t.to_string()];
        lines.extend(f.iter().map(|(n, v)| format!("{n}:{v}")));
        sign_in_visit_oracle::check(lines.join("\n").as_bytes());
    });
}
