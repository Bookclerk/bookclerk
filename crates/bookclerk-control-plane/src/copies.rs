//! A reader takes the copy this library already holds of an edition
//! (`copy.grant`, then the download endpoint).
//!
//! A branch whose owner has a book in their own store account would
//! otherwise download and process an edition this library already holds.
//! Instead it asks for the library's copy:
//!
//! 1. [`plan_copy`] decides whether the asker may have it and what its
//!    files are. Every rule lives there ([`visible_to`] is the one place a
//!    person's right to an edition is decided), and the answer for "you
//!    may not" and "there is no copy" is the same [`CopyPlanned::NotFound`].
//! 2. The daemon picks the destination it can read the files from and
//!    sizes them, then [`open_copy`] records the grant and mints the
//!    token. Only the token's hash is stored.
//! 3. Each download calls [`authorize_copy`], which runs [`plan_copy`]
//!    again: a branch whose trust ended, a library card signed out or
//!    expired, a person no longer active, an
//!    edition no longer visible or files replaced since the grant all stop
//!    the next request, whatever the token's remaining life.
//!
//! Nothing here reads a file: the rows of `edition_files` say what the
//! copy is, and the daemon streams the bytes from the destination.

use std::collections::BTreeMap;

use bookclerk_node_proto::{
    CopyFile, CopyRole, ProbeStream, UploadProbe, WindowCopy, MAX_COPY_FILES, MAX_COPY_NAME_BYTES,
    MAX_PROBE_BITRATE_KBPS, MAX_PROBE_STREAMS,
};
use chrono::{DateTime, Duration, Utc};
use sea_orm::sea_query::Query;
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};
use zeroize::Zeroizing;

use super::catalog_lookup::{is_trusted_branch, read_paged};
use super::window_books::{copies_of_editions, titles_within_bytes};
use crate::entities::{
    copy_grants, edition_acquisitions, edition_files, holdings, nodes, store_listings,
};
use crate::error::{LibraryError, Result};
use crate::models::AcquireStatus;
use crate::store::holdings::find_holdings;
use crate::store::{AcquireTitle, FileRole, LibraryStore};
use bookclerk_library::{sort_in_playing_order, PlayingPosition};

/// Seconds a copy token is accepted after its grant.
pub const COPY_TOKEN_TTL_SECS: i64 = 60 * 60;

/// Most holdings of one store product [`plan_copy`] reads: one per account
/// that holds it, so far more than any library has.
const MAX_PRODUCT_HOLDINGS: u64 = 64;

/// Who asks for a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyHolder<'a> {
    /// A branch node, on its node socket; the person is its owner.
    Node(&'a str),
    /// A clerk, on its clerk socket, named by the SHA-256 hex of its
    /// library card (`portal_sessions.token_hash`); the person is the
    /// card's.
    Card(&'a str),
}

impl CopyHolder<'_> {
    /// The stored `copy_grants.holder_kind`.
    fn kind(self) -> &'static str {
        match self {
            Self::Node(_) => "node",
            Self::Card(_) => "card",
        }
    }

    /// The stored `copy_grants.holder_id`.
    fn id(&self) -> &str {
        match self {
            Self::Node(id) | Self::Card(id) => id,
        }
    }
}

/// The store listing a reader names an edition by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyListing<'a> {
    /// Store id as the library's page states it (the store's alias).
    pub store: &'a str,
    /// Lowercase marketplace; empty for a store without marketplaces.
    pub marketplace: &'a str,
    /// The store's product id.
    pub product_id: &'a str,
    /// The languages the asker wants, best first (`output.languages` on a
    /// branch); empty for the copy as the library plays it. Only a copy
    /// the library wrote once per language is narrowed by them
    /// ([`plan_copy`]).
    pub languages: &'a [String],
}

/// One file of a planned copy, on one destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPlanFile {
    /// Storage key on the destination.
    pub key: String,
    /// The file as the answer frame lists it, its size not yet known
    /// (zero): the daemon reads sizes from the destination.
    pub file: CopyFile,
    /// Where the file plays, when its writer recorded it.
    pub position: Option<PlayingPosition>,
}

/// The copy of one edition a holder may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPlan {
    /// The person the copy is for.
    pub person: i64,
    /// The edition.
    pub edition_id: String,
    /// What the copy is, as the library's page states it.
    pub copy: WindowCopy,
    /// The language of the recording the copy lists, when the asker named
    /// languages and the library wrote the copy once per language with one
    /// of them; `None` for the copy as the library plays it.
    pub language: Option<String>,
    /// The edition's files on each destination that holds its primary
    /// audio, by destination id; each list has the primary audio first,
    /// then its other audio files in playing order, then the rest in key
    /// order. A file's place in its list is its
    /// download index.
    pub destinations: BTreeMap<String, Vec<CopyPlanFile>>,
    /// Per destination, the digest of the file rows the list was made
    /// from ([`open_copy`] stores it, [`authorize_copy`] compares it).
    digests: BTreeMap<String, String>,
}

/// The answer of [`plan_copy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyPlanned {
    /// The asker is not one this library gives copies to (frame code
    /// `refused`).
    Refused,
    /// The person cannot take that edition, or the library holds no copy
    /// of it (frame code `not_found` for both).
    NotFound,
    /// The copy and its files.
    Planned(CopyPlan),
}

/// The titles among `titles` that `person` may take a copy of: the single
/// place a person's right to an edition is decided, for the grant, every
/// download and every stream.
///
/// The person's patron scope (`docs/adr/patron-scopes.md`) decides it, as
/// it does for the library's own pages: an Owner or Administrator, or a
/// patron whose scope hides nothing, keeps every title; a scoped patron
/// keeps the editions whose work passes their include and exclude rules
/// and the explicit switch, and always keeps the books on their own store
/// accounts. A person who is no longer a user of the library keeps
/// nothing.
///
/// # Errors
///
/// Returns the read error; callers fail closed on it.
async fn visible_to(
    store: &LibraryStore,
    person: i64,
    titles: Vec<AcquireTitle>,
) -> Result<Vec<AcquireTitle>> {
    if titles.is_empty() {
        return Ok(titles);
    }
    let Some(user) = store.get_user(person).await? else {
        return Ok(Vec::new());
    };
    let Some(scope) = super::work_scope_for_user(store, &user).await? else {
        return Ok(titles);
    };
    let mut shown: BTreeMap<String, bool> = BTreeMap::new();
    for title in &titles {
        if !shown.contains_key(&title.edition_id) {
            let admitted = store
                .edition_in_scope(&title.edition_id, Some(&scope))
                .await?;
            shown.insert(title.edition_id.clone(), admitted);
        }
    }
    Ok(titles
        .into_iter()
        .filter(|title| shown.get(&title.edition_id).copied().unwrap_or(false))
        .collect())
}

/// The person `holder` asks for, when this library gives it copies: a
/// trusted branch's owner, or a library card's person, whose member
/// controls allow downloads ([`super::MemberControl::Download`]).
///
/// # Errors
///
/// Returns the read error.
async fn person_of(store: &LibraryStore, holder: CopyHolder<'_>) -> Result<Option<i64>> {
    let Some(person) = holder_person(store, holder).await? else {
        return Ok(None);
    };
    Ok(
        super::user_may(store, person, super::MemberControl::Download)
            .await?
            .then_some(person),
    )
}

/// The person behind `holder`: a trusted branch's owner, or a library
/// card's person.
///
/// # Errors
///
/// Returns the read error.
async fn holder_person(store: &LibraryStore, holder: CopyHolder<'_>) -> Result<Option<i64>> {
    match holder {
        CopyHolder::Node(node_id) => {
            let Some(node) = nodes::Entity::find_by_id(node_id.to_string())
                .one(store.db())
                .await
                .map_err(LibraryError::Orm)?
            else {
                return Ok(None);
            };
            if !is_trusted_branch(store, &node).await? {
                return Ok(None);
            }
            Ok(node.owner_user_id)
        }
        CopyHolder::Card(token_hash) => store.clerk_session_person(token_hash).await,
    }
}

/// The library's titles of the store product `listing` names, as the
/// books page lists them: every account holding of a listing with that
/// product id whose store and marketplace are the ones named.
///
/// # Errors
///
/// Returns the read error.
async fn titles_of_listing(
    store: &LibraryStore,
    listing: CopyListing<'_>,
) -> Result<Vec<AcquireTitle>> {
    let listings = Query::select()
        .column(store_listings::Column::Id)
        .from(store_listings::Entity)
        .and_where(store_listings::Column::ProductId.eq(listing.product_id))
        .to_owned();
    let held = read_paged(
        store,
        find_holdings()
            .filter(holdings::Column::HolderKind.eq("account"))
            .filter(holdings::Column::ListingId.in_subquery(listings)),
        Some(MAX_PRODUCT_HOLDINGS),
    )
    .await?;
    Ok(titles_within_bytes(store, held)
        .await?
        .into_iter()
        .filter(|title| {
            title.product_id == listing.product_id
                && title.source.trim().eq_ignore_ascii_case(listing.store)
                && title
                    .marketplace
                    .trim()
                    .eq_ignore_ascii_case(listing.marketplace)
        })
        .collect())
}

/// What a planned file is, from its row: the edition's primary key is its
/// audio, and any other row recorded as audio is a part.
fn role_of(row: &edition_files::Model, primary: &str) -> CopyRole {
    if row.storage_key == primary {
        return CopyRole::Audio;
    }
    match FileRole::parse(&row.role) {
        FileRole::Audio | FileRole::Part => CopyRole::Part,
        FileRole::Chapter => CopyRole::Chapter,
        FileRole::Pdf => CopyRole::Pdf,
        FileRole::Cover => CopyRole::Cover,
        FileRole::Sidecar => CopyRole::Sidecar,
        FileRole::Transcript => CopyRole::Transcript,
        FileRole::Epub => CopyRole::Epub,
    }
}

/// The folder a storage key lies in, with its trailing `/`; empty for a
/// key at the destination's root.
fn folder_of(key: &str) -> &str {
    key.rfind('/').map_or("", |at| &key[..=at])
}

/// The answer-frame entry of `row`, named relative to `folder`; `None`
/// for a row outside the folder or one a frame cannot carry.
fn plan_file(
    row: &edition_files::Model,
    primary: &str,
    folder: &str,
    streams: &StreamsByFile,
) -> Option<CopyPlanFile> {
    let name = row.storage_key.strip_prefix(folder)?;
    let role = role_of(row, primary);
    let probed = row.probed_at.is_some()
        && matches!(role, CopyRole::Audio | CopyRole::Part | CopyRole::Chapter);
    let file = CopyFile {
        track: None,
        name: name.to_string(),
        role,
        size: 0,
        content_type: row.content_type.clone().filter(|_| probed),
        probe: probed.then(|| UploadProbe {
            bitrate_kbps: row
                .bitrate_kbps
                .and_then(|kbps| u32::try_from(kbps).ok())
                .filter(|kbps| (1..=MAX_PROBE_BITRATE_KBPS).contains(kbps)),
            lossless: row.lossless != 0,
            source_store: row.source_store.clone(),
            streams: streams
                .get(&(row.destination.clone(), row.storage_key.clone()))
                .cloned()
                .unwrap_or_default(),
        }),
    };
    (name.len() <= MAX_COPY_NAME_BYTES && file.is_well_formed()).then(|| CopyPlanFile {
        key: row.storage_key.clone(),
        file,
        position: position_of(row),
    })
}

/// Where `row`'s file plays, when its writer recorded it.
fn position_of(row: &edition_files::Model) -> Option<PlayingPosition> {
    PlayingPosition::from_stored(row.play_order)
}

/// `files` with their playing order ([`CopyFile::track`]): the primary
/// audio is 1 and each part follows in list order, the order this
/// library's own player plays them in (see [`PlaybackPlan::destinations`]).
fn numbered(mut files: Vec<CopyPlanFile>) -> Vec<CopyPlanFile> {
    let mut next = 1u32;
    for file in &mut files {
        if matches!(file.file.role, CopyRole::Audio | CopyRole::Part) {
            file.file.track = Some(next);
            next = next.saturating_add(1);
        }
    }
    files
}

/// The digest of `rows` in order: what the files were when the list was
/// made. Any write of a key changes its `written_at`.
fn digest_of(rows: &[&edition_files::Model]) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    for row in rows {
        for part in [
            row.storage_key.as_str(),
            row.written_at.as_str(),
            row.writer.as_str(),
            row.sha256.as_deref().unwrap_or(""),
        ] {
            hasher.update(u64::try_from(part.len()).unwrap_or(u64::MAX).to_be_bytes());
            hasher.update(part.as_bytes());
        }
    }
    hex::encode(hasher.finalize())
}

/// The library copy (`output.copies`) `row` belongs to, as its format and
/// quality names; `None` for a file of no one copy.
fn copy_of(row: &edition_files::Model) -> Option<(&str, &str)> {
    Some((row.copy_format.as_deref()?, row.copy_quality.as_deref()?))
}

/// The key of the primary audio among one destination's `rows`: the
/// acquisition's `primary` where the destination holds it, else the only
/// row it recorded as the primary audio ([`FileRole::Audio`]), since a
/// destination with its own naming template stores the file under
/// another key. `None` when the destination holds neither, or more than
/// one candidate.
fn own_primary(rows: &[&edition_files::Model], primary: &str) -> Option<String> {
    if rows.iter().any(|row| row.storage_key == primary) {
        return Some(primary.to_string());
    }
    let mut audio = rows
        .iter()
        .filter(|row| FileRole::parse(&row.role) == FileRole::Audio);
    let only = audio.next()?;
    audio.next().is_none().then(|| only.storage_key.clone())
}

/// The files of `edition_id` on each destination that holds its primary
/// audio (`primary`, or the destination's own name for it,
/// [`own_primary`]), with each list's digest.
///
/// A destination whose list would pass [`MAX_COPY_FILES`] is left out: the
/// answer frame could not carry it.
///
/// # Errors
///
/// Returns the read error.
async fn files_of(
    store: &LibraryStore,
    edition_id: &str,
    primary: &str,
    language: Option<&str>,
) -> Result<PlannedFiles> {
    let read = StoredFiles::read(store, edition_id).await?;
    Ok(files_in(&read, primary, language))
}

/// The files a copy lists on each destination, and each list's digest.
type PlannedFiles = (
    BTreeMap<String, Vec<CopyPlanFile>>,
    BTreeMap<String, String>,
);

/// [`files_of`] over rows already read.
fn files_in(read: &StoredFiles, primary: &str, language: Option<&str>) -> PlannedFiles {
    let EditionRows {
        rows,
        streams,
        primaries,
    } = edition_rows(read, language.map(|language| (language, primary)));
    let mut by_destination: BTreeMap<&str, Vec<&edition_files::Model>> = BTreeMap::new();
    for row in rows.iter().copied() {
        by_destination
            .entry(row.destination.as_str())
            .or_default()
            .push(row);
    }
    // Only the main output's copy is stored at the plain names (every other
    // copy sits under a folder named after it), so any row at `primary`
    // names the main copy, whichever destination holds it. When that file
    // is another language's recording, the asked language's first file
    // stands for it.
    let primary_copy = rows
        .iter()
        .find(|row| row.storage_key == primary)
        .or_else(|| {
            rows.iter()
                .find(|row| primaries.values().any(|key| *key == row.storage_key))
        })
        .copied()
        .and_then(copy_of);
    let mut files = BTreeMap::new();
    let mut digests = BTreeMap::new();
    for (destination, rows) in by_destination {
        // Only the primary audio's own library copy is offered: another
        // copy (an MP3 at a lower bitrate, say) is not the library's copy
        // of the edition, even on a destination that holds nothing else.
        let rows: Vec<&edition_files::Model> = rows
            .into_iter()
            .filter(|row| match (copy_of(row), primary_copy) {
                (Some(copy), Some(primary)) => copy == primary,
                (None, _) | (_, None) => true,
            })
            .collect();
        // A language's own recording starts at its own first file; a
        // destination that does not hold that recording (one store failed
        // while the others were written) is left out, never offered in
        // another language under the asked one's name.
        if language.is_some() && !primaries.contains_key(destination) {
            continue;
        }
        let primary = primaries.get(destination).map_or(primary, String::as_str);
        let Some((listed, plan)) = list_copy(rows, primary, &streams) else {
            continue;
        };
        digests.insert(destination.to_string(), digest_of(&listed));
        files.insert(destination.to_string(), plan);
    }
    (files, digests)
}

/// The streams each probed audio file's current probe recorded, by
/// `(destination, storage key)`, as a copy lists them.
type StreamsByFile = std::collections::HashMap<(String, String), Vec<ProbeStream>>;

/// Everything this library records of one edition's files, as read once.
struct StoredFiles {
    /// The edition's file rows, up to a cap well past what a copy lists.
    rows: Vec<edition_files::Model>,
    /// Its audio files, each with its probe and streams.
    files: Vec<bookclerk_library::ProbedAudioFile>,
}

impl StoredFiles {
    /// Reads the files of `edition_id`.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn read(store: &LibraryStore, edition_id: &str) -> Result<Self> {
        let cap = u64::try_from(MAX_COPY_FILES)
            .unwrap_or(u64::MAX)
            .saturating_mul(8);
        let rows = read_paged(
            store,
            edition_files::Entity::find()
                .filter(edition_files::Column::OwnerKind.eq("edition"))
                .filter(edition_files::Column::OwnerId.eq(edition_id)),
            Some(cap),
        )
        .await?;
        let files = store.edition_audio_files(edition_id).await?;
        Ok(Self { rows, files })
    }
}

/// What [`edition_rows`] keeps of one edition's files.
struct EditionRows<'a> {
    /// The edition's file rows, less other languages' recordings.
    rows: Vec<&'a edition_files::Model>,
    /// The streams of each probed audio file.
    streams: StreamsByFile,
    /// Per destination, the first file of the asked language's recording,
    /// where the copy there was written once per language and the
    /// recording at the primary audio's key is another language.
    primaries: BTreeMap<String, String>,
}

/// A stored stream as a copy lists it ([`UploadProbe::streams`]).
fn probe_stream(stream: &bookclerk_library::AudioStream) -> ProbeStream {
    ProbeStream {
        track: stream.track_ref,
        language: stream
            .language
            .clone()
            .filter(|language| bookclerk_node_proto::is_probe_language(language)),
        role: stream.role.as_str().to_string(),
        default: stream.is_default,
        codec: stream.codec.map(|codec| codec.as_str().to_string()),
        bitrate_kbps: stream
            .bitrate_kbps
            .filter(|kbps| (1..=MAX_PROBE_BITRATE_KBPS).contains(kbps)),
        duration_ms: stream
            .duration_ms
            .filter(|ms| (1..=bookclerk_node_proto::MAX_PROBE_DURATION_MS).contains(ms)),
    }
}

/// The languages a copy of `files` was written in once per language: each
/// `copy_language` an audio file of a library copy records, lowercase,
/// in order; with `primary` (the primary audio's key), only those of the
/// main copy, the one at that key.
fn recorded_languages(
    files: &[bookclerk_library::ProbedAudioFile],
    primary: Option<&str>,
) -> Vec<String> {
    // Only the main copy is offered (the copy of the file at the primary
    // audio's key), so only its languages can be chosen.
    let main_copy = primary.and_then(|primary| {
        files
            .iter()
            .find(|file| file.storage_key == primary)
            .and_then(|file| file.copy.as_ref())
    });
    let mut languages: Vec<String> = files
        .iter()
        .filter(|file| file.copy.is_some())
        .filter(|file| main_copy.is_none_or(|main| file.copy.as_ref() == Some(main)))
        .filter_map(|file| file.copy_language.as_deref())
        .map(str::to_ascii_lowercase)
        .collect();
    languages.sort();
    languages.dedup();
    languages
}

/// The language of `code` in one form, so codes naming it differently
/// compare equal (`es-MX`, `spa` and `es` -> `es`): the host's
/// normalization, else the primary subtag in lower case.
fn primary_subtag(code: &str) -> String {
    bookclerk_resolve::normalize_language(code).unwrap_or_else(|| {
        code.split(['-', '_'])
            .next()
            .unwrap_or(code)
            .trim()
            .to_ascii_lowercase()
    })
}

/// The first of `wanted` that a recording among `recorded` is in,
/// compared by primary subtag; `None` when none is.
fn chosen_language(wanted: &[String], recorded: &[String]) -> Option<String> {
    wanted.iter().find_map(|code| {
        let code = primary_subtag(code);
        recorded
            .iter()
            .find(|language| primary_subtag(language) == code)
            .cloned()
    })
}

/// Every file row of `read`, less the audio files that are another
/// language's recording of their copy: a copy plays, and is offered, in
/// one language, never as one language after another.
///
/// With no `language`, that is the primary audio's language
/// ([`bookclerk_library::other_language_files`]). With one, given with
/// the primary audio's key, the main copy, where the library wrote it
/// once per language, keeps that language's recording instead, starting
/// at its first file to play, where the copy holds it.
fn edition_rows<'a>(read: &'a StoredFiles, language: Option<(&str, &str)>) -> EditionRows<'a> {
    let StoredFiles { rows, files } = read;
    let streams: StreamsByFile = files
        .iter()
        .filter(|file| !file.streams.is_empty())
        .map(|file| {
            (
                (file.destination.clone(), file.storage_key.clone()),
                file.streams
                    .iter()
                    .take(MAX_PROBE_STREAMS)
                    .map(probe_stream)
                    .collect(),
            )
        })
        .collect();
    let (others, primaries) = match language {
        Some((language, primary)) => language_recording(files, language, primary),
        None => (
            bookclerk_library::other_language_files(files),
            BTreeMap::new(),
        ),
    };
    let rows = rows
        .iter()
        .filter(|row| !others.contains(&(row.destination.clone(), row.storage_key.clone())))
        .collect();
    EditionRows {
        rows,
        streams,
        primaries,
    }
}

/// The files of `files` that are not `language`'s recording, and per
/// destination the first file of that recording of the main copy (the
/// copy of the file at `primary`, the primary audio's key), where it was
/// written once per language and holds one in `language`; every other
/// copy is narrowed as [`bookclerk_library::other_language_files`]
/// narrows it.
fn language_recording(
    files: &[bookclerk_library::ProbedAudioFile],
    language: &str,
    primary: &str,
) -> (
    std::collections::HashSet<(String, String)>,
    BTreeMap<String, String>,
) {
    let wanted = primary_subtag(language);
    let in_wanted = |file: &bookclerk_library::ProbedAudioFile| {
        file.copy_language
            .as_deref()
            .is_some_and(|other| primary_subtag(other) == wanted)
    };
    let audio = |file: &&bookclerk_library::ProbedAudioFile| {
        matches!(
            file.role,
            FileRole::Audio | FileRole::Part | FileRole::Chapter
        ) && file.copy.is_some()
    };
    let mut groups: BTreeMap<(&str, String), Vec<&bookclerk_library::ProbedAudioFile>> =
        BTreeMap::new();
    for file in files.iter().filter(audio) {
        let copy = file
            .copy
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        groups
            .entry((file.destination.as_str(), copy))
            .or_default()
            .push(file);
    }
    // Only the main copy is offered, so only its recording stands for the
    // primary audio: another copy's (an Opus copy in a folder, say) never
    // takes its place.
    let main_copy = files
        .iter()
        .find(|file| file.storage_key == primary)
        .and_then(|file| file.copy.as_ref())
        .map(ToString::to_string);
    let mut others = bookclerk_library::other_language_files(files);
    let mut primaries = BTreeMap::new();
    for ((destination, copy), group) in groups {
        if main_copy.as_ref().is_some_and(|main| *main != copy) {
            continue;
        }
        let mut recording: Vec<&bookclerk_library::ProbedAudioFile> = group
            .iter()
            .copied()
            .filter(|file| in_wanted(file))
            .collect();
        if recording.is_empty() {
            continue;
        }
        bookclerk_library::sort_audio_files(&mut recording);
        for file in &group {
            let key = (file.destination.clone(), file.storage_key.clone());
            if file.copy_language.is_some() && !in_wanted(file) {
                others.insert(key);
            } else {
                others.remove(&key);
            }
        }
        // The recording's primary audio where it has one, else its first
        // file to play.
        let first = recording
            .iter()
            .find(|file| file.role == FileRole::Audio)
            .unwrap_or(&recording[0]);
        primaries.insert(destination.to_string(), first.storage_key.clone());
    }
    (others, primaries)
}

/// One destination's copy among its `rows` (already narrowed to the one
/// copy), as a copy lists it: the primary audio first, its parts numbered
/// in playing order, then the copy's other files in its folder.
///
/// # Returns
///
/// The listed rows (for the copy's digest) and their entries; `None` when
/// the rows hold no one primary audio near `primary`
/// ([`own_primary`]), or more files than a copy lists.
fn list_copy<'a>(
    rows: Vec<&'a edition_files::Model>,
    primary: &str,
    streams: &StreamsByFile,
) -> Option<(Vec<&'a edition_files::Model>, Vec<CopyPlanFile>)> {
    // Destinations may name files differently, so each has its own
    // primary audio key: the acquisition's where this destination holds
    // it, else the one row it recorded as the primary audio.
    let primary = own_primary(&rows, primary)?;
    let folder = folder_of(&primary);
    let (mut audio, mut others): (Vec<_>, Vec<_>) = rows.into_iter().partition(|row| {
        matches!(
            role_of(row, &primary),
            CopyRole::Audio | CopyRole::Part | CopyRole::Chapter
        )
    });
    sort_in_playing_order(&mut audio, |row| position_of(row), |row| &row.storage_key);
    audio.sort_by_key(|row| row.storage_key != primary);
    others.sort_by(|a, b| a.storage_key.cmp(&b.storage_key));
    let listed: Vec<&edition_files::Model> = audio
        .into_iter()
        .chain(others)
        .filter(|row| plan_file(row, &primary, folder, streams).is_some())
        .collect();
    if listed.len() > MAX_COPY_FILES || listed.first().is_none_or(|row| row.storage_key != primary)
    {
        return None;
    }
    let plan = numbered(
        listed
            .iter()
            .filter_map(|row| plan_file(row, &primary, folder, streams))
            .collect(),
    );
    Some((listed, plan))
}

/// Decides whether `holder` may take this library's copy of the edition
/// `listing` names, and lists the copy's files.
///
/// The holder must be one this library gives copies to ([`CopyHolder`]);
/// the edition must be one the person may take (`visible_to`) and one
/// this library has acquired, with its primary audio recorded on at least
/// one destination.
///
/// # Errors
///
/// Returns the read error.
pub async fn plan_copy(
    store: &LibraryStore,
    holder: CopyHolder<'_>,
    listing: CopyListing<'_>,
) -> Result<CopyPlanned> {
    let Some(person) = person_of(store, holder).await? else {
        return Ok(CopyPlanned::Refused);
    };
    let titles = visible_to(store, person, titles_of_listing(store, listing).await?).await?;
    let mut editions: Vec<String> = titles.into_iter().map(|title| title.edition_id).collect();
    editions.sort();
    editions.dedup();
    for edition_id in editions {
        if let Some(plan) =
            edition_plan(store, person, &edition_id, Asked::Wanted(listing.languages)).await?
        {
            return Ok(CopyPlanned::Planned(plan));
        }
    }
    Ok(CopyPlanned::NotFound)
}

/// The library's titles of edition `edition_id`, as the books page lists
/// them: every account holding of one of its listings.
///
/// # Errors
///
/// Returns the read error.
async fn titles_of_edition(store: &LibraryStore, edition_id: &str) -> Result<Vec<AcquireTitle>> {
    let listings = Query::select()
        .column(store_listings::Column::Id)
        .from(store_listings::Entity)
        .and_where(store_listings::Column::EditionId.eq(edition_id))
        .to_owned();
    let held = read_paged(
        store,
        find_holdings()
            .filter(holdings::Column::HolderKind.eq("account"))
            .filter(holdings::Column::ListingId.in_subquery(listings)),
        Some(MAX_PRODUCT_HOLDINGS),
    )
    .await?;
    Ok(titles_within_bytes(store, held)
        .await?
        .into_iter()
        .filter(|title| title.edition_id == edition_id)
        .collect())
}

/// The copy this library holds of `edition_id` and its files, for
/// `person`; `None` when it has not acquired the edition or no
/// destination records its primary audio. Whether the person may take it
/// is the caller's check ([`visible_to`]).
///
/// # Errors
///
/// Returns the read error.
async fn edition_plan(
    store: &LibraryStore,
    person: i64,
    edition_id: &str,
    asked: Asked<'_>,
) -> Result<Option<CopyPlan>> {
    Ok(edition_plan_read(store, person, edition_id, asked)
        .await?
        .map(|planned| planned.plan))
}

/// A planned copy with the rows it was planned from.
struct PlanRead {
    /// The plan.
    plan: CopyPlan,
    /// The edition's files as read for it.
    read: StoredFiles,
    /// The key of the acquisition's primary audio.
    primary: String,
}

/// [`edition_plan`], with what it read.
///
/// # Errors
///
/// Returns the read error.
async fn edition_plan_read(
    store: &LibraryStore,
    person: i64,
    edition_id: &str,
    asked: Asked<'_>,
) -> Result<Option<PlanRead>> {
    let ids = [edition_id.to_string()];
    let Some(copy) = copies_of_editions(store, &ids).await?.remove(edition_id) else {
        return Ok(None);
    };
    let Some(primary) = edition_acquisitions::Entity::find()
        .filter(edition_acquisitions::Column::EditionId.eq(edition_id))
        .filter(edition_acquisitions::Column::Status.eq(AcquireStatus::Acquired.as_str()))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .and_then(|row| row.storage_key)
    else {
        return Ok(None);
    };
    let read = StoredFiles::read(store, edition_id).await?;
    let language = match asked {
        Asked::Wanted([]) | Asked::Plain => None,
        Asked::Wanted(wanted) => {
            chosen_language(wanted, &recorded_languages(&read.files, Some(&primary)))
        }
        Asked::Recording(language) => Some(language.to_string()),
    };
    let (destinations, digests) = files_in(&read, &primary, language.as_deref());
    let mut copy = copy;
    if language.is_some() {
        // One language's recording is described by its own primary audio,
        // not by the recording the copy plays by default.
        let measured = destinations
            .values()
            .flatten()
            .find(|file| file.file.role == CopyRole::Audio)
            .and_then(|file| file.file.probe.as_ref())
            .and_then(|probe| probe.bitrate_kbps);
        if measured.is_some() {
            copy.bitrate_kbps = measured;
        }
    }
    Ok((!destinations.is_empty()).then(|| PlanRead {
        plan: CopyPlan {
            person,
            edition_id: edition_id.to_string(),
            copy,
            language,
            destinations,
            digests,
        },
        read,
        primary,
    }))
}

/// Which recording [`edition_plan`] lists.
#[derive(Debug, Clone, Copy)]
enum Asked<'a> {
    /// The copy as the library plays it.
    Plain,
    /// The first of these languages the library wrote the copy in, else
    /// the copy as it plays it.
    Wanted(&'a [String]),
    /// That language's recording, where the copy has one.
    Recording(&'a str),
}

/// The files of this library's stored copy of `edition_id` on
/// `destination`, in the order a copy offer lists them: the primary audio first,
/// its parts numbered in playing order, then the edition's other files in
/// the title's folder.
///
/// This is the node's own copy, read to fill another of its destinations
/// through the acquire pipeline, so no person is checked: the caller is
/// the node's own acquire of a title it already holds. `primary` is the
/// primary audio's key where the caller found the title (the acquire
/// marks the edition queued before it runs, so the acquisition's own key
/// is not read); a destination with its own naming is matched by its
/// recorded primary audio instead.
///
/// # Returns
///
/// `None` when `destination` holds no primary audio of the edition.
///
/// # Errors
///
/// Returns the read error.
pub async fn stored_copy_files(
    store: &LibraryStore,
    edition_id: &str,
    destination: &str,
    primary: &str,
) -> Result<Option<Vec<StoredCopyFile>>> {
    let (mut destinations, _) = files_of(store, edition_id, primary, None).await?;
    Ok(destinations
        .remove(destination)
        .map(|files| files.into_iter().map(stored_file).collect()))
}

/// The files of this library's stored copy `copy` (one of the
/// destination's `output.copies`) of `edition_id` on `destination`, in the
/// order [`stored_copy_files`] lists the main copy's: the copy's primary
/// audio first, its parts numbered in playing order, then the other files
/// in the copy's folder.
///
/// A branch reads this from its scratch library to offer a destination's
/// own copy in a format the main copy does not have, so the library makes
/// that destination's files from it (`docs/adr/copy-sources.md`).
///
/// # Returns
///
/// `None` when `destination` holds no one primary audio of that copy.
///
/// # Errors
///
/// Returns the read error.
pub async fn stored_copy_files_in(
    store: &LibraryStore,
    edition_id: &str,
    destination: &str,
    copy: &bookclerk_config::OutputCopy,
) -> Result<Option<Vec<StoredCopyFile>>> {
    let read = StoredFiles::read(store, edition_id).await?;
    let EditionRows { rows, streams, .. } = edition_rows(&read, None);
    let format = copy.format.as_str();
    let quality = copy.quality.to_string();
    let wanted = |row: &&&edition_files::Model| {
        row.destination == destination && copy_of(row) == Some((format, quality.as_str()))
    };
    // The copy's primary audio: the one audio row recorded for the copy.
    let mut audio = rows
        .iter()
        .filter(wanted)
        .filter(|row| FileRole::parse(&row.role) == FileRole::Audio);
    let (Some(primary), None) = (audio.next(), audio.next()) else {
        return Ok(None);
    };
    let primary = primary.storage_key.clone();
    // The copy's own rows, and the files of no one copy (its PDF, say)
    // that sit in its folder.
    let rows: Vec<&edition_files::Model> = rows
        .iter()
        .copied()
        .filter(|row| {
            row.destination == destination
                && copy_of(row).is_none_or(|row_copy| row_copy == (format, quality.as_str()))
        })
        .collect();
    Ok(list_copy(rows, &primary, &streams)
        .map(|(_, plan)| plan.into_iter().map(stored_file).collect()))
}

/// A listed file of a stored copy, as [`stored_copy_files`] answers it.
fn stored_file(planned: CopyPlanFile) -> StoredCopyFile {
    let (bitrate_kbps, lossless, source_store, streams) =
        planned
            .file
            .probe
            .map_or((None, false, None, Vec::new()), |probe| {
                (
                    probe.bitrate_kbps,
                    probe.lossless,
                    probe.source_store,
                    probe.streams,
                )
            });
    StoredCopyFile {
        key: planned.key,
        name: planned.file.name,
        role: match planned.file.role {
            CopyRole::Audio => FileRole::Audio,
            CopyRole::Part => FileRole::Part,
            CopyRole::Chapter => FileRole::Chapter,
            CopyRole::Pdf => FileRole::Pdf,
            CopyRole::Cover => FileRole::Cover,
            CopyRole::Sidecar => FileRole::Sidecar,
            CopyRole::Transcript => FileRole::Transcript,
            CopyRole::Epub => FileRole::Epub,
        },
        track: planned.file.track,
        position: planned.position,
        content_type: planned.file.content_type,
        bitrate_kbps,
        lossless,
        source_store,
        streams,
    }
}

/// One file of a node's stored copy ([`stored_copy_files`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCopyFile {
    /// Storage key on the destination.
    pub key: String,
    /// The key below the title's folder.
    pub name: String,
    /// What the file is; the edition's primary audio is [`FileRole::Audio`]
    /// and every other audio file a [`FileRole::Part`].
    pub role: FileRole,
    /// Where the file plays, from 1, for the primary audio and parts.
    pub track: Option<u32>,
    /// The place its writer recorded for it among the audio files it wrote
    /// there; the order [`Self::track`] counts in is sure when every audio
    /// file has one ([`bookclerk_library::order_is_recorded`]).
    pub position: Option<PlayingPosition>,
    /// Media type the probe found, for probed audio.
    pub content_type: Option<String>,
    /// Average bitrate the probe found, in kilobits per second.
    pub bitrate_kbps: Option<u32>,
    /// True for a lossless encoding the probe found.
    pub lossless: bool,
    /// Plain id of the store the audio was downloaded from, when recorded.
    pub source_store: Option<String>,
    /// The audio streams the probe recorded, as an offer lists them.
    pub streams: Vec<ProbeStream>,
}

/// A grant just opened by [`open_copy`].
pub struct OpenedCopy {
    /// The copy id.
    pub copy_id: String,
    /// The bearer token; shown to the holder once and never stored.
    pub token: Zeroizing<String>,
    /// Seconds the token is accepted.
    pub expires_in_secs: u64,
}

impl Drop for OpenedCopy {
    /// The token leaves the redaction registry ([`open_copy`] registered
    /// it) and its copy here is zeroized with the grant. The holder's
    /// later requests carry it in a `Bookclerk-Copy` header, which the
    /// redaction patterns cover.
    fn drop(&mut self) {
        bookclerk_config::unregister_secret(self.token.as_str());
    }
}

impl std::fmt::Debug for OpenedCopy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenedCopy")
            .field("copy_id", &self.copy_id)
            .field("token", &"<redacted>")
            .field("expires_in_secs", &self.expires_in_secs)
            .finish()
    }
}

/// A fresh bearer token: 32 random bytes, base64url.
fn mint_token() -> Zeroizing<String> {
    use base64::Engine as _;
    let mut bytes = Zeroizing::new([0u8; 32]);
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        bytes.as_mut_slice(),
    );
    Zeroizing::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

/// Records that `holder` may download `plan`'s files from `destination`
/// on node `serving_node_id`, and mints the token.
///
/// # Returns
///
/// `None` when `plan` has no files on `destination`.
///
/// # Errors
///
/// Returns the write error.
pub async fn open_copy(
    store: &LibraryStore,
    holder: CopyHolder<'_>,
    plan: &CopyPlan,
    destination: &str,
    serving_node_id: &str,
) -> Result<Option<OpenedCopy>> {
    let Some(digest) = plan.digests.get(destination) else {
        return Ok(None);
    };
    let token = mint_token();
    // Registered before anything can fail or log with it in scope.
    bookclerk_config::register_secret(token.as_str());
    let opened = OpenedCopy {
        copy_id: uuid::Uuid::new_v4().to_string(),
        token,
        expires_in_secs: u64::try_from(COPY_TOKEN_TTL_SECS).unwrap_or(0),
    };
    let now = Utc::now();
    copy_grants::Entity::insert(copy_grants::ActiveModel {
        copy_id: Set(opened.copy_id.clone()),
        token_hash: Set(crate::hash_token(&opened.token)),
        holder_kind: Set(holder.kind().to_string()),
        holder_id: Set(holder.id().to_string()),
        user_id: Set(plan.person),
        edition_id: Set(plan.edition_id.clone()),
        serving_node_id: Set(serving_node_id.to_string()),
        destination: Set(destination.to_string()),
        files_digest: Set(digest.clone()),
        created_at: Set(now.to_rfc3339()),
        expires_at: Set((now + Duration::seconds(COPY_TOKEN_TTL_SECS)).to_rfc3339()),
    })
    .exec_without_returning(store.db())
    .await
    .map_err(LibraryError::Orm)?;
    Ok(Some(opened))
}

/// What a download request may read ([`authorize_copy`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyDownload {
    /// The node that granted the copy and serves its files.
    pub serving_node_id: String,
    /// The destination the files are read from.
    pub destination: String,
    /// The files, in download order.
    pub files: Vec<CopyPlanFile>,
}

/// The files `token` may download for copy `copy_id`, or `None`.
///
/// The token's hash must match and it must not have expired; and, read
/// afresh on every call, the holder must still be one this library gives
/// copies to for the same person, the person must still be allowed the
/// edition (`visible_to`), and the edition's files on the granted
/// destination must be the ones the grant listed. Every refusal is the
/// same `None`.
///
/// # Errors
///
/// Returns the read error.
pub async fn authorize_copy(
    store: &LibraryStore,
    copy_id: &str,
    token: &str,
) -> Result<Option<CopyDownload>> {
    if token.is_empty() || token.len() > 128 || !bookclerk_node_proto::is_copy_id(copy_id) {
        return Ok(None);
    }
    let Some(row) = copy_grants::Entity::find_by_id(copy_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    let unexpired = DateTime::parse_from_rfc3339(&row.expires_at)
        .is_ok_and(|expires| expires.with_timezone(&Utc) > Utc::now());
    if row.token_hash != crate::hash_token(token) || !unexpired {
        return Ok(None);
    }
    let holder = match row.holder_kind.as_str() {
        "node" => CopyHolder::Node(row.holder_id.as_str()),
        "card" => CopyHolder::Card(row.holder_id.as_str()),
        _ => return Ok(None),
    };
    if person_of(store, holder).await? != Some(row.user_id) {
        return Ok(None);
    }
    if visible_to(
        store,
        row.user_id,
        titles_of_edition(store, &row.edition_id).await?,
    )
    .await?
    .is_empty()
    {
        return Ok(None);
    }
    // The grant listed the copy as it plays, or one language's
    // recording of it: the one whose files still digest the same is it.
    let mut asks = vec![None];
    asks.extend(
        recorded_languages(&store.edition_audio_files(&row.edition_id).await?, None)
            .into_iter()
            .map(Some),
    );
    let mut granted = None;
    for language in &asks {
        let asked = language.as_deref().map_or(Asked::Plain, Asked::Recording);
        let Some(plan) = edition_plan(store, row.user_id, &row.edition_id, asked).await? else {
            // That way of listing the copy lists nothing now; another may
            // still be the one granted.
            continue;
        };
        if plan.digests.get(&row.destination) == Some(&row.files_digest) {
            granted = Some(plan);
            break;
        }
    }
    let Some(plan) = granted else {
        return Ok(None);
    };
    let Some(files) = plan.destinations.get(&row.destination).cloned() else {
        return Ok(None);
    };
    Ok(Some(CopyDownload {
        serving_node_id: row.serving_node_id,
        destination: row.destination,
        files,
    }))
}

/// One audio file a player streams for an edition, on one destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackTrack {
    /// Storage key on the destination.
    pub key: String,
    /// Media type of the file, once probed.
    pub content_type: Option<String>,
    /// Average bitrate in kilobits per second, once probed.
    pub bitrate_kbps: Option<u32>,
    /// True for a lossless encoding; false also for a file not probed.
    pub lossless: bool,
}

/// One language's recording of a copy the library wrote once per language
/// (an MP3 or Opus copy of a delivery with a stream per language).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackRecording {
    /// The language it is in: a normalized code of 2 or 3 lowercase
    /// letters (`en`).
    pub language: String,
    /// Its tracks in play order.
    pub tracks: Vec<PlaybackTrack>,
    /// The digest of its file rows, which a play session of it stores.
    pub digest: String,
}

/// What a person may play of one edition ([`plan_playback`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackPlan {
    /// The listener.
    pub person: i64,
    /// The edition.
    pub edition_id: String,
    /// The edition's tracks on each destination that holds its primary
    /// audio, by destination id: the primary audio first, then its other
    /// parts in playing order. A track's place in its list is its stream
    /// index. Chapter files of a title also stored whole are left out,
    /// since they repeat the primary audio.
    pub destinations: BTreeMap<String, Vec<PlaybackTrack>>,
    /// Per destination whose copy was written once per language, the
    /// recordings a listener can choose between, the one `destinations`
    /// lists first; at least two, so a destination with no choice is not
    /// a key.
    pub recordings: BTreeMap<String, Vec<PlaybackRecording>>,
    /// Per destination, the digest of the file rows the list was made
    /// from: a play session stores it, and [`authorize_playback`]
    /// compares it.
    digests: BTreeMap<String, String>,
}

impl PlaybackPlan {
    /// The digest of the edition's file rows on `destination`, or `None`
    /// when the destination does not hold the edition.
    #[must_use]
    pub fn digest(&self, destination: &str) -> Option<&str> {
        self.digests.get(destination).map(String::as_str)
    }

    /// The recordings on `destination` a listener can choose between;
    /// empty when its copy was not written once per language.
    #[must_use]
    pub fn recordings_on(&self, destination: &str) -> &[PlaybackRecording] {
        self.recordings
            .get(destination)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// What plays on `destination` in `language`, with its digest: that
    /// language's recording where the copy has one, else the tracks the
    /// copy plays by default.
    ///
    /// # Returns
    ///
    /// `None` when the destination does not hold the edition.
    #[must_use]
    pub fn playing_in(
        &self,
        destination: &str,
        language: Option<&str>,
    ) -> Option<(&[PlaybackTrack], &str)> {
        self.recordings_on(destination)
            .iter()
            .find(|recording| Some(recording.language.as_str()) == language)
            .map(|recording| (recording.tracks.as_slice(), recording.digest.as_str()))
            .or_else(|| {
                Some((
                    self.destinations.get(destination)?.as_slice(),
                    self.digest(destination)?,
                ))
            })
    }
}

/// The audio a player streams among a destination's planned `files`.
fn playback_tracks(files: Vec<CopyPlanFile>) -> Vec<PlaybackTrack> {
    files
        .into_iter()
        .filter(|file| matches!(file.file.role, CopyRole::Audio | CopyRole::Part))
        .map(|file| PlaybackTrack {
            key: file.key,
            content_type: file.file.content_type,
            bitrate_kbps: file
                .file
                .probe
                .as_ref()
                .and_then(|probe| probe.bitrate_kbps),
            lossless: file.file.probe.is_some_and(|probe| probe.lossless),
        })
        .collect()
}

/// The recordings a listener can choose between, per destination, of a
/// copy written once per language ([`PlaybackPlan::recordings`]).
///
/// # Arguments
///
/// * `read` - The edition's files.
/// * `primary` - The acquisition's primary audio key.
/// * `default` - What each destination plays by default.
fn playback_recordings(
    read: &StoredFiles,
    primary: &str,
    default: &BTreeMap<String, Vec<PlaybackTrack>>,
) -> BTreeMap<String, Vec<PlaybackRecording>> {
    let mut languages: Vec<String> = recorded_languages(&read.files, Some(primary))
        .iter()
        .map(|language| primary_subtag(language))
        // A session and a player's `language` are such codes.
        .filter(|code| {
            (2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase())
        })
        .collect();
    languages.sort();
    languages.dedup();
    let mut recordings: BTreeMap<String, Vec<PlaybackRecording>> = BTreeMap::new();
    if languages.len() < 2 {
        return recordings;
    }
    for language in languages {
        let (destinations, mut digests) = files_in(read, primary, Some(&language));
        for (destination, files) in destinations {
            let tracks = playback_tracks(files);
            let Some(digest) = digests.remove(&destination).filter(|_| !tracks.is_empty()) else {
                continue;
            };
            recordings
                .entry(destination)
                .or_default()
                .push(PlaybackRecording {
                    language: language.clone(),
                    tracks,
                    digest,
                });
        }
    }
    recordings.retain(|destination, found| {
        let plays = default.get(destination).and_then(|tracks| tracks.first());
        found.sort_by_key(|recording| recording.tracks.first() != plays);
        // Without the recording that plays by default there is no knowing
        // what a player that picks no language hears.
        found.len() > 1 && found.first().and_then(|first| first.tracks.first()) == plays
    });
    recordings
}

/// Decides whether `person` may play this library's copy of
/// `edition_id`, and lists its tracks: the one check behind the playback
/// manifest, a new play session and every stream request.
///
/// The edition must be a title on one of this library's store accounts
/// that the person's patron scope shows them (`visible_to`), and one this
/// library has acquired, with its primary audio recorded on at least one
/// destination. The routes also check the scope before they answer, so
/// a hidden edition gets the same 404 as an unknown one.
///
/// The Download member control ([`super::MemberControl::Download`]) is
/// not read: it stops taking copies to keep, and anyone who can see a
/// book may listen to it.
///
/// # Arguments
///
/// * `store` - The library.
/// * `person` - The listener (`users.id`).
/// * `edition_id` - The edition.
///
/// # Returns
///
/// The plan, or `None` for "you may not" and "there is no copy" alike.
///
/// # Errors
///
/// Returns the read error.
pub async fn plan_playback(
    store: &LibraryStore,
    person: i64,
    edition_id: &str,
) -> Result<Option<PlaybackPlan>> {
    if visible_to(store, person, titles_of_edition(store, edition_id).await?)
        .await?
        .is_empty()
    {
        return Ok(None);
    }
    let Some(PlanRead {
        plan,
        read,
        primary,
    }) = edition_plan_read(store, person, edition_id, Asked::Plain).await?
    else {
        return Ok(None);
    };
    let destinations: BTreeMap<String, Vec<PlaybackTrack>> = plan
        .destinations
        .into_iter()
        .map(|(destination, files)| (destination, playback_tracks(files)))
        .collect();
    Ok(Some(PlaybackPlan {
        person,
        edition_id: plan.edition_id,
        recordings: playback_recordings(&read, &primary, &destinations),
        destinations,
        digests: plan.digests,
    }))
}

/// The tracks a play session may still stream, or `None`.
///
/// Read afresh on every stream request: the person must still be allowed
/// the edition ([`plan_playback`]), and the edition's files on
/// `destination` must be the ones the session's `files_digest` was made
/// from, so a replaced file ends the session's streams instead of
/// splicing two encodings. Of a copy written once per language, the
/// digest names the language's recording the session plays.
///
/// # Arguments
///
/// * `store` - The library.
/// * `person` - The session's listener.
/// * `edition_id` - The session's edition.
/// * `destination` - The destination the session streams from.
/// * `files_digest` - The digest the session stored when it opened.
///
/// # Errors
///
/// Returns the read error.
pub async fn authorize_playback(
    store: &LibraryStore,
    person: i64,
    edition_id: &str,
    destination: &str,
    files_digest: &str,
) -> Result<Option<Vec<PlaybackTrack>>> {
    let Some(mut plan) = plan_playback(store, person, edition_id).await? else {
        return Ok(None);
    };
    if plan.digest(destination) == Some(files_digest) {
        return Ok(plan.destinations.remove(destination));
    }
    Ok(plan
        .recordings
        .remove(destination)
        .into_iter()
        .flatten()
        .find(|recording| recording.digest == files_digest)
        .map(|recording| recording.tracks))
}

#[cfg(test)]
#[path = "copies_tests.rs"]
mod tests;
