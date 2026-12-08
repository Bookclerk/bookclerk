//! Database calls overlap end to end: host vat, workerd's native
//! forwarding, the PostgreSQL guest and its pool.
//!
//! A batch that waits inside PostgreSQL (on a table another client locked)
//! must not hold up independent calls on the same session: a write, a read,
//! and a backup read view's reads. Correctness is the test, not timing:
//! before end-to-end multiplexing the second call queued behind the first in
//! the host's vat loop and the guest's process-wide gate, and never finished
//! while the lock was held.
//!
//! Ignored by default (needs `BOOKCLERK_TEST_POSTGRES_URL`, the built
//! `bookclerk-plugin-database-postgres`, `bookclerk-workerd` and the pinned
//! `workerd` beside the test binary); CI runs it in the `postgres` job:
//!
//! ```text
//! cargo test -p bookclerk-plugin-host --test postgres_overlap -- --ignored --nocapture
//! ```

// Test code: unwrap/expect and panics are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use bookclerk_config::task::JoinSetExt;
use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_plugin_catalog::{PluginKey, PluginProvenance};
use bookclerk_plugin_host::{
    consent_request, overlay_host_implied_network, DiscoveredPlugin, ExternalDatabase,
    PluginGrantStore,
};
use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait, Value};
use tempfile::TempDir;

/// Held for the whole of each test: every test stages the same platform
/// PluginKey with a grant of its own, and saving one fences live sessions of
/// that key whose grant differs, so two tests running at once would stop
/// each other's guest.
static ONE_GUEST_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Staged PostgreSQL guest: install and files directories kept alive for the
/// run.
struct StagedGuest {
    /// Files directory (grants, plugin state) for the run.
    files: TempDir,
    /// Install directory holding `plugin.toml` and the guest binary.
    _install: TempDir,
    /// The staged plugin, identified as the verified platform package.
    plugin: DiscoveredPlugin,
}

/// File name of the PostgreSQL guest binary on this platform.
fn binary_name() -> &'static str {
    if cfg!(windows) {
        "bookclerk-plugin-database-postgres.exe"
    } else {
        "bookclerk-plugin-database-postgres"
    }
}

/// Answers the built guest binary beside the test binary or in `target/`.
fn postgres_binary() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        candidates.extend(
            bookclerk_sandbox::helper_search_dirs(&exe)
                .into_iter()
                .map(|dir| dir.join(binary_name())),
        );
    }
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("target"));
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    candidates.push(target.join(profile).join(binary_name()));
    candidates.into_iter().find(|path| path.is_file())
}

/// Copies the guest's manifest and binary into a fresh install directory and
/// identifies it as the verified platform package, as staging does.
fn stage_postgres_guest() -> Option<StagedGuest> {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("crates/bookclerk-plugins/optional/database-postgres");
    let binary = postgres_binary()?;
    let install = TempDir::new().ok()?;
    let manifest_path = install.path().join("plugin.toml");
    let mut text = std::fs::read_to_string(src.join("plugin.toml")).ok()?;
    if cfg!(windows) {
        text = text.replace(
            "\"./bookclerk-plugin-database-postgres\"",
            &format!("\"./{}\"", binary_name()),
        );
    }
    std::fs::write(&manifest_path, &text).ok()?;
    let dest_bin = install.path().join(binary_name());
    std::fs::copy(&binary, &dest_bin).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&dest_bin).ok()?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&dest_bin, perms).ok()?;
    }
    let manifest = bookclerk_plugin_manifest::parse(&text).ok()?;
    let files = TempDir::new().ok()?;
    let mut plugin = DiscoveredPlugin::try_new(
        manifest,
        install.path().to_path_buf(),
        dest_bin,
        Some(files.path()),
    )
    .ok()?;
    let key = PluginKey::platform("bookclerk-plugin-database-postgres", "postgres").ok()?;
    plugin.identity.plugin_key = key.clone();
    plugin.identity.artifact.plugin_key = key;
    plugin.identity.provenance = PluginProvenance::VerifiedStaged;
    Some(StagedGuest {
        files,
        plugin,
        _install: install,
    })
}

/// Host configuration that runs the staged guest against `postgres_url`.
fn guest_config(files: &Path, postgres_url: String) -> Config {
    let mut config = Config {
        paths: Some(Paths::from_files_dir(files.to_path_buf())),
        ..Config::default()
    };
    // The overlap under test is in the session, not the jail.
    config.plugins.isolation = Isolation::Off;
    config.database.plugin = "postgres".to_string();
    config.database.postgres.url = Some(postgres_url);
    config
}

/// Records the guest's consent grant, with the host-implied network grant
/// for the database server.
fn approve_guest(config: &Config, plugin: &DiscoveredPlugin) {
    let files = &config.paths().files_dir;
    let mut grants = PluginGrantStore::load(files).expect("load grants");
    let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
    overlay_host_implied_network(&mut grant, plugin, config, std::slice::from_ref(plugin));
    grants.upsert(grant);
    grants.save(files).expect("save grants");
}

/// Whether the PostgreSQL tests can run; panics when CI requires them and
/// the server URL is missing.
fn postgres_plugin_tests_enabled() -> bool {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty());
    if url.is_some() {
        return true;
    }
    assert!(
        std::env::var("BOOKCLERK_REQUIRE_POSTGRES_TESTS")
            .ok()
            .as_deref()
            != Some("1"),
        "BOOKCLERK_TEST_POSTGRES_URL is required when BOOKCLERK_REQUIRE_POSTGRES_TESTS=1"
    );
    false
}

/// Creates a fresh database on the test server and answers its URL.
async fn create_disposable_postgres_url() -> String {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").expect("BOOKCLERK_TEST_POSTGRES_URL");
    let db_name = format!("overlap_{}", uuid::Uuid::new_v4().as_simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect BOOKCLERK_TEST_POSTGRES_URL");
    admin
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("CREATE DATABASE {db_name}"),
        ))
        .await
        .expect("create disposable postgres database");
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url.as_str(), None),
    };
    let base = base.trim_end_matches('/');
    let head = &base[..base.rfind('/').expect("the URL names a database")];
    match query {
        Some(q) => format!("{head}/{db_name}?{q}"),
        None => format!("{head}/{db_name}"),
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and bookclerk-plugin-database-postgres"]
async fn independent_calls_overlap_through_postgres_guest() {
    if !postgres_plugin_tests_enabled() {
        return;
    }
    let _one = ONE_GUEST_AT_A_TIME.lock().await;
    let staged = stage_postgres_guest().unwrap_or_else(|| {
        panic!("postgres plugin binary missing; cargo build -p bookclerk-plugin-database-postgres")
    });
    let url = create_disposable_postgres_url().await;
    let config = guest_config(staged.files.path(), url.clone());
    approve_guest(&config, &staged.plugin);
    let ext = ExternalDatabase::spawn(&staged.plugin, &config)
        .await
        .unwrap_or_else(|err| panic!("spawn postgres: {err}"));
    let (db, caps) = ext
        .connect(&config)
        .await
        .unwrap_or_else(|err| panic!("connect postgres: {err}"));

    // Another client holds `accounts`, so a read of it waits inside
    // PostgreSQL until the lock goes.
    let outsider = sea_orm::Database::connect(url.as_str())
        .await
        .expect("outside connection");
    let held = outsider.begin().await.expect("outside begin");
    held.execute_raw(Statement::from_string(
        DbBackend::Postgres,
        "LOCK TABLE accounts IN ACCESS EXCLUSIVE MODE".to_string(),
    ))
    .await
    .expect("lock accounts");

    let blocked = db.query_all_raw(bookclerk_db_exec::canonical_statement(
        "SELECT account_id FROM accounts",
        [],
    ));
    tokio::pin!(blocked);
    tokio::select! {
        out = &mut blocked => panic!("the locked read must wait: {out:?}"),
        () = tokio::time::sleep(Duration::from_millis(500)) => {}
    }

    let handles = ext.library_unit_handles(caps);
    let others = async {
        let view = handles.open_read_view().await.expect("open a read view");
        // PostgreSQL fixes a REPEATABLE READ snapshot at its first read.
        let before = view
            .conn
            .query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
                [Value::from("overlap")],
            ))
            .await
            .expect("the read view reads beside the waiting read");
        assert!(before.is_empty());
        db.execute_raw(bookclerk_db_exec::canonical_statement(
            "INSERT INTO bookclerk_slots (slot_key, bump) VALUES (?, ?)",
            [Value::from("overlap"), Value::from(3_i64)],
        ))
        .await
        .expect("a write runs beside the waiting read");
        let rows = db
            .query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
                [Value::from("overlap")],
            ))
            .await
            .expect("a read runs beside the waiting read");
        assert_eq!(rows.len(), 1, "the write committed");
        let seen = view
            .conn
            .query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
                [Value::from("overlap")],
            ))
            .await
            .expect("the read view reads beside the waiting read");
        assert!(
            seen.is_empty(),
            "the view keeps the snapshot from before the write"
        );
        view.control.close().await.expect("close the read view");
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::select! {
            biased;
            () = others => {}
            out = &mut blocked => panic!("the locked read ended early: {out:?}"),
        }
    })
    .await
    .expect("independent calls must not queue behind a waiting one");

    held.rollback().await.expect("release the lock");
    tokio::time::timeout(Duration::from_secs(20), blocked)
        .await
        .expect("the locked read finishes once the lock goes")
        .expect("locked read");
}

/// Calls the library may have admitted (running or waiting) on one vat:
/// its share of the lanes plus its share of the waiting room
/// (`vat_admission`: three quarters of 32 lanes and of 1024 places).
const LIBRARY_ADMITTED_MAX: usize = 24 + LIBRARY_WAITING;

/// Fewest calls the library holds admitted once saturated: its share of the
/// waiting room plus its share of the streamed calls (three quarters of
/// 16), the smaller of its two in-flight bounds when its reads stream.
const LIBRARY_ADMITTED_MIN: usize = 12 + LIBRARY_WAITING;

/// The library's share of the waiting room (three quarters of 1024).
const LIBRARY_WAITING: usize = 768;

/// Locks `accounts` inside `txn`, so every read of it waits until `txn`
/// ends.
async fn lock_accounts(txn: &sea_orm::DatabaseTransaction) {
    txn.execute_raw(Statement::from_string(
        DbBackend::Postgres,
        "LOCK TABLE accounts IN ACCESS EXCLUSIVE MODE".to_string(),
    ))
    .await
    .expect("lock accounts");
}

/// Waits for every read in `calls` to succeed.
async fn finish_all(calls: &mut tokio::task::JoinSet<Result<usize, sea_orm::DbErr>>) {
    tokio::time::timeout(Duration::from_secs(120), async {
        while let Some(next) = calls.join_next().await {
            next.expect("task").expect("an admitted read");
        }
    })
    .await
    .expect("admitted reads finish once the lock goes");
}

/// Starts `offered` reads that wait on a locked table and waits until every
/// refusal has come back.
///
/// # Returns
///
/// How many reads were admitted (they still wait on the lock), and the
/// reads themselves.
async fn saturate<F, Fut>(
    db: &sea_orm::DatabaseConnection,
    offered: usize,
    read: F,
) -> (usize, tokio::task::JoinSet<Result<usize, sea_orm::DbErr>>)
where
    F: Fn(sea_orm::DatabaseConnection) -> Fut,
    Fut: std::future::Future<Output = Result<usize, sea_orm::DbErr>> + Send + 'static,
{
    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..offered {
        calls.spawn_traced(read(db.clone()));
    }
    // Calls past the waiting room are refused at once, not queued.
    let mut refused = 0usize;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while refused < offered - LIBRARY_ADMITTED_MAX {
        let next = tokio::time::timeout_at(deadline, calls.join_next())
            .await
            .expect("refusals arrive while the guest is saturated")
            .expect("calls remain")
            .expect("task");
        match next {
            Err(err) if is_admission_refusal(&err) => refused += 1,
            other => panic!("only refusals end while the table is locked: {other:?}"),
        }
    }
    // Nothing else ends: the rest are admitted and waiting.
    tokio::time::sleep(Duration::from_millis(500)).await;
    while let Some(next) = calls.try_join_next() {
        match next.expect("task") {
            Err(err) if is_admission_refusal(&err) => refused += 1,
            other => panic!("only refusals end while the table is locked: {other:?}"),
        }
    }
    (offered - refused, calls)
}

/// Whether `err` is the vat's refusal of a call past its waiting room.
fn is_admission_refusal(err: &sea_orm::DbErr) -> bool {
    err.to_string()
        .contains("too many database calls are waiting")
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and bookclerk-plugin-database-postgres"]
async fn host_admission_stays_bounded_when_saturated_through_postgres_guest() {
    if !postgres_plugin_tests_enabled() {
        return;
    }
    let _one = ONE_GUEST_AT_A_TIME.lock().await;
    let staged = stage_postgres_guest().unwrap_or_else(|| {
        panic!("postgres plugin binary missing; cargo build -p bookclerk-plugin-database-postgres")
    });
    let url = create_disposable_postgres_url().await;
    let config = guest_config(staged.files.path(), url.clone());
    approve_guest(&config, &staged.plugin);
    let ext = ExternalDatabase::spawn(&staged.plugin, &config)
        .await
        .unwrap_or_else(|err| panic!("spawn postgres: {err}"));
    let (db, _caps) = ext
        .connect(&config)
        .await
        .unwrap_or_else(|err| panic!("connect postgres: {err}"));

    // Every read of `accounts` waits inside PostgreSQL while another client
    // holds it, so calls pile up behind the host's admission.
    let outsider = sea_orm::Database::connect(url.as_str())
        .await
        .expect("outside connection");
    let held = outsider.begin().await.expect("outside begin");
    lock_accounts(&held).await;

    let locked_read = |db: sea_orm::DatabaseConnection| async move {
        db.query_all_raw(bookclerk_db_exec::canonical_statement(
            "SELECT account_id FROM accounts",
            [],
        ))
        .await
        .map(|rows| rows.len())
    };
    let offered = LIBRARY_ADMITTED_MAX + 32;
    let (admitted, mut calls) = saturate(&db, offered, locked_read).await;
    assert!(
        (LIBRARY_ADMITTED_MIN..=LIBRARY_ADMITTED_MAX).contains(&admitted),
        "admitted {admitted} of {offered}"
    );

    // Callers that give up leave nothing behind. With the table still
    // locked, the abandoned waiters' places are all free again, and so are
    // the running reads' slots: a library read streams, so the guest opens
    // its reply before the statement ends and the call holds only a stream
    // slot, which dropping its reader gives back (the guest then rolls that
    // read back).
    calls.abort_all();
    while calls.join_next().await.is_some() {}
    let (again_admitted, mut again) = saturate(&db, offered, locked_read).await;
    assert_eq!(
        again_admitted, admitted,
        "abandoned callers returned every place and stream slot"
    );
    held.rollback().await.expect("release the lock");
    finish_all(&mut again).await;

    // Once the running calls end, every lane is back too: locked again, a
    // new wave is admitted exactly as far as the first.
    let held = outsider.begin().await.expect("outside begin");
    lock_accounts(&held).await;
    let (last_admitted, mut last) = saturate(&db, offered, locked_read).await;
    assert_eq!(
        last_admitted, admitted,
        "every slot came back ({last_admitted} admitted after, {admitted} before)"
    );
    held.rollback().await.expect("release the lock");
    finish_all(&mut last).await;
}
