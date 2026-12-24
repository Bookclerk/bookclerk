//! Coverage-guided checks of a Library browse list cursor
//! (`bookclerk-library::EntityBrowseCursor::decode`): the `cursor` query
//! parameter of `GET /api/library/series`, `/authors` and `/narrators`, and
//! as `TastePageCursor::decode` reads it for `GET /api/library/works`
//! ordered or filtered by taste.
//! The oracle in `fuzz/oracles/entity_browse_cursor.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/entity_browse_cursor.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
