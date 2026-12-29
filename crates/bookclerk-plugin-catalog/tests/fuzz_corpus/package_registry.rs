//! Replays the checked-in `package_registry` fuzz corpus in PR CI (no
//! libFuzzer required), so a registry answer that once got past the host's
//! checks stays refused (`docs/adr/untrusted-input-fuzzing.md`).

use std::path::Path;

#[path = "../../../../fuzz/oracles/package_registry.rs"]
mod oracle;

#[test]
fn fuzz_corpus_package_registry_holds_invariants() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/package_registry");
    let mut taken = 0;
    for entry in std::fs::read_dir(dir).expect("fuzz corpus") {
        let path = entry.expect("entry").path();
        if !path.is_file() {
            continue;
        }
        let ok = oracle::check(&std::fs::read(&path).expect("read"));
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // Seeds the host takes say so in their name.
        assert_eq!(ok, name.starts_with("accepted"), "seed {name}");
        taken += usize::from(ok);
    }
    assert!(taken > 0, "no seed was taken");
}
