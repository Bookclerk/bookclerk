//! Shared oracle for the `storage_naming` fuzz target and the
//! `bookclerk-acquire` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Where a book's files are stored is spelled from what its store says of
//! it: title, authors, narrators, series and chapter titles fill a naming
//! template, and the result is a path below the library's root or a key in
//! its bucket. The first two bytes pick the template, the replacement rules
//! and the length limit; each line after them is one field, the chapter
//! titles last.
//!
//! - Every key is a host key: no empty, `.` or `..` segment, no backslash
//!   and no control character.
//! - Only the template makes folders: a key has no more than it spells.
//! - Every segment and the whole key fit the limits.
//! - Files that must not replace each other have different names, in any
//!   case: two editions of one title, one copy per language, and the
//!   chapters of a split book.

use std::collections::HashSet;

use bookclerk_acquire::{storage_key_with_contexts, ChapterNaming, NamingContext};
use bookclerk_config::{
    posix_replacement_characters, s3_replacement_characters, windows_replacement_characters,
    NamingProfile, PathLimits, ReplacementRule,
};
use bookclerk_storage::key_syntax::HostKey;

/// Largest input worth checking, in bytes.
pub const MAX_INPUT_BYTES: usize = 8 * 1024;

/// Most chapters named; more only take longer.
const MAX_CHAPTERS: usize = 12;

/// A folder, file and chapter-file template of an operator's own. Both
/// names say the edition's call number, as an acquire requires.
const OWN_TEMPLATES: [&str; 3] = [
    "<narrator>/<series>/<title>",
    "<call number> <title>",
    "<call number> <ch title>",
];

/// Checks one key against the limits and `folders`, the most its template
/// may make.
fn check_key(key: &str, folders: usize, limits: PathLimits) {
    let parsed = HostKey::parse(key).unwrap_or_else(|err| panic!("{key:?}: {err}"));
    assert!(
        parsed.segments().count() <= folders + 1,
        "a folder too many: {key:?}"
    );
    if limits.max_filename_length > 0 {
        for segment in parsed.segments() {
            assert!(segment.len() <= limits.max_filename_length, "{segment:?}");
        }
    }
    assert!(key.len() <= limits.max_storage_key_bytes, "{key:?}");
}

/// Checks that no two of `keys` are one name in any case.
fn check_distinct(keys: &[String], what: &str) {
    let distinct: HashSet<String> = keys.iter().map(|key| key.to_lowercase()).collect();
    assert_eq!(distinct.len(), keys.len(), "{what} share a name: {keys:?}");
}

/// Checks one input; returns whether it had a title to name.
///
/// # Panics
///
/// When an invariant above does not hold.
#[must_use]
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some(([choice, limit], text)) = data.split_first_chunk::<2>() else {
        return false;
    };
    let text = String::from_utf8_lossy(text);
    let mut lines = text.split('\n');
    let mut field = || lines.next().unwrap_or_default().to_owned();
    let title = field();
    let subtitle = field();
    let authors = field();
    let narrators = field();
    let series = field();
    let series_index = field();
    let publisher = field();
    let content_kind = field();
    let chapters: Vec<(&str, &str)> = lines
        .map(|title| (title, "mp3"))
        .take(MAX_CHAPTERS)
        .collect();

    let profile = |profile: NamingProfile| {
        let of = profile.templates();
        [of.folder, of.file, of.chapter_file]
    };
    let [folder, file, chapter_file] = match choice % 3 {
        0 => profile(NamingProfile::Audiobookshelf),
        1 => profile(NamingProfile::Classic),
        _ => OWN_TEMPLATES,
    };
    let folders = folder.matches('/').count() + 1;
    let rules = match choice / 3 % 4 {
        0 => posix_replacement_characters(),
        1 => windows_replacement_characters(),
        2 => s3_replacement_characters(),
        // An operator's own rules, which cover no separator and write some.
        _ => [(":", " -"), ("[", "\\"), ("]", "/")]
            .map(|(find, replace)| ReplacementRule {
                find: find.into(),
                replace: replace.into(),
            })
            .to_vec(),
    };
    let limits = PathLimits::for_host_keys(u32::from(*limit), "library/");

    let context = |call_number: &str, language: Option<&str>| NamingContext {
        asin: "B00EXAMPLE".into(),
        call_number: Some(call_number.into()),
        title: title.clone(),
        subtitle: Some(subtitle.clone()),
        authors: Some(authors.clone()),
        narrators: Some(narrators.clone()),
        series: Some(series.clone()),
        series_index: Some(series_index.clone()),
        publisher: Some(publisher.clone()),
        content_kind: Some(content_kind.clone()),
        language: language.map(str::to_owned),
        ..NamingContext::default()
    };
    let key = |ctx: &NamingContext| {
        let key =
            storage_key_with_contexts(ctx, ctx, Some(folder), Some(file), "m4b", &rules, limits);
        check_key(&key, folders, limits);
        key
    };
    let one = context("k7mq2x9a", None);
    check_distinct(
        &[key(&one), key(&context("k7mq2x9b", None))],
        "two editions",
    );
    let languages = ["en", "es", "pt-BR"].map(|language| key(&context("k7mq2x9a", Some(language))));
    check_distinct(&languages, "two languages");

    let split = ChapterNaming {
        folder_ctx: &one,
        file_ctx: &one,
        folder_template: Some(folder),
        chapter_file_template: Some(chapter_file),
        replacement_rules: &rules,
        path_limits: limits,
    }
    .keys(&chapters);
    for key in &split {
        check_key(key, folders, limits);
    }
    check_distinct(&split, "two chapters");
    !title.trim().is_empty()
}
