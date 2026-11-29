//! Matches labels real storefronts and metadata sources send (Audible
//! category ladders, Libro.fm and publisher tags, Open Library subjects,
//! BISAC and Thema codes) against the bundled vocabulary, so a vocabulary
//! edit that loses one of them fails here.

use bookclerk_genres::{LabelPiece, MatchKind, PieceOutcome, Vocabulary};

/// Label paths (pieces joined by " > ") and the concept ids each should
/// resolve to, in any order.
const CASES: &[(&str, &[&str])] = &[
    // Audible ladders: the leaf is often only meaningful under its parent.
    (
        "Science Fiction & Fantasy > Fantasy > Epic",
        &["epic-fantasy"],
    ),
    (
        "Science Fiction & Fantasy > Science Fiction > Space Opera",
        &["space-opera"],
    ),
    (
        "Science Fiction & Fantasy > Science Fiction > Military",
        &["military-science-fiction"],
    ),
    (
        "Science Fiction & Fantasy > Fantasy > Urban",
        &["urban-fantasy"],
    ),
    (
        "Mystery, Thriller & Suspense > Thriller & Suspense > Psychological",
        &["psychological-thriller"],
    ),
    (
        "Mystery, Thriller & Suspense > Mystery > Cozy",
        &["cozy-mystery"],
    ),
    (
        "Mystery, Thriller & Suspense > Crime Fiction > Noir",
        &["noir"],
    ),
    ("Romance > Contemporary", &["contemporary-romance"]),
    ("Romance > Historical > Regency", &["historical-romance"]),
    (
        "Literature & Fiction > Historical Fiction",
        &["historical-fiction"],
    ),
    (
        "Literature & Fiction > Action & Adventure > War",
        &["action-adventure", "military"],
    ),
    ("Literature & Fiction > Humor & Satire", &["humor-fiction"]),
    ("Literature & Fiction > Classics", &["classics"]),
    (
        "Biographies & Memoirs > Entertainment & Celebrities",
        &["entertainment-biography"],
    ),
    ("History > Military > World War II", &["military-history"]),
    (
        "Health & Wellness > Psychology & Mental Health",
        &["health", "psychology"],
    ),
    ("Politics & Social Sciences > Philosophy", &["philosophy"]),
    (
        "Teen & Young Adult > Science Fiction & Fantasy > Fantasy",
        &["teen", "fantasy"],
    ),
    (
        "Children's Audiobooks > Fairy Tales, Folk Tales & Myths",
        &["children", "myths-folklore"],
    ),
    (
        "Science & Engineering > Science > Astronomy & Space Science",
        &["space-science"],
    ),
    // A combined category keeps both members until a later piece narrows it.
    ("Science Fiction & Fantasy", &["science-fiction", "fantasy"]),
    // Flat store and publisher tags.
    ("LitRPG", &["litrpg"]),
    ("Thrillers", &["thriller"]),
    ("Biography & Memoir", &["biography-memoir"]),
    ("Young Adult", &["teen"]),
    ("Kids", &["children"]),
    ("Cozy Mysteries", &["cozy-mystery"]),
    ("Women's fiction", &["womens-fiction"]),
    ("Sci-Fi", &["science-fiction"]),
    ("Post-Apocalyptic", &["post-apocalyptic"]),
    ("Found family", &["found-family"]),
    ("Enemies to lovers", &["enemies-to-lovers"]),
    ("Cultivation", &["progression-fantasy"]),
    ("Grimdark", &["dark"]),
    // Open Library subjects.
    ("Fantasy fiction", &["fantasy"]),
    ("Detective and mystery stories", &["mystery"]),
    ("Juvenile fiction", &["children"]),
    ("Domestic fiction", &["family"]),
    ("Love stories", &["romance"]),
    // Codes.
    ("FIC009000", &["fantasy"]),
    ("FMB", &["epic-fantasy"]),
    ("JUV037000", &["fantasy", "children"]),
    // Noise.
    ("Fiction", &[]),
    ("Audible Original", &[]),
    ("Literature & Fiction", &[]),
];

#[test]
fn real_store_labels_resolve_to_the_expected_concepts() {
    let vocabulary = Vocabulary::bundled();
    let mut failures = Vec::new();
    for (label, expected) in CASES {
        let path: Vec<LabelPiece<'_>> = label
            .split(" > ")
            .map(|name| LabelPiece {
                name,
                source_id: None,
            })
            .collect();
        let mut got: Vec<&str> = Vec::new();
        let result = vocabulary.match_path(&path);
        got.extend(result.concepts.iter().map(|(id, _, _)| id.as_str()));
        got.sort_unstable();
        let mut want = expected.to_vec();
        want.sort_unstable();
        if got != want {
            failures.push(format!("{label:?}: expected {want:?}, got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_source_id_code_outranks_the_display_name() {
    let piece = LabelPiece {
        name: "Something the store renamed",
        source_id: Some("FMB"),
    };
    let result = Vocabulary::bundled().match_path(&[piece]);
    assert_eq!(result.pieces.len(), 1);
    assert!(
        matches!(&result.pieces[0], PieceOutcome::Matched(found) if found[0].1 == MatchKind::ThemaCode)
    );
    assert_eq!(result.concepts[0].0.as_str(), "epic-fantasy");
}

#[test]
fn arbitrary_text_never_panics_and_keeps_one_outcome_per_piece() {
    let vocabulary = Vocabulary::bundled();
    let long = "x".repeat(10_000);
    let inputs = [
        "",
        " ",
        "&&&",
        "\u{0}",
        "ÄÖÜ ß",
        long.as_str(),
        "FIC",
        "AAA000000",
        "5AN",
    ];
    for name in inputs {
        let path = [
            LabelPiece {
                name,
                source_id: Some(name),
            },
            LabelPiece {
                name,
                source_id: None,
            },
        ];
        let result = vocabulary.match_path(&path);
        assert_eq!(result.pieces.len(), 2);
    }
}
