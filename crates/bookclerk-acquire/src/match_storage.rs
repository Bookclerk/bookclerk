//! Match acquired audio in storage to library rows via list + metadata probe.
//!
//! Unlike path-template reconciliation, this flow:
//! 1. Lists only audio objects (`.m4b` / `.mp3` / `.m4a` / `.flac` / `.aac` /
//!    `.ogg` / `.oga` / `.opus` / `.mka` / `.webm`)
//! 2. Probes each object for identity (`asin` user-metadata / local meta sidecar)
//!    without downloading bodies
//! 3. Falls back to ASIN/ISBN tokens embedded in the object key
//! 4. Optionally relocates matched files onto the configured naming-profile layout,
//!    moving stem-prefixed sidecars always; when the source folder has a single
//!    audio file, also moves known Audiobookshelf bare companions
//!    (`metadata.json` / `cover.jpg`, …)

#![allow(clippy::missing_docs_in_private_items)]

use std::collections::HashSet;

use bookclerk_library::{AcquireStatus, AcquireTitle, LibraryStore};
use bookclerk_source::DownloadOptions;
use bookclerk_storage::{bookclerk_meta_sidecar_key, is_audio_key, StorageBackend};
use tracing::{debug, info, warn};

use crate::error::{AcquireError, Result};
use crate::naming::sidecar_key;
use crate::pipeline::planned_storage_key;
use crate::reconcile::{request_from_title, title_update, TitleUpdate, TitleWalk};

/// Known sidecar suffixes written next to a acquired audio file (stem-prefixed:
/// `Title [ASIN].metadata.json`).
const SIDECAR_SUFFIXES: &[&str] = &[
    "jpg",
    "jpeg",
    "png",
    "webp",
    "cue",
    "chapters.tree.json",
    "chapters.flat.json",
    "metadata.json",
    "clips.json",
    "pdf",
    "epub",
    "aaxc",
    "bookclerk-meta.json",
];

/// Bare book-folder companion basenames used by Audiobookshelf and similar
/// scanners (`metadata.json`, `cover.jpg`, …). These do **not** share the audio
/// stem; they are only relocated when the source folder contains a single
/// audio file (so we do not steal companions from a multi-book / multi-file
/// directory).
const FOLDER_COMPANION_BASENAMES: &[&str] = &[
    "metadata.json",
    "metadata.abs",
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "cover.webp",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "desc.txt",
    "reader.txt",
    "author.txt",
    "title.txt",
];

/// Options for [`match_storage_to_library`].
#[derive(Debug, Clone)]
pub struct MatchStorageOptions {
    /// Optional account id filter; `None` means all accounts.
    pub account: Option<String>,
    /// Clear Acquired when no matching audio is found.
    pub clear_missing: bool,
    /// Limit to these ASINs / ids (empty = all).
    pub asins: Vec<String>,
    /// When true, only mark found files as Acquired (do not clear missing).
    pub only_mark_found: bool,
    /// When true, only clear Acquired rows with no matching file.
    pub only_clear_missing: bool,
    /// Relocate matched audio (and sidecars) onto the configured template layout.
    pub fix_layout: bool,
    /// When true, treat unmatched titles as download candidates.
    pub download: DownloadOptions,
}

impl Default for MatchStorageOptions {
    fn default() -> Self {
        Self {
            account: None,
            clear_missing: true,
            asins: Vec::new(),
            only_mark_found: false,
            only_clear_missing: false,
            fix_layout: false,
            download: DownloadOptions::default(),
        }
    }
}

/// Summary of a storage→library match run.
#[derive(Debug, Clone, Default)]
pub struct MatchStorageSummary {
    /// Titles matched to existing storage objects.
    pub matched: u32,
    /// Titles whose storage_key was updated to a newly matched object.
    pub relocated: u32,
    /// Titles cleared from Acquired because no matching file was found.
    pub cleared: u32,
    /// Titles already consistent with storage.
    pub unchanged: u32,
    /// Storage keys that could not be matched to a library row.
    pub unmatched_files: u32,
}

/// List audio in storage, probe metadata (no body download), match to library.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn match_storage_to_library(
    library: &LibraryStore,
    storage: &dyn StorageBackend,
    options: MatchStorageOptions,
) -> Result<MatchStorageSummary> {
    let index = crate::storage_scan::scan_storage(library, storage, None, None, true).await?;
    let summary = match_storage_using_index(library, storage, options, &index).await?;
    if let Some(scan_id) = index.scan_id() {
        let _ = library.storage_scan_delete(scan_id).await;
    }
    Ok(summary)
}

/// Prepares the storage index used throughout an acquire. A named acquire
/// matches just its holdings against recorded keys; unrestricted jobs maintain
/// the full library inventory and can relocate misplaced files.
///
/// # Errors
///
/// Propagates storage, database and checkpoint errors before acquisition starts.
pub async fn prepare_acquire_index(
    library: &LibraryStore,
    destinations: &crate::AcquireDestinations,
    title: Option<&str>,
    options: MatchStorageOptions,
    fence: Option<&bookclerk_library::JobFence>,
    prior: Option<&bookclerk_plugin_abi::JobCheckpoint>,
) -> Result<crate::StorageIndex> {
    if let Some(title) = title {
        return prepare_named(library, destinations, title, &options).await;
    }
    let storage = destinations.listing_backend()?;
    let index = crate::scan_storage(library, storage.as_ref(), fence, prior, true).await?;
    match_storage_using_index(library, storage.as_ref(), options, &index).await?;
    Ok(index)
}

/// Resolve each reachable destination independently before changing the
/// edition's shared acquisition state. Its primary key can be stale after
/// a move, and adopted files can predate destination copy rows.
async fn prepare_named(
    library: &LibraryStore,
    destinations: &crate::AcquireDestinations,
    id: &str,
    options: &MatchStorageOptions,
) -> Result<crate::StorageIndex> {
    let mut index = crate::StorageIndex::for_named_acquire();
    let titles = library
        .acquire_job_titles(options.account.as_deref(), id)
        .await?;
    let editions: Vec<_> = titles
        .iter()
        .map(|title| title.edition_id.clone())
        .collect();
    let copies = library.copies_of_editions(&editions).await?;
    let mut walk = TitleWalk::default();
    for title in titles {
        if !crate::reconcile::title_is_named(&title, &options.asins) {
            continue;
        }
        let mut found = None;
        for dest in &destinations.items {
            // The main output's copy names the title; one stored under no
            // copy's name stands for it, and another copy only when neither
            // is there.
            let main = dest.options.copies_to_make().into_iter().next();
            let tracked = copies
                .iter()
                .filter(|row| {
                    row.edition_id == title.edition_id
                        && row.destination == dest.id.as_str()
                        && row.state == bookclerk_library::CopyState::Stored
                })
                .min_by_key(|row| match row.label.copy() {
                    copy if copy == main.as_ref() => 0u8,
                    None => 1,
                    Some(_) => 2,
                })
                .and_then(|row| row.storage_key.as_deref());
            let mut key = None;
            // A legacy acquisition key has no destination field. Probe it
            // on each holder only until a copy row identifies its location.
            let legacy = title.storage_key.as_deref().filter(|legacy| {
                Some(*legacy) != tracked
                    && !copies.iter().any(|row| {
                        row.edition_id == title.edition_id
                            && row.destination != dest.id.as_str()
                            && row.storage_key.as_deref() == Some(*legacy)
                    })
            });
            for known in tracked.into_iter().chain(legacy) {
                if is_audio_key(known)
                    && crate::reconcile::exists_here(dest.backend.as_ref(), known).await?
                {
                    key = Some(known.to_owned());
                    break;
                }
            }
            if key.is_none() {
                let mut req = request_from_title(&title, &dest.options);
                req.destination_keys = crate::DestinationKeys::of(dest.backend.as_ref());
                key = crate::reconcile::find_existing_for_request(
                    &index,
                    dest.backend.as_ref(),
                    library,
                    &req,
                )
                .await?;
            }
            if let Some(key) = key {
                if dest.id == destinations.primary || found.is_none() {
                    found = Some(key.clone());
                }
                index.confirm(&title.holding_id, &dest.id, key);
            }
        }
        match title_update(&title, &walk, found.as_deref()) {
            TitleUpdate::Acquired(key) if !options.only_clear_missing => {
                library
                    .write_title_acquire_status(&title, AcquireStatus::Acquired, Some(&key), None)
                    .await?;
                walk.record_match(&title);
            }
            TitleUpdate::Cleared if options.clear_missing && !options.only_mark_found => {
                library
                    .write_title_acquire_status(&title, AcquireStatus::NotAcquired, None, None)
                    .await?;
                walk.record_clear(&title);
            }
            _ => {}
        }
    }
    Ok(index)
}

/// Match library rows against an existing scan index.
///
/// Does not delete the generation. The caller finishes it when the job completes.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn match_storage_using_index(
    library: &LibraryStore,
    storage: &dyn StorageBackend,
    options: MatchStorageOptions,
    index: &crate::reconcile::StorageIndex,
) -> Result<MatchStorageSummary> {
    let filter: HashSet<String> = options
        .asins
        .iter()
        .map(|a| a.to_ascii_uppercase())
        .collect();
    let mut summary = MatchStorageSummary::default();
    let mut walk = TitleWalk::default();
    let mut after = None;
    loop {
        let page = library
            .acquire_titles_page(options.account.as_deref(), after.as_deref(), 64)
            .await?;
        for title in &page.titles {
            if !filter.is_empty() {
                let ids = title_identity_tokens(title);
                if !ids.iter().any(|id| filter.contains(id)) {
                    continue;
                }
            }
            // Another account's title of the edition was matched (and maybe
            // relocated) earlier in this walk; its view predates that.
            if walk.already_matched(title) {
                summary.unchanged += 1;
                continue;
            }
            let Some(mut key) = find_audio_for_title(title, index, storage, library).await? else {
                if options.only_mark_found || !options.clear_missing {
                    summary.unchanged += 1;
                    continue;
                }
                if title_update(title, &walk, None) != TitleUpdate::Cleared {
                    summary.unchanged += 1;
                    continue;
                }
                let still_there = match title.storage_key.as_deref() {
                    Some(key) => storage.exists(key).await?,
                    None => false,
                };
                if still_there {
                    summary.unchanged += 1;
                    continue;
                }
                library
                    .write_title_acquire_status(title, AcquireStatus::NotAcquired, None, None)
                    .await?;
                summary.cleared += 1;
                continue;
            };

            if let Some(scan_id) = index.scan_id() {
                let _ = library.storage_scan_claim(scan_id, &key).await;
            }
            if options.only_clear_missing {
                summary.unchanged += 1;
                continue;
            }

            if options.fix_layout {
                let mut planned_req = request_from_title(title, &options.download);
                planned_req.destination_keys = crate::keys::DestinationKeys::of(storage);
                let planned = planned_storage_key(library, &planned_req).await;
                if planned != key {
                    match relocate_with_sidecars(storage, &key, &planned).await {
                        Ok(()) => {
                            debug!(from = %key, to = %planned, "relocated matched audio to template layout");
                            key = planned;
                            summary.relocated += 1;
                        }
                        Err(err) => {
                            warn!(
                                from = %key,
                                to = %planned,
                                error = %err,
                                "failed to relocate matched audio; keeping existing key"
                            );
                        }
                    }
                }
            }

            match title_update(title, &walk, Some(&key)) {
                TitleUpdate::Acquired(key) => {
                    library
                        .write_title_acquire_status(
                            title,
                            AcquireStatus::Acquired,
                            Some(&key),
                            None,
                        )
                        .await?;
                    walk.record_match(title);
                    summary.matched += 1;
                    if let Some(scan_id) = index.scan_id() {
                        let _ = library.storage_scan_claim(scan_id, &key).await;
                    }
                    info!(
                        asin = %title.asin_or_isbn(),
                        key = %key,
                        "matched existing acquired media via storage probe"
                    );
                }
                TitleUpdate::Unchanged | TitleUpdate::Cleared => summary.unchanged += 1,
            }
        }
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }

    if let Some(scan_id) = index.scan_id() {
        summary.unmatched_files = library
            .storage_scan_unclaimed_audio(scan_id)
            .await?
            .try_into()
            .unwrap_or(u32::MAX);
    }

    Ok(summary)
}

/// Uppercased product id/ASIN/ISBN tokens used to match an audio
/// object to a title.
fn title_identity_tokens(title: &AcquireTitle) -> Vec<String> {
    let mut ids = Vec::new();
    for raw in [
        Some(title.product_id.as_str()),
        Some(title.asin_or_isbn()),
        title.asin.as_deref(),
        title.isbn.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if !raw.is_empty() {
            ids.push(raw.to_ascii_uppercase());
        }
    }
    ids
}

/// Resolves a title's audio key from the edition's still-present
/// `storage_key`, then identity-token lookup.
async fn find_audio_for_title(
    title: &AcquireTitle,
    index: &crate::reconcile::StorageIndex,
    storage: &dyn StorageBackend,
    library: &LibraryStore,
) -> Result<Option<String>> {
    if let Some(key) = &title.storage_key {
        if is_audio_key(key) && storage.exists(key).await.map_err(AcquireError::Storage)? {
            return Ok(Some(key.clone()));
        }
    }
    for id in title_identity_tokens(title) {
        if let Some(scan_id) = index.scan_id() {
            let mut after: Option<(i64, String)> = None;
            loop {
                let page = library
                    .storage_scan_identity_page(
                        scan_id,
                        &id,
                        after.as_ref().map(|(rank, key)| (*rank, key.as_str())),
                        8,
                    )
                    .await
                    .map_err(|err| {
                        AcquireError::Other(anyhow::anyhow!("storage scan identity: {err}"))
                    })?;
                if page.is_empty() {
                    break;
                }
                let page_len = page.len();
                for (key, rank) in page {
                    if is_audio_key(&key)
                        && storage.exists(&key).await.map_err(AcquireError::Storage)?
                    {
                        return Ok(Some(key));
                    }
                    after = Some((rank, key));
                }
                if page_len < 8 {
                    break;
                }
            }
        }
    }
    Ok(None)
}

/// Renames audio and known companions; fails if the destination audio key already exists.
async fn relocate_with_sidecars(
    storage: &dyn StorageBackend,
    from_audio: &str,
    to_audio: &str,
) -> Result<()> {
    if from_audio == to_audio {
        return Ok(());
    }
    if storage.exists(to_audio).await? {
        return Err(AcquireError::Storage(
            bookclerk_storage::StorageError::InvalidKey(format!(
                "destination already exists: {to_audio}"
            )),
        ));
    }

    let from_dir = parent_dir(from_audio);
    let sole_audio = count_audio_in_dir(storage, from_dir).await? <= 1;
    storage.rename(from_audio, to_audio).await?;

    let companions = accompanying_keys(from_audio, sole_audio)?;
    for from_side in companions {
        if !storage.exists(&from_side).await.unwrap_or(false) {
            continue;
        }
        let to_side = remap_companion_key(from_audio, to_audio, &from_side);
        if to_side == from_side {
            continue;
        }
        if storage.exists(&to_side).await.unwrap_or(false) {
            warn!(
                from = %from_side,
                to = %to_side,
                "destination accompanying file already exists; skipping"
            );
            continue;
        }
        if let Err(err) = storage.rename(&from_side, &to_side).await {
            warn!(
                from = %from_side,
                to = %to_side,
                error = %err,
                "failed to relocate accompanying file"
            );
        }
    }
    Ok(())
}

/// Keys that should move with `audio_key` during a layout fix.
///
/// Always includes stem-prefixed sidecars (`Title.cue`, `Title.metadata.json`).
/// When the containing folder has exactly one audio object, also includes known
/// Audiobookshelf bare companions (`metadata.json`, `cover.jpg`, …) — not every
/// non-audio sibling.
fn accompanying_keys(audio_key: &str, sole_audio: bool) -> Result<Vec<String>> {
    let mut out = Vec::new();

    // Ensure known stem-prefixed suffixes are attempted even if listing raced.
    for suffix in SIDECAR_SUFFIXES {
        let key = if *suffix == "bookclerk-meta.json" {
            bookclerk_meta_sidecar_key(audio_key)
        } else {
            sidecar_key(audio_key, suffix)
        };
        push_unique(&mut out, key);
    }

    let from_dir = parent_dir(audio_key);
    if sole_audio {
        // Sole audio → relocate known ABS bare companions only (allowlist).
        // Always attempt known names even if listing raced; relocate checks exists.
        for name in FOLDER_COMPANION_BASENAMES {
            push_unique(&mut out, join_key(from_dir, name));
        }
    }

    Ok(out)
}

async fn count_audio_in_dir(storage: &dyn StorageBackend, dir: &str) -> Result<usize> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let mut audio = 0usize;
    let mut cursor = None;
    let mut hops = 0u32;
    loop {
        hops = hops.saturating_add(1);
        if hops > 10_000 {
            return Err(AcquireError::Storage(
                bookclerk_storage::StorageError::InvalidCursor(
                    "companion directory listing did not finish".into(),
                ),
            ));
        }
        let page = storage.list_page(&prefix, cursor.as_deref(), 64).await?;
        for obj in page.objects {
            if parent_dir(&obj.key) == dir && is_audio_key(&obj.key) {
                audio += 1;
                if audio > 1 {
                    return Ok(audio);
                }
            }
        }
        match page.next_cursor {
            Some(next) if cursor.as_deref() == Some(next.as_str()) => {
                return Err(AcquireError::Storage(
                    bookclerk_storage::StorageError::InvalidCursor(
                        "companion directory cursor did not advance".into(),
                    ),
                ));
            }
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(audio)
}

/// Rewrites a sidecar or bare-folder companion key to follow a renamed audio object.
fn remap_companion_key(from_audio: &str, to_audio: &str, companion: &str) -> String {
    let from_stem = from_audio
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(from_audio);
    let to_stem = to_audio
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(to_audio);
    if let Some(rest) = companion.strip_prefix(&format!("{from_stem}.")) {
        return format!("{to_stem}.{rest}");
    }
    // Bare folder companion (e.g. `OldBook/metadata.json` → `NewBook/metadata.json`).
    if parent_dir(companion) == parent_dir(from_audio) {
        return join_key(parent_dir(to_audio), basename(companion));
    }
    companion.to_string()
}

/// Directory prefix of a storage key, or empty for a root-level object.
fn parent_dir(key: &str) -> &str {
    key.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

/// Final path segment of a storage key.
fn basename(key: &str) -> &str {
    key.rsplit_once('/').map(|(_, name)| name).unwrap_or(key)
}

/// Joins a directory prefix and basename with `/`, omitting the slash at the root.
fn join_key(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Appends `key` when it is not already in the list.
fn push_unique(out: &mut Vec<String>, key: String) {
    if !out.iter().any(|k| k == &key) {
        out.push(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::NewBook;
    use bookclerk_storage::{LocalFsBackend, ObjectMeta};
    use bytes::Bytes;
    use tempfile::tempdir;

    #[tokio::test]
    async fn matches_via_object_meta_without_asin_in_path() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        backend
            .put(
                "Misc/random-name.m4b",
                Bytes::from_static(b"audio"),
                ObjectMeta {
                    asin: Some("B00EXAMPLE1".into()),
                    title: Some("Cool Book".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        backend
            .put(
                "Misc/random-name.jpg",
                Bytes::from_static(b"jpg"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let book = NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book");
        library.upsert_book(&book).await.unwrap();

        let summary = match_storage_to_library(
            &library,
            &backend,
            MatchStorageOptions {
                fix_layout: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(summary.matched, 1);
        let book = library
            .held_title("B00EXAMPLE1", "acct")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.storage_key.as_deref(), Some("Misc/random-name.m4b"));
    }

    #[tokio::test]
    async fn fix_layout_moves_audio_and_sidecars() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        backend
            .put(
                "Misc/random-name.m4b",
                Bytes::from_static(b"audio"),
                ObjectMeta {
                    asin: Some("B00EXAMPLE1".into()),
                    title: Some("Cool Book".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        backend
            .put(
                "Misc/random-name.jpg",
                Bytes::from_static(b"jpg"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        backend
            .put(
                "Misc/random-name.cue",
                Bytes::from_static(b"cue"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book");
        book.authors = Some("Jane Doe".into());
        library.upsert_book(&book).await.unwrap();

        let summary = match_storage_to_library(
            &library,
            &backend,
            MatchStorageOptions {
                fix_layout: true,
                download: DownloadOptions {
                    naming_profile: bookclerk_config::NamingProfile::Audiobookshelf,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(summary.matched, 1);
        assert_eq!(summary.relocated, 1);

        let book = library
            .held_title("B00EXAMPLE1", "acct")
            .await
            .unwrap()
            .unwrap();
        let key = book.storage_key.expect("storage key");
        assert!(key.ends_with(".m4b"), "{key}");
        assert!(backend.exists(&key).await.unwrap());
        assert!(!backend.exists("Misc/random-name.m4b").await.unwrap());
        let cover = sidecar_key(&key, "jpg");
        let cue = sidecar_key(&key, "cue");
        assert!(backend.exists(&cover).await.unwrap(), "missing {cover}");
        assert!(backend.exists(&cue).await.unwrap(), "missing {cue}");
        assert!(!backend.exists("Misc/random-name.jpg").await.unwrap());
        // Local meta sidecar should follow the audio stem.
        assert!(backend
            .exists(&bookclerk_meta_sidecar_key(&key))
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn matches_asin_token_in_path_without_meta() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        backend
            .put(
                "Old Layout/Cool Book [B00EXAMPLE1].m4b",
                Bytes::from_static(b"audio"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        library
            .upsert_book(&NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book"))
            .await
            .unwrap();

        let summary = match_storage_to_library(&library, &backend, MatchStorageOptions::default())
            .await
            .unwrap();
        assert_eq!(summary.matched, 1);
    }

    #[tokio::test]
    async fn an_edition_two_accounts_hold_is_matched_once_and_cleared_by_its_owner() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        backend
            .put(
                "Old Layout/Cool Book [B00EXAMPLE1].m4b",
                Bytes::from_static(b"audio"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        for account in ["acct", "other"] {
            library
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
            library
                .upsert_book(&NewBook::minimal("B00EXAMPLE1", account, "us", "Cool Book"))
                .await
                .unwrap();
        }
        let summary = match_storage_to_library(&library, &backend, MatchStorageOptions::default())
            .await
            .unwrap();
        assert_eq!((summary.matched, summary.unchanged), (1, 1));

        // The file goes away: only the title that acquired the edition
        // clears it.
        backend
            .delete("Old Layout/Cool Book [B00EXAMPLE1].m4b")
            .await
            .unwrap();
        let summary = match_storage_to_library(&library, &backend, MatchStorageOptions::default())
            .await
            .unwrap();
        assert_eq!((summary.cleared, summary.unchanged), (1, 1));
        let title = library
            .acquire_title("audible", "other", "us", "B00EXAMPLE1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(title.status, AcquireStatus::NotAcquired);

        // A filter that names neither title walks none of them.
        let none = match_storage_to_library(
            &library,
            &backend,
            MatchStorageOptions {
                asins: vec!["B0NOTHERE".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!((none.matched, none.unchanged, none.cleared), (0, 0, 0));
    }

    #[tokio::test]
    async fn fix_layout_moves_abs_bare_folder_companions() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        // Sole audio in folder → bare ABS companions should move with it.
        backend
            .put(
                "Misc/Cool Book/book.m4b",
                Bytes::from_static(b"audio"),
                ObjectMeta {
                    asin: Some("B00EXAMPLE1".into()),
                    title: Some("Cool Book".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        backend
            .put(
                "Misc/Cool Book/metadata.json",
                Bytes::from_static(b"{\"title\":\"Cool Book\"}"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        backend
            .put(
                "Misc/Cool Book/cover.jpg",
                Bytes::from_static(b"jpg"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book");
        book.authors = Some("Jane Doe".into());
        library.upsert_book(&book).await.unwrap();

        let summary = match_storage_to_library(
            &library,
            &backend,
            MatchStorageOptions {
                fix_layout: true,
                download: DownloadOptions {
                    naming_profile: bookclerk_config::NamingProfile::Audiobookshelf,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            summary.relocated,
            1,
            "matched={} relocated={} cleared={} unchanged={} unmatched={}",
            summary.matched,
            summary.relocated,
            summary.cleared,
            summary.unchanged,
            summary.unmatched_files
        );

        let book = library
            .held_title("B00EXAMPLE1", "acct")
            .await
            .unwrap()
            .unwrap();
        let key = book.storage_key.expect("storage key");
        let new_dir = parent_dir(&key);
        assert!(
            backend
                .exists(&join_key(new_dir, "metadata.json"))
                .await
                .unwrap(),
            "ABS metadata.json should move into the new book folder"
        );
        assert!(
            backend
                .exists(&join_key(new_dir, "cover.jpg"))
                .await
                .unwrap(),
            "ABS cover.jpg should move into the new book folder"
        );
        assert!(!backend
            .exists("Misc/Cool Book/metadata.json")
            .await
            .unwrap());
        assert!(!backend.exists("Misc/Cool Book/cover.jpg").await.unwrap());
    }

    #[tokio::test]
    async fn fix_layout_leaves_unrelated_sole_folder_files() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        backend
            .put(
                "Misc/Cool Book/book.m4b",
                Bytes::from_static(b"audio"),
                ObjectMeta {
                    asin: Some("B00EXAMPLE1".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        backend
            .put(
                "Misc/Cool Book/metadata.json",
                Bytes::from_static(b"{}"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        backend
            .put(
                "Misc/Cool Book/notes.txt",
                Bytes::from_static(b"keep me"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book");
        book.authors = Some("Jane Doe".into());
        library.upsert_book(&book).await.unwrap();

        let summary = match_storage_to_library(
            &library,
            &backend,
            MatchStorageOptions {
                fix_layout: true,
                download: DownloadOptions {
                    naming_profile: bookclerk_config::NamingProfile::Audiobookshelf,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(summary.relocated, 1);
        assert!(
            backend.exists("Misc/Cool Book/notes.txt").await.unwrap(),
            "unrelated siblings must not move"
        );
        assert!(!backend
            .exists("Misc/Cool Book/metadata.json")
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn matches_flac_passthrough_via_object_meta() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        backend
            .put(
                "Misc/ga-title.flac",
                Bytes::from_static(b"fLaC"),
                ObjectMeta {
                    asin: Some("B00EXAMPLE1".into()),
                    title: Some("Cool Book".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        library
            .upsert_book(&NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book"))
            .await
            .unwrap();

        let summary = match_storage_to_library(&library, &backend, MatchStorageOptions::default())
            .await
            .unwrap();
        assert_eq!(summary.matched, 1);
        let book = library
            .held_title("B00EXAMPLE1", "acct")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.storage_key.as_deref(), Some("Misc/ga-title.flac"));
    }

    #[tokio::test]
    async fn prefers_m4b_over_flac_when_both_match() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        for (key, body) in [
            ("Misc/book.flac", &b"fLaC"[..]),
            ("Misc/book.m4b", &b"audio"[..]),
        ] {
            backend
                .put(
                    key,
                    Bytes::copy_from_slice(body),
                    ObjectMeta {
                        asin: Some("B00EXAMPLE1".into()),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
        }

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        library
            .upsert_book(&NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book"))
            .await
            .unwrap();

        let summary = match_storage_to_library(&library, &backend, MatchStorageOptions::default())
            .await
            .unwrap();
        assert_eq!(summary.matched, 1);
        let book = library
            .held_title("B00EXAMPLE1", "acct")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.storage_key.as_deref(), Some("Misc/book.m4b"));
    }

    #[tokio::test]
    async fn fix_layout_skips_bare_companions_in_multi_audio_folder() {
        let dir = tempdir().unwrap();
        let backend = LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
        backend
            .put(
                "Flat/Cool Book [B00EXAMPLE1].m4b",
                Bytes::from_static(b"audio1"),
                ObjectMeta {
                    asin: Some("B00EXAMPLE1".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        backend
            .put(
                "Flat/Other Book [B00EXAMPLE2].m4b",
                Bytes::from_static(b"audio2"),
                ObjectMeta {
                    asin: Some("B00EXAMPLE2".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        // Shared/ambiguous bare metadata — must stay put when multiple audios share the folder.
        backend
            .put(
                "Flat/metadata.json",
                Bytes::from_static(b"{}"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        // Stem sidecar still moves with the matched book.
        backend
            .put(
                "Flat/Cool Book [B00EXAMPLE1].cue",
                Bytes::from_static(b"cue"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();

        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B00EXAMPLE1", "acct", "us", "Cool Book");
        book.authors = Some("Jane Doe".into());
        library.upsert_book(&book).await.unwrap();

        let summary = match_storage_to_library(
            &library,
            &backend,
            MatchStorageOptions {
                fix_layout: true,
                asins: vec!["B00EXAMPLE1".into()],
                download: DownloadOptions {
                    naming_profile: bookclerk_config::NamingProfile::Audiobookshelf,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(summary.relocated, 1);
        assert!(
            backend.exists("Flat/metadata.json").await.unwrap(),
            "bare metadata.json must stay in multi-audio folders"
        );
        assert!(backend
            .exists("Flat/Other Book [B00EXAMPLE2].m4b")
            .await
            .unwrap());

        let book = library
            .held_title("B00EXAMPLE1", "acct")
            .await
            .unwrap()
            .unwrap();
        let key = book.storage_key.expect("storage key");
        let cue = sidecar_key(&key, "cue");
        assert!(
            backend.exists(&cue).await.unwrap(),
            "stem cue should still move"
        );
    }
}
