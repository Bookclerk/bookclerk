//! `bookclerk library` — scan, acquire, accounts, set-status, get-license, search, export.

use bookclerk_acquire::{match_storage_to_library, AcquireRequest, MatchStorageOptions};
use bookclerk_config::{AudioQuality, Config};
use bookclerk_control_plane::{
    library_collections, set_library_collections, ConfigActor, LibraryCollection,
    LibraryCollections,
};
use bookclerk_library::{AcquireStatus, AcquireTitle, LibraryStore, WorkTagSource};
use bookclerk_plugin_host::HostControlPlane;
use bookclerk_search::WorkSearchIndex;
use bookclerk_source::{source_scope, DownloadOptions, FetchOptions};
use bookclerk_storage::StorageBackend;
use clap::Subcommand;

use crate::commands::export::{load_rows, write_export};
use crate::commands::queued;
use crate::format_out;
use crate::registry::{open_host, resolve_source, sources};

/// How long a CLI rebuild of the search index waits while a running daemon
/// (refreshing the same index from library events, or rebuilding it) holds
/// the writer, before it gives up with "busy with another writer".
const INDEX_WRITER_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

#[derive(Debug, Subcommand)]
/// `bookclerk library` subcommands for scan, acquire, accounts, and export.
pub enum LibraryCommand {
    /// List configured bookstore accounts.
    Accounts {
        /// Content source filter. Omit for all.
        #[arg(long)]
        source: Option<String>,
        /// Tab-separated values for scripts (source, account, name, locale, scan, auth).
        #[arg(short, long)]
        bare: bool,
    },
    /// Enable or disable an account for library scans (GUI: Include in library scan).
    SetScan {
        /// Account id, auth-file stem, or nickname.
        account: String,
        /// Content source, when the same account id exists on several plugins.
        #[arg(long)]
        source: Option<String>,
        /// Include this account when scanning (default: true).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        scan: bool,
    },
    /// Turn on or off the sync of the linked patron's listening position,
    /// finished flags, ratings and reviews with an account (GUI: Accounts,
    /// "Sync my listening and ratings"). On by default for stores that
    /// support it.
    SetPersonalSync {
        /// Account id, auth-file stem, or nickname.
        account: String,
        /// Content source, when the same account id exists on several plugins.
        #[arg(long)]
        source: Option<String>,
        /// Sync the patron's own state with this account (default: true).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        sync: bool,
    },
    /// Show or set how fast Bookclerk downloads from an account when it
    /// starts the downloads itself (auto-acquire, upgrades, requests from
    /// other libraries). With no option, prints the account's pace.
    SetPace {
        /// Account id, auth-file stem, or nickname.
        account: String,
        /// Content source, when the same account id exists on several plugins.
        #[arg(long)]
        source: Option<String>,
        /// Downloads allowed in any rolling 24 hours (1 to 10000).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10_000))]
        per_day: Option<u32>,
        /// Seconds between two downloads (0 to 86400).
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=86_400))]
        gap_seconds: Option<u32>,
        /// No daily budget and no gap (a store's cool-down still applies).
        #[arg(long, conflicts_with_all = ["per_day", "gap_seconds", "default"])]
        unlimited: bool,
        /// Go back to the storefront's declared pace.
        #[arg(long, conflicts_with_all = ["per_day", "gap_seconds"])]
        default: bool,
        /// End the cool-down the store asked for.
        #[arg(long)]
        clear_cooldown: bool,
    },
    /// Show token validity / refresh health across sources.
    Status {
        /// Content source filter. Omit for all.
        #[arg(long)]
        source: Option<String>,
    },
    /// Remove store credentials but keep acquired books and account rows.
    RevokeAccount {
        /// Account id, auth-file stem, or nickname.
        account: String,
        /// Content source, when the same account id exists on several plugins.
        #[arg(long)]
        source: Option<String>,
    },
    /// Sync the library from the content sources: queues one scan job per
    /// account (every scan-enabled account when none is named) for a
    /// bookclerkd node to run, and waits for them.
    Scan {
        /// Limit sync to one account (alias for positional account list).
        #[arg(long)]
        account: Option<String>,
        /// Account nickname(s) or id(s) to scan.
        #[arg(value_name = "ACCOUNT")]
        accounts: Vec<String>,
        /// Limit to one content source (`audible`, `libro`, `graphicaudio`, or `chirp`). Default: all.
        #[arg(long)]
        source: Option<String>,
        /// Pin the scan to one deployed plugin instance (default: each
        /// plugin's default instance).
        #[arg(long)]
        instance: Option<String>,
        /// After scan, match existing files in storage to library rows.
        ///
        /// Lists `.m4b` / `.mp3` / `.m4a` / `.flac` / `.aac` / `.ogg` / `.oga` /
        /// `.opus` / `.mka` / `.webm`, probes object metadata (no body
        /// download), and falls back to ASIN/ISBN tokens in the path.
        #[arg(long)]
        match_storage: bool,
        /// With `--match-storage`, relocate matched audio + sidecars onto the
        /// configured naming-profile layout (also `library.fix_storage_layout`).
        #[arg(long)]
        fix_layout: bool,
        /// Queue the scan jobs and print their ids without waiting for a
        /// bookclerkd node to run them.
        #[arg(long, conflicts_with = "match_storage")]
        no_wait: bool,
    },
    /// Download + decrypt + store titles: queues one acquire job per title
    /// id and account it is in (or one for every pending title) for a
    /// bookclerkd node to run, and waits for them. `--dry-run` only prints
    /// planned keys, here.
    Acquire {
        /// Acquire a single ASIN / product id / UUID.
        #[arg(long)]
        asin: Option<String>,
        /// Alias for `--asin` (Libro ISBN or any title id).
        #[arg(long)]
        isbn: Option<String>,
        /// Positional title id(s): UUID, ASIN, ISBN, or product id.
        #[arg(value_name = "ID")]
        asins: Vec<String>,
        /// Account id (required with `--asin` when multiple accounts exist).
        #[arg(long)]
        account: Option<String>,
        /// Fetch through this deployed plugin instance (default: the book's
        /// plugin default instance).
        #[arg(long)]
        instance: Option<String>,
        /// Dry-run: print planned storage keys only.
        #[arg(long)]
        dry_run: bool,
        /// Re-download even when matching media already exists in storage.
        #[arg(short, long)]
        force: bool,
        /// Download companion PDF only.
        #[arg(short, long)]
        pdf: bool,
        /// Queue the acquire jobs and print their ids without waiting for
        /// a bookclerkd node to run them.
        #[arg(long)]
        no_wait: bool,
    },
    /// Upload files, folders or ZIP / tar archives to a running bookclerkd
    /// as one upload, then wait for the ingest job.
    ///
    /// Each folder keeps its name and layout; symbolic links are skipped.
    /// The books are held by the library's first active Owner. Unidentified
    /// books are stored for an Administrator to review.
    Upload {
        /// Files, folders and archives to upload.
        #[arg(value_name = "PATH", required = true)]
        paths: Vec<std::path::PathBuf>,
        /// Commit the upload and print its job id without waiting for the
        /// ingest job.
        #[arg(long)]
        no_wait: bool,
        /// Continue an earlier upload of the same paths that did not
        /// finish, from the bytes the daemon already holds.
        #[arg(long, value_name = "UPLOAD_ID")]
        resume: Option<String>,
    },
    /// Match storage files to library rows and update acquire status.
    ///
    /// Lists audio in storage and probes custom object metadata (S3
    /// `HeadObject` / local `.bookclerk-meta.json`) without downloading bodies.
    /// Falls back to ASIN/ISBN tokens embedded in the object key.
    SetStatus {
        #[arg(long)]
        /// Limit matching to this account id, stem, or nickname.
        account: Option<String>,
        /// Do not clear Acquired status when the file is missing.
        #[arg(long)]
        keep_missing: bool,
        /// Only mark titles with matching files as Acquired.
        #[arg(long, conflicts_with = "not_downloaded")]
        downloaded: bool,
        /// Only clear Acquired status when the file is missing.
        #[arg(long, conflicts_with = "downloaded")]
        not_downloaded: bool,
        /// Force status without checking storage.
        #[arg(short, long)]
        force: bool,
        /// Relocate matched audio + accompanying sidecars onto the configured
        /// naming-profile layout (`library.fix_storage_layout`).
        #[arg(long)]
        fix_layout: bool,
        #[arg(value_name = "ASIN")]
        /// Title ids to update (UUID, ASIN, ISBN, or product id); empty means all matching the account filter.
        asins: Vec<String>,
    },
    /// Fetch a content license for an ASIN.
    GetLicense {
        /// Title id to resolve to an Audible ASIN (UUID, ASIN, ISBN, or product id).
        asin: String,
        #[arg(long)]
        /// Audible account when the title is missing or owned on multiple accounts.
        account: Option<String>,
        /// Emit full license summary as JSON.
        #[arg(long)]
        json: bool,
        /// Emit full license API response JSON (not summary).
        #[arg(long, conflicts_with = "json")]
        full: bool,
    },
    /// Search the library's works by title, people, series, store id or description.
    Search {
        /// Search text: names, `author:`, `series:` and other fields, quotes, `-word`, `OR`.
        query: String,
        /// Max results (0 = all).
        #[arg(short = 'n', long, default_value = "10")]
        limit: usize,
        /// Print work ids only.
        #[arg(short, long)]
        bare: bool,
        /// Rebuild the works search index before querying.
        #[arg(long)]
        rebuild_index: bool,
        /// Run a saved quick filter by name.
        #[arg(long)]
        filter: Option<String>,
    },
    /// Export library titles as CSV / JSON / XLSX (alias of `export library`):
    /// the whole library, or with `--user` that person's view.
    Export {
        /// Output file path.
        #[arg(short, long)]
        path: std::path::PathBuf,
        #[arg(long)]
        /// Write CSV (default when no format flag is set and the path ends in `.csv`).
        csv: bool,
        #[arg(long)]
        /// Write JSON.
        json: bool,
        #[arg(long)]
        /// Write XLSX.
        xlsx: bool,
        /// Limit to specific ASINs.
        asins: Vec<String>,
        #[arg(long)]
        /// Limit the export to this account id, stem, or nickname.
        account: Option<String>,
        #[arg(long)]
        /// Fill `tags` and `is_finished` with this person's own state (login
        /// name or user id); without it they are empty.
        user: Option<String>,
    },
    /// List books in the local library DB.
    List {
        #[arg(long)]
        /// Limit listed rows to this account id, stem, or nickname.
        account: Option<String>,
        #[arg(long)]
        /// Filter by acquire status (`acquired`, `not_downloaded`, …).
        status: Option<String>,
    },
    /// Add another copy of stored books, made from the copy the library
    /// holds and kept beside it (queued for the daemon, like acquire).
    Convert {
        #[arg(long)]
        /// Limit conversion to this account id, stem, or nickname.
        account: Option<String>,
        #[arg(long, value_name = "FORMAT:QUALITY", value_parser = parse_copy)]
        /// The copy to add, as `output.copies` writes it (`mp3:64k-mono`,
        /// `m4b:original`, `opus:32k`). Defaults to an MP3 at the
        /// library's `output.lame` quality.
        to: Option<bookclerk_config::OutputCopy>,
        #[arg(short, long)]
        /// Make the copy again when the book already has it.
        force: bool,
        #[arg(long)]
        /// Queue the jobs and print their ids without waiting.
        no_wait: bool,
        #[arg(value_name = "ID", required = true)]
        /// Title ids (uuid, ASIN, ISBN, product id) of the books to convert.
        asins: Vec<String>,
    },
    /// Give each destination the stored books it lacks, copied from another
    /// destination and never downloaded: after adding a destination, or
    /// widening its filter (queued for the daemon, like acquire).
    Fill {
        #[arg(long)]
        /// Only the books of this account id, stem, or nickname, which
        /// leaves out the ones only a branch shares.
        account: Option<String>,
        #[arg(long)]
        /// Queue the jobs and print their ids without waiting.
        no_wait: bool,
        #[arg(value_name = "ID")]
        /// Title ids (uuid, ASIN, ISBN, product id) of stored books. Every
        /// stored book when none is named.
        asins: Vec<String>,
    },
    /// Write transcripts of stored books with the library's speech-to-text
    /// model (queued for the daemon on the node that holds the audio). It
    /// runs now, whatever `media.transcripts` says and however busy the
    /// node is.
    Transcribe {
        #[arg(long)]
        /// Listen to the whole of each book named instead of sixteen
        /// two-minute samples. The wish is kept with the edition: its
        /// transcript is made in full again when its audio is replaced,
        /// and not for another copy while a full transcript stands.
        full: bool,
        #[arg(long, value_name = "NODE")]
        /// The node that holds the audio. This install when not given.
        node: Option<String>,
        #[arg(long)]
        /// Queue the jobs and print their ids without waiting.
        no_wait: bool,
        #[arg(value_name = "ID")]
        /// Edition or title ids (uuid, ASIN, ISBN, product id) of stored
        /// books. When none is named: every stored book that has no
        /// transcript, except audio written within the last hour, which
        /// may still be arriving.
        ids: Vec<String>,
    },
    /// Manage saved quick filters.
    Filters {
        #[command(subcommand)]
        /// Nested saved-filter list/save/delete action.
        command: FilterCommand,
    },
    /// Read or set a work's library tags, which everyone sees, the Library
    /// filters by, and a patron scope can include or exclude.
    Tags {
        #[command(subcommand)]
        /// Nested get/set action.
        command: TagsCommand,
    },
    /// Read or set the library's collections: named parts of the library,
    /// each defined by storage key prefixes, which the Library filters by
    /// and a patron scope can include or exclude.
    Collections {
        #[command(subcommand)]
        /// Nested get/set action.
        command: CollectionsCommand,
    },
}

#[derive(Debug, Subcommand)]
/// Nested `library collections` actions.
pub(crate) enum CollectionsCommand {
    /// Print each collection with its prefixes.
    Get,
    /// Replace every collection. The page index is rebuilt by a running
    /// daemon's next heartbeat.
    Set {
        /// A collection as `NAME=PREFIX[,PREFIX…]` (`Kids=kids/,children/`),
        /// repeatable. With none, every collection is removed.
        #[arg(long = "collection", value_name = "NAME=PREFIXES")]
        collections: Vec<String>,
    },
}

/// Reads `--to` for `library convert`: one copy written `format:quality`.
///
/// # Errors
///
/// Returns the reason the text names no copy.
fn parse_copy(arg: &str) -> Result<bookclerk_config::OutputCopy, String> {
    bookclerk_config::OutputCopy::parse(arg).map_err(|err| err.to_string())
}

/// Parses `NAME=PREFIX[,PREFIX…]` into a collection (validated on write).
fn parse_collection_arg(arg: &str) -> anyhow::Result<LibraryCollection> {
    let Some((name, prefixes)) = arg.split_once('=') else {
        anyhow::bail!("a collection is NAME=PREFIX[,PREFIX…], such as Kids=kids/");
    };
    Ok(LibraryCollection {
        name: name.to_string(),
        prefixes: prefixes.split(',').map(str::to_string).collect(),
    })
}

#[derive(Debug, Subcommand)]
/// Nested `library tags` actions.
pub(crate) enum TagsCommand {
    /// Print a work's library tags, one per line, with where each came from.
    Get {
        /// The work id (a top-level work, as `GET /api/library/works`
        /// lists it).
        work: String,
    },
    /// Replace the tags set in Bookclerk on a work; tags read from a
    /// sidecar file stay.
    Set {
        /// The work id.
        work: String,
        /// A tag to set (repeatable). With none, the work's tags set in
        /// Bookclerk are removed.
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
/// Nested `library filters` actions for named quick filters.
pub(crate) enum FilterCommand {
    /// List saved filters.
    List,
    /// Save or update a named filter.
    Save {
        /// Saved filter name to create or overwrite.
        name: String,
        /// Search text: names, `author:`, `series:` and other fields, quotes, `-word`, `OR`.
        query: String,
    },
    /// Delete a saved filter.
    Delete {
        /// Saved filter name to delete.
        name: String,
    },
}

/// Dispatches a `library` subcommand against the opened library store.
pub async fn run(command: LibraryCommand, config: &Config) -> anyhow::Result<()> {
    // An upload goes to the running daemon over HTTP; it opens no host here.
    if let LibraryCommand::Upload {
        paths,
        no_wait,
        resume,
    } = command
    {
        return crate::commands::upload::run(config, paths, !no_wait, resume).await;
    }
    let host = open_host(config).await?;
    // Database-authoritative domains (`core.events`, `core.output`) are
    // overlaid on the host config; read that, not the TOML seed.
    let overlaid = host.config.clone();
    let config = &overlaid;
    let paths = config.paths();
    let store = host.store.clone();

    match command {
        LibraryCommand::Scan {
            account,
            accounts,
            source,
            instance,
            match_storage,
            fix_layout,
            no_wait,
        } => {
            let mut scan_accounts = accounts;
            if let Some(one) = account {
                scan_accounts.push(one);
            }
            let finished = queued::scan(
                &store,
                config,
                queued::ScanArgs {
                    accounts: &scan_accounts,
                    source: source.as_deref(),
                    instance: instance.as_deref(),
                    wait: !no_wait,
                },
            )
            .await?;
            if !finished {
                return Ok(());
            }
            if match_storage {
                let (storage, download) = storage_and_options_for_host(&host, config).await?;
                let recon = match_storage_to_library(
                    &store,
                    storage.as_ref(),
                    MatchStorageOptions {
                        account: scan_accounts.first().cloned(),
                        clear_missing: true,
                        fix_layout: fix_layout || config.library.fix_storage_layout,
                        download,
                        ..Default::default()
                    },
                )
                .await?;
                println!(
                    "storage match: matched={} relocated={} cleared={} unchanged={} unmatched_files={}",
                    recon.matched,
                    recon.relocated,
                    recon.cleared,
                    recon.unchanged,
                    recon.unmatched_files
                );
            }
            let works = WorkSearchIndex::open(&paths.search_index_dir)?;
            let indexed = works.rebuild_waiting(&store, INDEX_WRITER_WAIT).await?;
            println!("works search index rebuilt: {indexed} work(s)");
            Ok(())
        }
        LibraryCommand::Acquire {
            asin,
            isbn,
            asins,
            account,
            instance,
            dry_run,
            force,
            pdf,
            no_wait,
        } => {
            if !dry_run {
                // Real acquires go through the job queue; only a dry run
                // plans keys here.
                let titles: Vec<String> = asin.into_iter().chain(isbn).chain(asins).collect();
                queued::acquire(
                    &store,
                    config,
                    queued::AcquireArgs {
                        titles: &titles,
                        account: account.as_deref(),
                        instance: instance.as_deref(),
                        force,
                        pdf_only: pdf,
                        wait: !no_wait,
                    },
                )
                .await?;
                return Ok(());
            }
            let cfg = config;
            let destinations = crate::registry::destinations(&host).await?;
            let destinations =
                // A dry run plans the primary's keys; nothing is placed.
                bookclerk_plugin_host::build_acquire_destinations(
                    cfg,
                    &destinations,
                    &std::collections::BTreeMap::new(),
                )?;
            // The primary destination's options carry its naming overrides
            // and prefix, so the planned keys match what an acquire writes.
            let options = destinations.primary_destination().options.clone();
            let registry = sources(&host).await?;

            let books = library_titles(&store, account.as_deref()).await?;
            let filter_ids: Vec<String> = asin.into_iter().chain(isbn).chain(asins).collect();
            let (targets, foreign): (Vec<_>, Vec<_>) = books
                .into_iter()
                .filter(|b| {
                    filter_ids.is_empty() || filter_ids.iter().any(|a| title_id_matches(b, a))
                })
                .filter(|b| {
                    if pdf {
                        force || b.pdf_status != AcquireStatus::Acquired
                    } else {
                        (force || b.status != AcquireStatus::Acquired)
                            && bookclerk_library::is_downloadable(b.content_kind)
                            && (cfg.library.download_episodes || b.content_kind != "episode")
                    }
                })
                .partition(|b| {
                    // A pinned instance serves its own plugin's books only;
                    // the rest are skipped, not failed.
                    instance
                        .as_deref()
                        .is_none_or(|pin| registry.route(&b.plugin_key, Some(pin)).is_some())
                });
            if !foreign.is_empty() {
                eprintln!(
                    "skipping {} title(s) owned by other plugins (--instance pins one plugin)",
                    foreign.len()
                );
            }

            if targets.is_empty() {
                eprintln!("nothing to acquire");
                return Ok(());
            }

            for book in targets {
                let req = AcquireRequest {
                    asin: book.product_id.clone(),
                    holding_id: Some(book.holding_id.clone()),
                    source: book.source.clone(),
                    account_id: book.account_id.clone(),
                    title: book.title.clone(),
                    authors: book.authors.clone(),
                    narrators: book.narrators.clone(),
                    series: book.series.clone(),
                    series_index: book.series_index.clone(),
                    options: options.clone(),
                    files_dir: paths.files_dir.clone(),
                    cache_dir: cfg.download_cache_dir(),
                    force,
                    write_destinations: None,
                    placement: None,
                    job_id: None,
                    temp_quota_bytes: None,
                    cancel: None,
                    call_number: None,
                    parent_call_number: None,
                    // Only plans the storage key; nothing is fetched.
                    metadata: bookclerk_acquire::AcquireMetadata::default(),
                    library_copies: bookclerk_acquire::LibraryCopySource::default(),
                    destination_keys: bookclerk_acquire::DestinationKeys::default(),
                    record_as: None,
                    filling: None,
                    slow_down: bookclerk_acquire::StoreSlowDown::default(),
                    edition: None,
                };
                let key = bookclerk_acquire::planned_storage_key(&store, &req).await;
                let key = if pdf {
                    bookclerk_acquire::sidecar_key(&key, "pdf")
                } else {
                    key
                };
                println!("{}\t{}", title_label(&book), key);
            }
            Ok(())
        }
        // Answered above, before the host opened.
        LibraryCommand::Upload { .. } => anyhow::bail!("library upload runs without a host"),
        LibraryCommand::SetStatus {
            account,
            keep_missing,
            downloaded,
            not_downloaded,
            force,
            fix_layout,
            asins,
        } => {
            let asins: Vec<String> = asins.into_iter().map(|a| a.to_ascii_uppercase()).collect();
            if force {
                let status = if not_downloaded {
                    AcquireStatus::NotAcquired
                } else {
                    AcquireStatus::Acquired
                };
                let n = store
                    .bulk_set_acquire_status(account.as_deref(), &asins, status)
                    .await?;
                println!("force-updated {n} book(s) to {}", status.as_str());
                return Ok(());
            }
            let (storage, download) = storage_and_options_for_host(&host, config).await?;
            let summary = match_storage_to_library(
                &store,
                storage.as_ref(),
                MatchStorageOptions {
                    account,
                    clear_missing: !keep_missing && !downloaded,
                    asins,
                    only_mark_found: downloaded,
                    only_clear_missing: not_downloaded,
                    fix_layout: fix_layout || config.library.fix_storage_layout,
                    download,
                },
            )
            .await?;
            println!(
                "matched {}\trelocated {}\tcleared {}\tunchanged {}",
                summary.matched, summary.relocated, summary.cleared, summary.unchanged
            );
            Ok(())
        }
        LibraryCommand::GetLicense {
            asin,
            account,
            json,
            full,
        } => {
            let registry = sources(&host).await?;
            let source = resolve_source(&registry, "audible", None)?;
            let (account_key, license_asin) =
                resolve_license_target(&store, &asin, account.as_deref()).await?;
            let mut download = DownloadOptions::from(config);
            download.quality = instance_audio_quality(&store, source.as_ref()).await;
            let inspected = source
                .inspect_title(
                    &source_scope(&store, source.as_ref()),
                    &account_key,
                    &license_asin,
                    &FetchOptions {
                        download,
                        cache_dir: paths.cache_dir.clone(),
                        files_dir: paths.files_dir.clone(),
                        budget: None,
                        cancel: None,
                        resume_dir: None,
                    },
                )
                .await?;
            if full {
                let full_json = inspected
                    .get("full")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                println!("{}", serde_json::to_string_pretty(&full_json)?);
                return Ok(());
            }
            let summary = inspected
                .get("summary")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            if json {
                println!("{}", serde_json::to_string_pretty(&summary)?);
                return Ok(());
            }
            println!(
                "asin\t{}",
                summary
                    .get("asin")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&license_asin)
            );
            println!(
                "status\t{}",
                summary
                    .get("status_code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
            );
            println!(
                "drm_type\t{}",
                summary
                    .get("drm_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
            );
            println!(
                "content_format\t{}",
                summary
                    .get("content_format")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
            );
            println!(
                "content_size\t{}",
                summary
                    .get("content_size")
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".into())
            );
            println!(
                "granted\t{}",
                summary
                    .get("granted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            );
            println!(
                "has_voucher\t{}",
                summary
                    .get("has_voucher")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            );
            println!(
                "offline_url\t{}",
                summary
                    .get("offline_url_present")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            );
            if let Some(msg) = summary.get("denial_message").and_then(|v| v.as_str()) {
                println!("denial\t{msg}");
            }
            Ok(())
        }
        LibraryCommand::Search {
            query,
            limit,
            bare,
            rebuild_index,
            filter,
        } => {
            let works_dir = &paths.search_index_dir;
            if rebuild_index {
                let works = WorkSearchIndex::open(works_dir)?;
                let n = works.rebuild_waiting(&store, INDEX_WRITER_WAIT).await?;
                println!("works search index rebuilt: {n} work(s)");
            }
            let query_text = if let Some(name) = filter {
                store
                    .get_saved_filter(&name)
                    .await?
                    .map(|f| f.query)
                    .ok_or_else(|| anyhow::anyhow!("unknown saved filter: {name}"))?
            } else {
                query
            };
            let index = match WorkSearchIndex::open_for_search(works_dir) {
                Err(bookclerk_search::SearchError::NotReady) => anyhow::bail!(
                    "the works search index is not built yet; run `bookclerk library search --rebuild-index`, or let the daemon build it"
                ),
                other => other?,
            };
            let hits = index.search(&query_text, limit)?;
            if limit != 0 {
                println!("Found {} matching result(s).", hits.len());
            }
            for hit in hits {
                if bare {
                    println!("{}", hit.work_id);
                } else {
                    println!("{} — {}", hit.work_id, hit.title);
                }
            }
            Ok(())
        }
        LibraryCommand::Export {
            path,
            csv,
            json,
            xlsx,
            asins,
            account,
            user,
        } => {
            let user = match user {
                Some(user) => Some(crate::commands::nodes::resolve_user(&store, &user).await?),
                None => None,
            };
            let rows = load_rows(&store, account.as_deref(), &asins, user.as_ref()).await?;
            write_export(&path, &rows, csv, json, xlsx)?;
            println!("exported {} book(s) to {}", rows.len(), path.display());
            Ok(())
        }
        LibraryCommand::Convert {
            account,
            to,
            force,
            no_wait,
            asins,
        } => {
            let copy = match to {
                Some(copy) => copy,
                None => bookclerk_config::OutputCopy::main(
                    bookclerk_config::OutputFormat::SingleMp3,
                    &config.output.lame,
                )
                .ok_or_else(|| anyhow::anyhow!("the MP3 copy has no quality"))?,
            };
            queued::convert(
                &store,
                config,
                queued::ConvertArgs {
                    titles: &asins,
                    account: account.as_deref(),
                    copy: &copy,
                    force,
                    wait: !no_wait,
                },
            )
            .await?;
            Ok(())
        }
        LibraryCommand::Fill {
            account,
            no_wait,
            asins,
        } => {
            queued::fill(
                &store,
                config,
                queued::FillArgs {
                    titles: &asins,
                    account: account.as_deref(),
                    wait: !no_wait,
                },
            )
            .await?;
            Ok(())
        }
        LibraryCommand::Transcribe {
            full,
            node,
            no_wait,
            ids,
        } => {
            queued::transcribe(
                &store,
                config,
                queued::TranscribeArgs {
                    titles: &ids,
                    full,
                    node: node.as_deref(),
                    wait: !no_wait,
                },
            )
            .await?;
            Ok(())
        }
        LibraryCommand::Filters { command } => match command {
            FilterCommand::List => {
                for f in store.list_saved_filters().await? {
                    println!("{}\t{}", f.name, f.query);
                }
                Ok(())
            }
            FilterCommand::Save { name, query } => {
                store.upsert_saved_filter(&name, &query).await?;
                println!("saved filter {name}");
                Ok(())
            }
            FilterCommand::Delete { name } => {
                store.delete_saved_filter(&name).await?;
                println!("deleted filter {name}");
                Ok(())
            }
        },
        LibraryCommand::Collections { command } => {
            let collections = match command {
                CollectionsCommand::Get => library_collections(&store).await?,
                CollectionsCommand::Set { collections } => {
                    let collections = LibraryCollections {
                        collections: collections
                            .iter()
                            .map(|arg| parse_collection_arg(arg))
                            .collect::<anyhow::Result<_>>()?,
                    };
                    let actor = ConfigActor::Operator { id: "cli".into() };
                    set_library_collections(&store, &actor, collections)
                        .await?
                        .body
                }
            };
            for collection in collections.collections {
                println!("{}\t{}", collection.name, collection.prefixes.join(","));
            }
            Ok(())
        }
        LibraryCommand::Tags { command } => {
            let tags = match command {
                TagsCommand::Get { work } => store.work_tags(&work).await?,
                TagsCommand::Set { work, tags } => store.set_work_tags(&work, &tags).await?,
            };
            for tag in tags {
                let source = match tag.source {
                    WorkTagSource::Admin => "set here",
                    WorkTagSource::Sidecar => "from a sidecar",
                };
                println!("{}\t{source}", tag.value);
            }
            Ok(())
        }
        LibraryCommand::List { account, status } => {
            let titles = library_titles(&store, account.as_deref()).await?;
            for line in list_lines(&titles, status.as_deref()) {
                println!("{line}");
            }
            Ok(())
        }
        LibraryCommand::Accounts { source, bare } => {
            list_all_accounts(&host, source.as_deref(), bare).await
        }
        LibraryCommand::SetScan {
            account,
            source,
            scan,
        } => {
            let registry = sources(&host).await?;
            let plugin_key = match source.as_deref() {
                Some(needle) => Some(account_plugin_key(&store, &registry, needle).await?),
                None => None,
            };
            let (plugin_key, account_id) =
                match store.find_account(&account, plugin_key.as_deref()).await? {
                    Some(acct) => (acct.plugin_key, acct.account_id),
                    None => {
                        // Not in the library yet (connected, never scanned):
                        // ask the deployed storefronts and record the row.
                        let mut found = None;
                        for src in registry.routed() {
                            if plugin_key
                                .as_deref()
                                .is_some_and(|key| key != src.plugin_key())
                            {
                                continue;
                            }
                            let Ok(accounts) =
                                src.list_accounts(&source_scope(&store, src.as_ref())).await
                            else {
                                continue;
                            };
                            if let Some(a) = accounts.into_iter().find(|a| {
                                a.account_id.eq_ignore_ascii_case(&account)
                                    || a.label
                                        .as_deref()
                                        .is_some_and(|l| l.eq_ignore_ascii_case(&account))
                            }) {
                                store
                                    .upsert_account(
                                        src.plugin_key(),
                                        &a.account_id,
                                        &a.marketplace,
                                        a.label.as_deref(),
                                        scan,
                                        src.id(),
                                    )
                                    .await?;
                                found = Some((src.plugin_key().to_string(), a.account_id));
                                break;
                            }
                        }
                        found.ok_or_else(|| {
                            anyhow::anyhow!(
                                "account `{account}` not found — run `bookclerk library accounts`"
                            )
                        })?
                    }
                };
            store
                .set_scan_enabled(&plugin_key, &account_id, scan)
                .await?;
            format_out::line(format!(
                "account {} scan_enabled={}",
                account_id,
                if scan { "yes" } else { "no" }
            ));
            Ok(())
        }
        LibraryCommand::SetPersonalSync {
            account,
            source,
            sync,
        } => {
            let plugin_key = match source.as_deref() {
                Some(needle) => {
                    let registry = sources(&host).await?;
                    Some(account_plugin_key(&store, &registry, needle).await?)
                }
                None => None,
            };
            let acct = store
                .find_account(&account, plugin_key.as_deref())
                .await?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "account `{account}` not found — run `bookclerk library accounts`"
                    )
                })?;
            store
                .set_personal_sync_enabled(&acct.plugin_key, &acct.account_id, sync)
                .await?;
            format_out::line(format!(
                "account {} personal_sync={}",
                acct.account_id,
                if sync { "yes" } else { "no" }
            ));
            Ok(())
        }
        LibraryCommand::SetPace {
            account,
            source,
            per_day,
            gap_seconds,
            unlimited,
            default,
            clear_cooldown,
        } => {
            let plugin_key = match source.as_deref() {
                Some(needle) => {
                    let registry = sources(&host).await?;
                    Some(account_plugin_key(&store, &registry, needle).await?)
                }
                None => None,
            };
            let acct = store
                .find_account(&account, plugin_key.as_deref())
                .await?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "account `{account}` not found — run `bookclerk library accounts`"
                    )
                })?;
            let new_override = pace_override_from_flags(per_day, gap_seconds, unlimited, default);
            let line = apply_pace(
                &store,
                &acct.plugin_key,
                &acct.account_id,
                new_override.as_ref(),
                clear_cooldown,
            )
            .await?;
            format_out::line(line);
            Ok(())
        }
        LibraryCommand::Status { source } => {
            let registry = sources(&host).await?;
            let sources: Vec<_> = match source.as_deref() {
                Some(needle) => vec![resolve_source(&registry, needle, None)?],
                None => registry.routed(),
            };
            let mut any = false;
            for src in sources {
                let accounts = src
                    .list_accounts(&source_scope(&store, src.as_ref()))
                    .await?;
                for acct in accounts {
                    any = true;
                    format_out::line(format!(
                        "{}\t{}\t{}\tstatus=present",
                        acct.source, acct.account_id, acct.marketplace
                    ));
                }
            }
            if !any {
                eprintln!("no accounts configured");
            }
            Ok(())
        }
        LibraryCommand::RevokeAccount { account, source } => {
            let registry = sources(&host).await?;
            let plugin_key = match source.as_deref() {
                Some(needle) => Some(account_plugin_key(&store, &registry, needle).await?),
                None => None,
            };
            let acct = store
                .find_account(&account, plugin_key.as_deref())
                .await?
                .ok_or_else(|| anyhow::anyhow!("account `{account}` not found in library DB"))?;
            let scope = store.scope(acct.plugin_key.as_str(), acct.source.as_str());
            if let Ok(content) = registry.require_routed(&acct.plugin_key, None) {
                if let Err(e) = content.revoke_credentials(&scope, &acct.account_id).await {
                    tracing::warn!(
                        error = %e,
                        source = %acct.source,
                        account = %acct.account_id,
                        "failed to revoke source credentials"
                    );
                }
            } else {
                // Plugin not deployed here — still clear common secret patterns.
                bookclerk_source::revoke_credentials_default(&scope, &acct.account_id).await?;
            }
            store
                .revoke_credentials(&acct.plugin_key, &acct.account_id)
                .await?;
            format_out::line(format!(
                "revoked credentials for {} (holdings removed; books and files retained, scan_enabled=false)",
                acct.account_id
            ));
            Ok(())
        }
    }
}

/// Prints storefront plus DB-only accounts, optionally filtered by source.
///
/// Accounts belong to a plugin, so the storefront list and the database rows
/// are matched on `(plugin_key, account_id)`: a third-party plugin that
/// reuses an alias never claims another plugin's accounts.
async fn list_all_accounts(
    host: &HostControlPlane,
    source_filter: Option<&str>,
    bare: bool,
) -> anyhow::Result<()> {
    let store = &host.store;
    let registry = sources(host).await?;
    let db_accounts = store.list_accounts().await?;

    let sources: Vec<_> = match source_filter {
        Some(needle) => vec![resolve_source(&registry, needle, None)?],
        None => registry.routed(),
    };
    let filter_key = source_filter
        .is_some()
        .then(|| sources[0].plugin_key().to_string());

    let mut listed = std::collections::HashSet::new();
    let mut any = false;

    let scan_by_key: std::collections::HashMap<(String, String), bool> = db_accounts
        .iter()
        .map(|a| ((a.plugin_key.clone(), a.account_id.clone()), a.scan_enabled))
        .collect();

    for src in sources {
        let key = src.plugin_key().to_string();
        let accounts = src
            .list_accounts(&source_scope(store, src.as_ref()))
            .await?;
        for acct in accounts {
            any = true;
            listed.insert((key.clone(), acct.account_id.clone()));
            let name = acct.label.as_deref().unwrap_or(&acct.account_id);
            let scan = yes_no(
                scan_by_key
                    .get(&(key.clone(), acct.account_id.clone()))
                    .copied()
                    .unwrap_or(true),
            );
            let auth_ok = true;
            let status = String::from("ok");
            if bare {
                format_out::line(format!(
                    "{}\t{}\t{name}\t{}\t{scan}\t{}",
                    acct.source,
                    acct.account_id,
                    acct.marketplace,
                    yes_no(auth_ok)
                ));
            } else {
                format_out::line(format!(
                    "{}\t{}\t{}\t{}\t{status}",
                    acct.source, acct.account_id, acct.marketplace, name
                ));
            }
        }
    }

    // DB-only rows (e.g. after migrate, or a plugin not deployed on this host).
    for db in db_accounts {
        if listed.contains(&(db.plugin_key.clone(), db.account_id.clone())) {
            continue;
        }
        if let Some(key) = &filter_key {
            if db.plugin_key != *key {
                continue;
            }
        }
        any = true;
        let name = db.label.as_deref().unwrap_or(&db.account_id);
        if bare {
            format_out::line(format!(
                "{}\t{}\t{name}\t{}\t{}\tno",
                db.source,
                db.account_id,
                db.marketplace,
                yes_no(db.scan_enabled)
            ));
        } else {
            format_out::line(format!(
                "{}\t{}\t{}\t{}\tdb_only",
                db.source, db.account_id, db.marketplace, name
            ));
        }
    }

    if !any {
        eprintln!("no accounts configured — connect a store in the Bookclerk Accounts UI");
    }
    Ok(())
}

/// The pace override that `library set-pace`'s flags ask for.
///
/// # Arguments
///
/// * `per_day` / `gap_seconds`: `--per-day` and `--gap-seconds`; either one
///   makes a custom pace (the other keeps the store's value).
/// * `unlimited` / `default`: `--unlimited` and `--default`, which clap keeps
///   apart from the custom values.
///
/// # Returns
///
/// `None` when no flag changes the pace (only `--clear-cooldown`, or nothing).
fn pace_override_from_flags(
    per_day: Option<u32>,
    gap_seconds: Option<u32>,
    unlimited: bool,
    default: bool,
) -> Option<bookclerk_library::pacing::PaceOverride> {
    use bookclerk_library::pacing::PaceOverride;
    if unlimited {
        Some(PaceOverride::Unlimited)
    } else if default {
        Some(PaceOverride::Default)
    } else if per_day.is_some() || gap_seconds.is_some() {
        Some(PaceOverride::Custom {
            downloads_per_day: per_day.and_then(std::num::NonZeroU32::new),
            min_gap_seconds: gap_seconds,
        })
    } else {
        None
    }
}

/// Stores a new pace and/or ends a cool-down for one account, then describes
/// the account's pace as it now stands.
///
/// # Returns
///
/// The line `library set-pace` prints (see [`pace_line`]).
///
/// # Errors
///
/// Returns an error when a library write or read fails.
async fn apply_pace(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
    new_override: Option<&bookclerk_library::pacing::PaceOverride>,
    clear_cooldown: bool,
) -> anyhow::Result<String> {
    if let Some(new_override) = new_override {
        store
            .set_account_pace_override(plugin_key, account_id, new_override)
            .await?;
    }
    if clear_cooldown {
        store.clear_account_cooldown(plugin_key, account_id).await?;
    }
    let now = chrono::Utc::now();
    let state = store
        .account_pace_state(plugin_key, account_id, now)
        .await?;
    Ok(pace_line(account_id, &state, now))
}

/// One line describing an account's pace for `library set-pace`.
fn pace_line(
    account_id: &str,
    state: &bookclerk_library::AccountPaceState,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    use bookclerk_library::pacing::PaceOverride;
    let pace = match state.override_ {
        PaceOverride::Default => "the store's default pace".to_string(),
        PaceOverride::Unlimited => "no limit".to_string(),
        PaceOverride::Custom {
            downloads_per_day,
            min_gap_seconds,
        } => {
            let budget =
                downloads_per_day.map_or("store default".to_string(), |n| format!("{n} a day"));
            let gap = min_gap_seconds.map_or("store default".to_string(), |s| format!("{s} s"));
            format!("{budget}, gap {gap}")
        }
    };
    let mut line = format!(
        "account {account_id} pace: {pace}; {} download(s) in the last 24 hours",
        state.window.count()
    );
    if let Some(until) = state.cooldown_until.filter(|until| *until > now) {
        line.push_str(&format!(
            "; cool-down until {}",
            until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        ));
    }
    line
}

/// Resolves `--source` to the plugin key that owns an account.
///
/// A storefront deployed on this host wins (alias, PluginKey, or instance
/// id). Otherwise the needle may name a PluginKey or display alias already
/// recorded on an account row: the plugin can be deployed on another library
/// host, and account rows belong to the plugin key, not to a host.
async fn account_plugin_key(
    store: &LibraryStore,
    registry: &bookclerk_source::SourceRegistry,
    needle: &str,
) -> anyhow::Result<String> {
    if let Ok(source) = registry.require_routed(needle, None) {
        return Ok(source.plugin_key().to_string());
    }
    let mut keys: Vec<String> = store
        .list_accounts()
        .await?
        .into_iter()
        .filter(|a| a.plugin_key == needle || a.source.eq_ignore_ascii_case(needle))
        .map(|a| a.plugin_key)
        .collect();
    keys.sort();
    keys.dedup();
    match keys.len() {
        0 => resolve_source(registry, needle, None).map(|src| src.plugin_key().to_string()),
        1 => Ok(keys.pop().unwrap_or_default()),
        _ => Err(anyhow::anyhow!(
            "`{needle}` names more than one plugin on this library ({}); pass the PluginKey",
            keys.join(", ")
        )),
    }
}

/// Formats a boolean as `yes` / `no` for tabular CLI output.
fn yes_no(v: bool) -> &'static str {
    if v {
        "yes"
    } else {
        "no"
    }
}

/// Resolve an account + Audible ASIN for `library get-license`.
///
/// Accepts uuid / product_id / isbn / asin. Never sends a Libro ISBN or library
/// UUID as the license title id. Enriched non-Audible rows may supply an ASIN,
/// but the account must still be an Audible auth identity.
async fn resolve_license_target(
    store: &LibraryStore,
    id: &str,
    account: Option<&str>,
) -> anyhow::Result<(String, String)> {
    let matches = store.acquire_titles_named(None, id).await?;

    if matches.is_empty() {
        let Some(account) = account else {
            anyhow::bail!("ASIN {id} not in library — pass --account or run library scan");
        };
        // Raw ASIN + explicit account (classic path when the title is not scanned).
        return Ok((account.to_string(), id.to_string()));
    }

    // Prefer an Audible ownership row when several match (e.g. shared ISBN).
    let book = matches
        .iter()
        .find(|b| b.source.eq_ignore_ascii_case("audible"))
        .or_else(|| matches.first())
        .expect("matches non-empty");

    let license_asin = book.asin.as_deref().ok_or_else(|| {
        anyhow::anyhow!(
            "title {id} has no Audible ASIN (source={}); enrich via ISBN or use an Audible library id",
            book.source
        )
    })?;

    if let Some(account) = account {
        return Ok((account.to_string(), license_asin.to_string()));
    }

    if book.source.eq_ignore_ascii_case("audible") {
        return Ok((book.account_id.clone(), license_asin.to_string()));
    }

    // Libro (or other) row with an enriched ASIN — find an Audible account that
    // owns the same ASIN, otherwise require --account.
    let audible_owners: Vec<_> = store
        .acquire_titles_named(None, license_asin)
        .await?
        .into_iter()
        .filter(|b| {
            b.source.eq_ignore_ascii_case("audible")
                && b.asin
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(license_asin))
        })
        .collect();
    match audible_owners.as_slice() {
        [one] => Ok((one.account_id.clone(), license_asin.to_string())),
        [] => anyhow::bail!(
            "title {id} is not on an Audible account; pass --account with an Audible login"
        ),
        many => anyhow::bail!(
            "ASIN {license_asin} exists on {} Audible accounts; pass --account ({})",
            many.len(),
            many.iter()
                .map(|b| b.account_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Every title the library's store accounts hold (all of them, or those of
/// `account`), walked in keyset pages
/// ([`LibraryStore::acquire_titles_page`]).
///
/// # Errors
///
/// Returns the store's read error.
async fn library_titles(
    store: &LibraryStore,
    account: Option<&str>,
) -> anyhow::Result<Vec<AcquireTitle>> {
    let mut titles = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let page = store
            .acquire_titles_page(account, after.as_deref(), 64)
            .await?;
        titles.extend(page.titles);
        match page.next {
            Some(next) => after = Some(next),
            None => return Ok(titles),
        }
    }
}

/// The `library list` lines of `titles`: label, audio state, title and
/// storage key, tab separated, keeping only titles in state `status` when
/// one is given.
fn list_lines(titles: &[AcquireTitle], status: Option<&str>) -> Vec<String> {
    titles
        .iter()
        .filter(|title| status.is_none_or(|status| title.status.as_str() == status))
        .map(|title| {
            format!(
                "{}\t{}\t{}\t{}",
                title_label(title),
                title.status.as_str(),
                title.title,
                title.storage_key.as_deref().unwrap_or("-")
            )
        })
        .collect()
}

/// The id a title is printed under: its ASIN, else its ISBN, else its
/// store product id.
fn title_label(title: &AcquireTitle) -> &str {
    title
        .asin
        .as_deref()
        .or(title.isbn.as_deref())
        .unwrap_or(title.product_id.as_str())
}

/// Whether `id` matches the title's holding id, product id, ISBN, or ASIN
/// (case-insensitive).
fn title_id_matches(book: &AcquireTitle, id: &str) -> bool {
    id.eq_ignore_ascii_case(&book.holding_id)
        || id.eq_ignore_ascii_case(&book.product_id)
        || book
            .isbn
            .as_ref()
            .is_some_and(|isbn| id.eq_ignore_ascii_case(isbn))
        || book
            .asin
            .as_ref()
            .is_some_and(|a| id.eq_ignore_ascii_case(a))
}

/// Listing backend plus the primary destination's download options, so a
/// match or layout pass computes the same keys acquire wrote (destination
/// naming overrides, S3 prefix, and S3 path limits included).
async fn storage_and_options_for_host(
    host: &HostControlPlane,
    config: &Config,
) -> anyhow::Result<(Box<dyn StorageBackend>, DownloadOptions)> {
    let destinations = crate::registry::destinations(host).await?;
    // Match and layout passes read every destination; nothing is placed.
    let acquire = bookclerk_plugin_host::build_acquire_destinations(
        config,
        &destinations,
        &std::collections::BTreeMap::new(),
    )?;
    let options = acquire.primary_destination().options.clone();
    let storage = acquire.into_listing_backend()?;
    Ok((storage, options))
}

/// The routed source's `bitrate` setting as an [`AudioQuality`]: `normal`
/// lowers the license request, anything else (or no instance document)
/// keeps the default high quality.
async fn instance_audio_quality(
    store: &LibraryStore,
    source: &dyn bookclerk_source::ContentSource,
) -> AudioQuality {
    use bookclerk_control_plane::{load_instance_config, PluginInstanceId, SettingValue};
    let Some(instance_id) = source
        .plugin_instance_id()
        .and_then(|id| PluginInstanceId::parse(id).ok())
    else {
        return AudioQuality::High;
    };
    match load_instance_config(store, &instance_id).await {
        Ok(document) => match document.body.settings.get("bitrate") {
            Some(SettingValue::String(text)) if text.eq_ignore_ascii_case("normal") => {
                AudioQuality::Normal
            }
            _ => AudioQuality::High,
        },
        Err(err) => {
            tracing::warn!(error = %err, "instance document unreadable; using high quality");
            AudioQuality::High
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::NewBook;

    /// A library with two Audible titles on one account (the first
    /// acquired) and a Libro.fm title whose enriched ASIN another Audible
    /// account owns.
    async fn library() -> LibraryStore {
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        store
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        store
            .upsert_account("audible", "owner", "us", None, true, "audible")
            .await
            .unwrap();
        store
            .upsert_account("libro", "libro-acct", "us", None, true, "libro")
            .await
            .unwrap();
        for (product, title) in [("B0LIST0001", "First"), ("B0LIST0002", "Second")] {
            store
                .upsert_book(&NewBook::minimal(product, "acct", "us", title))
                .await
                .unwrap();
        }
        store
            .set_acquire_status(
                "B0LIST0001",
                "acct",
                AcquireStatus::Acquired,
                Some("a/First.m4b"),
                None,
            )
            .await
            .unwrap();
        store
            .upsert_book(&NewBook::minimal("B0SHARED01", "owner", "us", "Shared"))
            .await
            .unwrap();
        store
            .upsert_book(&NewBook {
                asin: Some("B0SHARED01".into()),
                isbn: Some("9780000000001".into()),
                plugin_key: "libro".into(),
                source: "libro".into(),
                ..NewBook::minimal("9780000000001", "libro-acct", "us", "Shared")
            })
            .await
            .unwrap();
        store
    }

    /// The titles are walked in pages, listed under their label with their
    /// state and key, and narrowed by state.
    #[tokio::test]
    async fn list_reads_every_title_and_filters_by_state() {
        let store = library().await;
        let titles = library_titles(&store, Some("acct")).await.unwrap();
        let mut lines = list_lines(&titles, None);
        lines.sort();
        assert_eq!(
            lines,
            vec![
                "B0LIST0001\tacquired\tFirst\ta/First.m4b".to_string(),
                "B0LIST0002\tnot_acquired\tSecond\t-".to_string(),
            ]
        );
        assert_eq!(
            list_lines(&titles, Some("acquired")),
            vec!["B0LIST0001\tacquired\tFirst\ta/First.m4b".to_string()]
        );
        assert_eq!(library_titles(&store, None).await.unwrap().len(), 4);
    }

    /// A title is labelled by ASIN, else ISBN, else product id.
    #[tokio::test]
    async fn titles_are_labelled_by_their_strongest_id() {
        let store = library().await;
        let mut title = library_titles(&store, Some("libro-acct"))
            .await
            .unwrap()
            .remove(0);
        assert_eq!(title_label(&title), "B0SHARED01");
        assert!(title_id_matches(&title, "9780000000001"));
        title.asin = None;
        assert_eq!(title_label(&title), "9780000000001");
        title.isbn = None;
        assert_eq!(title_label(&title), title.product_id.as_str());
    }

    /// A license is fetched for an Audible title's account, for a Libro.fm
    /// title through the Audible account that owns its ASIN, and for an
    /// unscanned ASIN only with an explicit account.
    #[tokio::test]
    async fn license_targets_resolve_to_an_audible_account() {
        let store = library().await;
        assert_eq!(
            resolve_license_target(&store, "B0LIST0002", None)
                .await
                .unwrap(),
            ("acct".to_string(), "B0LIST0002".to_string())
        );
        assert_eq!(
            resolve_license_target(&store, "B0LIST0002", Some("other"))
                .await
                .unwrap(),
            ("other".to_string(), "B0LIST0002".to_string())
        );
        assert_eq!(
            resolve_license_target(&store, "9780000000001", None)
                .await
                .unwrap(),
            ("owner".to_string(), "B0SHARED01".to_string())
        );
        assert!(resolve_license_target(&store, "B0MISSING1", None)
            .await
            .is_err());
        assert_eq!(
            resolve_license_target(&store, "B0MISSING1", Some("acct"))
                .await
                .unwrap(),
            ("acct".to_string(), "B0MISSING1".to_string())
        );
    }

    /// Each flag combination asks for the override it names, and no flag
    /// leaves the pace alone.
    #[test]
    fn set_pace_flags_name_their_override() {
        use bookclerk_library::pacing::PaceOverride;
        assert_eq!(pace_override_from_flags(None, None, false, false), None);
        assert_eq!(
            pace_override_from_flags(None, None, true, false),
            Some(PaceOverride::Unlimited)
        );
        assert_eq!(
            pace_override_from_flags(None, None, false, true),
            Some(PaceOverride::Default)
        );
        assert_eq!(
            pace_override_from_flags(Some(20), None, false, false),
            Some(PaceOverride::Custom {
                downloads_per_day: std::num::NonZeroU32::new(20),
                min_gap_seconds: None,
            })
        );
        assert_eq!(
            pace_override_from_flags(None, Some(45), false, false),
            Some(PaceOverride::Custom {
                downloads_per_day: None,
                min_gap_seconds: Some(45),
            })
        );
    }

    /// `set-pace` stores each mode, reports the day's downloads and a live
    /// cool-down, and ends the cool-down when asked.
    #[tokio::test]
    async fn set_pace_stores_the_pace_and_describes_it() {
        use bookclerk_library::pacing::PaceOverride;
        let store = library().await;
        store
            .record_account_download(
                &bookclerk_library::DownloadId::new(),
                "audible",
                "acct",
                chrono::Utc::now(),
                None,
                bookclerk_library::DownloadStarter::Person,
            )
            .await
            .unwrap();

        let line = apply_pace(&store, "audible", "acct", None, false)
            .await
            .unwrap();
        assert_eq!(
            line,
            "account acct pace: the store's default pace; 1 download(s) in the last 24 hours"
        );

        let custom = PaceOverride::Custom {
            downloads_per_day: std::num::NonZeroU32::new(20),
            min_gap_seconds: None,
        };
        let line = apply_pace(&store, "audible", "acct", Some(&custom), false)
            .await
            .unwrap();
        assert!(
            line.contains("pace: 20 a day, gap store default;"),
            "{line}"
        );
        let custom = PaceOverride::Custom {
            downloads_per_day: None,
            min_gap_seconds: Some(45),
        };
        let line = apply_pace(&store, "audible", "acct", Some(&custom), false)
            .await
            .unwrap();
        assert!(line.contains("pace: store default, gap 45 s;"), "{line}");

        store
            .extend_account_cooldown(
                "audible",
                "acct",
                chrono::Utc::now() + chrono::Duration::hours(2),
            )
            .await
            .unwrap();
        let line = apply_pace(
            &store,
            "audible",
            "acct",
            Some(&PaceOverride::Unlimited),
            false,
        )
        .await
        .unwrap();
        assert!(line.contains("pace: no limit;"), "{line}");
        assert!(line.contains("; cool-down until "), "{line}");

        let line = apply_pace(&store, "audible", "acct", None, true)
            .await
            .unwrap();
        assert!(!line.contains("cool-down"), "{line}");
    }
}
