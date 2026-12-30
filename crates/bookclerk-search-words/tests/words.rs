//! The model over the tiny test model of the embedder plugin.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use bookclerk_model_pack::Pooling;
use bookclerk_search_words::exports::{words_input, words_load, words_plan, words_vector};
use bookclerk_search_words::model::{Loading, SearchModel, WordsError};
use bookclerk_text_model::text::Role;

#[path = "../../bookclerk-plugins/platform/ai-embedder/tests/support/tiny_model.rs"]
mod tiny_model;

/// The files of a tiny model.
struct Files {
    /// `model.json`.
    manifest: Vec<u8>,
    /// The tokenizer.
    tokenizer: Vec<u8>,
    /// The graph.
    graph: Vec<u8>,
    /// The base rows, whole.
    rows: Vec<u8>,
}

/// Reads a model directory.
fn read(dir: &Path) -> Files {
    let file = |name: &str| std::fs::read(dir.join(name)).unwrap();
    Files {
        manifest: file("model.json"),
        tokenizer: file("tokenizer.spm.fb"),
        graph: file("core.onnx"),
        rows: file("base.rows"),
    }
}

/// The whole tiny model's files.
fn whole(query_prefix: &str) -> Files {
    let dir = tempfile::tempdir().unwrap();
    let model = tiny_model::write_whole_model(dir.path(), "tiny", Pooling::Mean, query_prefix);
    read(&model.dir)
}

/// Loads a model as the Worker does.
fn load(files: &Files) -> Result<SearchModel, WordsError> {
    let mut loading = Loading::new(&files.manifest)?;
    let head = loading.head_bytes(&files.rows[..16])?;
    loading.rows(&files.rows[..head])?;
    loading.tokenizer(files.tokenizer.clone())?;
    loading.graph(files.graph.clone())?;
    loading.finish()
}

/// The bytes of the blocks a text needs.
fn blocks(model: &SearchModel, files: &Files, text: &str, role: Role) -> Vec<u8> {
    let mut bytes = Vec::new();
    for block in model.plan(text, role).unwrap() {
        let start = usize::try_from(block.offset).unwrap();
        bytes.extend_from_slice(&files.rows[start..start + block.bytes]);
    }
    bytes
}

#[test]
fn search_words_get_the_vector_the_model_defines() {
    let files = whole("");
    let model = load(&files).unwrap();
    for text in ["a ring", "A detective in Victorian London", "é", ""] {
        let vector = model
            .vector(
                text,
                Role::Query,
                &blocks(&model, &files, text, Role::Query),
            )
            .unwrap();
        tiny_model::assert_close(&vector, &tiny_model::expected(&tiny_model::framed(text)));
    }
}

#[test]
fn the_query_prefix_is_used_and_blocks_come_once() {
    let files = whole("Query: ");
    let model = load(&files).unwrap();
    let vector = model
        .vector(
            "a ring",
            Role::Query,
            &blocks(&model, &files, "a ring", Role::Query),
        )
        .unwrap();
    tiny_model::assert_close(
        &vector,
        &tiny_model::expected(&tiny_model::framed("Query: a ring")),
    );
    let plan = model.plan("a ring a ring a ring", Role::Query).unwrap();
    assert!(plan.is_sorted_by(|a, b| a.offset < b.offset));
}

#[test]
fn a_text_to_be_found_goes_without_the_query_prefix() {
    let files = whole("Query: ");
    let model = load(&files).unwrap();
    let bytes = blocks(&model, &files, "a ring", Role::Document);
    let vector = model.vector("a ring", Role::Document, &bytes).unwrap();
    tiny_model::assert_close(
        &vector,
        &tiny_model::expected(&tiny_model::framed("a ring")),
    );
}

#[test]
fn a_token_without_a_row_is_spelled_as_the_plugin_spells_it() {
    let dir = tempfile::tempdir().unwrap();
    let written = tiny_model::write_model(dir.path(), "tiny", Pooling::Mean, "");
    let files = read(&written.dir);
    let model = load(&files).unwrap();
    let vector = model
        .vector(
            "a ring",
            Role::Query,
            &blocks(&model, &files, "a ring", Role::Query),
        )
        .unwrap();
    assert_eq!(vector.len(), tiny_model::WIDTH);
}

#[test]
fn files_and_blocks_that_were_changed_are_refused() {
    let files = whole("");
    let changed = |edit: fn(&mut Files)| {
        let mut files = whole("");
        edit(&mut files);
        load(&files).unwrap_err()
    };
    assert!(matches!(changed(|f| f.graph[9] ^= 1), WordsError::Pack(_)));
    assert!(matches!(
        changed(|f| f.tokenizer[9] ^= 1),
        WordsError::Pack(_)
    ));
    assert!(matches!(changed(|f| f.rows[20] ^= 1), WordsError::Pack(_)));
    assert!(matches!(changed(|f| f.rows[0] ^= 1), WordsError::Pack(_)));
    assert!(matches!(
        changed(|f| f.manifest.truncate(9)),
        WordsError::Pack(_)
    ));

    let model = load(&files).unwrap();
    let good = blocks(&model, &files, "a ring", Role::Query);
    let mut bad = good.clone();
    bad[0] ^= 1;
    assert!(matches!(
        model.vector("a ring", Role::Query, &bad),
        Err(WordsError::Pack(_))
    ));
    assert_eq!(
        model.vector("a ring", Role::Query, &good[..good.len() - 1]),
        Err(WordsError::Blocks)
    );
    assert_eq!(
        model.vector("a ring", Role::Query, &[good, vec![0]].concat()),
        Err(WordsError::Blocks)
    );
}

#[test]
fn a_model_with_a_part_missing_does_not_finish() {
    let files = whole("");
    let mut loading = Loading::new(&files.manifest).unwrap();
    assert_eq!(loading.files().rows, "base.rows");
    loading.tokenizer(files.tokenizer.clone()).unwrap();
    assert_eq!(
        loading.finish().unwrap_err(),
        WordsError::NotLoaded("graph")
    );
}

#[test]
fn the_exported_calls_refuse_what_they_cannot_use() {
    // The loaded path runs in the Worker's own tests, through real Wasm.
    assert!(!words_input(2).is_null());
    assert_eq!(words_plan(0), 1);
    assert_eq!(words_plan(2), 1);
    assert_eq!(words_vector(1), 1);
    assert_eq!(words_vector(2), 1);
    assert_eq!(words_load(3), 1);
    assert_eq!(words_load(9), 1);
    assert_eq!(words_load(0), 1);
    assert_eq!(words_load(5), 1);
}
