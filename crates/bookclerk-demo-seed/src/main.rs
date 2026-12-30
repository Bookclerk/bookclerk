//! `bookclerk-demo-seed`: fills a fresh hosted-demo library with sample data
//! (see the library docs), then exits. The demo image runs it once before
//! bookclerkd, with the same environment, so it opens the same library the
//! same way the CLI does. A run that was interrupted leaves its storefront
//! records beside the library, and the next one finishes it with them.
//!
//! `bookclerk-demo-seed --write-records <path>` instead looks the sample
//! titles up and writes the records it found to `<path>` (the crate's
//! `records.json`), keeping the committed record of any title it missed,
//! and seeds nothing. Run it against a scratch
//! `BOOKCLERK_FILES_DIR` from a network the storefronts answer.
//!
//! `bookclerk-demo-seed --bake-finish` turns a seeded files dir into the
//! template the demo image ships (`packaging/demo/bake-seed.sh`): it strips
//! the install's own state from the library and deletes the secret and
//! runtime files each container makes for itself.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{bail, Context};
use bookclerk_config::Config;
use bookclerk_control_plane::strip_install_state;
use bookclerk_demo_seed::listening::seed_listening;
use bookclerk_demo_seed::{
    begin_seed, best_match, committed_records, configure_store, covers, deploy_on_node,
    distinct_records, finish_install_files, finish_seed, lookups, merge_records, pages, parse_mode,
    pending_records, queue_visitor_fetch, records_json, search_query, seed, seed_visitor,
    JobLimits, Lookup, Mode, SeedStart, Seeded, StoreRecords, VisitorSeeded, OBSERVABILITY_STORE,
    STOREFRONTS, VISITOR_PASSWORD_ENV,
};
use bookclerk_plugin_host::{consent_request, HostControlPlane, PluginGrantStore, SessionServices};
use bookclerk_source::{CatalogHit, CatalogSearchOpts};
use chrono::Utc;

/// How long starting the storefronts and all catalog lookups together may
/// take. The visitor is waiting on this; a title whose search has not
/// answered by then keeps the seed's own fields.
const LOOKUP_BUDGET: Duration = Duration::from_secs(15);

/// Search hits asked of a storefront per title.
const LOOKUP_HITS: usize = 10;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("BOOKCLERK_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("bookclerk-demo-seed: {err:#}");
            ExitCode::FAILURE
        }
    }
}

/// Opens the library and its control plane (enrolling the staged plugins,
/// as bookclerkd will), then seeds it.
///
/// # Errors
///
/// Returns an error when the library cannot be opened, no storefront is
/// enrolled, or a write fails.
async fn run() -> anyhow::Result<()> {
    let mode = parse_mode(std::env::args().skip(1))?;
    let config = Config::load(None, None).context("load config")?;
    let write_records = match mode {
        Mode::Seed => None,
        Mode::WriteRecords(path) => Some(path),
        Mode::BakeFinish => return bake_finish(&config).await,
        Mode::QueueVisitorFetch => return queue_visitor(&config).await,
        Mode::ListCovers(path) => return list_covers(&config, &path).await,
        Mode::FillPages => return fill_pages(&config).await,
        Mode::BakeCovers { list, base } => return bake_covers(&config, &list, &base),
    };
    let host = bookclerk_plugin_host::open_host_control_plane(&config)
        .await
        .context("open the library")?;
    let plugin_keys: BTreeMap<&str, String> = STOREFRONTS
        .iter()
        .filter_map(|front| {
            host.enrolled
                .iter()
                .find(|e| e.plugin.alias() == front.id)
                .map(|e| (front.id, e.plugin.plugin_key().to_string()))
        })
        .collect();
    if plugin_keys.is_empty() {
        bail!("no storefront plugin is enrolled");
    }
    for front in STOREFRONTS {
        if !plugin_keys.contains_key(front.id) {
            eprintln!(
                "bookclerk-demo-seed: the `{}` plugin is not enrolled; leaving its titles out",
                front.id
            );
        }
    }
    if let Some(path) = write_records {
        enable_demo_plugins(&host).await?;
        let enabled = bookclerk_plugin_host::open_host_control_plane(&config)
            .await
            .context("reopen the library")?;
        // A store that refuses this network keeps its committed records.
        let records = merge_records(store_records(&enabled).await, committed_records()?);
        let missing = lookups().len().saturating_sub(records.len());
        std::fs::write(&path, records_json(&records)?)
            .with_context(|| format!("write {}", path.display()))?;
        eprintln!(
            "bookclerk-demo-seed: wrote {} record(s) to {}; {missing} title(s) not found",
            records.len(),
            path.display()
        );
        return Ok(());
    }
    let files_dir = &host.config.paths().files_dir;
    let (start, records) = match pending_records(files_dir)? {
        Some(records) => {
            eprintln!("bookclerk-demo-seed: finishing an interrupted seed");
            (SeedStart::Resume, records)
        }
        None => {
            if host
                .store
                .get_user_by_login_name(bookclerk_demo_seed::SAMPLE_LOGIN)
                .await?
                .is_some()
            {
                eprintln!("bookclerk-demo-seed: already seeded");
                return Ok(());
            }
            let records = seed_records(&config, &host).await?;
            begin_seed(files_dir, &records)?;
            (SeedStart::Fresh, records)
        }
    };
    let missing = lookups().len().saturating_sub(records.len());
    if missing > 0 {
        eprintln!(
            "bookclerk-demo-seed: {missing} title(s) had no storefront record; using sample fields"
        );
    }
    let when = Utc::now();
    match seed(
        &host.store,
        start,
        &host.session.library_id,
        &plugin_keys,
        &records,
        when,
    )
    .await?
    {
        // No ids or counts: they come from the library and stay out of logs.
        Seeded::Wrote(_) => {
            eprintln!("bookclerk-demo-seed: added the sample member, books, branch and wishlist")
        }
        Seeded::AlreadySeeded => eprintln!("bookclerk-demo-seed: already seeded"),
    }
    // Only the bake passes the visitor's password; a seed at boot leaves the
    // Owner to the Worker's bootstrap.
    match std::env::var(VISITOR_PASSWORD_ENV) {
        Ok(password) => match seed_visitor(&host.store, &password).await? {
            VisitorSeeded::Wrote { .. } => eprintln!("bookclerk-demo-seed: added the visitor"),
            VisitorSeeded::HasOwner => eprintln!("bookclerk-demo-seed: the library has an Owner"),
        },
        Err(_) => eprintln!(
            "bookclerk-demo-seed: no {VISITOR_PASSWORD_ENV}; the visitor is left to bootstrap"
        ),
    }
    seed_listening(&host.store, &plugin_keys, &records, when).await?;
    finish_seed(files_dir)
}

/// The storefront records a first seed writes: what the storefronts answer
/// now, and the committed record of each title they did not.
///
/// # Errors
///
/// Returns an error when the committed records cannot be parsed.
async fn seed_records(config: &Config, host: &HostControlPlane) -> anyhow::Result<StoreRecords> {
    // The storefronts enroll without a grant, so none is deployed yet; the
    // Worker enables them through bookclerkd only after /health. Enable
    // them here the same way, then reopen so their deployments are present.
    let records = match enable_demo_plugins(host).await {
        Ok(()) => match bookclerk_plugin_host::open_host_control_plane(config).await {
            Ok(enabled) => store_records(&enabled).await,
            Err(err) => {
                eprintln!("bookclerk-demo-seed: could not reopen the library ({err}); using sample fields");
                StoreRecords::new()
            }
        },
        Err(err) => {
            eprintln!("bookclerk-demo-seed: could not enable the storefronts ({err:#}); using sample fields");
            StoreRecords::new()
        }
    };
    // A store that refuses the demo's network still gets its real records.
    Ok(merge_records(records, committed_records()?))
}

/// Looks every sample title up in its storefront's public catalog, through
/// the storefront plugins, within [`LOOKUP_BUDGET`].
///
/// Never fails: a storefront that does not start, a search that errors or
/// times out, or a title with no confident match just has no record.
async fn store_records(host: &HostControlPlane) -> StoreRecords {
    let started = tokio::time::Instant::now();
    let deadline = started + LOOKUP_BUDGET;
    let now = Utc::now();
    let services = SessionServices::from_outbox(Some(&host.store));
    let loading = host.load_sources(&services);
    let sources = match tokio::time::timeout_at(deadline, loading).await {
        Ok(Ok(sources)) => sources,
        Ok(Err(err)) => {
            eprintln!(
                "bookclerk-demo-seed: storefronts did not start ({err}); using sample fields"
            );
            return StoreRecords::new();
        }
        Err(_) => {
            eprintln!(
                "bookclerk-demo-seed: storefronts took too long to start; using sample fields"
            );
            return StoreRecords::new();
        }
    };
    // Each search has the rest of the budget, so a slow store costs only
    // its own titles.
    let searches = lookups().into_iter().map(|lookup| {
        let source = sources.get(lookup.store);
        async move {
            let source = source?;
            let opts = CatalogSearchOpts {
                query: search_query(&lookup),
                region: "us".into(),
                limit: LOOKUP_HITS,
                ..CatalogSearchOpts::default()
            };
            let hits = match tokio::time::timeout_at(deadline, source.search_catalog(&opts)).await {
                Ok(Ok(hits)) => hits,
                Ok(Err(err)) => {
                    tracing::warn!(store = lookup.store, %err, "catalog search failed");
                    return None;
                }
                Err(_) => {
                    tracing::warn!(store = lookup.store, "catalog search timed out");
                    return None;
                }
            };
            let hit = best_match(&lookup, &hits, now)?.clone();
            let hit = bookclerk_demo_seed::with_details(
                |id| async move { source.catalog_detail(&id).await },
                hit,
                deadline,
            )
            .await;
            Some((lookup, hit))
        }
    });
    let found: Vec<Option<(Lookup, CatalogHit)>> = futures::future::join_all(searches).await;
    distinct_records(
        found
            .into_iter()
            .flatten()
            .map(|(lookup, hit)| (lookup.key, hit))
            .collect(),
    )
}

/// Approves the requested grant of each enrolled storefront and the
/// [`OBSERVABILITY_STORE`] (then gives it its
/// demo settings and turns observability on, [`configure_store`]), and
/// deploys its default instance on this node: what
/// the Worker does through bookclerkd's operator API once the daemon is up
/// (tools/demo/src/lifecycle.ts), and what `bookclerk plugins approve --yes`
/// and `plugins deploy` do. The grant is exactly what the plugin's manifest
/// asks for, so the Worker finds both already in place and changes nothing.
///
/// # Errors
///
/// Returns an error when the grants file or a storefront's deployment cannot
/// be written. An observability store that cannot be deployed is logged
/// instead.
async fn enable_demo_plugins(host: &HostControlPlane) -> anyhow::Result<()> {
    let files_dir = &host.config.paths().files_dir;
    let mut grants = PluginGrantStore::load(files_dir)?;
    let mut fronts = Vec::new();
    let ids = STOREFRONTS
        .iter()
        .map(|front| (front.id, true))
        .chain(std::iter::once((OBSERVABILITY_STORE, false)));
    for (id, required) in ids {
        if let Some(enrolled) = host.enrolled.iter().find(|e| e.plugin.alias() == id) {
            let plugin = &enrolled.plugin;
            grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
            fronts.push((plugin.plugin_key().canonical(), required));
        }
    }
    grants.save(files_dir)?;
    for (key, required) in fronts {
        match deploy_on_node(&host.store, host.node_id(), key).await {
            Ok(()) => {}
            Err(err) if required => return Err(err),
            // The observability store must not cost the storefronts their
            // live records; the demo runs without it.
            Err(err) => eprintln!("bookclerk-demo-seed: {key} not deployed: {err:#}"),
        }
    }
    // The store keeps records in memory only, so it needs no bucket and the
    // demo still has no storage destination.
    if let Some(store) = host
        .enrolled
        .iter()
        .find(|e| e.plugin.alias() == OBSERVABILITY_STORE)
    {
        let key = store.plugin.plugin_key().canonical();
        if let Err(err) = configure_store(&host.store, key).await {
            eprintln!("bookclerk-demo-seed: the observability store is not set up: {err:#}");
        }
    }
    Ok(())
}

/// `--list-covers`: joins what the visitor's fetch left in several rows
/// ([`join_entities`]), then writes the cover URLs a new session's first pages can
/// show to `path`. Run it after bookclerkd has stopped.
///
/// # Errors
///
/// Returns an error when the library cannot be opened or read, or the list
/// cannot be written.
async fn list_covers(config: &Config, path: &std::path::Path) -> anyhow::Result<()> {
    let host = bookclerk_plugin_host::open_host_control_plane(config)
        .await
        .context("open the library")?;
    join_entities(&host.store).await;
    let urls = covers::cover_urls(&host.store).await?;
    std::fs::write(path, covers::list_text(&urls))
        .with_context(|| format!("write {}", path.display()))?;
    eprintln!(
        "bookclerk-demo-seed: listed {} cover(s) to bake",
        urls.len()
    );
    Ok(())
}

/// `--fill-pages`: reads the store text and pictures of the authors and
/// series of the seeded books, so their pages show them at once.
///
/// # Errors
///
/// Returns an error when the library cannot be opened, the storefronts do
/// not start, or a library read or write fails. A store that fails on a
/// page is reported, not fatal.
async fn fill_pages(config: &Config) -> anyhow::Result<()> {
    let host = bookclerk_plugin_host::open_host_control_plane(config)
        .await
        .context("open the library")?;
    let services = SessionServices::from_outbox(Some(&host.store));
    let sources = host
        .load_sources(&services)
        .await
        .context("start the storefronts")?;
    let started = std::time::Instant::now();
    let report = pages::fill_pages(&host.store, &sources.all(), pages::FILL_BUDGET).await?;
    eprintln!(
        "bookclerk-demo-seed: filled {} author and series page(s) in {:.1} s, {} with a picture; {} left",
        report.filled,
        started.elapsed().as_secs_f64(),
        report.pictures,
        report.left
    );
    Ok(())
}

/// Joins the people, series and books the bookclerkd that just stopped left
/// in several rows, as it would itself half a minute after storing them, so
/// no container has to. Best effort: a container joins what is left.
async fn join_entities(store: &bookclerk_library::LibraryStore) {
    match store.reconcile_entities().await {
        Ok(joined) => eprintln!(
            "bookclerk-demo-seed: joined {} row(s) of people, {} of series and {} of books",
            joined.people, joined.series, joined.works
        ),
        Err(err) => eprintln!("bookclerk-demo-seed: joining people and books failed: {err:#}"),
    }
}

/// `--queue-visitor-fetch`: joins what Sam's fetch left in several rows
/// ([`join_entities`]), then queues the visitor's Discover candidate fetch
/// and prints its subject key on stdout, for the bake to wait on.
///
/// # Errors
///
/// Returns an error when the library cannot be opened, holds no visitor,
/// or refuses the job.
async fn queue_visitor(config: &Config) -> anyhow::Result<()> {
    let host = bookclerk_plugin_host::open_host_control_plane(config)
        .await
        .context("open the library")?;
    join_entities(&host.store).await;
    let limits = JobLimits {
        max_pending: i64::from(config.jobs.max_pending),
        max_attempts: i64::from(config.jobs.max_attempts),
    };
    let subject = queue_visitor_fetch(&host.store, limits).await?;
    eprintln!("bookclerk-demo-seed: queued the visitor's Discover fetch");
    println!("{subject}");
    Ok(())
}

/// `--bake-covers`: requests every listed cover from the running bookclerkd,
/// so its cache holds them. Best effort: failures are reported, not fatal.
///
/// # Errors
///
/// Returns an error when the list or bookclerkd's cover key cannot be read.
fn bake_covers(config: &Config, list: &std::path::Path, base: &str) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(list).with_context(|| format!("read {}", list.display()))?;
    let urls = covers::parse_list(&text);
    let key = covers::read_key(&config.paths().cache_dir)?;
    let bearer = std::env::var("BOOKCLERK_OPERATOR_TOKEN").ok();
    let started = std::time::Instant::now();
    let report = covers::warm(base, &key, bearer.as_deref(), &urls, covers::WARM_BUDGET);
    eprintln!(
        "bookclerk-demo-seed: cached {} cover(s) in {:.1} s; {} failed, {} not reached",
        report.cached,
        started.elapsed().as_secs_f64(),
        report.failed,
        report.skipped
    );
    Ok(())
}

/// Longest `--bake-finish` waits for the guests it started (the database
/// guest among them) to stop before it checks the SQLite side files.
const GUEST_STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(20);

/// Turns the seeded files dir into the template the demo image ships.
///
/// Strips the install's own state from the library
/// ([`strip_install_state`]: it refuses a library holding any sealed secret
/// or session), stops the guests it started so the database guest
/// checkpoints its WAL, then deletes what every container must make for
/// itself ([`clear_install_files`]). Run it after bookclerkd has stopped.
///
/// # Errors
///
/// Returns an error when the library cannot be opened or stripped, a guest
/// does not stop in time, a file cannot be removed, or the rollback journal
/// or WAL still holds data (it would carry writes the copy cannot see).
async fn bake_finish(config: &Config) -> anyhow::Result<()> {
    let paths = config.paths().clone();
    {
        let host = bookclerk_plugin_host::open_host_control_plane(config)
            .await
            .context("open the library")?;
        let stripped = strip_install_state(&host.store)
            .await
            .context("strip install state")?;
        eprintln!(
            "bookclerk-demo-seed: stripped {} library identity row(s), {} lease(s), {} heartbeat(s)",
            stripped.identity_rows, stripped.leases, stripped.node_status
        );
    }
    finish_install_files(&paths.files_dir, &paths.cache_dir, GUEST_STOP_GRACE).await?;
    eprintln!("bookclerk-demo-seed: the files dir is ready to bake");
    Ok(())
}
